//! App state and background work behind the web UI.
//!
//! The UI sends commands and gets state back as events, one per part of the state (`emit`). It
//! refers to scan items and apps by ID only: what may be deleted always comes from our own scan.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde::Serialize;
use serde_json::{json, Value};
use tokio::runtime::Handle;

use crate::ai::ondevice_ml::MlFeedbackStore;
use crate::ai::{
    analyze_item, explain_item, inspect_adhoc_path, test_api_connection, test_cli_binary, AiAnalysis, AskedItem, Explanation,
};
use crate::clean_queue::{BrowsedEntry, CleanQueue, CleanTask};
use crate::cleaner::{browse_block_reason, is_private_path, append_history, load_history, CleanItemResult, CleanRunRecord};
use crate::clutter::{self, find_clutter};
use crate::config::{expand_tilde, AiBackend, AppConfig, DeleteMode, Language};
use crate::deep_os::{
    has_full_disk_access, list_apfs_local_snapshots, run_os_maintenance, OsMaintenanceTask,
};
use crate::disk_usage::{
    data_volume_root, list_files, scan_disk_usage, stepped_progress, DiskUsageReport, ScanProgress,
};
use crate::format::format_bytes;
use crate::fs_changes::{checkpoint, Checkpoint, Watcher};
use crate::lens_cache;
use crate::scanner::{get_disk_stats, run_full_scan, CleanAction, DiskStats, ScanItem, ScanReport};
use crate::scheduler::{install_launch_agent, is_launch_agent_installed, uninstall_launch_agent};
use crate::updates::{find_update, VERSION};
use crate::uninstaller::{
    reset_app_tcc_permissions, scan_installed_apps, InstalledApp, UninstallOptions,
};

pub type Emit = Box<dyn Fn(&str, Value) + Send + Sync>;

#[derive(Debug, Clone, Default, Serialize)]
struct Status {
    scanning: bool,
    apps_loading: bool,
    lens_scanning: bool,
    /// The scan only reads what changed, which takes seconds.
    lens_updating: bool,
    /// Unix ms.
    lens_measured_at: Option<i64>,
    /// 0 until the disk is measured. Goes up when folder sizes change, so the UI reloads them.
    lens_version: u64,
    ai_busy: HashSet<String>,
    maintenance_busy: Option<OsMaintenanceTask>,
    maintenance_output: Option<MaintenanceOutput>,
    full_disk_access: bool,
    apfs_snapshots: Vec<String>,
    launch_agent: bool,
    feedback_count: u64,
    version: &'static str,
    /// A newer version on GitHub.
    update: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct MaintenanceOutput {
    success: bool,
    message: String,
}

#[derive(Default)]
struct State {
    config: AppConfig,
    feedback: MlFeedbackStore,
    report: Option<ScanReport>,
    history: Vec<CleanRunRecord>,
    queue: CleanQueue,
    apps: Vec<InstalledApp>,
    analyses: HashMap<String, AiAnalysis>,
    status: Status,
    /// Something was deleted since the last scan started / the last app list refresh.
    disk_changed: bool,
    apps_changed: bool,
    lens: Option<Arc<DiskUsageReport>>,
    lens_progress: Option<Arc<ScanProgress>>,
    lens_disk: Option<DiskStats>,
    /// Collects changes since `lens` was measured. Missing if macOS keeps no log for the disk, and
    /// while a scan uses it.
    lens_watcher: Option<Watcher>,
    /// The point in the log that `lens` reflects.
    lens_checkpoint: Option<Checkpoint>,
    /// Used space the last scan could not attribute to a folder.
    lens_not_measured: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum LensKind {
    Folder,
    File,
}

#[derive(Debug, Serialize)]
pub struct LensEntry {
    name: String,
    size_bytes: u64,
    kind: LensKind,
    /// Files anywhere inside a folder. `None` for a file.
    file_count: Option<u64>,
}

/// One folder of Space Lens, with everything directly inside it, largest first.
#[derive(Debug, Serialize)]
pub struct LensFolder {
    path: PathBuf,
    size_bytes: u64,
    file_count: u64,
    unreadable: bool,
    entries: Vec<LensEntry>,
    /// Top level only: used space the scan cannot attribute to a readable folder.
    not_measured_bytes: u64,
}

#[derive(Debug, Serialize)]
pub struct BlockedEntry {
    name: String,
    reason: &'static str,
}

#[derive(Debug, Serialize)]
pub struct LensProgress {
    read_bytes: u64,
    used_bytes: u64,
    fraction: f32,
}

#[derive(Debug, Serialize)]
pub struct AdhocResult {
    path: PathBuf,
    size_bytes: u64,
    analysis: AiAnalysis,
}

pub struct Controller {
    state: Mutex<State>,
    rt: Handle,
    emit: Emit,
}

impl Controller {
    pub fn new(rt: Handle, emit: Emit) -> Arc<Self> {
        let feedback = MlFeedbackStore::load();
        let status = Status {
            launch_agent: is_launch_agent_installed(),
            feedback_count: feedback.total_feedback_events,
            version: VERSION,
            ..Default::default()
        };
        let state = State { config: AppConfig::load(), history: load_history(), feedback, status, ..Default::default() };
        Arc::new(Self { state: Mutex::new(state), rt, emit })
    }

    /// First work after launch.
    pub fn start(self: &Arc<Self>) {
        self.refresh_os_status();
        self.restore_lens();
        if self.lock().config.auto_scan_on_startup {
            self.start_scan();
        }
        if self.lock().config.check_updates_on_startup {
            let this = self.clone();
            self.rt.spawn(async move {
                // Being offline is normal, so this one fails silently.
                if let Err(e) = this.check_update().await {
                    tracing::info!("update check: {e}");
                }
            });
        }
    }

