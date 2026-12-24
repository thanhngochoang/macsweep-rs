use std::collections::HashMap;
use std::ffi::CString;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use chrono::{DateTime, Utc};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use crate::config::{expand_tilde, AppConfig};
use crate::disk_usage::{measure, Totals};
use crate::deep_os::{
    build_apfs_snapshot_item, fda_container_cache_paths, has_full_disk_access,
    scan_old_download_installers, scan_orphaned_app_paths,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ItemCategory {
    DevCache,
    Docker,
    VirtualMachine,
    IdeAndEditor,
    AiModels,
    BrowserAndApp,
    ProjectBuild,
    SystemLeftover,
    Custom,
}

impl ItemCategory {
    pub fn label(self, vi: bool) -> &'static str {
        match (self, vi) {
            (Self::DevCache, true) => "Cache lập trình",
            (Self::DevCache, false) => "Dev Caches",
            (Self::Docker, true) => "Docker",
            (Self::Docker, false) => "Docker",
            (Self::VirtualMachine, true) => "Máy ảo & Emulator",
            (Self::VirtualMachine, false) => "VMs & Emulators",
            (Self::IdeAndEditor, true) => "IDE & Editor",
            (Self::IdeAndEditor, false) => "IDEs & Editors",
            (Self::AiModels, true) => "Model AI cục bộ",
            (Self::AiModels, false) => "Local AI Models",
            (Self::BrowserAndApp, true) => "Trình duyệt & App",
            (Self::BrowserAndApp, false) => "Browsers & Apps",
            (Self::ProjectBuild, true) => "Build dự án",
            (Self::ProjectBuild, false) => "Project Builds",
            (Self::SystemLeftover, true) => "Tồn dư hệ thống",
            (Self::SystemLeftover, false) => "System Leftovers",
            (Self::Custom, true) => "Thư mục tùy chỉnh",
            (Self::Custom, false) => "Custom Targets",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum SafetyTier {
    Safe,
    Review,
    Caution,
}

impl SafetyTier {
    pub fn label(self, vi: bool) -> &'static str {
        match (self, vi) {
            (Self::Safe, true) => "An toàn",
            (Self::Safe, false) => "Safe",
            (Self::Review, true) => "Cân nhắc",
            (Self::Review, false) => "Review",
            (Self::Caution, true) => "Thận trọng",
            (Self::Caution, false) => "Caution",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum CleanAction {
    RemovePaths(Vec<PathBuf>),
    AdminForceRemove(Vec<PathBuf>),
    SipManaged {
        paths: Vec<PathBuf>,
        settings_url: String,
    },
    DockerBuildCachePrune,
    DockerImagePrune,
    DockerVolumePrune,
    HomebrewCleanup,
    ThinApfsSnapshots,
    EmptyTrash,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChildEntry {
    pub name: String,
    pub path: PathBuf,
    pub size_bytes: u64,
    pub days_since_used: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessRef {
    pub pid: u32,
    pub name: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiskStats {
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub used_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanItem {
    pub id: String,
    pub name: String,
    pub category: ItemCategory,
    pub safety: SafetyTier,
    pub description_vi: String,
    pub description_en: String,
    pub display_path: PathBuf,
    pub size_bytes: u64,
    pub file_count: u64,
    pub last_modified: Option<DateTime<Utc>>,
    pub last_accessed: Option<DateTime<Utc>>,
    pub days_since_used: Option<u64>,
    pub used_by_summary: String,
    pub active_processes: Vec<ProcessRef>,
    pub top_children: Vec<ChildEntry>,
    pub action: CleanAction,
    pub selected: bool,
    pub requires_admin: bool,
    pub is_sip_restricted: bool,
}

impl ScanItem {
    pub fn is_stale(&self, threshold_days: u32) -> bool {
        self.days_since_used
            .map(|d| d >= threshold_days as u64)
            .unwrap_or(false)
    }

    pub fn is_in_use(&self) -> bool {
        !self.active_processes.is_empty()
    }

    pub fn can_force_delete(&self) -> bool {
        !self.is_sip_restricted && !matches!(self.action, CleanAction::SipManaged { .. })
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ScanReport {
    pub disk: DiskStats,
    pub items: Vec<ScanItem>,
    pub scanned_at: DateTime<Utc>,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct BuiltinTargetMeta {
    pub id: &'static str,
    pub name: &'static str,
    pub category: ItemCategory,
    pub safety: SafetyTier,
    pub path_hint: &'static str,
}

pub const BUILTIN_TARGETS: &[BuiltinTargetMeta] = &[
    BuiltinTargetMeta {
        id: "gradle-caches",
        name: "Gradle Caches & Wrappers",
        category: ItemCategory::DevCache,
        safety: SafetyTier::Safe,
        path_hint: "~/.gradle/caches, ~/.gradle/wrapper",
    },
    BuiltinTargetMeta {
        id: "npm-cache",
        name: "npm Cache & npx",
        category: ItemCategory::DevCache,
        safety: SafetyTier::Safe,
        path_hint: "~/.npm/_cacache, ~/.npm/_npx",
    },
    BuiltinTargetMeta {
        id: "docker-prune",
        name: "Docker Build Cache / Images / Volumes",
        category: ItemCategory::Docker,
        safety: SafetyTier::Safe,
        path_hint: "Docker Engine (Docker.raw)",
    },
    BuiltinTargetMeta {
        id: "nuget-cache",
        name: "NuGet Packages Cache",
        category: ItemCategory::DevCache,
        safety: SafetyTier::Safe,
        path_hint: "~/.nuget/packages, ~/.local/share/NuGet",
    },
    BuiltinTargetMeta {
        id: "cargo-registry",
        name: "Cargo Registry Cache",
        category: ItemCategory::DevCache,
        safety: SafetyTier::Safe,
        path_hint: "~/.cargo/registry",
    },
    BuiltinTargetMeta {
        id: "pub-dart-cache",
        name: "Flutter / Dart Pub & Analysis Cache",
        category: ItemCategory::DevCache,
        safety: SafetyTier::Safe,
        path_hint: "~/.pub-cache, ~/.dartServer",
    },
    BuiltinTargetMeta {
        id: "homebrew-cache",
        name: "Homebrew Downloads & Old Portable Ruby",
        category: ItemCategory::DevCache,
        safety: SafetyTier::Safe,
        path_hint: "~/Library/Caches/Homebrew",
    },
    BuiltinTargetMeta {
        id: "uv-pip-cache",
        name: "Python uv & pip Caches",
        category: ItemCategory::DevCache,
        safety: SafetyTier::Safe,
        path_hint: "~/.cache/uv, ~/Library/Caches/pip",
    },
    BuiltinTargetMeta {
        id: "playwright-puppeteer",
        name: "Playwright & Puppeteer Browser Caches",
        category: ItemCategory::DevCache,
        safety: SafetyTier::Safe,
        path_hint: "~/Library/Caches/ms-playwright, ~/.cache/puppeteer",
    },
    BuiltinTargetMeta {
        id: "lima-cache",
        name: "Lima VM Image Cache",
        category: ItemCategory::VirtualMachine,
        safety: SafetyTier::Safe,
        path_hint: "~/Library/Caches/lima",
    },
    BuiltinTargetMeta {
        id: "browser-caches",
        name: "Browser Caches (Edge / Chrome)",
        category: ItemCategory::BrowserAndApp,
        safety: SafetyTier::Safe,
        path_hint: "~/Library/Caches/Microsoft Edge, Google",
    },
    BuiltinTargetMeta {
        id: "vscode-caches",
        name: "VS Code Cached VSIXs & Logs",
        category: ItemCategory::IdeAndEditor,
        safety: SafetyTier::Safe,
        path_hint: "~/Library/Application Support/Code/Cached*",
    },
    BuiltinTargetMeta {
        id: "claude-vm",
        name: "Claude Desktop VM Bundles & Cache",
        category: ItemCategory::VirtualMachine,
        safety: SafetyTier::Review,
        path_hint: "~/Library/Application Support/Claude/vm_bundles",
    },
    BuiltinTargetMeta {
        id: "android-avd",
        name: "Android Emulator AVDs",
        category: ItemCategory::VirtualMachine,
        safety: SafetyTier::Review,
        path_hint: "~/.android/avd/*.avd",
    },
    BuiltinTargetMeta {
        id: "genymotion",
        name: "Genymotion Emulators & System Images",
        category: ItemCategory::VirtualMachine,
        safety: SafetyTier::Review,
        path_hint: "~/.Genymobile/Genymotion",
    },
    BuiltinTargetMeta {
        id: "huggingface-cache",
        name: "HuggingFace Local Model Cache",
        category: ItemCategory::AiModels,
        safety: SafetyTier::Review,
        path_hint: "~/.cache/huggingface",
    },
    BuiltinTargetMeta {
        id: "codeium-db",
        name: "Codeium / Windsurf Local Index",
        category: ItemCategory::IdeAndEditor,
        safety: SafetyTier::Review,
        path_hint: "~/.codeium",
    },
    BuiltinTargetMeta {
        id: "jetbrains-old",
        name: "JetBrains Older IDE Versions",
        category: ItemCategory::IdeAndEditor,
        safety: SafetyTier::Review,
        path_hint: "~/Library/Application Support/JetBrains/*",
    },
    BuiltinTargetMeta {
        id: "project-builds",
        name: "Project Build Artifacts (target / node_modules)",
        category: ItemCategory::ProjectBuild,
        safety: SafetyTier::Safe,
        path_hint: "Configured project roots",
    },
    BuiltinTargetMeta {
        id: "macos-install-data",
        name: "macOS OS Update & Installer Leftovers",
        category: ItemCategory::SystemLeftover,
        safety: SafetyTier::Caution,
        path_hint: "/System/Volumes/Data/macOS Install Data, MobileSoftwareUpdate",
    },
    BuiltinTargetMeta {
        id: "macos-wallpapers",
        name: "macOS 4K Aerial Wallpaper Cache",
        category: ItemCategory::SystemLeftover,
        safety: SafetyTier::Review,
        path_hint: "/Library/Application Support/com.apple.idleassetsd",
    },
    BuiltinTargetMeta {
        id: "apple-intelligence-assets",
        name: "Apple Intelligence / Siri / MobileAssets",
        category: ItemCategory::AiModels,
        safety: SafetyTier::Caution,
        path_hint: "/System/Library/AssetsV2, ~/Library/UnifiedAssetFramework",
    },
    BuiltinTargetMeta {
        id: "deep-os-logs",
        name: "Crash Reports, Diagnostic & App Logs",
        category: ItemCategory::SystemLeftover,
        safety: SafetyTier::Safe,
        path_hint: "~/Library/Logs, /Library/Logs/DiagnosticReports",
    },
    BuiltinTargetMeta {
        id: "deep-os-orphans",
        name: "Orphaned App Data (Uninstalled Apps)",
        category: ItemCategory::BrowserAndApp,
        safety: SafetyTier::Review,
        path_hint: "~/Library/Application Support & Caches (leftovers)",
    },
    BuiltinTargetMeta {
        id: "deep-os-xcode-ios",
        name: "Xcode DerivedData & iOS Device Backups",
        category: ItemCategory::DevCache,
        safety: SafetyTier::Review,
        path_hint: "~/Library/Developer/Xcode, MobileSync/Backup",
    },
    BuiltinTargetMeta {
        id: "deep-os-fda",
        name: "Full Disk Access Deep Targets (Trash, .dmg, Outlook/Teams/Telegram Caches)",
        category: ItemCategory::BrowserAndApp,
        safety: SafetyTier::Review,
        path_hint: "~/.Trash, ~/Downloads/*.dmg, ~/Library/Containers/*/Caches",
    },
];

pub fn get_disk_stats() -> DiskStats {
    let probe = if Path::new("/System/Volumes/Data").exists() {
        "/System/Volumes/Data"
    } else {
        "/"
    };
    if let Ok(c_path) = CString::new(probe) {
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) };
        if rc == 0 {
            let frsize = stat.f_frsize as u64;
            let total = (stat.f_blocks as u64).saturating_mul(frsize);
            let avail = (stat.f_bavail as u64).saturating_mul(frsize);
            let free = (stat.f_bfree as u64).saturating_mul(frsize);
            let used = total.saturating_sub(free);
            return DiskStats {
                total_bytes: total,
                available_bytes: avail,
                used_bytes: used,
            };
        }
    }
    DiskStats {
        total_bytes: 0,
        available_bytes: 0,
        used_bytes: 0,
    }
}

#[derive(Debug, Clone)]
pub(crate) struct RunningProc {
    pid: u32,
    comm: String,
    args: String,
}

pub(crate) fn snapshot_processes() -> Vec<RunningProc> {
    let Ok(out) = Command::new("ps").args(["-axo", "pid=,comm=,args="]).output() else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut procs = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(pid_s) = parts.next() else { continue };
        let Ok(pid) = pid_s.parse::<u32>() else { continue };
        let Some(comm) = parts.next() else { continue };
        let args = parts.collect::<Vec<_>>().join(" ");
        procs.push(RunningProc {
            pid,
            comm: comm.to_string(),
            args,
        });
    }
    procs
}

pub(crate) fn match_processes(procs: &[RunningProc], keywords: &[&str]) -> Vec<ProcessRef> {
    let mut matched = Vec::new();
    for p in procs {
        let hay = format!("{} {}", p.comm.to_lowercase(), p.args.to_lowercase());
        if keywords.iter().any(|kw| hay.contains(&kw.to_lowercase())) {
            let short_name = Path::new(&p.comm)
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| p.comm.clone());
            let detail = if p.args.len() > 96 {
                format!("{}...", &p.args[..96])
            } else {
                p.args.clone()
            };
            matched.push(ProcessRef {
                pid: p.pid,
                name: short_name,
                detail,
            });
            if matched.len() >= 5 {
                break;
            }
        }
    }
    matched
}

pub(crate) fn freshest_age_days(mtime: Option<SystemTime>, atime: Option<SystemTime>) -> Option<u64> {
    let now = SystemTime::now();
    // Prefer mtime as the primary reliable usage indicator (Spotlight/Finder can bump atime).
    let ref_time = mtime.or(atime)?;
    let elapsed = now.duration_since(ref_time).unwrap_or(Duration::ZERO);
    Some(elapsed.as_secs() / 86_400)
}

pub(crate) fn to_utc(st: Option<SystemTime>) -> Option<DateTime<Utc>> {
    st.map(DateTime::<Utc>::from)
}

/// Inspects macOS BSD `st_flags` and ownership to detect:
/// - `SF_RESTRICTED` (0x0008_0000): macOS SIP kernel-locked (even root cannot delete)
/// - `requires_admin`: owned by root (`uid == 0`) or marked `SF_NOUNLINK` (0x0010_0000) / `SF_IMMUTABLE` (0x0002_0000)
pub fn inspect_macos_flags(paths: &[PathBuf]) -> (bool, bool) {
    #[cfg(target_os = "macos")]
    {
        use std::os::darwin::fs::MetadataExt as DarwinMetadataExt;
        const SF_RESTRICTED: u32 = 0x0008_0000;
        const SF_NOUNLINK: u32 = 0x0010_0000;
        const SF_IMMUTABLE: u32 = 0x0002_0000;

        let mut sip = false;
        let mut admin = false;
        for p in paths {
            if let Ok(meta) = fs::metadata(p) {
                let flags = meta.st_flags();
                if (flags & SF_RESTRICTED) != 0 {
                    sip = true;
                }
                if meta.uid() == 0 || (flags & (SF_NOUNLINK | SF_IMMUTABLE)) != 0 {
                    admin = true;
                }
            }
        }
        (sip, admin)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = paths;
        (false, false)
    }
}

#[derive(Debug)]
struct SpecTarget {
    id: String,
    name: String,
    category: ItemCategory,
    safety: SafetyTier,
    description_vi: String,
    description_en: String,
    paths: Vec<PathBuf>,
    proc_keywords: Vec<String>,
    used_by_hint: String,
    action_override: Option<CleanAction>,
}

fn build_spec_targets(cfg: &AppConfig, home: &Path, full_disk_access: bool) -> Vec<SpecTarget> {
    let mut specs = Vec::new();

    if cfg.is_builtin_enabled("gradle-caches") {
        specs.push(SpecTarget {
            id: "gradle-caches".into(),
            name: "Gradle Caches & Wrappers".into(),
            category: ItemCategory::DevCache,
            safety: SafetyTier::Safe,
            description_vi: "Cache build và các phiên bản Gradle wrapper cũ (giữ nguyên ~/.gradle/jdks).".into(),
            description_en: "Build caches and old Gradle wrapper distributions (preserves ~/.gradle/jdks).".into(),
            paths: vec![home.join(".gradle/caches"), home.join(".gradle/wrapper")],
            proc_keywords: vec!["gradledaemon".into(), "gradle".into()],
            used_by_hint: "Android / JVM / Kotlin Gradle builds".into(),
            action_override: None,
        });
    }

    if cfg.is_builtin_enabled("npm-cache") {
        specs.push(SpecTarget {
            id: "npm-cache".into(),
            name: "npm Cache & npx".into(),
            category: ItemCategory::DevCache,
            safety: SafetyTier::Safe,
            description_vi: "Gói npm đã tải trước và bộ đệm thực thi tạm _npx.".into(),
            description_en: "Downloaded npm package tarballs and temporary _npx caches.".into(),
            paths: vec![home.join(".npm/_cacache"), home.join(".npm/_npx")],
            proc_keywords: vec!["npm".into()],
            used_by_hint: "Node.js / npm CLI".into(),
            action_override: None,
        });
    }

    if cfg.is_builtin_enabled("nuget-cache") {
        specs.push(SpecTarget {
            id: "nuget-cache".into(),
            name: "NuGet Packages Cache".into(),
            category: ItemCategory::DevCache,
            safety: SafetyTier::Safe,
            description_vi: "Gói thư viện .NET NuGet đã cache (giữ nguyên NuGet.Config).".into(),
            description_en: "Cached .NET NuGet packages (preserves NuGet.Config).".into(),
            paths: vec![
                home.join(".nuget/packages"),
                home.join(".local/share/NuGet"),
            ],
            proc_keywords: vec!["dotnet".into(), "rider".into()],
            used_by_hint: ".NET SDK / JetBrains Rider / VS Code C#".into(),
            action_override: None,
        });
    }

    if cfg.is_builtin_enabled("cargo-registry") {
        specs.push(SpecTarget {
            id: "cargo-registry".into(),
            name: "Cargo Registry Cache".into(),
            category: ItemCategory::DevCache,
            safety: SafetyTier::Safe,
            description_vi: "Mã nguồn crate đã tải về trong ~/.cargo/registry (giữ nguyên ~/.cargo/bin).".into(),
            description_en: "Downloaded crate archives/sources in ~/.cargo/registry (preserves ~/.cargo/bin).".into(),
            paths: vec![home.join(".cargo/registry")],
            proc_keywords: vec!["cargo".into(), "rustc".into()],
            used_by_hint: "Rust / Cargo toolchain".into(),
            action_override: None,
        });
    }

    if cfg.is_builtin_enabled("pub-dart-cache") {
        specs.push(SpecTarget {
            id: "pub-dart-cache".into(),
            name: "Flutter / Dart Pub & Server Cache".into(),
            category: ItemCategory::DevCache,
            safety: SafetyTier::Safe,
            description_vi: "Cache gói pub.dev và chỉ mục Dart Analysis Server.".into(),
            description_en: "Cached pub.dev packages and Dart Analysis Server indexes.".into(),
            paths: vec![home.join(".pub-cache"), home.join(".dartServer")],
            proc_keywords: vec!["dart".into(), "flutter".into()],
            used_by_hint: "Flutter / Dart SDK".into(),
            action_override: None,
        });
    }

    if cfg.is_builtin_enabled("homebrew-cache") {
        specs.push(SpecTarget {
            id: "homebrew-cache".into(),
            name: "Homebrew Downloads & Old Versions".into(),
            category: ItemCategory::DevCache,
            safety: SafetyTier::Safe,
            description_vi: "File cài đặt bottle tải về của Homebrew và các phiên bản cũ.".into(),
            description_en: "Homebrew downloaded bottles and old formula/portable-ruby versions.".into(),
            paths: vec![home.join("Library/Caches/Homebrew")],
            proc_keywords: vec!["brew".into()],
            used_by_hint: "Homebrew Package Manager".into(),
            action_override: Some(CleanAction::HomebrewCleanup),
        });
    }

    if cfg.is_builtin_enabled("uv-pip-cache") {
        specs.push(SpecTarget {
            id: "uv-pip-cache".into(),
            name: "Python uv & pip Caches".into(),
            category: ItemCategory::DevCache,
            safety: SafetyTier::Safe,
            description_vi: "Wheel và bộ đệm tải gói Python của uv và pip.".into(),
            description_en: "Python wheels and download caches for uv and pip.".into(),
            paths: vec![home.join(".cache/uv"), home.join("Library/Caches/pip")],
            proc_keywords: vec!["uv".into(), "pip".into()],
            used_by_hint: "Python / uv / pip".into(),
            action_override: None,
        });
    }

    if cfg.is_builtin_enabled("playwright-puppeteer") {
        specs.push(SpecTarget {
            id: "playwright-puppeteer".into(),
            name: "Playwright & Puppeteer Browsers".into(),
            category: ItemCategory::DevCache,
            safety: SafetyTier::Safe,
            description_vi: "Trình duyệt Chromium/WebKit tải riêng cho test tự động.".into(),
            description_en: "Bundled browser binaries downloaded for automated testing.".into(),
            paths: vec![
                home.join("Library/Caches/ms-playwright"),
                home.join(".cache/puppeteer"),
            ],
            proc_keywords: vec!["playwright".into(), "puppeteer".into()],
            used_by_hint: "Playwright / Puppeteer E2E tests".into(),
            action_override: None,
        });
    }

    if cfg.is_builtin_enabled("lima-cache") {
        specs.push(SpecTarget {
            id: "lima-cache".into(),
            name: "Lima Linux Image Cache".into(),
            category: ItemCategory::VirtualMachine,
            safety: SafetyTier::Safe,
            description_vi: "Ảnh đĩa Linux đã tải về của Lima (thường còn sót sau khi xóa VM).".into(),
            description_en: "Downloaded Linux cloud images cached by Lima.".into(),
            paths: vec![home.join("Library/Caches/lima")],
            proc_keywords: vec!["limactl".into(), "colima".into()],
            used_by_hint: "Lima / Colima Linux VMs".into(),
            action_override: None,
        });
    }

    if cfg.is_builtin_enabled("browser-caches") {
        specs.push(SpecTarget {
            id: "browser-caches".into(),
            name: "Browser Caches (Edge / Chrome)".into(),
            category: ItemCategory::BrowserAndApp,
            safety: SafetyTier::Safe,
            description_vi: "Cache trang web tạm thời của Microsoft Edge và Google Chrome.".into(),
            description_en: "Temporary web caches for Microsoft Edge and Google Chrome.".into(),
            paths: vec![
                home.join("Library/Caches/Microsoft Edge"),
                home.join("Library/Caches/Google"),
            ],
            proc_keywords: vec!["microsoft edge".into(), "google chrome".into()],
            used_by_hint: "Microsoft Edge / Google Chrome".into(),
            action_override: None,
        });
    }

    if cfg.is_builtin_enabled("vscode-caches") {
        specs.push(SpecTarget {
            id: "vscode-caches".into(),
            name: "VS Code Cached VSIXs & Logs".into(),
            category: ItemCategory::IdeAndEditor,
            safety: SafetyTier::Safe,
            description_vi: "Gói extension cũ đã tải, CachedData và log của VS Code.".into(),
            description_en: "Cached extension installers, CachedData, and VS Code logs.".into(),
            paths: vec![
                home.join("Library/Application Support/Code/CachedExtensionVSIXs"),
                home.join("Library/Application Support/Code/CachedData"),
                home.join("Library/Application Support/Code/logs"),
            ],
            proc_keywords: vec!["visual studio code".into(), "code helper".into()],
            used_by_hint: "Visual Studio Code".into(),
            action_override: None,
        });
    }

    if cfg.is_builtin_enabled("claude-vm") {
        specs.push(SpecTarget {
            id: "claude-vm".into(),
            name: "Claude Desktop VM Bundles & Cache".into(),
            category: ItemCategory::VirtualMachine,
            safety: SafetyTier::Review,
            description_vi: "Máy ảo cục bộ (vm_bundles) và cache của ứng dụng Claude Desktop.".into(),
            description_en: "Local VM bundles and disk cache created by Claude Desktop.".into(),
            paths: vec![
                home.join("Library/Application Support/Claude/vm_bundles"),
                home.join("Library/Application Support/Claude/Cache.noindex"),
            ],
            proc_keywords: vec!["claude".into()],
            used_by_hint: "Claude Desktop (Cowork / Code VM)".into(),
            action_override: None,
        });
    }

    if cfg.is_builtin_enabled("android-avd") {
        let avd_dir = home.join(".android/avd");
        if let Ok(rd) = fs::read_dir(&avd_dir) {
            for ent in rd.flatten() {
                let p = ent.path();
                if p.is_dir() && p.extension().and_then(|e| e.to_str()) == Some("avd") {
                    let stem = p
                        .file_stem()
                        .map(|s| s.to_string_lossy().to_string())
                        .unwrap_or_else(|| "avd".into());
                    let ini = avd_dir.join(format!("{stem}.ini"));
                    let mut paths = vec![p.clone()];
                    if ini.exists() {
                        paths.push(ini);
                    }
                    specs.push(SpecTarget {
                        id: format!("android-avd-{stem}"),
                        name: format!("Android AVD: {stem}"),
                        category: ItemCategory::VirtualMachine,
                        safety: SafetyTier::Review,
                        description_vi: "Máy ảo Android Emulator (giữ nguyên debug.keystore & adbkey).".into(),
                        description_en: "Android Emulator virtual device image (preserves debug.keystore & adbkey).".into(),
                        paths,
                        proc_keywords: vec!["qemu-system".into(), format!("-avd {stem}"), "emulator".into()],
                        used_by_hint: format!("Android Studio / Emulator ({stem})"),
                        action_override: None,
                    });
                }
            }
        }
    }

    if cfg.is_builtin_enabled("genymotion") {
        specs.push(SpecTarget {
            id: "genymotion".into(),
            name: "Genymotion Emulators & Images".into(),
            category: ItemCategory::VirtualMachine,
            safety: SafetyTier::Review,
            description_vi: "System images, OVA và thiết bị ảo Genymotion.".into(),
            description_en: "Genymotion virtual devices, OVA archives, and system images.".into(),
            paths: vec![home.join(".Genymobile/Genymotion")],
            proc_keywords: vec!["genymotion".into(), "virtualbox".into()],
            used_by_hint: "Genymotion Android Emulator".into(),
            action_override: None,
        });
    }

    if cfg.is_builtin_enabled("huggingface-cache") {
        specs.push(SpecTarget {
            id: "huggingface-cache".into(),
            name: "HuggingFace Local Model Cache".into(),
            category: ItemCategory::AiModels,
            safety: SafetyTier::Review,
            description_vi: "Các trọng số model AI đã tải cục bộ từ HuggingFace Hub.".into(),
            description_en: "Locally cached model weights downloaded from HuggingFace Hub.".into(),
            paths: vec![home.join(".cache/huggingface")],
            proc_keywords: vec!["python".into(), "ollama".into(), "llama".into()],
            used_by_hint: "HuggingFace Transformers / Python AI scripts".into(),
            action_override: None,
        });
    }

    if cfg.is_builtin_enabled("codeium-db") {
        specs.push(SpecTarget {
            id: "codeium-db".into(),
            name: "Codeium / Windsurf Local Index".into(),
            category: ItemCategory::IdeAndEditor,
            safety: SafetyTier::Review,
            description_vi: "Cơ sở dữ liệu chỉ mục mã nguồn cục bộ của Codeium/Windsurf.".into(),
            description_en: "Local codebase index database created by Codeium/Windsurf.".into(),
            paths: vec![home.join(".codeium")],
            proc_keywords: vec!["windsurf".into(), "language_server_macos".into(), "codeium".into()],
            used_by_hint: "Codeium / Windsurf IDE".into(),
            action_override: None,
        });
    }

    if cfg.is_builtin_enabled("jetbrains-old") {
        let jb_dir = home.join("Library/Application Support/JetBrains");
        if let Ok(rd) = fs::read_dir(&jb_dir) {
            let mut by_product: HashMap<String, Vec<(String, PathBuf)>> = HashMap::new();
            for ent in rd.flatten() {
                let p = ent.path();
                if !p.is_dir() {
                    continue;
                }
                let name = ent.file_name().to_string_lossy().to_string();
                let prefix: String = name.chars().take_while(|c| c.is_alphabetic()).collect();
                let rest: String = name.chars().skip(prefix.len()).collect();
                if !prefix.is_empty() && rest.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                    by_product.entry(prefix).or_default().push((name, p));
                }
            }
            for (product, mut versions) in by_product {
                versions.sort_by(|a, b| a.0.cmp(&b.0));
                if versions.len() > 1 {
                    let newest = versions.pop().map(|v| v.0).unwrap_or_default();
                    let old_names: Vec<String> = versions.iter().map(|v| v.0.clone()).collect();
                    let old_paths: Vec<PathBuf> = versions.into_iter().map(|v| v.1).collect();
                    specs.push(SpecTarget {
                        id: format!("jetbrains-old-{}", product.to_lowercase()),
                        name: format!("JetBrains {product} Old Versions ({})", old_names.join(", ")),
                        category: ItemCategory::IdeAndEditor,
                        safety: SafetyTier::Review,
                        description_vi: format!("Dữ liệu các bản {product} cũ (giữ nguyên bản mới nhất {newest})."),
                        description_en: format!("Data from older {product} versions (keeps newest {newest})."),
                        paths: old_paths,
                        proc_keywords: vec![product.to_lowercase()],
                        used_by_hint: format!("JetBrains {product} (hiện tại: {newest})"),
                        action_override: None,
                    });
                }
            }
        }
    }

    if cfg.is_builtin_enabled("project-builds") {
        for root_str in &cfg.project_scan_roots {
            let root = expand_tilde(root_str);
            if !root.exists() {
                continue;
            }
            for entry in WalkDir::new(&root)
                .min_depth(2)
                .max_depth(3)
                .into_iter()
                .flatten()
            {
                if !entry.file_type().is_dir() {
                    continue;
                }
                let fname = entry.file_name().to_string_lossy();
                let (is_artifact, tool_label) = if fname == "target"
                    && entry.path().parent().is_some_and(|p| p.join("Cargo.toml").exists())
                {
                    (true, "Rust Cargo")
                } else if fname == "node_modules"
                    && entry.path().parent().is_some_and(|p| p.join("package.json").exists())
                {
                    (true, "Node.js")
                } else {
                    (false, "")
                };
                if is_artifact {
                    let proj = entry
                        .path()
                        .parent()
                        .and_then(|p| p.file_name())
                        .map(|s| s.to_string_lossy().to_string())
                        .unwrap_or_else(|| "project".into());
                    specs.push(SpecTarget {
                        id: format!("proj-{proj}-{fname}"),
                        name: format!("{proj}/{fname} ({tool_label})"),
                        category: ItemCategory::ProjectBuild,
                        safety: SafetyTier::Safe,
                        description_vi: format!("Thư mục build/dependency của dự án {proj}, có thể tạo lại bằng build/install."),
                        description_en: format!("Build/dependency artifact for project {proj}; regenerable anytime."),
                        paths: vec![entry.path().to_path_buf()],
                        proc_keywords: vec![proj.clone()],
                        used_by_hint: format!("Project: {proj} ({})", entry.path().parent().unwrap_or(entry.path()).display()),
                        action_override: None,
                    });
                }
            }
        }
    }

    if cfg.is_builtin_enabled("macos-install-data") {
        let mut update_paths = Vec::new();
        for p_str in [
            "/System/Volumes/Data/macOS Install Data",
            "/System/Volumes/Data/MobileSoftwareUpdate",
        ] {
            let p = PathBuf::from(p_str);
            if p.exists() {
                update_paths.push(p);
            }
        }
        if !update_paths.is_empty() {
            specs.push(SpecTarget {
                id: "macos-install-data".into(),
                name: "macOS OS Update & Installer Leftovers".into(),
                category: ItemCategory::SystemLeftover,
                safety: SafetyTier::Caution,
                description_vi: "Bộ cài macOS / dữ liệu OS Update còn sót lại (có cờ sunlnk — hỗ trợ Buộc xóa bằng mật khẩu Admin macOS).".into(),
                description_en: "Leftover macOS installer / OS update data (has sunlnk flag — supports Force Delete with macOS Admin auth).".into(),
                paths: update_paths.clone(),
                proc_keywords: vec!["softwareupdated".into(), "mobileassetd".into()],
                used_by_hint: "macOS Software Update".into(),
                action_override: Some(CleanAction::AdminForceRemove(update_paths)),
            });
        }
    }

    if cfg.is_builtin_enabled("macos-wallpapers") {
        let p = PathBuf::from("/Library/Application Support/com.apple.idleassetsd");
        if p.exists() {
            specs.push(SpecTarget {
                id: "macos-wallpapers".into(),
                name: "macOS 4K Aerial Wallpaper Cache".into(),
                category: ItemCategory::SystemLeftover,
                safety: SafetyTier::Review,
                description_vi: "Video hình nền động 4K Aerial do macOS tải về (hỗ trợ Buộc xóa với quyền Admin).".into(),
                description_en: "Downloaded 4K Aerial wallpaper videos (supports Force Delete with Admin auth).".into(),
                paths: vec![p.clone()],
                proc_keywords: vec!["idleassetsd".into()],
                used_by_hint: "macOS Screen Saver / Aerial Wallpapers".into(),
                action_override: Some(CleanAction::AdminForceRemove(vec![p])),
            });
        }
    }

    if cfg.is_builtin_enabled("apple-intelligence-assets") {
        // 1. User-space Apple Intelligence / Trial caches (Force-deletable!)
        let user_ai_paths: Vec<PathBuf> = [
            home.join("Library/UnifiedAssetFramework"),
            home.join("Library/Trial"),
            home.join("Library/IntelligencePlatform"),
        ]
        .into_iter()
        .filter(|p| p.exists())
        .collect();
        if !user_ai_paths.is_empty() {
            specs.push(SpecTarget {
                id: "apple-intelligence-user".into(),
                name: "Apple Intelligence & Siri User Cache".into(),
                category: ItemCategory::AiModels,
                safety: SafetyTier::Review,
                description_vi: "Cache người dùng của Apple Intelligence / UnifiedAssetFramework / Trial (hỗ trợ Buộc xóa).".into(),
                description_en: "User-space Apple Intelligence / UnifiedAssetFramework / Trial caches (Force-deletable).".into(),
                paths: user_ai_paths,
                proc_keywords: vec![
                    "siriinferenced".into(),
                    "generativeexperiencesd".into(),
                    "assistantd".into(),
                    "triald".into(),
                ],
                used_by_hint: "Apple Intelligence / Siri (User space)".into(),
                action_override: None,
            });
        }

        // 2. System-level MobileAssets / Apple Intelligence models (SIP-protected by macOS kernel)
        let sys_assets = PathBuf::from("/System/Library/AssetsV2");
        if sys_assets.exists() {
            specs.push(SpecTarget {
                id: "apple-intelligence-assetsv2".into(),
                name: "Apple Intelligence / Siri / Linguistic AssetsV2".into(),
                category: ItemCategory::AiModels,
                safety: SafetyTier::Caution,
                description_vi: "Kho tài nguyên Siri, ngôn ngữ và model Apple Intelligence trong /System/Library/AssetsV2. macOS khóa SIP (cờ restricted) ở mức kernel — cần tắt Apple Intelligence / Siri trong System Settings để macOS tự xả dung lượng.".into(),
                description_en: "Siri, LinguisticData, and Apple Intelligence models in /System/Library/AssetsV2. Kernel-locked by macOS SIP (restricted flag) — disable in System Settings for macOS to purge.".into(),
                paths: vec![sys_assets.clone()],
                proc_keywords: vec![
                    "mobileassetd".into(),
                    "siriinferenced".into(),
                    "generativeexperiencesd".into(),
                ],
                used_by_hint: "macOS MobileAsset / Siri / Apple Intelligence (SIP-Locked)".into(),
                action_override: Some(CleanAction::SipManaged {
                    paths: vec![sys_assets],
                    settings_url: "x-apple.systempreferences:com.apple.Siri-Settings.extension".into(),
                }),
            });
        }
    }

    // Deep OS: Crash Reports & Logs
    if cfg.is_builtin_enabled("deep-os-logs") {
        let log_paths: Vec<PathBuf> = [
            home.join("Library/Logs"),
            PathBuf::from("/Library/Logs/DiagnosticReports"),
        ]
        .into_iter()
        .filter(|p| p.exists())
        .collect();
        if !log_paths.is_empty() {
            specs.push(SpecTarget {
                id: "deep-os-logs".into(),
                name: "Crash Reports & Diagnostic Logs".into(),
                category: ItemCategory::SystemLeftover,
                safety: SafetyTier::Safe,
                description_vi: "Nhật ký ứng dụng và báo cáo lỗi Crash/DiagnosticReports cũ.".into(),
                description_en: "Application logs and macOS Crash/DiagnosticReports.".into(),
                paths: log_paths,
                proc_keywords: vec![],
                used_by_hint: "macOS Diagnostic & App Logs".into(),
                action_override: None,
            });
        }
    }

    // Deep OS: Orphaned App Data (uninstalled apps)
    if cfg.is_builtin_enabled("deep-os-orphans") {
        for (label, path) in scan_orphaned_app_paths(home, cfg) {
            let slug: String = label
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
                .collect();
            specs.push(SpecTarget {
                id: format!("orphan-{slug}"),
                name: format!("Orphan: {label}"),
                category: ItemCategory::BrowserAndApp,
                safety: SafetyTier::Review,
                description_vi: "Thư mục còn sót lại của ứng dụng không thấy cài trong /Applications (nên kiểm tra nhanh trước khi xóa).".into(),
                description_en: "Leftover folder not matching any app in /Applications (verify before deleting).".into(),
                paths: vec![path],
                proc_keywords: vec![],
                used_by_hint: "Ứng dụng đã gỡ (Orphaned App Data)".into(),
                action_override: None,
            });
        }
    }

    // Deep OS: Xcode DerivedData / CoreSimulator & iOS Backups
    if cfg.is_builtin_enabled("deep-os-xcode-ios") {
        let xcode_paths: Vec<PathBuf> = [
            home.join("Library/Developer/Xcode/DerivedData"),
            home.join("Library/Developer/Xcode/iOS DeviceSupport"),
            home.join("Library/Developer/CoreSimulator/Caches"),
        ]
        .into_iter()
        .filter(|p| p.exists())
        .collect();
        if !xcode_paths.is_empty() {
            specs.push(SpecTarget {
                id: "xcode-derived-data".into(),
                name: "Xcode DerivedData & Simulator Caches".into(),
                category: ItemCategory::DevCache,
                safety: SafetyTier::Safe,
                description_vi: "Dữ liệu build tạm DerivedData, DeviceSupport và Simulator cache của Xcode.".into(),
                description_en: "Xcode DerivedData, iOS DeviceSupport, and CoreSimulator caches.".into(),
                paths: xcode_paths,
                proc_keywords: vec!["xcode".into(), "simulatortrampoline".into()],
                used_by_hint: "Xcode / iOS Simulator".into(),
                action_override: None,
            });
        }

        let ios_backup = home.join("Library/Application Support/MobileSync/Backup");
        if ios_backup.exists() {
            specs.push(SpecTarget {
                id: "ios-device-backups".into(),
                name: "iPhone / iPad Local Backups".into(),
                category: ItemCategory::BrowserAndApp,
                safety: SafetyTier::Review,
                description_vi: "Bản sao lưu iPhone/iPad cục bộ (chỉ xóa nếu bạn đã backup lên iCloud hoặc không cần bản cũ).".into(),
                description_en: "Local iPhone/iPad backups in MobileSync (verify before deleting).".into(),
                paths: vec![ios_backup],
                proc_keywords: vec!["ampdevicesagent".into()],
                used_by_hint: "Finder / iPhone Backup".into(),
                action_override: None,
            });
        }
    }

    // Deep OS (Full Disk Access unlocked): Trash, Old Downloads .dmg/.pkg, Container Caches
    if cfg.is_builtin_enabled("deep-os-fda") && full_disk_access {
        let trash_dir = home.join(".Trash");
        if trash_dir.exists() {
            specs.push(SpecTarget {
                id: "fda-macos-trash".into(),
                name: "macOS Trash (Thùng rác)".into(),
                category: ItemCategory::SystemLeftover,
                safety: SafetyTier::Safe,
                description_vi: "Các file đang nằm trong Thùng rác macOS — xả trống để thu hồi dung lượng ngay.".into(),
                description_en: "Files currently waiting in macOS Trash.".into(),
                paths: vec![trash_dir],
                proc_keywords: vec![],
                used_by_hint: "Finder Trash (~/.Trash)".into(),
                action_override: Some(CleanAction::EmptyTrash),
            });
        }

        let old_installers = scan_old_download_installers(home);
        if !old_installers.is_empty() {
            specs.push(SpecTarget {
                id: "fda-downloads-installers".into(),
                name: format!("Old Installers in Downloads ({} .dmg/.pkg)", old_installers.len()),
                category: ItemCategory::BrowserAndApp,
                safety: SafetyTier::Safe,
                description_vi: "Các file bộ cài .dmg / .pkg / .iso cũ trong ~/Downloads (chỉ xóa file bộ cài, giữ nguyên toàn bộ file khác).".into(),
                description_en: "Standalone .dmg / .pkg / .iso installer files in ~/Downloads.".into(),
                paths: old_installers,
                proc_keywords: vec![],
                used_by_hint: "Downloads Installers (.dmg/.pkg)".into(),
                action_override: None,
            });
        }

        let container_caches = fda_container_cache_paths(home);
        if !container_caches.is_empty() {
            specs.push(SpecTarget {
                id: "fda-container-caches".into(),
                name: "App Container Caches (Outlook / Teams / Telegram / Slack)".into(),
                category: ItemCategory::BrowserAndApp,
                safety: SafetyTier::Safe,
                description_vi: "Chỉ xóa thư mục Caches bên trong Sandbox Containers của Outlook, Teams, Telegram, Slack (giữ nguyên dữ liệu chat/mail).".into(),
                description_en: "Only cleans Caches inside Outlook, Teams, Telegram, and Slack containers.".into(),
                paths: container_caches,
                proc_keywords: vec!["outlook".into(), "teams".into(), "telegram".into(), "slack".into()],
                used_by_hint: "Outlook / Teams / Telegram / Slack (Caches)".into(),
                action_override: None,
            });
        }
    }

    // User custom targets
    for custom in &cfg.custom_targets {
        if !custom.enabled || custom.path.trim().is_empty() {
            continue;
        }
        let expanded = expand_tilde(&custom.path);
        specs.push(SpecTarget {
            id: format!("custom-{}", custom.id),
            name: custom.name.clone(),
            category: ItemCategory::Custom,
            safety: if custom.safe_by_default {
                SafetyTier::Safe
            } else {
                SafetyTier::Review
            },
            description_vi: format!("Mục tùy chỉnh của bạn ({})", custom.category),
            description_en: format!("User-configured custom target ({})", custom.category),
            paths: vec![expanded],
            proc_keywords: vec![custom.name.to_lowercase()],
            used_by_hint: format!("Custom: {}", custom.category),
            action_override: None,
        });
    }

    specs
}

fn scan_docker_items(procs: &[RunningProc]) -> Vec<ScanItem> {
    let Ok(out) = Command::new("docker")
        .args(["system", "df", "--format", "{{json .}}"])
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }

    let docker_procs = match_processes(procs, &["docker", "com.docker"]);
    let running_containers = Command::new("docker")
        .args(["ps", "--format", "{{.Names}} ({{.Image}})"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    let active_summary = if running_containers.is_empty() {
        "Docker Engine (không có container đang chạy)".to_string()
    } else {
        format!(
            "Docker Engine — {} container đang chạy: {}",
            running_containers.len(),
            running_containers.iter().take(3).cloned().collect::<Vec<_>>().join(", ")
        )
    };

    let docker_raw = dirs::home_dir()
        .map(|h| h.join("Library/Containers/com.docker.docker/Data/vms/0/data/Docker.raw"))
        .unwrap_or_else(|| PathBuf::from("/var/run/docker.sock"));

    let mut items = Vec::new();
    let stdout = String::from_utf8_lossy(&out.stdout);

    for line in stdout.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let kind = v.get("Type").and_then(|x| x.as_str()).unwrap_or("");
        let reclaim_raw = v.get("Reclaimable").and_then(|x| x.as_str()).unwrap_or("0B");
        let total_cnt = v.get("TotalCount").and_then(|x| x.as_str()).unwrap_or("0");
        let active_cnt = v.get("Active").and_then(|x| x.as_str()).unwrap_or("0");
        let reclaim_bytes = parse_docker_size(reclaim_raw);

        if reclaim_bytes == 0 {
            continue;
        }

        let (id, name, safety, desc_vi, desc_en, action) = match kind {
            "Build Cache" => (
                "docker-build-cache",
                format!("Docker Build Cache ({total_cnt} layers)"),
                SafetyTier::Safe,
                "Bộ đệm build Docker không còn dùng — xóa rất an toàn, không ảnh hưởng container đang chạy.",
                "Unused Docker build cache layers — completely safe to prune.",
                CleanAction::DockerBuildCachePrune,
            ),
            "Images" => (
                "docker-unused-images",
                format!("Docker Unused Images ({active_cnt}/{total_cnt} active)"),
                SafetyTier::Safe,
                "Các Docker image không gắn với container nào — có thể pull/build lại bất cứ lúc nào.",
                "Unused Docker images not referenced by any container.",
                CleanAction::DockerImagePrune,
            ),
            "Local Volumes" => (
                "docker-unused-volumes",
                format!("Docker Unused Volumes ({active_cnt}/{total_cnt} active)"),
                SafetyTier::Review,
                "Các Docker volume mồ côi không gắn container nào — kiểm tra nếu còn dữ liệu DB cũ cần giữ.",
                "Orphaned Docker volumes unattached to any container — review before pruning.",
                CleanAction::DockerVolumePrune,
            ),
            _ => continue,
        };

        items.push(ScanItem {
            id: id.into(),
            name,
            category: ItemCategory::Docker,
            safety,
            description_vi: desc_vi.into(),
            description_en: desc_en.into(),
            display_path: docker_raw.clone(),
            size_bytes: reclaim_bytes,
            file_count: total_cnt.parse().unwrap_or(0),
            last_modified: Some(Utc::now()),
            last_accessed: Some(Utc::now()),
            days_since_used: Some(0),
            used_by_summary: active_summary.clone(),
            active_processes: if kind == "Local Volumes" {
                Vec::new()
            } else {
                docker_procs.clone()
            },
            top_children: Vec::new(),
            action,
            selected: safety == SafetyTier::Safe,
            requires_admin: false,
            is_sip_restricted: false,
        });
    }

    items
}

pub fn parse_docker_size(raw: &str) -> u64 {
    // Handles strings like "3.435GB (53%)", "586MB", "16.46GB (92%)", "0B", "417.8kB"
    let token = raw.split_whitespace().next().unwrap_or("0B");
    let num_end = token
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(token.len());
    let num: f64 = token[..num_end].parse().unwrap_or(0.0);
    let unit = token[num_end..].to_lowercase();
    let mult: f64 = match unit.as_str() {
        "b" | "" => 1.0,
        "kb" | "kib" => 1_000.0,
        "mb" | "mib" => 1_000_000.0,
        "gb" | "gib" => 1_000_000_000.0,
        "tb" | "tib" => 1_000_000_000_000.0,
        _ => 1.0,
    };
    (num * mult) as u64
}

pub fn run_full_scan(cfg: &AppConfig) -> ScanReport {
    let start = std::time::Instant::now();
    let disk = get_disk_stats();
    let procs = snapshot_processes();
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));

    let specs = build_spec_targets(cfg, &home, has_full_disk_access());

    let mut items: Vec<ScanItem> = specs
        .into_par_iter()
        .filter_map(|spec| {
            let existing: Vec<PathBuf> = spec
                .paths
                .into_iter()
                .filter(|p| p.exists() && !cfg.is_path_excluded(p))
                .collect();
            if existing.is_empty() {
                return None;
            }

            let mut total = Totals::default();
            let mut children = Vec::new();
            for p in &existing {
                let (sum, entries) = measure(p);
                total = total.plus(&sum);
                children.extend(entries.into_iter().filter(|(_, t)| t.size_bytes > 0).map(|(name, t)| ChildEntry {
                    name: name.to_string_lossy().into_owned(),
                    path: p.join(&name),
                    size_bytes: t.size_bytes,
                    days_since_used: freshest_age_days(t.latest_mtime, t.latest_atime),
                }));
            }
            children.sort_by_key(|c| std::cmp::Reverse(c.size_bytes));
            children.truncate(8);

            if total.size_bytes < 1_000_000 {
                // Skip tiny < 1MB entries to keep UI focused
                return None;
            }

            let kw_refs: Vec<&str> = spec.proc_keywords.iter().map(|s| s.as_str()).collect();
            let active_procs = match_processes(&procs, &kw_refs);
            let days = freshest_age_days(total.latest_mtime, total.latest_atime);
            let display_path = existing[0].clone();

            let used_by_summary = if active_procs.is_empty() {
                spec.used_by_hint
            } else {
                let names: Vec<String> = active_procs.iter().map(|p| format!("{} (PID {})", p.name, p.pid)).collect();
                format!("{} — Đang chạy: {}", spec.used_by_hint, names.join(", "))
            };

            let (is_sip_restricted, requires_admin) = inspect_macos_flags(&existing);
            let action = spec
                .action_override
                .unwrap_or_else(|| {
                    if requires_admin {
                        CleanAction::AdminForceRemove(existing.clone())
                    } else {
                        CleanAction::RemovePaths(existing)
                    }
                });

            let auto_select = spec.safety == SafetyTier::Safe
                && !requires_admin
                && !is_sip_restricted
                && !(cfg.protect_active_processes && !active_procs.is_empty());

            Some(ScanItem {
                id: spec.id,
                name: spec.name,
                category: spec.category,
                safety: spec.safety,
                description_vi: spec.description_vi,
                description_en: spec.description_en,
                display_path,
                size_bytes: total.size_bytes,
                file_count: total.file_count,
                last_modified: to_utc(total.latest_mtime),
                last_accessed: to_utc(total.latest_atime),
                days_since_used: days,
                used_by_summary,
                active_processes: active_procs,
                top_children: children,
                action,
                selected: auto_select,
                requires_admin,
                is_sip_restricted,
            })
        })
        .collect();

    if cfg.is_builtin_enabled("docker-prune") {
        items.extend(scan_docker_items(&procs));
    }

    if let Some(snap_item) = build_apfs_snapshot_item() {
        items.push(snap_item);
    }

    items.sort_by(|a, b| b.size_bytes.cmp(&a.size_bytes));

    ScanReport {
        disk,
        items,
        scanned_at: Utc::now(),
        duration_ms: start.elapsed().as_millis() as u64,
    }
}

#[cfg(test)]
impl ScanItem {
    pub(crate) fn for_test() -> Self {
        Self {
            id: "test".into(),
            name: "test".into(),
            category: ItemCategory::Custom,
            safety: SafetyTier::Safe,
            description_vi: String::new(),
            description_en: String::new(),
            display_path: PathBuf::from("/nonexistent"),
            size_bytes: 10,
            file_count: 1,
            last_modified: None,
            last_accessed: None,
            days_since_used: None,
            used_by_summary: String::new(),
            active_processes: Vec::new(),
            top_children: Vec::new(),
            action: CleanAction::RemovePaths(Vec::new()),
            selected: false,
            requires_admin: false,
            is_sip_restricted: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_offers_messages_data_the_cleaner_blocks() {
        let home = tempfile::tempdir().unwrap();
        fs::create_dir_all(home.path().join("Library/Messages/Attachments")).unwrap();
        fs::create_dir_all(home.path().join(".Trash")).unwrap();

        let specs = build_spec_targets(&AppConfig::default(), home.path(), true);

        assert!(specs.iter().any(|s| s.id == "fda-macos-trash"), "FDA targets were built");
        let messages = home.path().join("Library/Messages");
        assert!(specs.iter().all(|s| s.paths.iter().all(|p| !p.starts_with(&messages))));
    }

    #[test]
    fn parses_docker_sizes() {
        assert_eq!(parse_docker_size("3.435GB (53%)"), 3_435_000_000);
        assert_eq!(parse_docker_size("16.46GB (92%)"), 16_460_000_000);
        assert_eq!(parse_docker_size("586MB"), 586_000_000);
        assert_eq!(parse_docker_size("0B"), 0);
    }

    #[test]
    fn disk_stats_nonzero() {
        let stats = get_disk_stats();
        assert!(stats.total_bytes > 0);
    }
}
