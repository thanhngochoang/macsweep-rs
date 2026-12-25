// Sample data for `npm run dev`. Never part of the app itself.
import type { Backend } from "./api";
import type { BuiltinTarget, Config, InstalledApp, LensFolder, ScanItem, Snapshot } from "./types";

const GB = 1e9;
const handlers: Record<string, ((payload: never) => void)[]> = {};
const emit = (event: string, payload: unknown) => handlers[event]?.forEach((h) => h(payload as never));

const item = (id: string, name: string, gb: number, over: Partial<ScanItem> = {}): ScanItem => ({
  id, name, category: "DevCache", safety: "Safe",
  description_vi: "Gói đã tải về. Công cụ tự tải lại khi cần.", description_en: "Downloaded packages. The tool fetches them again when needed.",
  display_path: `/Users/me/Library/Caches/${id}`, size_bytes: gb * GB, file_count: 48213, days_since_used: 21,
  used_by_summary: "npm, các dự án Node", active_processes: [], action: { RemovePaths: [] }, selected: true,
  top_children: [
    { name: "_cacache", path: "/a", size_bytes: gb * 0.7 * GB, days_since_used: 21 },
    { name: "_logs", path: "/b", size_bytes: gb * 0.1 * GB, days_since_used: 21 },
  ],
  requires_admin: false, is_sip_restricted: false, ...over,
});

const items: ScanItem[] = [
  item("npm", "npm cache", 6.2),
  item("gradle", "Gradle caches", 11.4, { days_since_used: 3 }),
  item("rust", "Rust target/ (photo-booking)", 8.9, { category: "ProjectBuild", days_since_used: 64 }),
  item("brew", "Homebrew downloads", 1.3, { action: "HomebrewCleanup" }),
  item("docker", "Docker build cache", 14.7, { category: "Docker", safety: "Review", selected: false }),
  item("avd", "Android Emulator Pixel 8", 9.8, { category: "VirtualMachine", safety: "Review", selected: false,
    active_processes: [{ pid: 4312, name: "qemu-system-aarch64", detail: "" }], days_since_used: 0 }),
  item("models", "Ollama models", 22.1, { category: "AiModels", safety: "Review", selected: false, days_since_used: 120 }),
  item("aerials", "Hình nền động macOS", 5.4, { category: "SystemLeftover", safety: "Caution", selected: false,
    requires_admin: true, action: { AdminForceRemove: [] } }),
  item("assets", "Apple Intelligence models", 7.2, { category: "SystemLeftover", safety: "Caution", selected: false,
    is_sip_restricted: true, action: { SipManaged: {} } }),
];

const app = (name: string, gb: number, days: number, over: Partial<InstalledApp> = {}): InstalledApp => ({
  id: name, name, bundle_id: `com.example.${name.replace(/ /g, "").toLowerCase()}`, version: "4.2.1",
  app_path: `/Applications/${name}.app`, app_size_bytes: gb * GB, last_used_days: days, running_pids: [],
  related: ["Caches", "Application Support", "LaunchAgent"].map((kind, i) => ({
    kind, path: `/Users/me/Library/${kind}/com.example.${name}`, size_bytes: (gb * GB) / (i + 2),
    requires_admin: false, is_launch_plist: i === 2, selected: true,
  })),
  is_self: false, requires_admin: false, ...over,
});

const config: Config = {
  theme: location.hash === "#light" ? "Light" : "Dark", language: "Vietnamese", delete_mode: "MoveToTrash",
  confirm_before_delete: true, protect_active_processes: true, auto_scan_on_startup: true, check_updates_on_startup: true, stale_days_threshold: 14,
  reminder_interval_days: 7, notify_threshold_gb: 10, project_scan_roots: ["~/Projects"],
  excluded_paths: ["~/.ssh", "~/.gradle/jdks"], builtin_target_enabled: {}, custom_targets: [],
  ai: {
    backend: "OnDeviceMl", junk_confidence_threshold: 0.7, enable_online_learning: true, claude_cli_path: "/usr/local/bin/claude",
    claude_model: "", agy_cli_path: "", agy_model: "", api_base_url: "http://localhost:11434/v1", api_model: "llama3", api_key: "",
  },
};
const disk = { total_bytes: 494 * GB, used_bytes: 431 * GB, available_bytes: 63 * GB };
const state: Snapshot = {
  config, disk,
  report: { disk, items, scanned_at: new Date().toISOString(), duration_ms: 4000 },
  history: [
    { timestamp: new Date(Date.now() - 9 * 864e5).toISOString(), reclaimed_bytes: 18.2 * GB, succeeded: 1, failed: 1, delete_mode: "MoveToTrash",
      details: [
        { id: "a", name: "npm cache", estimated_bytes: 6 * GB, success: true, message: "Đã đưa vào Thùng rác" },
        { id: "b", name: "Docker", estimated_bytes: 3 * GB, success: false, message: "Docker daemon is not running" },
      ] },
  ],
  queue: { running: null, pending: [], keys: [] },
  apps: [app("Xcode", 12.4, 2, { running_pids: [22] }), app("Android Studio", 3.1, 40), app("Figma", 0.6, 0), app("MacSweep AI", 0.02, 0, { is_self: true })],
  analyses: Object.fromEntries(items.map((i) => [i.id, {
    item_id: i.id, verdict: i.active_processes.length ? "KeepInUse" : i.safety === "Safe" ? "JunkSafeDelete" : "ReviewNeeded",
    confidence_pct: 91, engine_used: "On-Device INT8 ML", where_used: "", last_used_note: "",
    reason: "Nằm trong thư mục cache, không có tiến trình nào đang mở.", recommended_action: "Có thể dọn, công cụ sẽ tải lại khi cần.", latency_ms: 0,
  }])),
  status: {
    scanning: false, apps_loading: false, lens_scanning: false, lens_updating: false, lens_measured_at: null, lens_version: 0, ai_busy: [], maintenance_busy: null,
    maintenance_output: null, full_disk_access: false, apfs_snapshots: [], launch_agent: false, feedback_count: 4, version: "0.8.3", update: "0.9.0",
  },
};
const status = (patch: Partial<Snapshot["status"]>) => emit("status", Object.assign(state.status, patch));

