use std::fs;
use std::path::Path;
use std::process::Command;

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::config::{AppConfig, DeleteMode};
use crate::scanner::{CleanAction, ScanItem};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CleanItemResult {
    pub id: String,
    pub name: String,
    pub estimated_bytes: u64,
    pub success: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CleanRunRecord {
    pub timestamp: DateTime<Utc>,
    pub reclaimed_bytes: u64,
    pub succeeded: usize,
    pub failed: usize,
    pub delete_mode: DeleteMode,
    pub details: Vec<CleanItemResult>,
}

pub fn load_history() -> Vec<CleanRunRecord> {
    let path = AppConfig::history_path();
    fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn append_history(record: &CleanRunRecord) -> Result<()> {
    let mut history = load_history();
    history.insert(0, record.clone());
    history.truncate(100);
    let dir = AppConfig::config_dir();
    fs::create_dir_all(&dir)?;
    let json = serde_json::to_string_pretty(&history)?;
    fs::write(AppConfig::history_path(), json)?;
    Ok(())
}

/// Multi-layer hardcoded safety guard that CANNOT be bypassed by UI, AI, or MCP.
/// Checks both the raw path AND its canonicalized target to block symlink escapes.
pub fn is_forbidden_path(path: &Path) -> bool {
    if check_single_path_forbidden(path) {
        return true;
    }
    // Resolve symlinks so a malicious/accidental symlink cannot escape into /System or ~/.ssh
    if let Ok(canonical) = fs::canonicalize(path) {
        if check_single_path_forbidden(&canonical) {
            return true;
        }
    }
    false
}

fn check_single_path_forbidden(path: &Path) -> bool {
    let s = path.to_string_lossy();
    let lower = s.to_lowercase();

    // 1. OS / System root directories & everything directly under core OS trees
    let exact_roots = [
        "/",
        "/Users",
        "/System",
        "/System/Volumes",
        "/System/Volumes/Data",
        "/Library",
        "/Applications",
        "/Volumes",
        "/private",
        "/private/etc",
        "/private/var",
        "/etc",
        "/var",
        "/usr",
        "/opt",
        "/bin",
        "/sbin",
        "/cores",
    ];
    if exact_roots.iter().any(|b| s == *b) {
        return true;
    }

    let forbidden_prefixes = [
        "/System/Library",
        "/System/Applications",
        "/System/DriverKit",
        "/System/Cryptexes",
        "/usr/",
        "/bin/",
        "/sbin/",
        "/private/etc/",
        "/etc/",
        "/Library/Extensions",
        "/Library/SystemExtensions",
        "/Library/Keychains",
        "/Library/Apple",
    ];
    if forbidden_prefixes.iter().any(|p| s.starts_with(p)) {
        return true;
    }

    // 2. Critical user personal folders, credential stores and key files
    if let Some(home) = dirs::home_dir() {
        let protected_home_exact = [
            home.clone(),
            home.join("Library"),
            home.join("Library/Application Support"),
            home.join("Library/Caches"),
            home.join("Library/Containers"),
            home.join("Library/Group Containers"),
            home.join("Library/Preferences"),
            home.join("Desktop"),
            home.join("Documents"),
            home.join("Downloads"),
            home.join("Pictures"),
            home.join("Movies"),
            home.join("Music"),
        ];
        if protected_home_exact.iter().any(|p| path == p) {
            return true;
        }
    }
    if check_single_path_private(path) {
        return true;
    }

    // 3. Reject relative path traversal
    if lower.contains("/../") || lower.ends_with("/..") {
        return true;
    }

    false
}

/// Credentials and personal messages: not even the names inside may leave this Mac.
pub fn is_private_path(path: &Path) -> bool {
    check_single_path_private(path) || fs::canonicalize(path).is_ok_and(|p| check_single_path_private(&p))
}

fn check_single_path_private(path: &Path) -> bool {
    if let Some(home) = dirs::home_dir() {
        let private = [
            ".ssh",
            ".gnupg",
            ".aws",
            ".kube",
            "Library/Keychains",
            "Library/Mail",
            "Library/Messages",
            "Library/Photos",
        ];
        if private.iter().any(|p| path.starts_with(home.join(p))) {
            return true;
        }
    }

    // Sensitive key/certificate filenames anywhere
    let Some(name) = path.file_name().and_then(|f| f.to_str()) else { return false };
    let name = name.to_lowercase();
    let sensitive_exts = [".keystore", ".jks", ".pem", ".p12", ".pfx", ".key", ".kdbx"];
    sensitive_exts.iter().any(|ext| name.ends_with(ext))
        || matches!(
            name.as_str(),
            "id_rsa" | "id_ed25519" | "adbkey" | "adbkey.pub" | "known_hosts" | "authorized_keys"
        )
}

/// Why something picked in Folder Lens may not be deleted, if so. There the user can point at any
/// path, so on top of the blocklist this protects the folders macOS and apps expect to exist.
pub fn browse_block_reason(path: &Path, cfg: &AppConfig) -> Option<&'static str> {
    let vi = cfg.language == crate::config::Language::Vietnamese;
    if cfg.is_path_excluded(path) {
        return Some(if vi {
            "Thuộc danh sách không bao giờ xóa của bạn"
        } else {
            "On your never-delete list"
        });
    }
    let in_trash = dirs::home_dir().is_some_and(|h| path.starts_with(h.join(".Trash")));
    if in_trash && cfg.delete_mode == DeleteMode::MoveToTrash {
        return Some(if vi { "Đã ở trong Thùng rác, chỉ có thể xóa vĩnh viễn" } else { "Already in the Trash, can only be deleted permanently" });
    }
    (is_forbidden_path(path) || is_structural_path(path)).then_some(if vi {
        "macOS hoặc tài khoản của bạn cần mục này"
    } else {
        "Needed by macOS or your account"
    })
}

fn is_structural_path(path: &Path) -> bool {
    let Some(home) = dirs::home_dir() else { return true };
    let is_child_of = |parent: &Path| path.parent() == Some(parent);
    if let Ok(inside) = path.strip_prefix(&home) {
        let library = home.join("Library");
        return inside == Path::new("")
            || inside == Path::new(".Trash")
            || is_child_of(&library)
            // Whole cloud accounts: deleting one here deletes it on every device.
            || is_child_of(&library.join("Mobile Documents"))
            || is_child_of(&library.join("CloudStorage"));
    }
    let depth = path.components().count();
    // Only below these; everything else belongs to macOS or to another user.
    let deletable = path.starts_with("/Applications") && depth > 2
        || path.starts_with("/Library") && depth > 3
        || path.starts_with("/opt") && depth > 2
        || path.starts_with("/Users/Shared") && depth > 3
        || path.starts_with("/private/tmp") && depth > 3
        // /private/var/folders/<a>/<b>/{C,T}/...: temporary files and caches of apps.
        || path.starts_with("/private/var/folders") && depth > 7;
    !deletable
}

/// Deletes something picked in Folder Lens.
pub fn delete_browsed(path: &Path, size_bytes: u64, cfg: &AppConfig) -> CleanItemResult {
    let gone = fs::symlink_metadata(path).is_err();
    let res = if gone {
        Ok("Already gone")
    } else if let Some(reason) = browse_block_reason(path, cfg) {
        Err(anyhow::anyhow!("{reason}: {}", path.display()))
    } else {
        remove_single_path(path, cfg).map(|()| match cfg.delete_mode {
            DeleteMode::MoveToTrash => "Moved to Trash",
            DeleteMode::PermanentDelete => "Deleted permanently",
        })
    };
    CleanItemResult {
        id: path.to_string_lossy().into_owned(),
        name: path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        estimated_bytes: if gone || res.is_err() { 0 } else { size_bytes },
        success: res.is_ok(),
        message: match res {
            Ok(msg) => msg.into(),
            Err(e) => format!("{e:#}"),
        },
    }
}

fn remove_single_path(path: &Path, cfg: &AppConfig) -> Result<()> {
    if !path.exists() {
        return Ok(());
    }
    if is_forbidden_path(path) {
        bail!("BLOCKED protected system/credential path: {}", path.display());
    }
    if cfg.is_path_excluded(path) {
        bail!("Excluded by user settings: {}", path.display());
    }

    match cfg.delete_mode {
        DeleteMode::MoveToTrash => {
            trash::delete(path)
                .with_context(|| format!("move to Trash failed for {}", path.display()))?;
        }
        DeleteMode::PermanentDelete => {
            if path.is_dir() {
                fs::remove_dir_all(path)
                    .with_context(|| format!("remove_dir_all failed for {}", path.display()))?;
            } else {
                fs::remove_file(path)
                    .with_context(|| format!("remove_file failed for {}", path.display()))?;
            }
        }
    }
    Ok(())
}

pub fn execute_clean_item(item: &ScanItem, cfg: &AppConfig) -> CleanItemResult {
    if cfg.protect_active_processes
        && item.is_in_use()
        && !matches!(
            item.action,
            CleanAction::DockerBuildCachePrune | CleanAction::DockerImagePrune
        )
    {
        let procs: Vec<String> = item
            .active_processes
            .iter()
            .map(|p| p.name.clone())
            .collect();
        return CleanItemResult {
            id: item.id.clone(),
            name: item.name.clone(),
            estimated_bytes: 0,
            success: false,
            message: format!("Skipped (active process protection): {}", procs.join(", ")),
        };
    }

    let res: Result<String> = match &item.action {
        CleanAction::RemovePaths(paths) => {
            let mut errors = Vec::new();
            for p in paths {
                if let Err(e) = remove_single_path(p, cfg) {
                    errors.push(format!("{e:#}"));
                }
            }
            if errors.is_empty() {
                Ok(match cfg.delete_mode {
                    DeleteMode::MoveToTrash => "Moved to Trash".into(),
                    DeleteMode::PermanentDelete => "Deleted permanently".into(),
                })
            } else {
                Err(anyhow::anyhow!(errors.join("; ")))
            }
        }
        CleanAction::DockerBuildCachePrune => run_cli("docker", &["builder", "prune", "-af"]),
        CleanAction::DockerImagePrune => run_cli("docker", &["image", "prune", "-af"]),
        CleanAction::DockerVolumePrune => run_cli("docker", &["volume", "prune", "-af"]),
        CleanAction::HomebrewCleanup => run_cli("brew", &["cleanup", "--prune=all", "-s"]),
        CleanAction::ThinApfsSnapshots => {
            run_cli("tmutil", &["thinlocalsnapshots", "/", "99999999999", "4"])
        }
        CleanAction::EmptyTrash => empty_macos_trash(),
        CleanAction::AdminForceRemove(_) => Err(anyhow::anyhow!(
            "Requires Admin Force Delete (use 'Buộc xóa / Force Delete' button in Inspector)"
        )),
        CleanAction::SipManaged { .. } => Err(anyhow::anyhow!(
            "SIP-protected by macOS kernel — disable in System Settings to purge"
        )),
    };

    match res {
        Ok(msg) => CleanItemResult {
            id: item.id.clone(),
            name: item.name.clone(),
            estimated_bytes: item.size_bytes,
            success: true,
            message: msg,
        },
        Err(e) => CleanItemResult {
            id: item.id.clone(),
            name: item.name.clone(),
            estimated_bytes: 0,
            success: false,
            message: format!("{e:#}"),
        },
    }
}

/// Explicitly allowlisted macOS system cache/update locations that may be force-deleted
/// via macOS native Administrator authentication (still rejects core OS trees).
fn is_allowlisted_admin_cleanup_path(path: &Path) -> bool {
    let s = path.to_string_lossy();
    matches!(
        s.as_ref(),
        "/System/Volumes/Data/macOS Install Data"
            | "/System/Volumes/Data/MobileSoftwareUpdate"
            | "/Library/Application Support/com.apple.idleassetsd"
            | "/Library/Logs/DiagnosticReports"
    )
}

fn empty_macos_trash() -> Result<String> {
    let home = dirs::home_dir().context("resolve home dir")?;
    let trash_dir = home.join(".Trash");
    let mut removed = 0usize;
    for ent in fs::read_dir(&trash_dir)
        .with_context(|| format!("read {} (grant Full Disk Access)", trash_dir.display()))?
        .flatten()
    {
        let p = ent.path();
        if p.is_dir() {
            fs::remove_dir_all(&p)?;
        } else {
            fs::remove_file(&p)?;
        }
        removed += 1;
    }
    Ok(format!("Emptied Trash ({removed} entries)"))
}

fn is_protected_system_process(name: &str, pid: u32) -> bool {
    if pid <= 100 || pid == std::process::id() {
        return true;
    }
    let low = name.to_lowercase();
    matches!(
        low.as_str(),
        "launchd"
            | "kernel_task"
            | "windowserver"
            | "finder"
            | "dock"
            | "loginwindow"
            | "systemuiserver"
            | "macsweep-rs"
    )
}

/// Whether `pid` still runs an executable whose path contains `expected`. A task can wait in the
/// queue long enough for macOS to give the PID to an unrelated process.
pub fn pid_still_runs(pid: u32, expected: &str) -> bool {
    let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: `buf` is valid for writes of the length passed.
    let len = unsafe { libc::proc_pidpath(pid as i32, buf.as_mut_ptr().cast(), buf.len() as u32) };
    len > 0 && String::from_utf8_lossy(&buf[..len as usize]).contains(expected)
}

fn shell_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn run_admin_shell_script(shell_cmd: &str) -> Result<String> {
    let escaped_for_as = shell_cmd.replace('\\', "\\\\").replace('"', "\\\"");
    let script = format!("do shell script \"{escaped_for_as}\" with administrator privileges");
    let out = Command::new("osascript")
        .args(["-e", &script])
        .output()
        .context("failed to invoke macOS Admin authorization dialog (osascript)")?;
    if out.status.success() {
        Ok("Force-deleted with macOS Administrator privileges".into())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!(
            "Admin Force Delete failed or cancelled: {}",
            stderr.trim().chars().take(200).collect::<String>()
        )
    }
}

/// Force-deletes an item even when held by active processes or root/`sunlnk` flags.
/// - Still strictly blocks core OS trees, user personal folders, credentials, and SIP-locked paths.
/// - Optionally terminates non-critical holding processes (`SIGTERM` -> `SIGKILL`).
/// - Uses native macOS Touch ID / Admin password prompt (`osascript ... with administrator privileges`)
///   when root or `sunlnk` flag removal is required.
pub fn execute_force_clean_item(
    item: &ScanItem,
    kill_holding_processes: bool,
    cfg: &AppConfig,
) -> CleanItemResult {
    if item.is_sip_restricted || matches!(item.action, CleanAction::SipManaged { .. }) {
        return CleanItemResult {
            id: item.id.clone(),
            name: item.name.clone(),
            estimated_bytes: 0,
            success: false,
            message: "Blocked by macOS SIP (SF_RESTRICTED kernel flag). Open System Settings to disable & purge safely.".into(),
        };
    }

    // Step 1: Stop non-critical holding user processes if requested
    let mut killed_notes = Vec::new();
    if kill_holding_processes && !item.active_processes.is_empty() {
        for proc_ref in &item.active_processes {
            if is_protected_system_process(&proc_ref.name, proc_ref.pid)
                || !pid_still_runs(proc_ref.pid, &proc_ref.name)
            {
                continue;
            }
            let pid_s = proc_ref.pid.to_string();
            let _ = Command::new("kill").args(["-TERM", &pid_s]).output();
            killed_notes.push(format!("{} (PID {})", proc_ref.name, proc_ref.pid));
        }
        if !killed_notes.is_empty() {
            std::thread::sleep(std::time::Duration::from_millis(450));
            for proc_ref in &item.active_processes {
                if !is_protected_system_process(&proc_ref.name, proc_ref.pid)
                    && pid_still_runs(proc_ref.pid, &proc_ref.name)
                {
                    let _ = Command::new("kill")
                        .args(["-KILL", &proc_ref.pid.to_string()])
                        .output();
                }
            }
        }
    }

    // Step 2: Execute force deletion
    let res: Result<String> = match &item.action {
        CleanAction::RemovePaths(paths) | CleanAction::AdminForceRemove(paths) => {
            let mut valid_paths = Vec::new();
            for p in paths {
                if !p.exists() {
                    continue;
                }
                if is_forbidden_path(p) && !is_allowlisted_admin_cleanup_path(p) {
                    return CleanItemResult {
                        id: item.id.clone(),
                        name: item.name.clone(),
                        estimated_bytes: 0,
                        success: false,
                        message: format!(
                            "HARD BLOCKED protected OS/credential path: {}",
                            p.display()
                        ),
                    };
                }
                if cfg.is_path_excluded(p) {
                    return CleanItemResult {
                        id: item.id.clone(),
                        name: item.name.clone(),
                        estimated_bytes: 0,
                        success: false,
                        message: format!("Excluded by user settings: {}", p.display()),
                    };
                }
                valid_paths.push(p.clone());
            }

            if valid_paths.is_empty() {
                Ok("Already removed".into())
            } else if item.requires_admin || matches!(item.action, CleanAction::AdminForceRemove(_))
            {
                let mut cmds = Vec::new();
                for p in &valid_paths {
                    let q = shell_single_quote(&p.to_string_lossy());
                    cmds.push(format!("chflags -R nouchg,nosunlink {q} 2>/dev/null || true; rm -rf {q}"));
                }
                run_admin_shell_script(&cmds.join(" && "))
            } else {
                // User-space force delete: clear uchg flags, remove directly, escalate to Admin only if permission denied
                let mut need_admin = Vec::new();
                for p in &valid_paths {
                    let _ = Command::new("chflags").args(["-R", "nouchg"]).arg(p).output();
                    let rm_res = if p.is_dir() {
                        fs::remove_dir_all(p)
                    } else {
                        fs::remove_file(p)
                    };
                    if rm_res.is_err() && p.exists() {
                        need_admin.push(p.clone());
                    }
                }
                if need_admin.is_empty() {
                    Ok(if killed_notes.is_empty() {
                        "Force-deleted permanently".into()
                    } else {
                        format!("Stopped [{}] & force-deleted", killed_notes.join(", "))
                    })
                } else {
                    let mut cmds = Vec::new();
                    for p in &need_admin {
                        let q = shell_single_quote(&p.to_string_lossy());
                        cmds.push(format!(
                            "chflags -R nouchg,nosunlink {q} 2>/dev/null || true; rm -rf {q}"
                        ));
                    }
                    run_admin_shell_script(&cmds.join(" && "))
                }
            }
        }
        CleanAction::DockerBuildCachePrune => run_cli("docker", &["builder", "prune", "-af"]),
        CleanAction::DockerImagePrune => run_cli("docker", &["image", "prune", "-af"]),
        CleanAction::DockerVolumePrune => run_cli("docker", &["volume", "prune", "-af"]),
        CleanAction::HomebrewCleanup => run_cli("brew", &["cleanup", "--prune=all", "-s"]),
        CleanAction::ThinApfsSnapshots => {
            run_cli("tmutil", &["thinlocalsnapshots", "/", "99999999999", "4"])
        }
        CleanAction::EmptyTrash => empty_macos_trash(),
        CleanAction::SipManaged { .. } => Err(anyhow::anyhow!("SIP-protected path")),
    };

    match res {
        Ok(msg) => CleanItemResult {
            id: item.id.clone(),
            name: item.name.clone(),
            estimated_bytes: item.size_bytes,
            success: true,
            message: msg,
        },
        Err(e) => CleanItemResult {
            id: item.id.clone(),
            name: item.name.clone(),
            estimated_bytes: 0,
            success: false,
            message: format!("{e:#}"),
        },
    }
}

fn run_cli(bin: &str, args: &[&str]) -> Result<String> {
    let out = Command::new(bin)
        .args(args)
        .output()
        .with_context(|| format!("failed to invoke `{bin}`"))?;
    if out.status.success() {
        let stdout = String::from_utf8_lossy(&out.stdout);
        let tail = stdout
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("OK");
        Ok(tail.to_string())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("`{bin}` exited with {}: {}", out.status, stderr.trim())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use tempfile::tempdir;

    #[test]
    fn browsing_cannot_delete_folders_the_system_needs() {
        let mut cfg = AppConfig { excluded_paths: vec![], ..Default::default() };
        let home = dirs::home_dir().unwrap();
        let blocked = [
            "/", "/Users", "/Users/someone", "/Users/someone/file", "/Applications", "/Library/Fonts",
            "/.Spotlight-V100/Store", "/System/Library/x", "/private/var/db/x", "/private/var/folders/ab/cd/T",
            "/private/tmp", "/opt", "/usr/local/x",
        ];
        for path in blocked {
            assert!(browse_block_reason(Path::new(path), &cfg).is_some(), "{path}");
        }
        for rel in ["", "Documents", "Library/Fonts", ".Trash", ".ssh/config", "Library/CloudStorage/GoogleDrive-x", "a/key.pem"] {
            assert!(browse_block_reason(&home.join(rel), &cfg).is_some(), "{rel}");
        }
        for rel in ["Documents/a.pdf", "Movies/x", "Library/Caches/com.example", "node_modules"] {
            assert_eq!(browse_block_reason(&home.join(rel), &cfg), None, "{rel}");
        }
        assert!(browse_block_reason(&home.join(".Trash/x"), &cfg).is_some());
        cfg.delete_mode = DeleteMode::PermanentDelete;
        assert_eq!(browse_block_reason(&home.join(".Trash/x"), &cfg), None);
        for path in ["/Applications/X.app", "/private/tmp/x", "/opt/homebrew", "/private/var/folders/ab/cd/T/x"] {
            assert_eq!(browse_block_reason(Path::new(path), &cfg), None, "{path}");
        }
    }

    #[test]
    fn deleting_a_folder_never_takes_an_excluded_path_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("parent");
        fs::create_dir_all(parent.join("keep")).unwrap();
        let mut cfg = AppConfig { delete_mode: DeleteMode::PermanentDelete, ..Default::default() };
        cfg.excluded_paths = vec![parent.join("keep").to_string_lossy().into_owned()];
        assert!(remove_single_path(&parent, &cfg).is_err());
        assert!(browse_block_reason(&parent, &cfg).is_some());
        assert!(parent.join("keep").exists());
        cfg.excluded_paths.clear();
        remove_single_path(&parent, &cfg).unwrap();
        assert!(!parent.exists());
    }

    #[test]
    fn blocks_critical_system_and_credential_paths() {
        assert!(is_forbidden_path(Path::new("/")));
        assert!(is_forbidden_path(Path::new("/System")));
        assert!(is_forbidden_path(Path::new("/System/Library/CoreServices")));
        assert!(is_forbidden_path(Path::new("/usr/bin/env")));
        assert!(is_forbidden_path(Path::new("/tmp/upload-keystore.jks")));
        assert!(is_forbidden_path(Path::new("/tmp/debug.keystore")));
        if let Some(home) = dirs::home_dir() {
            assert!(is_forbidden_path(&home));
            assert!(is_forbidden_path(&home.join(".ssh")));
            assert!(is_forbidden_path(&home.join(".ssh/id_ed25519")));
            assert!(is_forbidden_path(&home.join("Documents")));
            assert!(is_forbidden_path(&home.join("Library/Keychains/login.keychain-db")));
        }
    }

    #[test]
    fn blocks_symlink_escape_to_system_dir() {
        let dir = tempdir().unwrap();
        let evil_link = dir.path().join("fake-cache");
        symlink("/System/Library", &evil_link).unwrap();
        assert!(is_forbidden_path(&evil_link));
    }

    #[test]
    fn permanent_delete_works_on_safe_temp_dir() {
        let dir = tempdir().unwrap();
        let target = dir.path().join("cache-test");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("a.bin"), vec![1u8; 64]).unwrap();

        let mut cfg = AppConfig::default();
        cfg.delete_mode = DeleteMode::PermanentDelete;
        remove_single_path(&target, &cfg).unwrap();
        assert!(!target.exists());
    }

    #[test]
    fn recognizes_a_pid_that_now_belongs_to_another_program() {
        let me = std::process::id();
        let exe = std::env::current_exe().unwrap();
        assert!(pid_still_runs(me, &exe.file_name().unwrap().to_string_lossy()));
        assert!(!pid_still_runs(me, "SomeOtherApp.app"));
        assert!(!pid_still_runs(u32::MAX >> 1, "anything"));
    }

    #[test]
    fn force_delete_still_blocks_sip_and_core_os() {
        use crate::scanner::{ItemCategory, SafetyTier};
        use std::path::PathBuf;

        let sip_item = ScanItem {
            id: "sip-test".into(),
            name: "AssetsV2".into(),
            category: ItemCategory::AiModels,
            safety: SafetyTier::Caution,
            description_vi: String::new(),
            description_en: String::new(),
            display_path: PathBuf::from("/System/Library/AssetsV2"),
            size_bytes: 1000,
            file_count: 1,
            last_modified: None,
            last_accessed: None,
            days_since_used: Some(10),
            used_by_summary: String::new(),
            active_processes: vec![],
            top_children: vec![],
            action: CleanAction::SipManaged {
                paths: vec![PathBuf::from("/System/Library/AssetsV2")],
                settings_url: String::new(),
            },
            selected: false,
            requires_admin: true,
            is_sip_restricted: true,
        };
        let cfg = AppConfig::default();
        let res = execute_force_clean_item(&sip_item, false, &cfg);
        assert!(!res.success);
        assert!(res.message.contains("SIP"));
    }
}
