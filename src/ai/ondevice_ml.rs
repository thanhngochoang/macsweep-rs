use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;

use chrono::{DateTime, NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::cleaner::is_forbidden_path;
use crate::config::{AppConfig, Language};
use crate::scanner::{ItemCategory, SafetyTier, ScanItem};
use crate::format::format_bytes;

use super::{AiAnalysis, JunkVerdict};

/// Local online-learning feedback store persisted in `~/.config/macsweep-rs/ml_feedback.json`.
/// Lets the on-device quantized classifier adapt to your personal workflow over time.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MlFeedbackStore {
    /// Positive value => user marked as JUNK, Negative value => user marked as KEEP.
    pub item_biases: BTreeMap<String, f32>,
    pub total_feedback_events: u64,
}

impl MlFeedbackStore {
    pub fn load() -> Self {
        fs::read_to_string(AppConfig::feedback_path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let dir = AppConfig::config_dir();
        fs::create_dir_all(&dir)?;
        let json = serde_json::to_string_pretty(self)?;
        fs::write(AppConfig::feedback_path(), json)?;
        Ok(())
    }

    pub fn record_feedback(&mut self, key: &str, is_junk: bool) {
        let delta = if is_junk { 2.2 } else { -2.8 };
        let entry = self.item_biases.entry(key.to_string()).or_insert(0.0);
        *entry = (*entry + delta).clamp(-6.0, 6.0);
        self.total_feedback_events += 1;
    }

    pub fn bias_for(&self, item_id: &str, path: &Path) -> f32 {
        if let Some(&b) = self.item_biases.get(item_id) {
            return b;
        }
        let path_key = path.to_string_lossy().to_string();
        self.item_biases.get(&path_key).copied().unwrap_or(0.0)
    }
}

/// Deep on-machine macOS forensic signals gathered without MCP or cloud calls.
#[derive(Debug, Clone, Default)]
pub struct LocalForensicSignals {
    pub spotlight_last_used_days: Option<u64>,
    pub open_file_pids: Vec<String>,
    pub launch_agent_refs: Vec<String>,
}

pub fn gather_deep_macos_signals(path: &Path) -> LocalForensicSignals {
    let mut sig = LocalForensicSignals::default();

    // 1. macOS Spotlight true last-opened timestamp (kMDItemLastUsedDate)
    if let Ok(out) = Command::new("mdls")
        .args(["-raw", "-name", "kMDItemLastUsedDate"])
        .arg(path)
        .output()
    {
        if out.status.success() {
            let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if raw != "(null)" && !raw.is_empty() {
                if let Some(days) = parse_mdls_date_days_ago(&raw) {
                    sig.spotlight_last_used_days = Some(days);
                }
            }
        }
    }

    // 2. Check user LaunchAgents plists referencing this path (fast, pure filesystem read)
    if let Some(home) = dirs::home_dir() {
        let path_str = path.to_string_lossy();
        let agents_dir = home.join("Library/LaunchAgents");
        if let Ok(rd) = fs::read_dir(&agents_dir) {
            for ent in rd.flatten() {
                let p = ent.path();
                if p.extension().and_then(|e| e.to_str()) == Some("plist") {
                    if let Ok(content) = fs::read_to_string(&p) {
                        if content.contains(path_str.as_ref()) {
                            let label = ent.file_name().to_string_lossy().to_string();
                            sig.launch_agent_refs.push(label);
                        }
                    }
                }
            }
        }
    }

    // 3. Fast bounded lsof check on the root path (single path, no deep +D stall)
    if let Ok(out) = Command::new("lsof")
        .args(["-F", "pc", "--"])
        .arg(path)
        .output()
    {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            let mut cur_pid = String::new();
            for line in text.lines() {
                if let Some(pid) = line.strip_prefix('p') {
                    cur_pid = pid.to_string();
                } else if let Some(cmd) = line.strip_prefix('c') {
                    if !cur_pid.is_empty() {
                        let entry = format!("{cmd} (PID {cur_pid})");
                        if !sig.open_file_pids.contains(&entry) {
                            sig.open_file_pids.push(entry);
                        }
                        if sig.open_file_pids.len() >= 4 {
                            break;
                        }
                    }
                }
            }
        }
    }

    sig
}

fn parse_mdls_date_days_ago(raw: &str) -> Option<u64> {
    // Format from mdls: "2026-12-20 14:22:01 +0000"
    if let Ok(dt) = DateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S %z") {
        let days = (Utc::now() - dt.with_timezone(&Utc)).num_days().max(0);
        return Some(days as u64);
    }
    if let Ok(ndt) = NaiveDateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S") {
        let dt = DateTime::<Utc>::from_naive_utc_and_offset(ndt, Utc);
        let days = (Utc::now() - dt).num_days().max(0);
        return Some(days as u64);
    }
    None
}

