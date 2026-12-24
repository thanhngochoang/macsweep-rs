use std::fs;
use std::path::PathBuf;
use std::process::Command;

use anyhow::{Context, Result};

use crate::config::AppConfig;
use crate::scanner::{run_full_scan, SafetyTier};
use crate::format::format_bytes;

const AGENT_LABEL: &str = "com.macsweep.ai.reminder";

pub fn launch_agent_plist_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Library/LaunchAgents")
        .join(format!("{AGENT_LABEL}.plist"))
}

pub fn is_launch_agent_installed() -> bool {
    launch_agent_plist_path().exists()
}

/// Installs a local macOS user LaunchAgent (100% on-machine, zero MCP) that
/// periodically checks reclaimable developer junk and shows a native macOS Notification.
pub fn install_launch_agent(interval_days: u32) -> Result<String> {
    let exe = std::env::current_exe().context("locate macsweep-rs binary")?;
    let plist_path = launch_agent_plist_path();
    if let Some(parent) = plist_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let seconds = (interval_days.max(1) as u64) * 86_400;
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{AGENT_LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{}</string>
        <string>--check-notify</string>
    </array>
    <key>StartInterval</key>
    <integer>{seconds}</integer>
    <key>RunAtLoad</key>
    <false/>
</dict>
</plist>
"#,
        exe.display()
    );

    fs::write(&plist_path, plist).with_context(|| format!("write {}", plist_path.display()))?;
    let _ = Command::new("launchctl")
        .args(["unload", "-w"])
        .arg(&plist_path)
        .output();
    let _ = Command::new("launchctl")
        .args(["load", "-w"])
        .arg(&plist_path)
        .output();

    Ok(format!(
        "Installed macOS LaunchAgent (every {}d): {}",
        interval_days.max(1),
        plist_path.display()
    ))
}

pub fn uninstall_launch_agent() -> Result<String> {
    let plist_path = launch_agent_plist_path();
    if plist_path.exists() {
        let _ = Command::new("launchctl")
            .args(["unload", "-w"])
            .arg(&plist_path)
            .output();
        fs::remove_file(&plist_path)?;
    }
    Ok("Removed macOS LaunchAgent reminder".to_string())
}

/// Runs headless read-only disk scan and posts a native macOS notification if
/// reclaimable junk exceeds the configured GB threshold. Never deletes anything!
pub fn run_scheduled_check_and_notify() {
    let cfg = AppConfig::load();
    let report = run_full_scan(&cfg);
    let safe_bytes: u64 = report
        .items
        .iter()
        .filter(|i| i.safety == SafetyTier::Safe)
        .map(|i| i.size_bytes)
        .sum();
    let total_bytes: u64 = report.items.iter().map(|i| i.size_bytes).sum();
    let threshold_bytes = (cfg.notify_threshold_gb as u64) * 1_000_000_000;

    if total_bytes >= threshold_bytes {
        let msg = format!(
            "Phát hiện {} có thể dọn ({} an toàn ngay). Mở MacSweep AI để kiểm tra.",
            format_bytes(total_bytes),
            format_bytes(safe_bytes)
        );
        let script = format!(
            "display notification \"{}\" with title \"MacSweep AI\"",
            msg.replace('"', "\\\"")
        );
        let _ = Command::new("osascript").args(["-e", &script]).output();
    }
}