    /// Looks for a newer release and returns its version.
    pub async fn check_update(&self) -> Result<Option<String>, String> {
        let update = find_update().await.map_err(|e| format!("{e:#}"))?;
        let mut st = self.lock();
        st.status.update = update.clone();
        self.send_status(&st);
        Ok(update)
    }

    /// Asks running work to stop. Dropping the runtime waits for it, so without this quitting
    /// would hang until a whole cleanup or disk scan is done.
    pub fn shutdown(&self) {
        let mut st = self.lock();
        st.queue.stop_all();
        if let Some(progress) = &st.lens_progress {
            progress.cancelled.store(true, Ordering::Relaxed);
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn spawn_blocking(self: &Arc<Self>, work: impl FnOnce(Arc<Self>) + Send + 'static) {
        let this = self.clone();
        self.rt.spawn_blocking(move || work(this));
    }

    // ---- State sent to the UI ----

    /// Everything the UI needs when it loads; later changes arrive as events of the same names.
    pub fn snapshot(&self) -> Value {
        let st = self.lock();
        json!({
            "config": st.config,
            "disk": get_disk_stats(),
            "report": st.report,
            "history": st.history,
            "queue": queue_json(&st),
            "apps": st.apps,
            "analyses": st.analyses,
            "status": st.status,
        })
    }

    fn send_status(&self, st: &State) {
        (self.emit)("status", json!(st.status));
    }

    fn send_report(&self, st: &State) {
        (self.emit)("report", json!(st.report));
    }

    fn send_queue(&self, st: &State) {
        (self.emit)("queue", queue_json(st));
    }

    fn toast(&self, message: impl Into<String>, is_error: bool) {
        (self.emit)("toast", json!({ "message": message.into(), "is_error": is_error }));
    }

    fn is_vi(&self) -> bool {
        self.lock().config.language == Language::Vietnamese
    }

    // ---- Settings ----

    pub fn set_config(&self, config: AppConfig) -> Result<(), String> {
        config.save().map_err(|e| format!("{e:#}"))?;
        self.lock().config = config;
        Ok(())
    }

    pub fn set_launch_agent(&self, enabled: bool) {
        let days = self.lock().config.reminder_interval_days;
        let result = if enabled { install_launch_agent(days) } else { uninstall_launch_agent() };
        let mut st = self.lock();
        st.status.launch_agent = is_launch_agent_installed();
        self.send_status(&st);
        drop(st);
        match result {
            Ok(msg) => self.toast(msg, false),
            Err(e) => self.toast(format!("{e:#}"), true),
        }
    }

    pub async fn test_backend(&self, backend: AiBackend) -> Result<String, String> {
        let ai = self.lock().config.ai.clone();
        match backend {
            AiBackend::OnDeviceMl => return Ok("On-Device ML".into()),
            AiBackend::LocalHttpApi => test_api_connection(&ai.api_base_url, &ai.api_key).await,
            AiBackend::ClaudeCodeCli => test_cli_binary(&ai.claude_cli_path, "Claude CLI").await,
            AiBackend::AgyCli => test_cli_binary(&ai.agy_cli_path, "AGY CLI").await,
        }
        .map_err(|e| format!("{e:#}"))
    }

    // ---- Scan ----

    pub fn start_scan(self: &Arc<Self>) {
        let mut st = self.lock();
        if st.status.scanning {
            return;
        }
        st.status.scanning = true;
        st.disk_changed = false;
        self.send_status(&st);
        let cfg = st.config.clone();
        drop(st);
        self.spawn_blocking(move |this| {
            let mut report = run_full_scan(&cfg);
            this.add_clutter(&mut report);
            this.on_scan_done(report);
        });
    }

    /// Adds the project build folders found in the measured disk, if there is one. Touches the disk.
    fn add_clutter(&self, report: &mut ScanReport) {
        let st = self.lock();
        let (lens, cfg) = (st.lens.clone(), st.config.clone());
        drop(st);
        let (Some(lens), Some(home)) = (lens, dirs::home_dir()) else { return };
        report.items.retain(|i| !i.id.starts_with(clutter::ID_PREFIX));
        let known: Vec<PathBuf> = report.items.iter().flat_map(|i| removed_paths(&i.action)).cloned().collect();
        report.items.extend(find_clutter(&lens, &home, &known, &cfg));
        report.items.sort_by_key(|i| std::cmp::Reverse(i.size_bytes));
    }

    /// The disk was measured after the last scan, so its items can now include whole projects.
    fn refresh_clutter(self: &Arc<Self>) {
        let st = self.lock();
        // A running scan adds them itself.
        let report = st.report.clone().filter(|_| !st.status.scanning && st.queue.is_idle());
        drop(st);
        let Some(mut report) = report else { return };
        let scanned_at = report.scanned_at;
        self.add_clutter(&mut report);
        let mut st = self.lock();
        let unchanged = st.report.as_ref().is_some_and(|r| r.scanned_at == scanned_at);
        if !unchanged || st.status.scanning || !st.queue.is_idle() {
            return;
        }
        let found = report.items.iter().filter(|i| i.id.starts_with(clutter::ID_PREFIX)).cloned().collect();
        st.report = Some(report);
        self.send_report(&st);
        let auto_analyze = st.config.ai.backend == AiBackend::OnDeviceMl;
        drop(st);
        if auto_analyze {
            self.analyze(found);
        }
    }

    fn on_scan_done(self: &Arc<Self>, report: ScanReport) {
        let mut st = self.lock();
        st.status.scanning = false;
        let items = report.items.clone();
        st.report = Some(report);
        self.send_report(&st);
        self.send_status(&st);
        // The on-device model is instant and offline, so every item is scored right away.
        let auto_analyze = st.config.ai.backend == AiBackend::OnDeviceMl;
        // Items were deleted while this scan was running, so its results are outdated.
        let outdated = st.disk_changed && st.queue.is_idle();
        drop(st);
        if auto_analyze {
            self.analyze(items);
        }
        if outdated {
            self.start_scan();
        }
    }

    // ---- Deleting: everything goes through the queue ----

    /// `delete_mode` is the mode the user saw when confirming.
    pub fn clean(self: &Arc<Self>, ids: &[String], delete_mode: DeleteMode) {
        let items = self.lock().items(ids);
        let items: Vec<ScanItem> = items
            .into_iter()
            .filter(|i| !matches!(i.action, CleanAction::AdminForceRemove(_) | CleanAction::SipManaged { .. }))
            .collect();
        if !items.is_empty() {
            self.enqueue(CleanTask::Clean(items), delete_mode);
        }
    }

    pub fn force_clean(self: &Arc<Self>, id: &str, kill_processes: bool) {
        let Some(item) = self.lock().items(&[id.to_owned()]).pop() else { return };
        if item.can_force_delete() {
            let task = CleanTask::ForceClean { item: Box::new(item), kill_processes };
            self.enqueue(task, DeleteMode::PermanentDelete);
        }
    }

    /// Removes the app and those of its related files listed in `related`.
    pub fn uninstall(
        self: &Arc<Self>,
        app_id: &str,
        related: &HashSet<PathBuf>,
        reset_permissions: bool,
        unload_launch_items: bool,
        delete_mode: DeleteMode,
    ) {
        let Some(mut app) = self.lock().apps.iter().find(|a| a.id == app_id).cloned() else { return };
        if app.is_self {
            return;
        }
        for entry in &mut app.related {
            entry.selected = related.contains(&entry.path);
        }
        let opts = UninstallOptions {
            remove_app_bundle: true,
            reset_tcc_permissions: reset_permissions,
            unload_launch_items,
            quit_running_app: true,
            delete_mode,
        };
        self.enqueue(CleanTask::Uninstall { app: Box::new(app), opts }, delete_mode);
    }

    pub fn cancel_task(&self, id: u64) {
        let mut st = self.lock();
        st.queue.cancel(id);
        self.send_queue(&st);
    }

    pub fn stop_queue(&self) {
        let mut st = self.lock();
        st.queue.stop_all();
        self.send_queue(&st);
    }

    fn enqueue(self: &Arc<Self>, task: CleanTask, delete_mode: DeleteMode) {
        self.lock().queue.push(task, delete_mode);
        self.run_next_task();
    }

    fn run_next_task(self: &Arc<Self>) {
        let mut st = self.lock();
        let next = st.queue.start_next();
        self.send_queue(&st);
        let Some((queued, stop)) = next else { return };
        // Exclusions and protections added while the task was waiting apply to it.
        let mut cfg = st.config.clone();
        cfg.delete_mode = queued.delete_mode;
        drop(st);
        self.spawn_blocking(move |this| {
            let record = queued.task.run(&cfg, &stop, |res| this.on_item_done(res));
            if !record.details.is_empty() {
                let _ = append_history(&record);
            }
            this.on_task_done(record);
        });
    }

    fn on_item_done(&self, res: &CleanItemResult) {
        let mut st = self.lock();
        st.queue.item_finished();
        let task = st.queue.running().map(|r| r.queued.task.clone());
        if let (true, Some(CleanTask::DeleteBrowsed(entries))) = (res.success, task.as_deref()) {
            let entry = entries.iter().find(|e| e.path.to_string_lossy() == res.id);
            if let (Some(entry), Some(lens)) = (entry, st.lens.as_mut()) {
                Arc::make_mut(lens).remove(&entry.names, entry.size_bytes);
                st.status.lens_version += 1;
                self.send_status(&st);
            }
        }
        if let (true, Some(CleanTask::Clean(items))) = (res.success, task.as_deref()) {
            let paths = items.iter().filter(|i| i.id == res.id).flat_map(|i| removed_paths(&i.action));
            if let Some(lens) = st.lens.as_mut().map(Arc::make_mut) {
                // `|` so that every folder is removed.
                if paths.fold(false, |changed, p| changed | lens.remove_folder(p)) {
                    st.status.lens_version += 1;
                    self.send_status(&st);
                }
            }
        }
        if let Some(report) = st.report.as_mut().filter(|_| res.success) {
            report.items.retain(|i| i.id != res.id);
        }
        self.send_report(&st);
        self.send_queue(&st);
    }

    fn on_task_done(self: &Arc<Self>, rec: CleanRunRecord) {
        let vi = self.is_vi();
        let mut st = self.lock();
        let task = st.queue.finish();
        let is_uninstall = task.as_ref().is_some_and(|t| t.is_uninstall());
        // Space is not free until the Trash is emptied.
        let to_trash = matches!(task.as_deref(), Some(CleanTask::DeleteBrowsed(_)))
            && rec.delete_mode == DeleteMode::MoveToTrash;
        if !rec.details.is_empty() {
            let (ok, failed) = (rec.succeeded, rec.failed);
            let freed = format_bytes(rec.reclaimed_bytes);
            let msg = match (is_uninstall, vi) {
                _ if to_trash && vi => format!("Đã đưa {ok} mục vào Thùng rác ({freed})"),
                _ if to_trash => format!("Moved {ok} items to the Trash ({freed})"),
                (false, true) => format!("Đã dọn {ok} mục, thu hồi {freed}"),
                (false, false) => format!("Cleaned {ok} items, reclaimed {freed}"),
                (true, true) => format!("Đã gỡ xong, thu hồi {freed}"),
                (true, false) => format!("Uninstalled, reclaimed {freed}"),
            };
            let msg = match (failed, vi) {
                (0, _) => msg,
                (_, true) => format!("{msg}. {failed} mục lỗi, xem ở Lịch sử."),
                (_, false) => format!("{msg}. {failed} failed, see History."),
            };
            self.toast(msg, failed > 0);
            st.history.insert(0, rec);
            (self.emit)("history", json!(st.history));
            if is_uninstall {
                st.apps_changed = true;
                st.apps.retain(|a| a.app_path.exists());
                (self.emit)("apps", json!(st.apps));
            } else {
                st.disk_changed = true;
            }
        }
        drop(st);

        self.run_next_task();
        // Rescan once the queue is empty instead of after every task.
        let mut st = self.lock();
        if st.queue.is_idle() {
            let rescan_disk = st.disk_changed && !st.status.scanning;
            let rescan_apps = std::mem::take(&mut st.apps_changed);
            drop(st);
            if rescan_disk {
                self.start_scan();
            }
            if rescan_apps {
                self.load_apps();
            }
        }
    }

    // ---- Apps ----

    pub fn load_apps(self: &Arc<Self>) {
        let mut st = self.lock();
        if st.status.apps_loading {
            return;
        }
        st.status.apps_loading = true;
        self.send_status(&st);
        drop(st);
        self.spawn_blocking(|this| {
            let mut apps = scan_installed_apps();
            let mut st = this.lock();
            apps.retain(|a| a.app_path.exists());
            st.apps = apps;
            st.status.apps_loading = false;
            (this.emit)("apps", json!(st.apps));
            this.send_status(&st);
        });
    }

    pub fn reset_app_permissions(self: &Arc<Self>, app_id: &str) {
        let Some(bundle_id) = self.lock().apps.iter().find(|a| a.id == app_id).map(|a| a.bundle_id.clone()) else {
            return;
        };
        self.spawn_blocking(move |this| match reset_app_tcc_permissions(&bundle_id) {
            Ok(msg) => this.toast(msg, false),
            Err(e) => this.toast(format!("{e:#}"), true),
        });
    }

    // ---- AI classifier ----

    pub fn analyze_ids(self: &Arc<Self>, ids: &[String]) {
        let items = self.lock().items(ids);
        self.analyze(items);
    }

    fn analyze(self: &Arc<Self>, items: Vec<ScanItem>) {
        if items.is_empty() {
            return;
        }
        let mut st = self.lock();
        st.status.ai_busy.extend(items.iter().map(|i| i.id.clone()));
        self.send_status(&st);
        let cfg = st.config.clone();
        drop(st);
        let this = self.clone();
        self.rt.spawn(async move {
            for item in items {
                let analysis = analyze_item(&item, &cfg).await;
                let mut st = this.lock();
                st.status.ai_busy.remove(&analysis.item_id);
                (this.emit)("analysis", json!(analysis));
                st.analyses.insert(analysis.item_id.clone(), analysis);
                this.send_status(&st);
            }
        });
    }

    pub async fn inspect_path(&self, raw_path: &str) -> Result<AdhocResult, String> {
        let cfg = self.lock().config.clone();
        let path = expand_tilde(raw_path.trim());
        let item = tokio::task::spawn_blocking(move || inspect_adhoc_path(&path))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| format!("{e:#}"))?;
        let analysis = analyze_item(&item, &cfg).await;
        Ok(AdhocResult { path: item.display_path, size_bytes: item.size_bytes, analysis })
    }

    pub fn teach(self: &Arc<Self>, item_id: &str, is_junk: bool) {
        let mut st = self.lock();
        st.feedback.record_feedback(item_id, is_junk);
        let _ = st.feedback.save();
        st.status.feedback_count = st.feedback.total_feedback_events;
        self.send_status(&st);
        drop(st);
        self.analyze_ids(&[item_id.to_owned()]);
    }

    pub fn reset_feedback(&self) {
        let mut st = self.lock();
        st.feedback = MlFeedbackStore::default();
        let _ = st.feedback.save();
        st.status.feedback_count = 0;
        self.send_status(&st);
    }

    // ---- macOS maintenance ----

    pub fn refresh_os_status(self: &Arc<Self>) {
        self.spawn_blocking(|this| {
            let access = has_full_disk_access();
            let snapshots = list_apfs_local_snapshots();
            let mut st = this.lock();
            st.status.full_disk_access = access;
            st.status.apfs_snapshots = snapshots;
            this.send_status(&st);
        });
    }

    pub fn run_maintenance(self: &Arc<Self>, task: OsMaintenanceTask) {
        let mut st = self.lock();
        if st.status.maintenance_busy.is_some() {
            return;
        }
        st.status.maintenance_busy = Some(task);
        st.status.maintenance_output = None;
        self.send_status(&st);
        drop(st);
        self.spawn_blocking(move |this| {
            let res = run_os_maintenance(task);
            let mut st = this.lock();
            st.status.maintenance_busy = None;
            st.status.maintenance_output = Some(MaintenanceOutput { success: res.success, message: res.message });
            this.send_status(&st);
            drop(st);
            this.refresh_os_status();
        });
    }

    // ---- Space Lens ----

    /// Shows the tree of the last session, then brings it up to date.
    fn restore_lens(self: &Arc<Self>) {
        self.spawn_blocking(|this| {
            let Some(saved) = lens_cache::cache_path().and_then(|p| lens_cache::load(&p)) else { return };
            let root = data_volume_root();
            if saved.report.root_path != root {
                return;
            }
            let watcher = device_of(&root).and_then(|device| Watcher::start(device, saved.checkpoint));
            let mut st = this.lock();
            if st.lens.is_some() || st.lens_progress.is_some() {
                return; // the user was faster
            }
            let can_update = watcher.is_some();
            st.lens_disk = Some(get_disk_stats());
            st.lens_watcher = watcher;
            st.lens_checkpoint = Some(saved.checkpoint);
            this.set_lens(&mut st, saved.report, saved.measured_at);
            let update = can_update && st.config.auto_scan_on_startup;
            drop(st);
            if update {
                this.start_lens_scan(false);
            } else {
                this.refresh_clutter();
            }
        });
    }

    fn set_lens(&self, st: &mut State, report: DiskUsageReport, measured_at: i64) {
        let used = st.lens_disk.as_ref().map_or(0, |d| d.used_bytes);
        st.lens_not_measured = used.saturating_sub(report.root.size_bytes);
        st.lens = Some(Arc::new(report));
        st.status.lens_version += 1;
        st.status.lens_measured_at = Some(measured_at);
        self.send_status(st);
    }

    /// Reads only the folders that changed since the last time, if that is known. `from_scratch`
    /// reads the whole disk.
    pub fn start_lens_scan(self: &Arc<Self>, from_scratch: bool) {
        self.start_lens_scan_of(data_volume_root(), from_scratch);
    }

    fn start_lens_scan_of(self: &Arc<Self>, root: PathBuf, from_scratch: bool) {
        let mut st = self.lock();
        if st.lens_progress.is_some() {
            return;
        }
        let progress = Arc::new(ScanProgress::default());
        st.lens_progress = Some(progress.clone());
        st.lens_disk = Some(get_disk_stats());
        let old = st.lens.clone().filter(|_| !from_scratch);
        let watcher = st.lens_watcher.take().filter(|_| !from_scratch);
        let version = st.status.lens_version;
        st.status.lens_scanning = true;
        st.status.lens_updating = old.is_some() && watcher.is_some();
        self.send_status(&st);
        drop(st);
        self.spawn_blocking(move |this| {
            let measured = match old.zip(watcher) {
                Some((old, watcher)) => update_lens(&old, watcher, &progress),
                None => None,
            };
            let is_full = measured.is_none();
            let measured = measured.or_else(|| {
                let mut st = this.lock();
                st.status.lens_updating = false;
                this.send_status(&st);
                drop(st);
                measure_lens(&root, &progress)
            });
            let cancelled = progress.cancelled.load(Ordering::Relaxed);
            let failed = measured.is_none() && !cancelled;
            let measured_at = chrono::Utc::now().timestamp_millis();

            let mut st = this.lock();
            st.lens_progress = None;
            st.status.lens_scanning = false;
            st.status.lens_updating = false;
            // Something was deleted here in the meantime, and may have been read before that.
            let outdated = measured.is_some() && st.status.lens_version != version;
            let mut to_save = None;
            if let Some((report, tracking)) = measured {
                st.lens_checkpoint = tracking.as_ref().map(|(_, checkpoint)| *checkpoint);
                let checkpoint = tracking.map(|(watcher, checkpoint)| {
                    st.lens_watcher = Some(watcher);
                    checkpoint
                });
                this.set_lens(&mut st, report, measured_at);
                to_save = st.lens.clone().zip(checkpoint);
            } else {
                // The old tree stays, so its changes have to be collected again.
                let old = device_of(&root).zip(st.lens_checkpoint);
                st.lens_watcher = old.and_then(|(device, since)| Watcher::start(device, since));
                this.send_status(&st);
            }
            let can_update = st.lens_watcher.is_some();
            drop(st);
            if let (Some((report, checkpoint)), Some(path)) = (to_save, lens_cache::cache_path()) {
                if let Err(e) = lens_cache::save(&path, &report, checkpoint, measured_at) {
                    tracing::warn!("cannot keep the measured disk: {e}");
                }
            }
            tracing::info!(is_full, failed, cancelled, "folder lens measured");
            if outdated && can_update {
                return this.start_lens_scan_of(root, false);
            }
            this.refresh_clutter();
            if failed {
                this.toast(if this.is_vi() { "Không quét được ổ cứng." } else { "Could not scan the disk." }, true);
            }
        });
    }

    pub fn cancel_lens_scan(&self) {
        if let Some(progress) = &self.lock().lens_progress {
            progress.cancelled.store(true, Ordering::Relaxed);
        }
    }

    pub fn lens_progress(&self) -> Option<LensProgress> {
        let st = self.lock();
        let (progress, disk) = (st.lens_progress.as_ref()?, st.lens_disk.as_ref()?);
        let (read_bytes, fraction) = stepped_progress(progress.bytes.load(Ordering::Relaxed), disk);
        Some(LensProgress { read_bytes, used_bytes: disk.used_bytes, fraction })
    }

    /// Opens the folder reached by these names from the disk root. `None` if the last scan has no
    /// such folder. Reads the folder's files from disk, so call it off the main thread.
    pub fn open_lens_folder(&self, names: &[String]) -> Option<LensFolder> {
        let st = self.lock();
        let report = st.lens.clone()?;
        let not_measured_bytes = if names.is_empty() { st.lens_not_measured } else { 0 };
        drop(st);
        let (node, path) = report.find(names)?;
        let folders = node.children.iter().map(|c| LensEntry {
            name: c.name.to_string_lossy().into_owned(),
            size_bytes: c.size_bytes,
            kind: LensKind::Folder,
            file_count: Some(c.file_count),
        });
        let files = list_files(&path).unwrap_or_default().into_iter().map(|f| LensEntry {
            name: f.name.to_string_lossy().into_owned(),
            size_bytes: f.size_bytes,
            kind: LensKind::File,
            file_count: None,
        });
        let mut entries: Vec<LensEntry> = folders.chain(files).collect();
        entries.sort_by_key(|e| std::cmp::Reverse(e.size_bytes));
        Some(LensFolder {
            path,
            size_bytes: node.size_bytes + not_measured_bytes,
            file_count: node.file_count,
            unreadable: node.unreadable,
            entries,
            not_measured_bytes,
        })
    }

    /// Finds entries of a measured folder. Names that are not in it are ignored, so the UI cannot
    /// make up a path. Reads the folder from disk.
    fn browsed(&self, folder: &[String], names: &[String]) -> Vec<BrowsedEntry> {
        let Some(content) = self.open_lens_folder(folder) else { return Vec::new() };
        let picked = content.entries.iter().filter(|e| names.contains(&e.name));
        picked
            .map(|e| BrowsedEntry {
                names: folder.iter().chain([&e.name]).cloned().collect(),
                path: content.path.join(&e.name),
                size_bytes: e.size_bytes,
            })
            .collect()
    }

    /// Which of these entries may not be deleted, and why.
    pub fn check_lens_delete(&self, folder: &[String], names: &[String], delete_mode: DeleteMode) -> Vec<BlockedEntry> {
        let entries = self.browsed(folder, names);
        let cfg = AppConfig { delete_mode, ..self.lock().config.clone() };
        let blocked = entries.iter().filter_map(|e| {
            let reason = browse_block_reason(&e.path, &cfg)?;
            Some(BlockedEntry { name: e.names.last()?.clone(), reason })
        });
        blocked.collect()
    }

    pub fn delete_in_lens(self: &Arc<Self>, folder: &[String], names: &[String], delete_mode: DeleteMode) {
        let mut entries = self.browsed(folder, names);
        let cfg = AppConfig { delete_mode, ..self.lock().config.clone() };
        entries.retain(|e| browse_block_reason(&e.path, &cfg).is_none());
        if !entries.is_empty() {
            self.enqueue(CleanTask::DeleteBrowsed(entries), delete_mode);
        }
    }

    /// Asks the chosen AI what a measured file or folder is for. Private and excluded paths are
    /// refused, and left out of the names inside.
    pub async fn explain_in_lens(self: &Arc<Self>, names: &[String]) -> Result<Explanation, String> {
        let cfg = self.lock().config.clone();
        let (this, names, for_lookup) = (self.clone(), names.to_vec(), cfg.clone());
        let item = tokio::task::spawn_blocking(move || this.asked_item(&names, &for_lookup))
            .await
            .map_err(|e| e.to_string())??;
        explain_item(&item, &cfg).await.map_err(|e| format!("{e:#}"))
    }

    fn asked_item(&self, names: &[String], cfg: &AppConfig) -> Result<AskedItem, String> {
        let vi = cfg.language == Language::Vietnamese;
        let hidden = |path: &Path| {
            let excluded = cfg.excluded_paths.iter().filter(|p| !p.trim().is_empty());
            is_private_path(path) || excluded.map(|p| expand_tilde(p)).any(|p| path.starts_with(p))
        };
        let gone = || String::from(if vi { "Không còn mục này. Hãy cập nhật lại." } else { "This item is gone. Update the sizes." });
        let (name, parent) = names.split_last().ok_or_else(gone)?;
        let entry = self.browsed(parent, std::slice::from_ref(name)).pop().ok_or_else(gone)?;
        if hidden(&entry.path) {
            return Err(if vi {
                "Mục này là dữ liệu riêng tư hoặc nằm trong danh sách loại trừ của bạn, nên app không gửi cho AI."
            } else {
                "This item is private or on your exclusion list, so the app does not send it to the AI."
            }
            .into());
        }
        let folder = self.open_lens_folder(names);
        Ok(AskedItem {
            is_folder: folder.is_some(),
            size_bytes: entry.size_bytes,
            file_count: folder.as_ref().map_or(1, |f| f.file_count),
            children: folder
                .into_iter()
                .flat_map(|f| f.entries)
                .filter(|e| !hidden(&entry.path.join(&e.name)))
                .map(|e| (e.name, e.size_bytes))
                .collect(),
            path: entry.path,
        })
    }

    // ---- Opening things outside the app ----

    /// The System Settings page for an item macOS manages itself.
    pub fn settings_url_of(&self, item_id: &str) -> Option<String> {
        match self.lock().items(&[item_id.to_owned()]).pop()?.action {
            CleanAction::SipManaged { settings_url, .. } => Some(settings_url),
            _ => None,
        }
    }
}

impl State {
    /// Scan items with these IDs.
    fn items(&self, ids: &[String]) -> Vec<ScanItem> {
        let items = self.report.iter().flat_map(|r| &r.items);
        items.filter(|i| ids.contains(&i.id)).cloned().collect()
    }
}

/// A measured disk, with what is needed to update it later if macOS keeps a log.
type Measured = (DiskUsageReport, Option<(Watcher, Checkpoint)>);

fn device_of(path: &Path) -> Option<i32> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).ok().map(|m| m.dev() as i32)
}

fn update_lens(old: &DiskUsageReport, mut watcher: Watcher, progress: &ScanProgress) -> Option<Measured> {
    // Reading a long log can take more time than reading the disk.
    let timeout = Duration::from_millis(old.duration_ms.max(5_000));
    let (changes, checkpoint) = watcher.take(timeout, &progress.cancelled)?;
    let mut report = old.clone();
    report.update(&changes, progress).then_some((report, Some((watcher, checkpoint))))
}

fn measure_lens(root: &Path, progress: &ScanProgress) -> Option<Measured> {
    // Changes are relative to the root of the disk, so only a tree of the whole disk can use them.
    // Watching starts first: what changes during the scan is read again next time.
    let is_whole_disk = root == data_volume_root();
    let tracking = device_of(root).filter(|_| is_whole_disk).and_then(|device| {
        let now = checkpoint(device)?;
        Some((Watcher::start(device, now)?, now))
    });
    Some((scan_disk_usage(root, progress)?, tracking))
}

fn removed_paths(action: &CleanAction) -> &[PathBuf] {
    match action {
        CleanAction::RemovePaths(paths) | CleanAction::AdminForceRemove(paths) => paths,
        _ => &[],
    }
}

fn queue_json(st: &State) -> Value {
    let vi = st.config.language == Language::Vietnamese;
    let running = st.queue.running().map(|r| {
        let (total, current) = match &*r.queued.task {
            CleanTask::Clean(items) => (items.len(), items.get(r.items_done).map(|i| i.name.clone())),
            CleanTask::DeleteBrowsed(entries) => {
                (entries.len(), entries.get(r.items_done).and_then(|e| e.names.last().cloned()))
            }
            _ => (1, None),
        };
        json!({
            "title": r.queued.task.title(vi),
            "done": r.items_done,
            "total": total,
            "current": current,
            "stopping": r.stop.load(Ordering::Relaxed),
        })
    });
    let pending: Vec<Value> =
        st.queue.pending().map(|q| json!({ "id": q.id, "title": q.task.title(vi) })).collect();
    json!({ "running": running, "pending": pending, "keys": st.queue.keys() })
}

#[cfg(test)]
mod tests {
    use super::*;