/// Build folders of a project touched within this time are likely needed again tomorrow.
const RECENT_WORK_DAYS: u64 = 14;

/// Quantized INT8 feature weights (scale = 1.0 / 32.0) trained specifically for
/// macOS developer file/folder junk classification. Zero external model files!
const QUANT_SCALE: f32 = 1.0 / 32.0;
const BIAS_Q8: i8 = -8; // Conservative baseline bias (-0.25)

#[derive(Debug, Clone, Copy)]
struct FeatureSpec {
    weight_q8: i8,
    label_vi: &'static str,
    label_en: &'static str,
}

const FEATURES: [FeatureSpec; 14] = [
    FeatureSpec { weight_q8: 68, label_vi: "Chữ ký thư mục cache/tạm", label_en: "Cache/temp signature" },
    FeatureSpec { weight_q8: 62, label_vi: "Thư mục build tái tạo được", label_en: "Regenerable build artifact" },
    FeatureSpec { weight_q8: 56, label_vi: "Kho gói tải về (pkg cache)", label_en: "Package registry cache" },
    FeatureSpec { weight_q8: 22, label_vi: "Ảnh máy ảo / Emulator lớn", label_en: "Large VM/Emulator image" },
    FeatureSpec { weight_q8: 44, label_vi: "Phiên bản IDE cũ", label_en: "Older IDE version" },
    FeatureSpec { weight_q8: 20, label_vi: "Cache trọng số AI cục bộ", label_en: "Local AI weight cache" },
    FeatureSpec { weight_q8: -96, label_vi: "Dấu hiệu mã nguồn / dữ liệu người dùng", label_en: "User source/data indicator" },
    FeatureSpec { weight_q8: 46, label_vi: "Lâu chưa sử dụng (quá ngưỡng)", label_en: "Stale / unused duration" },
    FeatureSpec { weight_q8: 16, label_vi: "Mật độ file nhỏ dày đặc (kiểu cache)", label_en: "High small-file cache density" },
    FeatureSpec { weight_q8: -72, label_vi: "Đang có tiến trình/handle mở", label_en: "Active process / open handle" },
    FeatureSpec { weight_q8: -88, label_vi: "Được tham chiếu bởi LaunchAgent", label_en: "Referenced by LaunchAgent" },
    FeatureSpec { weight_q8: -32, label_vi: "Spotlight ghi nhận vừa mở gần đây", label_en: "Recently opened in Spotlight" },
    FeatureSpec { weight_q8: 52, label_vi: "Nhóm An toàn (tự tạo lại)", label_en: "Safe regenerable category" },
    FeatureSpec { weight_q8: -64, label_vi: "Nhóm Thận trọng / hệ thống", label_en: "Caution/system tier" },
];

