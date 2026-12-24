//! Background queue for everything that deletes: tasks run one at a time, in the order requested.

use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use chrono::Utc;

use crate::cleaner::{
    delete_browsed, execute_clean_item, execute_force_clean_item, CleanItemResult, CleanRunRecord,
};
use crate::config::{AppConfig, DeleteMode};
use crate::scanner::ScanItem;
use crate::uninstaller::{uninstall_app, InstalledApp, UninstallOptions};

/// Something picked in Folder Lens.
#[derive(Debug, Clone)]
pub struct BrowsedEntry {
    /// Names leading to it from the disk root.
    pub names: Vec<String>,
    pub path: PathBuf,
    pub size_bytes: u64,
}

#[derive(Debug, Clone)]
pub enum CleanTask {
    DeleteBrowsed(Vec<BrowsedEntry>),
    Clean(Vec<ScanItem>),
    ForceClean {
        item: Box<ScanItem>,
        kill_processes: bool,
    },
    Uninstall {
        app: Box<InstalledApp>,
        opts: UninstallOptions,
    },
}

fn item_key(id: &str) -> String {
    format!("item:{id}")
}

fn path_key(entry: &BrowsedEntry) -> String {
    format!("path:{}", entry.path.display())
}

fn app_key(id: &str) -> String {
    format!("app:{id}")
}

impl CleanTask {
    fn keys(&self) -> Vec<String> {
        match self {
            Self::Clean(items) => items.iter().map(|i| item_key(&i.id)).collect(),
            Self::DeleteBrowsed(entries) => entries.iter().map(path_key).collect(),
            Self::ForceClean { item, .. } => vec![item_key(&item.id)],
            Self::Uninstall { app, .. } => vec![app_key(&app.id)],
        }
    }

    pub fn title(&self, vi: bool) -> String {
        match (self, vi) {
            (Self::Clean(items), _) if items.len() == 1 => items[0].name.clone(),
            (Self::Clean(items), true) => format!("Dọn {} mục", items.len()),
            (Self::Clean(items), false) => format!("Clean {} items", items.len()),
            (Self::DeleteBrowsed(entries), true) => match entries.as_slice() {
                [one] => format!("Xóa {}", one.names.last().map_or("", |n| n)),
                _ => format!("Xóa {} mục", entries.len()),
            },
            (Self::DeleteBrowsed(entries), false) => match entries.as_slice() {
                [one] => format!("Delete {}", one.names.last().map_or("", |n| n)),
                _ => format!("Delete {} items", entries.len()),
            },
            (Self::ForceClean { item, .. }, true) => format!("Buộc xóa {}", item.name),
            (Self::ForceClean { item, .. }, false) => format!("Force delete {}", item.name),
            (Self::Uninstall { app, .. }, true) => format!("Gỡ {}", app.name),
            (Self::Uninstall { app, .. }, false) => format!("Uninstall {}", app.name),
        }
    }

    pub fn is_uninstall(&self) -> bool {
        matches!(self, Self::Uninstall { .. })
    }

    /// Runs the task on the calling thread. `stop` is checked between items, never in the middle
    /// of a deletion; items not reached are left out of the record.
    pub fn run(
        &self,
        cfg: &AppConfig,
        stop: &AtomicBool,
        mut on_item: impl FnMut(&CleanItemResult),
    ) -> CleanRunRecord {
        let (details, delete_mode) = match self {
            Self::Clean(items) => {
                let mut details = Vec::new();
                for item in items {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let res = execute_clean_item(item, cfg);
                    on_item(&res);
                    details.push(res);
                }
                (details, cfg.delete_mode)
            }
            Self::DeleteBrowsed(entries) => {
                let mut details = Vec::new();
                for entry in entries {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let res = delete_browsed(&entry.path, entry.size_bytes, cfg);
                    on_item(&res);
                    details.push(res);
                }
                (details, cfg.delete_mode)
            }
            Self::ForceClean { item, kill_processes } => {
                let res = execute_force_clean_item(item, *kill_processes, cfg);
                on_item(&res);
                (vec![res], DeleteMode::PermanentDelete)
            }
            Self::Uninstall { app, opts } => return uninstall_app(app, opts, cfg),
        };
        let succeeded = details.iter().filter(|d| d.success).count();
        CleanRunRecord {
            timestamp: Utc::now(),
            reclaimed_bytes: details.iter().filter(|d| d.success).map(|d| d.estimated_bytes).sum(),
            succeeded,
            failed: details.len() - succeeded,
            delete_mode,
            details,
        }
    }
}

#[derive(Debug, Clone)]
pub struct QueuedTask {
    pub id: u64,
    pub task: Arc<CleanTask>,
    /// The mode shown when the user confirmed; a later settings change must not alter it.
    pub delete_mode: DeleteMode,
}

#[derive(Debug)]
pub struct RunningTask {
    pub queued: QueuedTask,
    pub items_done: usize,
    pub stop: Arc<AtomicBool>,
}

#[derive(Debug, Default)]
pub struct CleanQueue {
    pending: VecDeque<QueuedTask>,
    running: Option<RunningTask>,
    next_id: u64,
}

impl CleanQueue {
    /// Adds a task, dropping items that are already queued. Returns false if nothing was left to add.
    pub fn push(&mut self, mut task: CleanTask, delete_mode: DeleteMode) -> bool {
        let queued = self.keys();
        if let CleanTask::Clean(items) = &mut task {
            items.retain(|i| !queued.contains(&item_key(&i.id)));
        }
        if let CleanTask::DeleteBrowsed(entries) = &mut task {
            entries.retain(|e| !queued.contains(&path_key(e)));
        }
        let keys = task.keys();
        if keys.is_empty() || keys.iter().any(|k| queued.contains(k)) {
            return false;
        }
        self.pending.push_back(QueuedTask {
            id: self.next_id,
            task: Arc::new(task),
            delete_mode,
        });
        self.next_id += 1;
        true
    }