    type Events = Arc<Mutex<Vec<(String, Value)>>>;

    fn controller(state: State) -> (tokio::runtime::Runtime, Arc<Controller>, Events) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let events = Events::default();
        let sink = events.clone();
        let emit: Emit = Box::new(move |name, value| sink.lock().unwrap().push((name.into(), value)));
        let controller = Arc::new(Controller { state: Mutex::new(state), rt: rt.handle().clone(), emit });
        (rt, controller, events)
    }

    fn item(id: &str, action: CleanAction) -> ScanItem {
        ScanItem { id: id.into(), name: id.into(), action, ..ScanItem::for_test() }
    }

    /// A state whose queue is already busy, so that nothing under test gets deleted.
    fn busy_state(items: Vec<ScanItem>) -> State {
        let mut state = State {
            report: Some(ScanReport { disk: get_disk_stats(), items, scanned_at: chrono::Utc::now(), duration_ms: 0 }),
            ..Default::default()
        };
        let busy = item("busy", CleanAction::RemovePaths(vec![]));
        state.queue.push(CleanTask::Clean(vec![busy]), DeleteMode::MoveToTrash);
        state.queue.start_next();
        state
    }

    fn queued(c: &Controller) -> Vec<String> {
        c.lock().queue.pending().map(|q| q.task.title(false)).collect()
    }