/// Runs the pure-Rust INT8-quantized on-device ML junk classifier (< 0.5 ms).
pub fn classify_on_device(
    item: &ScanItem,
    signals: &LocalForensicSignals,
    cfg: &AppConfig,
    feedback: &MlFeedbackStore,
) -> AiAnalysis {
    let start = std::time::Instant::now();
    let vi = cfg.language == Language::Vietnamese;

    if is_forbidden_path(&item.display_path) || cfg.is_path_excluded(&item.display_path) {
        return AiAnalysis {
            item_id: item.id.clone(),
            verdict: JunkVerdict::KeepInUse,
            confidence_pct: 100,
            engine_used: if vi {
                "Lá chắn bảo vệ hệ thống (Hard Block)".into()
            } else {
                "System Protection Guard (Hard Block)".into()
            },
            where_used: item.used_by_summary.clone(),
            last_used_note: if vi {
                "Đường dẫn hệ thống hoặc dữ liệu nhạy cảm — bị khóa tuyệt đối".into()
            } else {
                "Protected OS/credential path — permanently locked".into()
            },
            reason: if vi {
                "Đường dẫn nằm trong danh sách bảo vệ cứng của macOS / khóa bảo mật hoặc danh sách loại trừ. MacSweep tuyệt đối chặn xóa mục này.".into()
            } else {
                "Path matches macOS system/credential hard blocklist or user exclusions. Deletion is blocked.".into()
            },
            recommended_action: if vi {
                "KHÔNG XÓA — giữ nguyên để đảm bảo an toàn hệ thống.".into()
            } else {
                "DO NOT DELETE — protected system/sensitive path.".into()
            },
            latency_ms: start.elapsed().as_millis() as u64,
        };
    }

    let path_low = item.display_path.to_string_lossy().to_lowercase();
    let name_low = item.name.to_lowercase();
    let hay = format!("{path_low} {name_low}");

    let f_cache = has_any(
        &hay,
        &[
            "/caches/",
            "/.cache",
            "_cacache",
            "_npx",
            "cacheddata",
            "cache.noindex",
            "/logs",
            "playwright",
            "puppeteer",
            ".dartserver",
        ],
    );
    // The scanner found the project file that recreates these folders, so the location (often
    // ~/Documents) says nothing about them.
    let is_project_build = item.category == ItemCategory::ProjectBuild;
    let f_build = if is_project_build { 1.0 } else { has_any(
        &hay,
        &[
            "/target",
            "/node_modules",
            "/build",
            "/.gradle/caches",
            "/.gradle/wrapper",
            "/deriveddata",
            "docker build cache",
            "docker unused images",
        ],
    ) };
    let f_pkg = has_any(
        &hay,
        &[
            ".npm",
            ".nuget",
            "nuget",
            ".cargo/registry",
            ".pub-cache",
            "homebrew",
            "/.cache/uv",
            "/caches/pip",
        ],
    );
    let f_vm = has_any(
        &hay,
        &[
            ".avd",
            "genymotion",
            "vm_bundles",
            "docker unused volumes",
            "/caches/lima",
        ],
    );
    let f_old_ide = has_any(&hay, &["old versions", "cachedextensionvsixs", ".codeium"]);
    let f_ai_weights = has_any(&hay, &["huggingface", ".ollama", ".lmstudio"]);
    let f_user_data = if is_project_build { 0.0 } else { has_any(
        &hay,
        &[
            "/src",
            "/.git",
            "/documents/",
            "/desktop/",
            ".sqlite",
            ".db",
            ".env",
        ],
    ) };

    // Combine mtime age and Spotlight true last-opened age (pick the fresher one to stay safe!)
    let effective_days = match (item.days_since_used, signals.spotlight_last_used_days) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };
    let stale_thresh = cfg.stale_days_threshold.max(1) as f32;
    let f_stale = effective_days
        .map(|d| ((d as f32) / stale_thresh).clamp(0.0, 2.0) / 2.0)
        .unwrap_or(0.25);

    let mb = (item.size_bytes as f32 / 1_000_000.0).max(1.0);
    let files_per_mb = item.file_count as f32 / mb;
    let f_dense = if files_per_mb > 15.0 { 1.0 } else { (files_per_mb / 15.0).clamp(0.0, 1.0) };

    let has_active_proc = !item.active_processes.is_empty() || !signals.open_file_pids.is_empty();
    let f_active = if has_active_proc { 1.0 } else { 0.0 };
    let f_launch_agent = if !signals.launch_agent_refs.is_empty() { 1.0 } else { 0.0 };
    let f_spotlight_recent = signals
        .spotlight_last_used_days
        .map(|d| if d <= 3 { 1.0 } else { 0.0 })
        .unwrap_or(0.0);
    let f_safe_tier = if item.safety == SafetyTier::Safe { 1.0 } else { 0.0 };
    let f_caution_tier = if item.safety == SafetyTier::Caution { 1.0 } else { 0.0 };

    let x: [f32; 14] = [
        f_cache,
        f_build,
        f_pkg,
        f_vm,
        f_old_ide,
        f_ai_weights,
        f_user_data,
        f_stale,
        f_dense,
        f_active,
        f_launch_agent,
        f_spotlight_recent,
        f_safe_tier,
        f_caution_tier,
    ];

    let mut logit = (BIAS_Q8 as f32) * QUANT_SCALE;
    let mut contributions: Vec<(f32, &str)> = Vec::new();
    for (val, spec) in x.iter().zip(FEATURES.iter()) {
        if *val > 0.05 {
            let c = val * (spec.weight_q8 as f32) * QUANT_SCALE;
            logit += c;
            contributions.push((c, if vi { spec.label_vi } else { spec.label_en }));
        }
    }

    // Apply user online-learning feedback bias if enabled
    let fb_bias = if cfg.ai.enable_online_learning {
        feedback.bias_for(&item.id, &item.display_path)
    } else {
        0.0
    };
    if fb_bias.abs() > 0.01 {
        logit += fb_bias;
        contributions.push((
            fb_bias,
            if vi {
                "Học từ lựa chọn trước của bạn"
            } else {
                "Learned from your prior feedback"
            },
        ));
    }

    let prob_junk = 1.0 / (1.0 + (-logit).exp());
    let thresh = cfg.ai.junk_confidence_threshold.clamp(0.50, 0.95);

    let in_recent_work = is_project_build && effective_days.is_some_and(|d| d < RECENT_WORK_DAYS);
    let (verdict, confidence_pct) = if in_recent_work && prob_junk > 0.35 && !has_active_proc {
        (JunkVerdict::ReviewNeeded, 80)
    } else if prob_junk >= thresh && !has_active_proc {
        (JunkVerdict::JunkSafeDelete, (prob_junk * 100.0).round().clamp(55.0, 99.0) as u8)
    } else if prob_junk <= 0.35 || (has_active_proc && item.safety != SafetyTier::Safe) {
        let keep_conf = ((1.0 - prob_junk) * 100.0).round().clamp(60.0, 99.0) as u8;
        (JunkVerdict::KeepInUse, keep_conf)
    } else {
        let rev_conf = (50.0 + (prob_junk - 0.5).abs() * 80.0).round().clamp(55.0, 90.0) as u8;
        (JunkVerdict::ReviewNeeded, rev_conf)
    };

    // Sort top 3 explainable factors by absolute impact
    contributions.sort_by(|a, b| b.0.abs().total_cmp(&a.0.abs()));
    let factors: Vec<String> = contributions
        .iter()
        .take(3)
        .map(|(c, lbl)| {
            let sign = if *c >= 0.0 { "+" } else { "" };
            format!("{lbl} ({sign}{:.2})", c)
        })
        .collect();

    // Enrich "Where Used" with LaunchAgents & lsof handles
    let mut where_parts = vec![item.used_by_summary.clone()];
    if !signals.open_file_pids.is_empty() {
        where_parts.push(format!("lsof mở bởi: {}", signals.open_file_pids.join(", ")));
    }
    if !signals.launch_agent_refs.is_empty() {
        where_parts.push(format!("LaunchAgent: {}", signals.launch_agent_refs.join(", ")));
    }
    let where_used = where_parts.join(" · ");

    let last_used_note = match (effective_days, signals.spotlight_last_used_days) {
        (Some(0), Some(0)) => {
            if vi {
                "Spotlight & filesystem xác nhận vừa dùng hôm nay (< 24h)".into()
            } else {
                "Spotlight & filesystem confirm used today (< 24h)".into()
            }
        }
        (Some(d), Some(sp)) => {
            if vi {
                format!("Không dùng {d} ngày (Spotlight mở gần nhất {sp} ngày trước)")
            } else {
                format!("Unused for {d} days (Spotlight last opened {sp}d ago)")
            }
        }
        (Some(d), None) if d >= cfg.stale_days_threshold as u64 => {
            if vi {
                format!("Đã {d} ngày chưa đụng tới (vượt ngưỡng {} ngày -> CŨ)", cfg.stale_days_threshold)
            } else {
                format!("Untouched for {d} days (exceeds {}d stale threshold)", cfg.stale_days_threshold)
            }
        }
        (Some(d), None) => {
            if vi {
                format!("Dùng gần nhất cách đây {d} ngày")
            } else {
                format!("Last used {d} days ago")
            }
        }
        (None, _) => {
            if vi {
                "Không có dấu vết truy cập gần đây".into()
            } else {
                "No recent usage metadata".into()
            }
        }
    };

    let reason = if vi {
        format!(
            "Tổng {} trong {} file. Điểm rác: {:.0}%. Yếu tố chính: {}.",
            format_bytes(item.size_bytes),
            item.file_count,
            prob_junk * 100.0,
            if factors.is_empty() { "Mặc định".into() } else { factors.join("; ") }
        )
    } else {
        format!(
            "{} in {} files. Junk score: {:.0}%. Key signals: {}.",
            format_bytes(item.size_bytes),
            item.file_count,
            prob_junk * 100.0,
            if factors.is_empty() { "Baseline".into() } else { factors.join("; ") }
        )
    };

    let recommended_action = match verdict {
        JunkVerdict::JunkSafeDelete => {
            if vi {
                "Xóa an toàn (chuyển vào Thùng rác) để thu hồi dung lượng ngay.".into()
            } else {
                "Safe to clean (Move to Trash) to reclaim space immediately.".into()
            }
        }
        JunkVerdict::ReviewNeeded => {
            if has_active_proc {
                if vi {
                    "Tắt tiến trình đang mở rồi mới dọn để tránh khóa file.".into()
                } else {
                    "Close the active process first before cleaning.".into()
                }
            } else if in_recent_work {
                if vi {
                    "Dự án vừa làm gần đây. Xóa được, nhưng lần build sau phải tải và tạo lại.".into()
                } else {
                    "You worked on this recently. It can go, but the next build recreates it.".into()
                }
            } else if vi {
                "Xem nhanh thư mục con / Mở trong Finder trước khi quyết định xóa.".into()
            } else {
                "Inspect subfolders or reveal in Finder before deleting.".into()
            }
        }
        JunkVerdict::KeepInUse => {
            if vi {
                "Giữ lại — đang được tiến trình/hệ thống sử dụng hoặc chứa dữ liệu quan trọng.".into()
            } else {
                "Keep — actively used or contains important user/system data.".into()
            }
        }
    };

    AiAnalysis {
        item_id: item.id.clone(),
        verdict,
        confidence_pct,
        engine_used: if vi {
            "On-Device INT8 ML (thuần Rust · 0 MB · Offline)".into()
        } else {
            "On-Device INT8 ML (Pure Rust · 0 MB · Offline)".into()
        },
        where_used,
        last_used_note,
        reason,
        recommended_action,
        latency_ms: start.elapsed().as_millis() as u64,
    }
}

