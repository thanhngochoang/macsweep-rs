use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};
use chrono::Utc;

use crate::config::AppConfig;
use serde::{Deserialize, Serialize};

use crate::scanner::{
    inspect_macos_flags, CleanAction, ItemCategory, SafetyTier, ScanItem,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OsMaintenanceTask {
    ThinApfsSnapshots,
    ResetQuickLookCache,
    FlushFontCache,
    FlushDnsCache,
    RebuildSpotlightIndex,
    PruneUnavailableSimulators,
}

#[derive(Debug, Clone)]
pub struct MaintenanceResult {
    pub task: OsMaintenanceTask,
    pub success: bool,
    pub message: String,
}

/// Checks whether macOS has granted Full Disk Access (FDA) to this process
/// by probing TCC-protected directories (~/.Trash & ~/Library/Mail).
pub fn has_full_disk_access() -> bool {
    let Some(home) = dirs::home_dir() else {
        return false;
    };
    let trash_ok = fs::read_dir(home.join(".Trash")).is_ok();
    let mail_dir = home.join("Library/Mail");
    let mail_ok = !mail_dir.exists() || fs::read_dir(&mail_dir).is_ok();
    trash_ok && mail_ok
}

pub fn open_full_disk_access_settings() {
    let _ = Command::new("open")
        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles")
        .spawn();
}

/// Lists APFS local Time Machine / OS Update snapshots on `/` via `tmutil`.
pub fn list_apfs_local_snapshots() -> Vec<String> {
    let Ok(out) = Command::new("tmutil")
        .args(["listlocalsnapshots", "/"])
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| l.starts_with("com.apple."))
        .collect()
}