    #[test]
    fn cleans_only_known_items_the_normal_path_may_delete() {
        let state = busy_state(vec![
            item("cache", CleanAction::RemovePaths(vec![])),
            item("admin", CleanAction::AdminForceRemove(vec![])),
            item("sip", CleanAction::SipManaged { paths: vec![], settings_url: String::new() }),
        ]);
        let (_rt, c, _) = controller(state);
        c.clean(&["cache", "admin", "sip", "/etc"].map(String::from), DeleteMode::MoveToTrash);
        assert_eq!(queued(&c), ["cache"]);
        c.force_clean("sip", false);
        c.force_clean("unknown", false);
        assert_eq!(queued(&c), ["cache"]);
    }

    #[test]
    fn a_task_keeps_the_mode_the_user_confirmed() {
        let (_rt, c, _) = controller(busy_state(vec![item("cache", CleanAction::RemovePaths(vec![]))]));
        c.lock().config.delete_mode = DeleteMode::PermanentDelete;
        c.clean(&["cache".into()], DeleteMode::MoveToTrash);
        assert_eq!(c.lock().queue.pending().next().unwrap().delete_mode, DeleteMode::MoveToTrash);
    }

    #[test]
    fn uninstall_takes_only_related_files_from_our_own_scan() {
        let related = |path: &str| crate::uninstaller::AppRelatedEntry {
            kind: "Cache".into(),
            path: path.into(),
            size_bytes: 1,
            requires_admin: false,
            is_launch_plist: false,
            selected: true,
        };
        let app = |id: &str, is_self| InstalledApp {
            id: id.into(),
            name: id.into(),
            bundle_id: id.into(),
            version: String::new(),
            app_path: "/nonexistent.app".into(),
            app_size_bytes: 0,
            last_used_days: None,
            running_pids: vec![],
            related: vec![related("/a"), related("/b")],
            is_self,
            requires_admin: false,
        };
        let mut state = busy_state(vec![]);
        state.apps = vec![app("other", false), app("me", true)];
        let (_rt, c, _) = controller(state);
        let ticked = HashSet::from([PathBuf::from("/b"), PathBuf::from("/not-scanned")]);
        c.uninstall("me", &ticked, false, false, DeleteMode::MoveToTrash);
        c.uninstall("other", &ticked, false, false, DeleteMode::MoveToTrash);
        let st = c.lock();
        assert_eq!(st.queue.pending().len(), 1, "the app never uninstalls itself");
        let CleanTask::Uninstall { app, .. } = &*st.queue.pending().next().unwrap().task else { panic!() };
        let selected: Vec<_> = app.related.iter().filter(|r| r.selected).map(|r| r.path.as_path()).collect();
        assert_eq!(selected, [std::path::Path::new("/b")]);
    }

