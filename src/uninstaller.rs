use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};
use chrono::{DateTime, NaiveDateTime, Utc};
use rayon::prelude::*;
use serde::Serialize;

use crate::cleaner::{is_forbidden_path, pid_still_runs, CleanItemResult, CleanRunRecord};
use crate::config::{AppConfig, DeleteMode};
use crate::scanner::inspect_macos_flags;

#[derive(Debug, Clone, Serialize)]
pub struct AppRelatedEntry {
    pub kind: String,
    pub path: PathBuf,
    pub size_bytes: u64,
    pub requires_admin: bool,
    pub is_launch_plist: bool,
    pub selected: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstalledApp {
    pub id: String,
    pub name: String,
    pub bundle_id: String,
    pub version: String,
    pub app_path: PathBuf,
    pub app_size_bytes: u64,
    pub last_used_days: Option<u64>,
    pub running_pids: Vec<u32>,
    pub related: Vec<AppRelatedEntry>,
    pub is_self: bool,
    pub requires_admin: bool,
}

impl InstalledApp {
    pub fn related_size_bytes(&self) -> u64 {
        self.related
            .iter()
            .filter(|r| r.selected)
            .map(|r| r.size_bytes)
            .sum()
    }

    pub fn total_size_bytes(&self) -> u64 {
        self.app_size_bytes.saturating_add(self.related_size_bytes())
    }
}

#[derive(Debug, Clone)]
pub struct UninstallOptions {
    pub remove_app_bundle: bool,
    pub reset_tcc_permissions: bool,
    pub unload_launch_items: bool,
    pub quit_running_app: bool,
    pub delete_mode: DeleteMode,
}

fn measure_phys_bytes(path: &Path) -> u64 {
    crate::disk_usage::measure(path).0.size_bytes
}

fn read_info_plist(app_path: &Path) -> (String, String, String) {
    let stem = app_path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "App".into());
    let plist_path = app_path.join("Contents/Info.plist");
    if !plist_path.exists() {
        return (stem, String::new(), String::new());
    }

    let Ok(out) = Command::new("plutil")
        .args(["-convert", "json", "-o", "-"])
        .arg(&plist_path)
        .output()
    else {
        return (stem, String::new(), String::new());
    };
    if !out.status.success() {
        return (stem, String::new(), String::new());
    }
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&out.stdout) else {
        return (stem, String::new(), String::new());
    };

    let name = v
        .get("CFBundleDisplayName")
        .or_else(|| v.get("CFBundleName"))
        .and_then(|x| x.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or(stem);
    let bundle_id = v
        .get("CFBundleIdentifier")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let version = v
        .get("CFBundleShortVersionString")
        .or_else(|| v.get("CFBundleVersion"))
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .trim()
        .to_string();

    (name, bundle_id, version)
}

fn app_last_used_days(app_path: &Path) -> Option<u64> {
    if let Ok(out) = Command::new("mdls")
        .args(["-raw", "-name", "kMDItemLastUsedDate"])
        .arg(app_path)
        .output()
    {
        if out.status.success() {
            let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if raw != "(null)" && !raw.is_empty() {
                if let Ok(dt) = DateTime::parse_from_str(&raw, "%Y-%m-%d %H:%M:%S %z") {
                    return Some((Utc::now() - dt.with_timezone(&Utc)).num_days().max(0) as u64);
                }
                if let Ok(ndt) = NaiveDateTime::parse_from_str(&raw, "%Y-%m-%d %H:%M:%S") {
                    let dt = DateTime::<Utc>::from_naive_utc_and_offset(ndt, Utc);
                    return Some((Utc::now() - dt).num_days().max(0) as u64);
                }
            }
        }
    }
    fs::metadata(app_path)
        .ok()
        .and_then(|m| m.modified().ok())
        .map(DateTime::<Utc>::from)
        .map(|dt| (Utc::now() - dt).num_days().max(0) as u64)
}

fn snapshot_proc_lines() -> Vec<(u32, String)> {
    let Ok(out) = Command::new("ps").args(["-axo", "pid=,args="]).output() else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut rows = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        let mut parts = t.splitn(2, char::is_whitespace);
        if let (Some(pid_s), Some(args)) = (parts.next(), parts.next()) {
            if let Ok(pid) = pid_s.trim().parse::<u32>() {
                rows.push((pid, args.trim().to_string()));
            }
        }
    }
    rows
}

