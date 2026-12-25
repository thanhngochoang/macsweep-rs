use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeMode {
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    Vietnamese,
    English,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeleteMode {
    MoveToTrash,
    PermanentDelete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AiBackend {
    /// Built-in pure-Rust quantized logistic + feature-scoring ML classifier (<50 KB, <1 ms, offline, learns from feedback).
    OnDeviceMl,
    /// Optional local HTTP LLM server (Ollama / LM Studio / llama-server on localhost, non-MCP).
    LocalHttpApi,
    /// Optional direct read-only Claude Code CLI (`claude -p --tools ""`, non-MCP).
    ClaudeCodeCli,
    /// Optional direct read-only AGY CLI (`agy -p --mode plan`, non-MCP).
    AgyCli,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomTarget {
    pub id: String,
    pub name: String,
    pub path: String,
    pub category: String,
    pub safe_by_default: bool,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AiConfig {
    pub backend: AiBackend,
    /// Minimum probability (0.50..0.95) required by the on-device ML model to mark as JUNK.
    pub junk_confidence_threshold: f32,
    pub enable_online_learning: bool,
    pub claude_cli_path: String,
    pub claude_model: String,
    pub agy_cli_path: String,
    pub agy_model: String,
    pub cli_timeout_secs: u64,
    pub api_base_url: String,
    pub api_model: String,
    pub api_key: String,
    pub temperature: f32,
    pub max_tokens: usize,
}

impl Default for AiConfig {
    fn default() -> Self {
        let claude_path = detect_cli_binary("claude").unwrap_or_else(|| "claude".to_string());
        let agy_path = detect_cli_binary("agy").unwrap_or_else(|| "agy".to_string());
        Self {
            backend: AiBackend::OnDeviceMl,
            junk_confidence_threshold: 0.72,
            enable_online_learning: true,
            claude_cli_path: claude_path,
            claude_model: "haiku".to_string(),
            agy_cli_path: agy_path,
            agy_model: String::new(),
            cli_timeout_secs: 45,
            api_base_url: "http://localhost:11434/v1".to_string(),
            api_model: "qwen2.5:1.5b".to_string(),
            api_key: String::new(),
            temperature: 0.1,
            max_tokens: 180,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub theme: ThemeMode,
    pub language: Language,
    pub delete_mode: DeleteMode,
    pub confirm_before_delete: bool,
    pub protect_active_processes: bool,
    pub auto_scan_on_startup: bool,
    pub check_updates_on_startup: bool,
    pub stale_days_threshold: u32,
    pub reminder_interval_days: u32,
    pub notify_threshold_gb: u32,
    pub project_scan_roots: Vec<String>,
    pub excluded_paths: Vec<String>,
    pub builtin_target_enabled: BTreeMap<String, bool>,
    pub custom_targets: Vec<CustomTarget>,
    pub ai: AiConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        let mut project_roots = Vec::new();
        if let Some(home) = dirs::home_dir() {
            let scratch = home.join(".gemini/antigravity/scratch");
            if scratch.exists() {
                project_roots.push(scratch.to_string_lossy().to_string());
            }
        }
        Self {
            theme: ThemeMode::Dark,
            language: Language::Vietnamese,
            delete_mode: DeleteMode::MoveToTrash,
            confirm_before_delete: true,
            protect_active_processes: true,
            auto_scan_on_startup: true,
            check_updates_on_startup: true,
            stale_days_threshold: 14,
            reminder_interval_days: 7,
            notify_threshold_gb: 10,
            project_scan_roots: project_roots,
            excluded_paths: vec![
                "~/.ssh".to_string(),
                "~/.android/debug.keystore".to_string(),
                "~/.android/adbkey".to_string(),
                "~/.nuget/NuGet".to_string(),
                "~/.gradle/jdks".to_string(),
            ],
            builtin_target_enabled: BTreeMap::new(),
            custom_targets: Vec::new(),
            ai: AiConfig::default(),
        }
    }
}

impl AppConfig {
    pub fn config_dir() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("macsweep-rs")
    }

    pub fn config_path() -> PathBuf {
        Self::config_dir().join("config.toml")
    }

    pub fn history_path() -> PathBuf {
        Self::config_dir().join("history.json")
    }

    pub fn feedback_path() -> PathBuf {
        Self::config_dir().join("ml_feedback.json")
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        match fs::read_to_string(&path) {
            Ok(raw) => toml::from_str(&raw).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) -> Result<()> {
        let dir = Self::config_dir();
        fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
        let text = toml::to_string_pretty(self).context("serialize config")?;
        let path = Self::config_path();
        fs::write(&path, text).with_context(|| format!("write {}", path.display()))?;
        Ok(())
    }

    pub fn is_builtin_enabled(&self, id: &str) -> bool {
        *self.builtin_target_enabled.get(id).unwrap_or(&true)
    }

    pub fn set_builtin_enabled(&mut self, id: &str, enabled: bool) {
        self.builtin_target_enabled.insert(id.to_string(), enabled);
    }

    /// Whether the user excluded this path, a folder above it, or something inside it: deleting a
    /// folder would take the excluded path along.
    pub fn is_path_excluded(&self, candidate: &Path) -> bool {
        let cand_str = candidate.to_string_lossy();
        for excl in &self.excluded_paths {
            let expanded = expand_tilde(excl);
            let ex_str = expanded.to_string_lossy();
            if !ex_str.is_empty()
                && (cand_str == ex_str
                    || cand_str.starts_with(&format!("{ex_str}/"))
                    || (expanded.starts_with(candidate) && expanded.exists()))
            {
                return true;
            }
        }
        false
    }
}

pub fn expand_tilde(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    } else if trimmed == "~" {
        if let Some(home) = dirs::home_dir() {
            return home;
        }
    }
    PathBuf::from(trimmed)
}

pub fn detect_cli_binary(name: &str) -> Option<String> {
    if let Some(home) = dirs::home_dir() {
        for rel in [".local/bin", ".npm-global/bin", ".cargo/bin"] {
            let candidate = home.join(rel).join(name);
            if candidate.exists() {
                return Some(candidate.to_string_lossy().to_string());
            }
        }
    }
    for dir in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"] {
        let candidate = Path::new(dir).join(name);
        if candidate.exists() {
            return Some(candidate.to_string_lossy().to_string());
        }
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(name);
            if candidate.exists() {
                return Some(candidate.to_string_lossy().to_string());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_roundtrip_toml() {
        let cfg = AppConfig::default();
        let serialized = toml::to_string_pretty(&cfg).expect("serialize");
        let parsed: AppConfig = toml::from_str(&serialized).expect("deserialize");
        assert_eq!(parsed.stale_days_threshold, 14);
        assert_eq!(parsed.ai.backend, AiBackend::OnDeviceMl);
    }

    #[test]
    fn missing_fields_keep_the_other_saved_settings() {
        let raw = r#"
theme = "Light"

[[custom_targets]]
id = "c1"
name = "Mine"
path = "~/mine"

[ai]
api_model = "my-model"
"#;
        let cfg: AppConfig = toml::from_str(raw).expect("older config must still load");
        assert_eq!(cfg.theme, ThemeMode::Light);
        assert_eq!(cfg.ai.api_model, "my-model");
        assert_eq!(cfg.custom_targets[0].path, "~/mine");
        assert!(!cfg.custom_targets[0].safe_by_default);
        assert_eq!(cfg.stale_days_threshold, 14);
        assert_eq!(cfg.ai.max_tokens, 180);
    }

    #[test]
    fn path_exclusion_matches_prefix() {
        let cfg = AppConfig::default();
        let home = dirs::home_dir().unwrap();
        assert!(cfg.is_path_excluded(&home.join(".ssh")));
        assert!(cfg.is_path_excluded(&home.join(".ssh/id_ed25519")));
        assert!(!cfg.is_path_excluded(&home.join(".npm/_cacache")));
    }
}