    #[test]
    fn a_finished_item_leaves_the_report() {
        let (_rt, c, events) = controller(busy_state(vec![item("busy", CleanAction::RemovePaths(vec![]))]));
        c.on_item_done(&CleanItemResult {
            id: "busy".into(),
            name: "busy".into(),
            estimated_bytes: 1,
            success: true,
            message: String::new(),
        });
        let events = events.lock().unwrap();
        let (_, report) = events.iter().find(|(name, _)| name == "report").unwrap();
        assert_eq!(report["items"], json!([]));
        let (_, queue) = events.iter().find(|(name, _)| name == "queue").unwrap();
        assert_eq!(queue["running"]["done"], 1);
    }

    #[test]
    fn lens_opens_folders_by_name_with_their_files() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("a/b")).unwrap();
        std::fs::write(dir.path().join("a/file"), vec![1; 100_000]).unwrap();
        let (rt, c, _) = controller(State::default());
        assert!(c.open_lens_folder(&[]).is_none(), "nothing scanned yet");
        c.start_lens_scan_of(dir.path().to_path_buf(), false);
        drop(rt); // waits for the scan
        let a = c.open_lens_folder(&["a".into()]).unwrap();
        let entries: Vec<_> = a.entries.iter().map(|e| (e.name.as_str(), e.kind)).collect();
        assert_eq!(entries, [("file", LensKind::File), ("b", LensKind::Folder)]);
        assert_eq!(a.not_measured_bytes, 0);
        assert!(c.open_lens_folder(&[]).unwrap().not_measured_bytes > 0);
        assert!(c.open_lens_folder(&["gone".into()]).is_none());
        assert!(c.lens_progress().is_none());
    }

    #[test]
    fn deleting_in_the_lens_goes_through_the_queue_and_updates_sizes() {
        let dir = tempfile::tempdir().unwrap();
        // The real path, as the lens shows it.
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("a/old")).unwrap();
        std::fs::write(root.join("a/old/x"), vec![1; 100_000]).unwrap();
        std::fs::write(root.join("a/id_rsa"), "secret").unwrap();
        std::fs::write(root.join("a/keep"), "x").unwrap();
        let mut state = busy_state(vec![]);
        state.config.auto_scan_on_startup = false;
        let (_rt, c, _) = controller(state);
        let report = scan_disk_usage(&root, &ScanProgress::default()).unwrap();
        c.lock().lens = Some(Arc::new(report));

        let folder = ["a".to_string()];
        let names = ["old", "id_rsa", "../a", "gone"].map(String::from);
        let blocked = c.check_lens_delete(&folder, &names, DeleteMode::PermanentDelete);
        assert_eq!(blocked.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(), ["id_rsa"]);
        c.delete_in_lens(&folder, &names, DeleteMode::PermanentDelete);
        assert_eq!(queued(&c), ["Delete old"]);
        assert!(root.join("a/old").exists(), "waits for its turn");

        let mut st = c.lock();
        st.queue.finish();
        let (task, stop) = st.queue.start_next().unwrap();
        let cfg = AppConfig { delete_mode: task.delete_mode, ..Default::default() };
        drop(st);
        task.task.run(&cfg, &stop, |res| c.on_item_done(res));
        assert!(!root.join("a/old").exists());
        assert!(root.join("a/id_rsa").exists() && root.join("a/keep").exists());
        let a = c.open_lens_folder(&folder).unwrap();
        assert_eq!((a.entries.len(), a.file_count), (2, 2));
        assert_eq!(c.lock().status.lens_version, 1);
    }

    #[test]
    fn asking_never_sends_private_or_excluded_paths() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("a/hidden")).unwrap();
        std::fs::create_dir_all(root.join("a/tool")).unwrap();
        std::fs::write(root.join("a/id_rsa"), "secret").unwrap();
        // Prints what it was asked, in place of a real AI.
        let cli = root.join("fake-claude");
        std::fs::write(&cli, "#!/bin/sh\nfor last; do :; done\necho \"$last\"\n").unwrap();
        std::fs::set_permissions(&cli, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let mut state = State::default();
        state.config.ai.claude_cli_path = cli.to_string_lossy().into_owned();
        state.config.excluded_paths = vec![root.join("a/hidden").to_string_lossy().into_owned()];
        let (rt, c, _) = controller(state);
        c.lock().lens = Some(Arc::new(scan_disk_usage(&root, &ScanProgress::default()).unwrap()));
        let ask = |names: &[&str]| {
            let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
            rt.block_on(c.explain_in_lens(&names))
        };

        assert!(ask(&["a", "tool"]).is_err(), "the on-device model cannot explain");
        c.lock().config.ai.backend = AiBackend::ClaudeCodeCli;
        assert!(ask(&["a", "tool"]).unwrap().text.contains("a/tool"));
        for refused in [&["a", "hidden"][..], &["a", "id_rsa"], &["a", "gone"], &["..", "etc"], &[]] {
            assert!(ask(refused).is_err(), "{refused:?}");
        }
        let parent = ask(&["a"]).unwrap().text;
        assert!(parent.contains("tool") && !parent.contains("hidden") && !parent.contains("id_rsa"), "{parent}");
    }
}
