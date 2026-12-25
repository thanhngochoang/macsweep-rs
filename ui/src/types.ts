// Mirrors the Rust types sent by src/controller.rs.

export type Safety = "Safe" | "Review" | "Caution";
export type Verdict = "JunkSafeDelete" | "ReviewNeeded" | "KeepInUse";
export type DeleteMode = "MoveToTrash" | "PermanentDelete";
export type Backend = "OnDeviceMl" | "LocalHttpApi" | "ClaudeCodeCli" | "AgyCli";
export type Category =
  | "DevCache" | "Docker" | "VirtualMachine" | "IdeAndEditor" | "AiModels"
  | "BrowserAndApp" | "ProjectBuild" | "SystemLeftover" | "Custom";
export type MaintenanceTask =
  | "ThinApfsSnapshots" | "ResetQuickLookCache" | "FlushFontCache"
  | "FlushDnsCache" | "RebuildSpotlightIndex" | "PruneUnavailableSimulators";

export interface Disk { total_bytes: number; available_bytes: number; used_bytes: number }

/** A unit variant is a string, any other one an object with the variant's name as key. */
export type CleanAction = string | Record<string, unknown>;

export interface ScanItem {
  id: string;
  name: string;
  category: Category;
  safety: Safety;
  description_vi: string;
  description_en: string;
  display_path: string;
  size_bytes: number;
  file_count: number;
  days_since_used: number | null;
  used_by_summary: string;
  active_processes: { pid: number; name: string; detail: string }[];
  top_children: { name: string; path: string; size_bytes: number; days_since_used: number | null }[];
  action: CleanAction;
  selected: boolean;
  requires_admin: boolean;
  is_sip_restricted: boolean;
}

export interface Report { disk: Disk; items: ScanItem[]; scanned_at: string; duration_ms: number }

export interface Analysis {
  item_id: string;
  verdict: Verdict;
  confidence_pct: number;
  engine_used: string;
  where_used: string;
  last_used_note: string;
  reason: string;
  recommended_action: string;
  latency_ms: number;
}

export interface Related {
  kind: string;
  path: string;
  size_bytes: number;
  requires_admin: boolean;
  is_launch_plist: boolean;
  selected: boolean;
}

export interface InstalledApp {
  id: string;
  name: string;
  bundle_id: string;
  version: string;
  app_path: string;
  app_size_bytes: number;
  last_used_days: number | null;
  running_pids: number[];
  related: Related[];
  is_self: boolean;
  requires_admin: boolean;
}

export interface HistoryRecord {
  timestamp: string;
  reclaimed_bytes: number;
  succeeded: number;
  failed: number;
  delete_mode: DeleteMode;
  details: { id: string; name: string; estimated_bytes: number; success: boolean; message: string }[];
}

export interface Queue {
  running: { title: string; done: number; total: number; current: string | null; stopping: boolean } | null;
  pending: { id: number; title: string }[];
  /** `item:<id>`, `app:<id>` and `path:<path>` of everything waiting or running. */
  keys: string[];
}

export interface Status {
  scanning: boolean;
  apps_loading: boolean;
  lens_scanning: boolean;
  /** The scan only reads what changed, which takes seconds. */
  lens_updating: boolean;
  /** Unix ms. */
  lens_measured_at: number | null;
  /** 0 until the disk is measured. Goes up when folder sizes change. */
  lens_version: number;
  ai_busy: string[];
  maintenance_busy: MaintenanceTask | null;
  maintenance_output: { success: boolean; message: string } | null;
  full_disk_access: boolean;
  apfs_snapshots: string[];
  launch_agent: boolean;
  feedback_count: number;
  version: string;
  /** A newer version on GitHub. */
  update: string | null;
}

export interface Config {
  theme: "Dark" | "Light";
  language: "Vietnamese" | "English";
  delete_mode: DeleteMode;
  confirm_before_delete: boolean;
  protect_active_processes: boolean;
  auto_scan_on_startup: boolean;
  check_updates_on_startup: boolean;
  stale_days_threshold: number;
  reminder_interval_days: number;
  notify_threshold_gb: number;
  project_scan_roots: string[];
  excluded_paths: string[];
  builtin_target_enabled: Record<string, boolean>;
  custom_targets: {
    id: string; name: string; path: string; category: string; safe_by_default: boolean; enabled: boolean;
  }[];
  ai: {
    backend: Backend;
    junk_confidence_threshold: number;
    enable_online_learning: boolean;
    claude_cli_path: string;
    claude_model: string;
    agy_cli_path: string;
    agy_model: string;
    api_base_url: string;
    api_model: string;
    api_key: string;
    [other: string]: unknown;
  };
}

export interface BuiltinTarget { id: string; name: string; category: Category; safety: Safety; path_hint: string }

export interface Snapshot {
  config: Config;
  disk: Disk;
  report: Report | null;
  history: HistoryRecord[];
  queue: Queue;
  apps: InstalledApp[];
  analyses: Record<string, Analysis>;
  status: Status;
}

/** `file_count` counts everything inside a folder; it is null for a file. */
export interface LensEntry { name: string; size_bytes: number; kind: "folder" | "file"; file_count: number | null }
export interface LensFolder {
  path: string;
  size_bytes: number;
  file_count: number;
  unreadable: boolean;
  entries: LensEntry[];
  not_measured_bytes: number;
}
export interface BlockedEntry { name: string; reason: string }
export interface LensProgress { read_bytes: number; used_bytes: number; fraction: number }
export interface Explanation { text: string; engine: string }
export interface AdhocResult { path: string; size_bytes: number; analysis: Analysis }