const folder = (names: string[]): LensFolder => {
  const size = (disk.used_bytes * 0.9) / 3 ** names.length;
  const list = names.length === 0
    ? ["Users", "Applications", "Library", "private", "opt", "System"]
    : names.length === 1 && names[0] === "Users" ? ["me", "Shared"]
    : ["Documents", "Library", "Downloads", "node_modules", "Một thư mục có tên rất dài để thử cắt chữ", ".cargo"];
  return {
    path: `/${names.join("/")}`, size_bytes: size + (names.length ? 0 : 43 * GB), file_count: 12345, unreadable: names.includes("private"),
    not_measured_bytes: names.length ? 0 : 43 * GB,
    entries: names.includes("private") || names.length > 6 ? [] : [
      ...list.map((name, i) => ({ name, kind: "folder" as const, file_count: 48210 >> i, size_bytes: size / 2 ** (i + 1) })),
      ...Array.from({ length: names.includes("node_modules") ? 5000 : 3 }, (_, i) => ({ name: `file-${i}.bin`, kind: "file" as const, file_count: null, size_bytes: size / 200 / (i + 1) })),
    ],
  };
};

const deleted = new Set<string>();
let scanStart = 0;
const commands: Record<string, (args: never) => unknown> = {
  snapshot: () => structuredClone(state),
  builtin_targets: (): BuiltinTarget[] => items.map((i) => ({ id: i.id, name: i.name, category: i.category, safety: i.safety, path_hint: i.display_path })),
  lens_scan: ({ fromScratch: from_scratch }: { fromScratch: boolean }) => {
    scanStart = Date.now();
    status({ lens_scanning: true, lens_updating: state.status.lens_version > 0 && !from_scratch });
    setTimeout(() => status({ lens_scanning: false, lens_updating: false, lens_measured_at: Date.now(), lens_version: state.status.lens_version + 1 }), 2500);
  },
  lens_progress: () => ({ read_bytes: 86 * GB * Math.floor((Date.now() - scanStart) / 500), used_bytes: disk.used_bytes, fraction: (Date.now() - scanStart) / 2600 }),
  lens_open: ({ names }: { names: string[] }) => {
    const f = folder(names);
    return { ...f, entries: f.entries.filter((e) => !deleted.has(e.name)) };
  },
  lens_explain: ({ names }: { names: string[] }) => ({
    text: `${names[names.length - 1]} chứa dữ liệu tạm do công cụ lập trình tạo ra. Xóa đi thì công cụ sẽ tải lại ở lần chạy sau, nên lần đó chậm hơn.`,
    engine: "Claude CLI (haiku)",
  }),
  lens_check_delete: ({ names }: { names: string[] }) => names.filter((n) => n === "Library").map((name) => ({ name, reason: "macOS hoặc tài khoản của bạn cần mục này" })),
  lens_delete: ({ names }: { names: string[] }) => { names.forEach((n) => deleted.add(n)); status({ lens_version: state.status.lens_version + 1 }); },
  clean: ({ ids }: { ids: string[] }) => emit("queue", {
    running: { title: `Dọn ${ids.length} mục`, done: 1, total: ids.length, current: "Gradle caches", stopping: false },
    pending: [{ id: 2, title: "Gỡ Figma" }], keys: ids.map((i) => `item:${i}`),
  }),
  stop_queue: () => { emit("queue", { running: null, pending: [], keys: [] }); emit("toast", { message: "Đã dọn 2 mục, thu hồi 17.6 GB", is_error: false }); },
  check_update: () => state.status.update,
  pick_folder: () => "/Users/me/Projects",
  inspect_path: ({ path }: { path: string }) => ({ path, size_bytes: 2 * GB, analysis: state.analyses.npm }),
  test_backend: () => { throw "Không kết nối được http://localhost:11434"; },
};

export const mockBackend: Backend = {
  call: async (command, args) => structuredClone(commands[command]?.(args as never) ?? null) as never,
  on: async (event, handler) => { (handlers[event] ??= []).push(handler); },
};