    /// Moves the next task to running, unless one is running already.
    pub fn start_next(&mut self) -> Option<(QueuedTask, Arc<AtomicBool>)> {
        if self.running.is_some() {
            return None;
        }
        let queued = self.pending.pop_front()?;
        let stop = Arc::new(AtomicBool::new(false));
        self.running = Some(RunningTask {
            queued: queued.clone(),
            items_done: 0,
            stop: stop.clone(),
        });
        Some((queued, stop))
    }

    pub fn item_finished(&mut self) {
        if let Some(run) = &mut self.running {
            run.items_done += 1;
        }
    }

    /// Marks the running task as done and returns it.
    pub fn finish(&mut self) -> Option<Arc<CleanTask>> {
        self.running.take().map(|r| r.queued.task)
    }

    /// Removes a task that has not started yet.
    pub fn cancel(&mut self, id: u64) {
        self.pending.retain(|q| q.id != id);
    }

    /// Drops all waiting tasks and stops the running one after its current item.
    pub fn stop_all(&mut self) {
        self.pending.clear();
        if let Some(run) = &self.running {
            run.stop.store(true, Ordering::Relaxed);
        }
    }

    pub fn is_idle(&self) -> bool {
        self.running.is_none() && self.pending.is_empty()
    }

    pub fn running(&self) -> Option<&RunningTask> {
        self.running.as_ref()
    }

    pub fn pending(&self) -> impl ExactSizeIterator<Item = &QueuedTask> {
        self.pending.iter()
    }

    /// `item:<id>`, `app:<id>` and `path:<path>` of everything waiting or running.
    pub fn keys(&self) -> HashSet<String> {
        self.running
            .iter()
            .map(|r| &r.queued)
            .chain(&self.pending)
            .flat_map(|q| q.task.keys())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scanner::CleanAction;
    use std::path::PathBuf;

    fn item(id: &str, path: PathBuf) -> ScanItem {
        ScanItem {
            id: id.into(),
            name: id.into(),
            action: CleanAction::RemovePaths(vec![path]),
            ..ScanItem::for_test()
        }
    }

    fn clean(ids: &[&str]) -> CleanTask {
        CleanTask::Clean(ids.iter().map(|id| item(id, PathBuf::from("/nonexistent"))).collect())
    }

    const TRASH: DeleteMode = DeleteMode::MoveToTrash;

    #[test]
    fn runs_one_task_at_a_time_in_order() {
        let mut q = CleanQueue::default();
        assert!(q.push(clean(&["a"]), TRASH));
        assert!(q.push(clean(&["b"]), DeleteMode::PermanentDelete));

        let (first, _) = q.start_next().expect("first task starts");
        assert_eq!(first.task.title(true), "a");
        assert!(q.start_next().is_none(), "second task must wait");

        assert!(q.finish().is_some());
        let (second, _) = q.start_next().expect("second task starts");
        assert_eq!(second.task.title(true), "b");
        assert_eq!(second.delete_mode, DeleteMode::PermanentDelete);
        q.finish();
        assert!(q.is_idle());
    }

    #[test]
    fn an_item_is_never_queued_twice() {
        let mut q = CleanQueue::default();
        q.push(clean(&["a"]), TRASH);
        q.start_next();
        assert!(q.keys().contains("item:a"), "a running item counts as queued");
        assert!(!q.push(clean(&["a"]), TRASH));

        assert!(q.push(clean(&["a", "b"]), TRASH));
        assert_eq!(q.pending().next().unwrap().task.title(true), "b");
    }

    #[test]
    fn cancel_only_affects_waiting_tasks() {
        let mut q = CleanQueue::default();
        q.push(clean(&["a"]), TRASH);
        q.push(clean(&["b"]), TRASH);
        let (running, stop) = q.start_next().unwrap();
        let waiting = q.pending().next().unwrap().id;
        q.cancel(running.id);
        q.cancel(waiting);
        assert!(q.keys().contains("item:a") && !q.keys().contains("item:b"));
        assert!(!stop.load(Ordering::Relaxed));
    }

    #[test]
    fn stop_all_drops_waiting_tasks_and_signals_the_running_one() {
        let mut q = CleanQueue::default();
        q.push(clean(&["a"]), TRASH);
        q.push(clean(&["b"]), TRASH);
        let (_, stop) = q.start_next().unwrap();
        q.stop_all();
        assert!(stop.load(Ordering::Relaxed));
        assert_eq!(q.pending().len(), 0);
        assert!(!q.is_idle(), "the running task still has to finish");
    }

    #[test]
    fn stopping_leaves_the_remaining_files_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let paths = [dir.path().join("a"), dir.path().join("b")];
        for p in &paths {
            std::fs::create_dir(p).unwrap();
        }
        let task = CleanTask::Clean(vec![item("a", paths[0].clone()), item("b", paths[1].clone())]);
        let cfg = AppConfig { delete_mode: DeleteMode::PermanentDelete, ..Default::default() };
        let stop = AtomicBool::new(false);

        let record = task.run(&cfg, &stop, |_| stop.store(true, Ordering::Relaxed));

        assert!(!paths[0].exists() && paths[1].exists());
        assert_eq!((record.succeeded, record.failed, record.details.len()), (1, 0, 1));
        assert_eq!(record.reclaimed_bytes, 10);
    }
}
