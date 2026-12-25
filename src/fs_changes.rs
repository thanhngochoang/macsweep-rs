//! Which folders changed since an earlier point in time, from the log macOS keeps for every disk
//! (FSEvents). It also covers the time when the app was not running.

use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

/// A position in the log of one disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Checkpoint {
    /// Changes when macOS starts a new log, which makes older positions meaningless.
    pub log: [u8; 16],
    pub event_id: u64,
}

/// Changed folders, relative to the root of the disk. `true` means that anything below may have
/// changed too, instead of only the entries directly inside.
pub type Changes = HashMap<PathBuf, bool>;

type Ref = *const c_void;

#[repr(C)]
struct UuidBytes([u8; 16]);

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFTypeArrayCallBacks: c_void;
    fn CFRelease(object: Ref);
    fn CFUUIDGetUUIDBytes(uuid: Ref) -> UuidBytes;
    fn CFStringCreateWithCString(allocator: Ref, text: *const c_char, encoding: u32) -> Ref;
    fn CFArrayCreate(allocator: Ref, values: *const Ref, count: isize, callbacks: *const c_void) -> Ref;
}

#[repr(C)]
struct StreamContext {
    version: isize,
    info: *mut c_void,
    retain: Ref,
    release: Ref,
    copy_description: Ref,
}

type Callback = extern "C" fn(Ref, *mut c_void, usize, *const *const c_char, *const u32, *const u64);

#[link(name = "CoreServices", kind = "framework")]
extern "C" {
    fn FSEventsCopyUUIDForDevice(device: i32) -> Ref;
    fn FSEventsGetCurrentEventId() -> u64;
    fn FSEventStreamCreateRelativeToDevice(
        allocator: Ref,
        callback: Callback,
        context: *mut StreamContext,
        device: i32,
        paths: Ref,
        since: u64,
        latency: f64,
        flags: u32,
    ) -> *mut c_void;
    fn FSEventStreamSetDispatchQueue(stream: *mut c_void, queue: *mut c_void);
    fn FSEventStreamStart(stream: *mut c_void) -> u8;
    fn FSEventStreamStop(stream: *mut c_void);
    fn FSEventStreamInvalidate(stream: *mut c_void);
    fn FSEventStreamRelease(stream: *mut c_void);
}

extern "C" {
    fn dispatch_queue_create(label: *const c_char, attributes: Ref) -> *mut c_void;
    fn dispatch_sync_f(queue: *mut c_void, context: *mut c_void, work: extern "C" fn(*mut c_void));
    fn dispatch_release(object: *mut c_void);
}

/// Batches the many events of a build.
const LATENCY_SECS: f64 = 0.3;
const LATEST_CHANGES_WAIT: Duration = Duration::from_millis(1500);
const UTF8: u32 = 0x0800_0100;
const CREATE_NO_DEFER: u32 = 0x2;
const MUST_SCAN_SUBDIRS: u32 = 0x1;
const EVENT_IDS_WRAPPED: u32 = 0x8;
const HISTORY_DONE: u32 = 0x10;

#[derive(Default)]
struct Received {
    changes: Changes,
    history_done: bool,
    wrapped: bool,
    last_id: u64,
}

#[derive(Default)]
struct Inbox {
    received: Mutex<Received>,
    arrived: Condvar,
}

extern "C" fn on_events(
    _stream: Ref,
    info: *mut c_void,
    count: usize,
    paths: *const *const c_char,
    flags: *const u32,
    ids: *const u64,
) {
    // SAFETY: `info` is the inbox, which outlives the stream; the arrays hold `count` entries.
    let (inbox, paths, flags, ids) = unsafe {
        (
            &*info.cast::<Inbox>(),
            std::slice::from_raw_parts(paths, count),
            std::slice::from_raw_parts(flags, count),
            std::slice::from_raw_parts(ids, count),
        )
    };
    let mut received = inbox.received.lock().unwrap_or_else(|e| e.into_inner());
    for ((&path, &flags), &id) in paths.iter().zip(flags).zip(ids) {
        if flags & EVENT_IDS_WRAPPED != 0 {
            received.wrapped = true;
        }
        if flags & HISTORY_DONE != 0 {
            received.history_done = true;
            continue; // carries no path
        }
        received.last_id = received.last_id.max(id);
        // SAFETY: a NUL-terminated string that lives during the callback.
        let path = OsStr::from_bytes(unsafe { CStr::from_ptr(path) }.to_bytes());
        // Drops slashes at both ends.
        let folder = PathBuf::from(path).components().filter(|c| matches!(c, Component::Normal(_))).collect();
        *received.changes.entry(folder).or_default() |= flags & MUST_SCAN_SUBDIRS != 0;
    }
    inbox.arrived.notify_all();
}

extern "C" fn nothing(_: *mut c_void) {}

/// The current position. `None` if the disk keeps no log.
pub fn checkpoint(device: i32) -> Option<Checkpoint> {
    // SAFETY: plain calls; the returned object is released once.
    unsafe {
        let uuid = FSEventsCopyUUIDForDevice(device);
        if uuid.is_null() {
            return None;
        }
        let log = CFUUIDGetUUIDBytes(uuid).0;
        CFRelease(uuid);
        Some(Checkpoint { log, event_id: FSEventsGetCurrentEventId() })
    }
}