/// Collects installed app names and bundle IDs from `/Applications`, `/System/Applications`, and `~/Applications`.
fn collect_installed_app_tokens() -> HashSet<String> {
    let mut tokens = HashSet::new();
    let mut app_dirs = vec![
        PathBuf::from("/Applications"),
        PathBuf::from("/System/Applications"),
    ];
    if let Some(home) = dirs::home_dir() {
        app_dirs.push(home.join("Applications"));
    }

    for dir in app_dirs {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for ent in rd.flatten() {
            let p = ent.path();
            if p.extension().and_then(|e| e.to_str()) != Some("app") {
                continue;
            }
            if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                let low = stem.to_lowercase();
                tokens.insert(low.clone());
                tokens.insert(low.replace(' ', ""));
                for word in low.split_whitespace() {
                    if word.len() >= 4 {
                        tokens.insert(word.to_string());
                    }
                }
            }
            // Extract CFBundleIdentifier cleanly via plutil / plist text scan
            let plist = p.join("Contents/Info.plist");
            if let Ok(raw) = fs::read_to_string(&plist) {
                if let Some(pos) = raw.find("CFBundleIdentifier") {
                    let slice = &raw[pos..raw.len().min(pos + 240)];
                    if let (Some(s1), Some(s2)) = (slice.find("<string>"), slice.find("</string>")) {
                        if s2 > s1 + 8 {
                            let bid = slice[s1 + 8..s2].trim().to_lowercase();
                            tokens.insert(bid.clone());
                            for seg in bid.split('.') {
                                if seg.len() >= 4 && seg != "com" && seg != "org" && seg != "app" {
                                    tokens.insert(seg.to_string());
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    tokens
}

const KNOWN_SHARED_VENDORS: &[&str] = &[
    "apple",
    "com.apple",
    "google",
    "microsoft",
    "adobe",
    "jetbrains",
    "code",
    "claude",
    "antigravity",
    "docker",
    "homebrew",
    "mozilla",
    "firefox",
    "brave",
    "bravesoftware",
    "slack",
    "telegram",
    "raycast",
    "cloudflare",
    "logi",
    "logitech",
    "dbeaver",
    "xmind",
    "apidog",
    "caches",
    "crashreporter",
    "clouddocs",
    "fileprovider",
    "syncservices",
    "addressbook",
    "dock",
    "icdd",
    "knowledge",
    "mobilesync",
    "cef",
    "workspaces",
    "macsweep-rs",
    "node-gyp",
    "geoservices",
    "pip",
    "pnpm",
    "yarn",
    "ms-playwright",
    "lima",
];

/// Scans `~/Library/Application Support` and `~/Library/Caches` for leftover directories
/// that do not match any currently installed `.app` or known system/CLI vendor.
pub fn scan_orphaned_app_paths(home: &Path, cfg: &AppConfig) -> Vec<(String, PathBuf)> {
    let installed = collect_installed_app_tokens();
    let mut found = Vec::new();

    for (base, label) in [
        (home.join("Library/Application Support"), "App Support"),
        (home.join("Library/Caches"), "Caches"),
    ] {
        let Ok(rd) = fs::read_dir(&base) else { continue };
        for ent in rd.flatten() {
            let p = ent.path();
            if !p.is_dir() || cfg.is_path_excluded(&p) {
                continue;
            }
            let name = ent.file_name().to_string_lossy().to_string();
            let low = name.to_lowercase();
            let compact = low.replace([' ', '-', '_', '.'], "");

            if low.starts_with("com.apple.")
                || KNOWN_SHARED_VENDORS
                    .iter()
                    .any(|v| low == *v || low.contains(v))
            {
                continue;
            }

            let matches_installed = installed.iter().any(|tok| {
                tok.len() >= 4
                    && (low.contains(tok) || compact.contains(tok) || tok.contains(&low))
            });
            if !matches_installed {
                found.push((format!("{name} ({label})"), p));
            }
        }
    }
    found
}

/// Scans `~/Downloads` for old standalone `.dmg`, `.pkg`, `.iso` installer files (requires FDA).
pub fn scan_old_download_installers(home: &Path) -> Vec<PathBuf> {
    let dl = home.join("Downloads");
    let Ok(rd) = fs::read_dir(&dl) else {
        return Vec::new();
    };
    let mut installers = Vec::new();
    for ent in rd.flatten() {
        let p = ent.path();
        if !p.is_file() {
            continue;
        }
        if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
            let ex = ext.to_lowercase();
            if matches!(ex.as_str(), "dmg" | "pkg" | "iso" | "ipsw") {
                installers.push(p);
            }
        }
    }
    installers
}

/// Builds a ScanItem for APFS Local Snapshots if any exist.
pub fn build_apfs_snapshot_item() -> Option<ScanItem> {
    let snaps = list_apfs_local_snapshots();
    if snaps.is_empty() {
        return None;
    }
    Some(ScanItem {
        id: "apfs-local-snapshots".into(),
        name: format!("APFS Local Snapshots ({} snapshots)", snaps.len()),
        category: ItemCategory::SystemLeftover,
        safety: SafetyTier::Safe,
        description_vi: format!(
            "Phát hiện {} APFS local snapshots đang giữ dung lượng ẩn trong System Data: {}",
            snaps.len(),
            snaps.iter().take(3).cloned().collect::<Vec<_>>().join(", ")
        ),
        description_en: format!(
            "Found {} APFS local snapshots holding hidden System Data space.",
            snaps.len()
        ),
        display_path: PathBuf::from("/System/Volumes/Data"),
        size_bytes: (snaps.len() as u64) * 512_000_000, // conservative placeholder until thinned
        file_count: snaps.len() as u64,
        last_modified: Some(Utc::now()),
        last_accessed: Some(Utc::now()),
        days_since_used: Some(1),
        used_by_summary: "Time Machine / macOS APFS Snapshots".into(),
        active_processes: Vec::new(),
        top_children: Vec::new(),
        action: CleanAction::ThinApfsSnapshots,
        selected: false,
        requires_admin: false,
        is_sip_restricted: false,
    })
}

/// Returns a list of FDA-unlocked container cache paths (Outlook, Teams, Telegram, Slack)
/// so MacSweep safely cleans only their *Caches*, never losing user chats/emails.
pub fn fda_container_cache_paths(home: &Path) -> Vec<PathBuf> {
    let candidates = [
        home.join("Library/Containers/com.microsoft.Outlook/Data/Library/Caches"),
        home.join("Library/Containers/com.microsoft.teams2/Data/Library/Caches"),
        home.join("Library/Containers/ru.keepcoder.Telegram/Data/Library/Caches"),
        home.join("Library/Containers/com.tinyspeck.slackmacgap/Data/Library/Caches"),
        home.join("Library/Containers/com.microsoft.Word/Data/Library/Caches"),
    ];
    candidates
        .into_iter()
        .filter(|p| p.exists() && fs::read_dir(p).is_ok())
        .collect()
}

/// Executes official Apple macOS maintenance commands safely.
pub fn run_os_maintenance(task: OsMaintenanceTask) -> MaintenanceResult {
    let res: Result<String> = match task {
        OsMaintenanceTask::ThinApfsSnapshots => run_cmd(
            "tmutil",
            &["thinlocalsnapshots", "/", "99999999999", "4"],
        ),
        OsMaintenanceTask::ResetQuickLookCache => run_cmd("qlmanage", &["-r", "cache"]),
        OsMaintenanceTask::FlushFontCache => run_cmd("atsutil", &["databases", "-removeUser"]),
        OsMaintenanceTask::FlushDnsCache => {
            run_admin_cmd("dscacheutil -flushcache && killall -HUP mDNSResponder")
        }
        OsMaintenanceTask::RebuildSpotlightIndex => run_admin_cmd("mdutil -E /"),
        OsMaintenanceTask::PruneUnavailableSimulators => {
            run_cmd("xcrun", &["simctl", "delete", "unavailable"])
        }
    };

    match res {
        Ok(msg) => MaintenanceResult {
            task,
            success: true,
            message: msg,
        },
        Err(e) => MaintenanceResult {
            task,
            success: false,
            message: format!("{e:#}"),
        },
    }
}

fn run_cmd(bin: &str, args: &[&str]) -> Result<String> {
    let out = Command::new(bin)
        .args(args)
        .output()
        .with_context(|| format!("failed to run `{bin}`"))?;
    if out.status.success() {
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Ok(if s.is_empty() {
            format!("`{bin}` completed successfully")
        } else {
            s.lines().take(2).collect::<Vec<_>>().join(" | ")
        })
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("`{bin}` failed ({}): {}", out.status, err.trim())
    }
}

fn run_admin_cmd(shell_cmd: &str) -> Result<String> {
    let escaped = shell_cmd.replace('\\', "\\\\").replace('"', "\\\"");
    let script = format!("do shell script \"{escaped}\" with administrator privileges");
    let out = Command::new("osascript")
        .args(["-e", &script])
        .output()
        .context("failed to run osascript admin prompt")?;
    if out.status.success() {
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Ok(if s.is_empty() {
            "Completed with Administrator privileges".into()
        } else {
            s
        })
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("Cancelled or failed: {}", err.trim())
    }
}

/// Checks if a path is an admin-only OS diagnostic/temp log dir that is NOT SIP-locked.
pub fn is_safe_os_temp_dir(path: &Path) -> bool {
    let (sip, _) = inspect_macos_flags(&[path.to_path_buf()]);
    !sip
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_installed_apps_on_macos() {
        let apps = collect_installed_app_tokens();
        assert!(!apps.is_empty());
    }
}