/// Discovers related support files, caches, containers, preferences, LaunchAgents,
/// LaunchDaemons, and privileged helpers for a given installed app.
fn find_related_files(app_name: &str, bundle_id: &str, home: &Path) -> Vec<AppRelatedEntry> {
    let name_low = app_name.to_lowercase();
    let bid_low = bundle_id.to_lowercase();
    let mut entries = Vec::new();
    let mut seen: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();

    let mut push_if_match = |kind: &str, path: PathBuf, is_launch: bool| {
        if !path.exists() || seen.contains(&path) {
            return;
        }
        seen.insert(path.clone());
        let (sip, admin) = inspect_macos_flags(&[path.clone()]);
        if sip {
            return;
        }
        let sz = measure_phys_bytes(&path);
        entries.push(AppRelatedEntry {
            kind: kind.to_string(),
            path,
            size_bytes: sz,
            requires_admin: admin,
            is_launch_plist: is_launch,
            selected: true,
        });
    };

    let matches_entry = |fname: &str, strict_bid_only: bool| -> bool {
        let fl = fname.to_lowercase();
        if !bid_low.is_empty() {
            if fl == bid_low
                || fl.starts_with(&format!("{bid_low}."))
                || fl.contains(&bid_low)
            {
                return true;
            }
        }
        if !strict_bid_only && name_low.len() >= 4 && fl == name_low {
            return true;
        }
        false
    };

    let scan_specs: Vec<(PathBuf, &str, bool, bool)> = vec![
        (home.join("Library/Application Support"), "Application Support", false, false),
        (home.join("Library/Caches"), "Cache", false, false),
        (home.join("Library/Containers"), "Container", true, false),
        (home.join("Library/Group Containers"), "Group Container", true, false),
        (home.join("Library/Preferences"), "Preferences", true, false),
        (home.join("Library/Saved Application State"), "Saved State", true, false),
        (home.join("Library/HTTPStorages"), "HTTP Storage", true, false),
        (home.join("Library/WebKit"), "WebKit Data", true, false),
        (home.join("Library/Logs"), "Logs", false, false),
        (home.join("Library/LaunchAgents"), "User LaunchAgent", true, true),
        (PathBuf::from("/Library/LaunchAgents"), "System LaunchAgent", true, true),
        (PathBuf::from("/Library/LaunchDaemons"), "LaunchDaemon", true, true),
        (PathBuf::from("/Library/PrivilegedHelperTools"), "Privileged Helper", true, false),
        (PathBuf::from("/Library/Application Support"), "System App Support", false, false),
        (PathBuf::from("/Library/Preferences"), "System Preferences", true, false),
    ];

    for (dir, kind, strict_bid, is_launch) in scan_specs {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for ent in rd.flatten() {
            let fname = ent.file_name().to_string_lossy().to_string();
            if matches_entry(&fname, strict_bid) {
                push_if_match(kind, ent.path(), is_launch);
            }
        }
    }

    entries.sort_by(|a, b| b.size_bytes.cmp(&a.size_bytes));
    entries
}

pub fn scan_installed_apps() -> Vec<InstalledApp> {
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
    let procs = snapshot_proc_lines();

    let mut bundles = Vec::new();
    for dir in [PathBuf::from("/Applications"), home.join("Applications")] {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for ent in rd.flatten() {
            let p = ent.path();
            if p.is_dir() && p.extension().and_then(|e| e.to_str()) == Some("app") {
                // Skip Apple system bundles if any symlinked into /Applications
                let (sip, _) = inspect_macos_flags(&[p.clone()]);
                if !sip {
                    bundles.push(p);
                }
            }
        }
    }

    let mut apps: Vec<InstalledApp> = bundles
        .into_par_iter()
        .map(|app_path| {
            let (name, bundle_id, version) = read_info_plist(&app_path);
            let app_size_bytes = measure_phys_bytes(&app_path);
            let last_used_days = app_last_used_days(&app_path);
            let path_prefix = app_path.to_string_lossy().to_string();
            let running_pids: Vec<u32> = procs
                .iter()
                .filter(|(_, args)| args.contains(&path_prefix))
                .map(|(pid, _)| *pid)
                .collect();
            let related = find_related_files(&name, &bundle_id, &home);
            let is_self = bundle_id == "com.macsweep.ai";
            let (_, requires_admin) = inspect_macos_flags(&[app_path.clone()]);

            InstalledApp {
                id: if bundle_id.is_empty() {
                    path_prefix
                } else {
                    bundle_id.clone()
                },
                name,
                bundle_id,
                version,
                app_path,
                app_size_bytes,
                last_used_days,
                running_pids,
                related,
                is_self,
                requires_admin,
            }
        })
        .collect();

    apps.sort_by(|a, b| b.total_size_bytes().cmp(&a.total_size_bytes()));
    apps
}