fn has_any(hay: &str, needles: &[&str]) -> f32 {
    if needles.iter().any(|n| hay.contains(n)) {
        1.0
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scanner::{CleanAction, ItemCategory};
    use std::path::PathBuf;

    #[test]
    fn on_device_ml_classifies_stale_npm_cache_as_junk() {
        let item = ScanItem {
            id: "npm-cache".into(),
            name: "npm Cache & npx".into(),
            category: ItemCategory::DevCache,
            safety: SafetyTier::Safe,
            description_vi: String::new(),
            description_en: String::new(),
            display_path: PathBuf::from("/Users/test/.npm/_cacache"),
            size_bytes: 12_000_000_000,
            file_count: 250_000,
            last_modified: None,
            last_accessed: None,
            days_since_used: Some(30),
            used_by_summary: "npm CLI".into(),
            active_processes: vec![],
            top_children: vec![],
            action: CleanAction::RemovePaths(vec![]),
            selected: true,
            requires_admin: false,
            is_sip_restricted: false,
        };
        let cfg = AppConfig::default();
        let res = classify_on_device(&item, &LocalForensicSignals::default(), &cfg, &MlFeedbackStore::default());
        assert_eq!(res.verdict, JunkVerdict::JunkSafeDelete);
        assert!(res.confidence_pct >= 85);
    }

    #[test]
    fn project_builds_in_documents_are_junk_unless_recently_worked_on() {
        let mut item = ScanItem::for_test();
        item.category = ItemCategory::ProjectBuild;
        item.safety = SafetyTier::Safe;
        item.display_path = PathBuf::from("/Users/test/Documents/Projects/shop");
        (item.size_bytes, item.file_count) = (900_000_000, 60_000);
        item.days_since_used = Some(90);
        let classify = |item: &ScanItem| {
            classify_on_device(item, &LocalForensicSignals::default(), &AppConfig::default(), &MlFeedbackStore::default())
        };
        let old = classify(&item);
        assert_eq!(old.verdict, JunkVerdict::JunkSafeDelete);
        assert!(old.reason.contains("60000 file"), "{}", old.reason);
        item.days_since_used = Some(2);
        assert_eq!(classify(&item).verdict, JunkVerdict::ReviewNeeded);
        item.category = ItemCategory::Custom;
        assert_eq!(classify(&item).verdict, JunkVerdict::KeepInUse);
    }

    #[test]
    fn online_feedback_shifts_verdict_to_keep() {
        let item = ScanItem {
            id: "hf-cache".into(),
            name: "HuggingFace Cache".into(),
            category: ItemCategory::AiModels,
            safety: SafetyTier::Review,
            description_vi: String::new(),
            description_en: String::new(),
            display_path: PathBuf::from("/Users/test/.cache/huggingface"),
            size_bytes: 4_800_000_000,
            file_count: 100,
            last_modified: None,
            last_accessed: None,
            days_since_used: Some(25),
            used_by_summary: "Python AI".into(),
            active_processes: vec![],
            top_children: vec![],
            action: CleanAction::RemovePaths(vec![]),
            selected: false,
            requires_admin: false,
            is_sip_restricted: false,
        };
        let cfg = AppConfig::default();
        let mut fb = MlFeedbackStore::default();
        fb.record_feedback("hf-cache", false);
        fb.record_feedback("hf-cache", false);
        let res = classify_on_device(&item, &LocalForensicSignals::default(), &cfg, &fb);
        assert_eq!(res.verdict, JunkVerdict::KeepInUse);
    }
}