/// Collects changes from a position in the log on, and keeps collecting until dropped. Reading old
/// entries takes seconds per hour of heavy disk use, so it is best kept running.
pub struct Watcher {
    device: i32,
    since: Checkpoint,
    stream: *mut c_void,
    queue: *mut c_void,
    /// Boxed because the stream holds a pointer to it.
    inbox: Box<Inbox>,
}

// SAFETY: the pointers are only used by the owner, and FSEvents and dispatch allow any thread.
unsafe impl Send for Watcher {}

impl Watcher {
    /// `None` if the log no longer reaches back to `since`.
    pub fn start(device: i32, since: Checkpoint) -> Option<Self> {
        let now = checkpoint(device)?;
        if now.log != since.log || now.event_id < since.event_id {
            return None;
        }
        let inbox = Box::<Inbox>::default();
        // SAFETY: every object is released once; `inbox` outlives the stream, see `drop`.
        unsafe {
            let whole_disk = CFStringCreateWithCString(null(), c"".as_ptr(), UTF8);
            let paths = CFArrayCreate(null(), &whole_disk, 1, &raw const kCFTypeArrayCallBacks);
            let mut context = StreamContext {
                version: 0,
                info: (&raw const *inbox).cast_mut().cast(),
                retain: null(),
                release: null(),
                copy_description: null(),
            };
            let stream = FSEventStreamCreateRelativeToDevice(
                null(), on_events, &mut context, device, paths, since.event_id, LATENCY_SECS, CREATE_NO_DEFER,
            );
            CFRelease(paths);
            CFRelease(whole_disk);
            if stream.is_null() {
                return None;
            }
            let queue = dispatch_queue_create(c"macsweep.fs-changes".as_ptr(), null());
            FSEventStreamSetDispatchQueue(stream, queue);
            let started = FSEventStreamStart(stream) != 0;
            let watcher = Self { device, since, stream, queue, inbox };
            started.then_some(watcher)
        }
    }

    /// The changes since the last call, and the position they reach. `None` if some were lost, if
    /// reading old entries takes longer than `timeout`, or if `cancelled`.
    pub fn take(&mut self, timeout: Duration, cancelled: &AtomicBool) -> Option<(Changes, Checkpoint)> {
        let now = checkpoint(self.device)?;
        self.wait(timeout, cancelled, |r| r.history_done);
        // The latest changes follow a moment later. What does not arrive in time comes next time.
        self.wait(LATEST_CHANGES_WAIT, cancelled, |r| r.last_id >= now.event_id);

        let mut received = self.inbox.received.lock().unwrap_or_else(|e| e.into_inner());
        let everything_lost = received.changes.get(Path::new("")).is_some_and(|deep| *deep);
        if !received.history_done || received.wrapped || everything_lost || cancelled.load(Ordering::Relaxed) {
            return None;
        }
        self.since.event_id = received.last_id.max(self.since.event_id);
        Some((std::mem::take(&mut received.changes), self.since))
    }

    fn wait(&self, timeout: Duration, cancelled: &AtomicBool, ready: impl Fn(&Received) -> bool) {
        let deadline = Instant::now() + timeout;
        let mut received = self.inbox.received.lock().unwrap_or_else(|e| e.into_inner());
        while !ready(&received) && Instant::now() < deadline && !cancelled.load(Ordering::Relaxed) {
            let step = Duration::from_millis(100);
            (received, _) = self.inbox.arrived.wait_timeout(received, step).unwrap_or_else(|e| e.into_inner());
        }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        // SAFETY: draining the queue ends any running callback, so `inbox` is unused afterwards.
        unsafe {
            FSEventStreamStop(self.stream);
            FSEventStreamInvalidate(self.stream);
            FSEventStreamRelease(self.stream);
            dispatch_sync_f(self.queue, null_mut(), nothing);
            dispatch_release(self.queue);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    #[test]
    #[ignore = "the log is not reachable from a sandbox"]
    fn reports_the_folders_that_changed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("quiet")).unwrap();
        std::fs::create_dir_all(root.join("busy/deep")).unwrap();
        std::fs::write(root.join("busy/deep/old"), "x").unwrap();
        std::thread::sleep(Duration::from_secs(2));
        let device = std::fs::metadata(&root).unwrap().dev() as i32;
        let since = checkpoint(device).unwrap();
        std::fs::write(root.join("busy/deep/old"), "longer").unwrap();
        let on_disk = |path: PathBuf| path.strip_prefix("/").unwrap().to_owned();
        let running = AtomicBool::new(false);
        let mut watcher = Watcher::start(device, since).unwrap();
        let (changes, next) = watcher.take(Duration::from_secs(20), &running).unwrap();
        assert!(changes.contains_key(&on_disk(root.join("busy/deep"))), "{changes:?}");
        assert!(!changes.contains_key(&on_disk(root.join("quiet"))));
        assert!(next.event_id > since.event_id);

        std::fs::write(root.join("quiet/new"), "x").unwrap();
        let (changes, _) = watcher.take(Duration::from_secs(20), &running).unwrap();
        assert!(changes.contains_key(&on_disk(root.join("quiet"))), "{changes:?}");
        // macOS may report `busy/deep` a second time here, which only costs an extra read.

        assert!(watcher.take(Duration::from_secs(20), &AtomicBool::new(true)).is_none());
        assert!(Watcher::start(device, Checkpoint { log: [0; 16], ..since }).is_none());
    }
}