/// Resets ALL macOS TCC Privacy permissions (Full Disk Access, Screen Recording, Camera, Mic,
/// Accessibility, Files & Folders, Contacts, Photos, Automation...) for a given bundle ID.
pub fn reset_app_tcc_permissions(bundle_id: &str) -> Result<String> {
    let bid = bundle_id.trim();
    if bid.is_empty() || bid.starts_with("com.apple.") {
        bail!("Invalid or system bundle ID: {bid}");
    }
    let out = Command::new("tccutil")
        .args(["reset", "All", bid])
        .output()
        .context("failed to execute `tccutil`")?;
    if out.status.success() {
        Ok(format!("Reset all macOS TCC permissions for `{bid}`"))
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("`tccutil` failed ({}): {}", out.status, err.trim())
    }
}

fn shell_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn is_valid_app_uninstall_path(path: &Path) -> bool {
    let s = path.to_string_lossy();
    // Never allow deleting root /Applications itself or system directories
    if s == "/Applications" || s == "/Library" || s.starts_with("/System/") {
        return false;
    }
    if s.starts_with("/Applications/") && s.ends_with(".app") {
        return true;
    }
    if s.starts_with("/Library/LaunchAgents/")
        || s.starts_with("/Library/LaunchDaemons/")
        || s.starts_with("/Library/PrivilegedHelperTools/")
        || s.starts_with("/Library/Application Support/")
        || s.starts_with("/Library/Preferences/")
    {
        return true;
    }
    if let Some(home) = dirs::home_dir() {
        if path.starts_with(home.join("Library")) || path.starts_with(home.join("Applications")) {
            return true;
        }
    }
    false
}

/// Returns why `path` must not be removed during an uninstall, or `None` if removal is allowed.
fn uninstall_block_reason(path: &Path, cfg: &AppConfig) -> Option<String> {
    if !is_valid_app_uninstall_path(path) {
        return Some(format!("Blocked non-app path: {}", path.display()));
    }
    if is_forbidden_path(path) {
        return Some(format!("BLOCKED protected system/credential path: {}", path.display()));
    }
    if cfg.is_path_excluded(path) {
        return Some(format!("Excluded by user settings: {}", path.display()));
    }
    None
}

/// Performs a complete, clean uninstall of an app:
/// 1. Quits running app processes
/// 2. Unloads user/system LaunchAgents & LaunchDaemons
/// 3. Resets macOS TCC permissions (`tccutil reset All <bundle_id>`)
/// 4. Removes `.app` bundle and all selected related files (Trash or Permanent, escalating to
///    macOS Admin dialog only for root-owned paths).
pub fn uninstall_app(app: &InstalledApp, opts: &UninstallOptions, cfg: &AppConfig) -> CleanRunRecord {
    let mut details = Vec::new();
    let mut reclaimed = 0u64;
    let mut succeeded = 0usize;
    let mut failed = 0usize;

    if app.is_self {
        details.push(CleanItemResult {
            id: app.id.clone(),
            name: app.name.clone(),
            estimated_bytes: 0,
            success: false,
            message: "Cannot uninstall MacSweep AI while it is running.".into(),
        });
        return CleanRunRecord {
            timestamp: Utc::now(),
            reclaimed_bytes: 0,
            succeeded: 0,
            failed: 1,
            delete_mode: opts.delete_mode,
            details,
        };
    }

    // Refuse before any side effect (quitting the app, resetting permissions) if the bundle is protected
    if opts.remove_app_bundle {
        if let Some(reason) = uninstall_block_reason(&app.app_path, cfg) {
            details.push(CleanItemResult {
                id: app.id.clone(),
                name: app.name.clone(),
                estimated_bytes: 0,
                success: false,
                message: reason,
            });
            return CleanRunRecord {
                timestamp: Utc::now(),
                reclaimed_bytes: 0,
                succeeded: 0,
                failed: 1,
                delete_mode: opts.delete_mode,
                details,
            };
        }
    }

    // 1. Quit running app cleanly
    if opts.quit_running_app && !app.running_pids.is_empty() {
        let quit_script = format!(
            "tell application \"{}\" to quit",
            app.name.replace('"', "\\\"")
        );
        let _ = Command::new("osascript").args(["-e", &quit_script]).output();
        std::thread::sleep(std::time::Duration::from_millis(500));
        for &pid in &app.running_pids {
            if pid > 100 && pid != std::process::id() && pid_still_runs(pid, &app.app_path.to_string_lossy()) {
                let _ = Command::new("kill").args(["-TERM", &pid.to_string()]).output();
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(350));
        for &pid in &app.running_pids {
            if pid > 100 && pid != std::process::id() && pid_still_runs(pid, &app.app_path.to_string_lossy()) {
                let _ = Command::new("kill").args(["-KILL", &pid.to_string()]).output();
            }
        }
    }

    // 2. Unload user LaunchAgents (system LaunchDaemons unloaded inside admin command below)
    let mut admin_cmds: Vec<String> = Vec::new();
    if opts.unload_launch_items {
        for rel in &app.related {
            if rel.selected && rel.is_launch_plist && uninstall_block_reason(&rel.path, cfg).is_none() {
                if rel.requires_admin {
                    let q = shell_single_quote(&rel.path.to_string_lossy());
                    admin_cmds.push(format!("launchctl unload -w {q} 2>/dev/null || true"));
                } else {
                    let _ = Command::new("launchctl")
                        .args(["unload", "-w"])
                        .arg(&rel.path)
                        .output();
                }
            }
        }
    }

    // 3. Reset macOS TCC Privacy Permissions
    if opts.reset_tcc_permissions && !app.bundle_id.is_empty() {
        match reset_app_tcc_permissions(&app.bundle_id) {
            Ok(msg) => {
                succeeded += 1;
                details.push(CleanItemResult {
                    id: format!("tcc-{}", app.bundle_id),
                    name: format!("TCC Permissions ({})", app.bundle_id),
                    estimated_bytes: 0,
                    success: true,
                    message: msg,
                });
            }
            Err(e) => {
                failed += 1;
                details.push(CleanItemResult {
                    id: format!("tcc-{}", app.bundle_id),
                    name: format!("TCC Permissions ({})", app.bundle_id),
                    estimated_bytes: 0,
                    success: false,
                    message: format!("{e:#}"),
                });
            }
        }
    }

    // 4. Collect all paths to remove (app bundle + selected related files)
    let mut targets: Vec<(String, PathBuf, u64, bool)> = Vec::new();
    if opts.remove_app_bundle {
        targets.push((
            format!("App: {}", app.name),
            app.app_path.clone(),
            app.app_size_bytes,
            app.requires_admin,
        ));
    }
    for rel in &app.related {
        if rel.selected {
            targets.push((
                format!("{}: {}", rel.kind, rel.path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()),
                rel.path.clone(),
                rel.size_bytes,
                rel.requires_admin,
            ));
        }
    }

    let mut admin_targets: Vec<(String, PathBuf, u64)> = Vec::new();
    for (label, path, sz, needs_admin) in targets {
        if !path.exists() {
            continue;
        }
        if let Some(reason) = uninstall_block_reason(&path, cfg) {
            failed += 1;
            details.push(CleanItemResult {
                id: label.clone(),
                name: label,
                estimated_bytes: 0,
                success: false,
                message: reason,
            });
            continue;
        }

        if needs_admin {
            let q = shell_single_quote(&path.to_string_lossy());
            admin_cmds.push(format!("chflags -R nouchg {q} 2>/dev/null || true; rm -rf {q}"));
            admin_targets.push((label, path, sz));
            continue;
        }

        let rm_res = match opts.delete_mode {
            DeleteMode::MoveToTrash => trash::delete(&path).map_err(|e| anyhow::anyhow!("{e}")),
            DeleteMode::PermanentDelete => {
                if path.is_dir() {
                    fs::remove_dir_all(&path).map_err(|e| anyhow::anyhow!("{e}"))
                } else {
                    fs::remove_file(&path).map_err(|e| anyhow::anyhow!("{e}"))
                }
            }
        };

        match rm_res {
            Ok(()) => {
                succeeded += 1;
                reclaimed = reclaimed.saturating_add(sz);
                details.push(CleanItemResult {
                    id: label.clone(),
                    name: label,
                    estimated_bytes: sz,
                    success: true,
                    message: match opts.delete_mode {
                        DeleteMode::MoveToTrash => "Moved to Trash".into(),
                        DeleteMode::PermanentDelete => "Deleted permanently".into(),
                    },
                });
            }
            Err(_) if path.exists() => {
                // Escalate permission-denied items to single batched Admin prompt
                let q = shell_single_quote(&path.to_string_lossy());
                admin_cmds.push(format!("chflags -R nouchg {q} 2>/dev/null || true; rm -rf {q}"));
                admin_targets.push((label, path, sz));
            }
            Err(e) => {
                failed += 1;
                details.push(CleanItemResult {
                    id: label.clone(),
                    name: label,
                    estimated_bytes: 0,
                    success: false,
                    message: format!("{e:#}"),
                });
            }
        }
    }

    // 5. Execute single batched macOS Admin dialog for any root-owned app/daemon/helper files
    if !admin_cmds.is_empty() {
        let joined = admin_cmds.join(" && ");
        let escaped = joined.replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!("do shell script \"{escaped}\" with administrator privileges");
        match Command::new("osascript").args(["-e", &script]).output() {
            Ok(out) if out.status.success() => {
                for (label, _, sz) in admin_targets {
                    succeeded += 1;
                    reclaimed = reclaimed.saturating_add(sz);
                    details.push(CleanItemResult {
                        id: label.clone(),
                        name: label,
                        estimated_bytes: sz,
                        success: true,
                        message: "Removed with Administrator privileges".into(),
                    });
                }
            }
            Ok(out) => {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                for (label, _, _) in admin_targets {
                    failed += 1;
                    details.push(CleanItemResult {
                        id: label.clone(),
                        name: label,
                        estimated_bytes: 0,
                        success: false,
                        message: format!("Admin removal cancelled/failed: {err}"),
                    });
                }
            }
            Err(e) => {
                for (label, _, _) in admin_targets {
                    failed += 1;
                    details.push(CleanItemResult {
                        id: label.clone(),
                        name: label,
                        estimated_bytes: 0,
                        success: false,
                        message: format!("osascript error: {e}"),
                    });
                }
            }
        }
    }

    CleanRunRecord {
        timestamp: Utc::now(),
        reclaimed_bytes: reclaimed,
        succeeded,
        failed,
        delete_mode: opts.delete_mode,
        details,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_root_applications_and_system_paths() {
        assert!(!is_valid_app_uninstall_path(Path::new("/Applications")));
        assert!(!is_valid_app_uninstall_path(Path::new("/System/Applications/Safari.app")));
        assert!(is_valid_app_uninstall_path(Path::new("/Applications/SomeApp.app")));
    }

    #[test]
    fn uninstall_blocks_protected_credential_paths() {
        let cfg = AppConfig::default();
        let home = dirs::home_dir().unwrap();
        for rel in ["Library/Keychains/login.keychain-db", "Library/Messages", "Library/Caches"] {
            assert!(uninstall_block_reason(&home.join(rel), &cfg).is_some(), "{rel}");
        }
    }

    #[test]
    fn uninstall_respects_user_exclusions() {
        let mut cfg = AppConfig::default();
        let path = dirs::home_dir().unwrap().join("Library/Caches/com.example.app");
        assert_eq!(uninstall_block_reason(&path, &cfg), None);
        cfg.excluded_paths.push("~/Library/Caches/com.example.app".into());
        assert!(uninstall_block_reason(&path, &cfg).is_some());
    }

    #[test]
    fn scans_at_least_one_app() {
        let apps = scan_installed_apps();
        assert!(!apps.is_empty());
    }
}
