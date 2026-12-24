//! Read-only disk usage analysis: measures every folder on the data volume.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use rayon::prelude::*;

use crate::fs_changes::Changes;
use crate::scanner::DiskStats;

const DATA_VOLUME: &str = "/System/Volumes/Data";
/// `SF_DATALESS`: a cloud placeholder. Listing such a folder would make macOS download it.
const SF_DATALESS: u32 = 0x4000_0000;
/// Shared between the scanning thread and the UI.
#[derive(Debug, Default)]
pub struct ScanProgress {
    pub bytes: AtomicU64,
    pub cancelled: AtomicBool,
}

#[derive(Debug, Clone, Default)]
pub struct FolderNode {
    /// Name within the parent folder. The tree can hold a million folders, so full paths are
    /// built on demand by `DiskUsageReport::find`.
    pub name: Box<OsStr>,
    /// Tells a folder from another one that took its place.
    pub inode: u64,
    /// Physical size of everything below this folder.
    pub size_bytes: u64,
    pub file_count: u64,
    pub unreadable: bool,
    /// Every subfolder, largest first.
    pub children: Vec<FolderNode>,
}

#[derive(Debug, Clone)]
pub struct DiskUsageReport {
    pub root_path: PathBuf,
    pub root: FolderNode,
    pub unreadable: u64,
    /// Of the last full scan.
    pub duration_ms: u64,
    /// Which folder counts a file with several hard links: inode to `folder_key`.
    pub links: HashMap<u64, u64>,
    /// Keys of folders deleted since the last scan; their links can be counted elsewhere.
    pub retired: HashSet<u64>,
}

impl DiskUsageReport {
    /// Reads only the folders in `changes` again (paths relative to the root), plus new ones and
    /// those that could not be read before. Returns false if cancelled, which leaves the report
    /// half updated.
    ///
    /// Two things stay unnoticed until the next full scan: a file that grows while it is kept
    /// open, and a hard link whose counted twin was deleted.
    pub fn update(&mut self, changes: &Changes, progress: &ScanProgress) -> bool {
        let mut root_change = ChangeNode::default();
        mark_unreadable(&self.root, &mut root_change);
        for (folder, deep) in changes {
            let mut at = &mut root_change;
            for name in folder {
                at = at.below.entry(name.into()).or_default();
            }
            at.here = true;
            at.deep |= deep;
        }
        let Ok(meta) = fs::metadata(&self.root_path) else { return false };
        let retired = Mutex::new(std::mem::take(&mut self.retired));
        LENS_THREADS.install(|| list_changed(&self.root, &self.root_path, meta.dev(), &mut root_change, &retired, progress));
        let retired = retired.into_inner().unwrap_or_else(|e| e.into_inner());
        self.links.retain(|_, folder| !retired.contains(folder));

        let walker = Walker { device: meta.dev(), links: Mutex::new(std::mem::take(&mut self.links)), progress };
        LENS_THREADS.install(|| walker.apply(&mut self.root, &self.root_path, &root_change));
        self.links = walker.links.into_inner().unwrap_or_else(|e| e.into_inner());
        self.unreadable = count_unreadable(&self.root);
        !progress.cancelled.load(Ordering::Relaxed)
    }

    /// Takes a deleted file or folder out of the sizes, so the user need not measure again.
    pub fn remove(&mut self, names: &[String], size_bytes: u64) {
        let Some((name, parents)) = names.split_last() else { return };
        if self.find(parents).is_none() {
            return;
        }
        fn position(node: &FolderNode, name: &str) -> Option<usize> {
            node.children.iter().position(|c| c.name.to_string_lossy() == name)
        }
        let mut path = self.root_path.clone();
        path.extend(names);
        if let Some((node, _)) = self.find(names) {
            let mut keys = HashSet::new();
            folder_keys(node, &path, &mut keys);
            self.retired.extend(keys);
        }
        let removed = self.find(names).map(|(node, _)| (node.size_bytes, node.file_count));
        let (size, files) = removed.unwrap_or((size_bytes, 1));
        let mut node = &mut self.root;
        for i in 0..=parents.len() {
            node.size_bytes = node.size_bytes.saturating_sub(size);
            node.file_count = node.file_count.saturating_sub(files);
            let Some(parent) = parents.get(i) else { break };
            let Some(at) = position(node, parent) else { return };
            node = &mut node.children[at];
        }
        if let Some(at) = position(node, name) {
            node.children.remove(at);
        }
    }

    /// Like `remove`, for a folder deleted elsewhere in the app. Unknown paths are ignored.
    pub fn remove_folder(&mut self, path: &Path) -> bool {
        let known = self.names_of(path).filter(|names| !names.is_empty() && self.find(names).is_some());
        if let Some(names) = &known {
            self.remove(names, 0);
        }
        known.is_some()
    }

    /// The folder names leading to `path`, given as the user knows it (`/Users/...`).
    pub fn names_of(&self, path: &Path) -> Option<Vec<String>> {
        let inside = match path.strip_prefix(&self.root_path) {
            Ok(rest) => rest,
            Err(_) if self.root_path == Path::new(DATA_VOLUME) => path.strip_prefix("/").ok()?,
            Err(_) => return None,
        };
        Some(inside.iter().map(|n| n.to_string_lossy().into_owned()).collect())
    }

    /// Follows folder names down from the root. Returns the folder and its path.
    pub fn find(&self, names: &[String]) -> Option<(&FolderNode, PathBuf)> {
        let mut path = self.root_path.clone();
        let mut node = &self.root;
        for name in names {
            node = node.children.iter().find(|c| c.name.to_string_lossy() == name.as_str())?;
            path.push(node.name.as_ref());
        }
        Some((node, display_path(&path)))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub name: OsString,
    pub size_bytes: u64,
}

/// Lists the files directly inside `dir` with their physical size.
pub fn list_files(dir: &Path) -> io::Result<Vec<FileEntry>> {
    let mut files = Vec::new();
    bulk::for_each_entry(dir, |entry| {
        if let bulk::Kind::File { allocated, .. } = entry.kind {
            files.push(FileEntry {
                name: entry.name.to_owned(),
                size_bytes: allocated,
            });
        }
    })?;
    Ok(files)
}

/// Progress as (bytes read, fraction of the used space). Moves in steps of 1% of the disk's
/// capacity so the numbers stay readable, and stops short of 100% until the scan is done.
pub fn stepped_progress(read_bytes: u64, disk: &DiskStats) -> (u64, f32) {
    let step = (disk.total_bytes / 100).max(1);
    let shown = (read_bytes / step * step).min(disk.used_bytes);
    let fraction = shown as f32 / disk.used_bytes.max(1) as f32;
    (shown, fraction.min(0.99))
}

/// The volume holding all user-writable data. Scanning `/` instead would count it twice,
/// because macOS exposes the same folders through firmlinks (`/Users`, `/Applications`, ...).
pub fn data_volume_root() -> PathBuf {
    let data = PathBuf::from(DATA_VOLUME);
    if data.exists() {
        data
    } else {
        PathBuf::from("/")
    }
}

/// Measures `root`. Returns `None` if cancelled or if `root` cannot be read.
pub fn scan_disk_usage(root: &Path, progress: &ScanProgress) -> Option<DiskUsageReport> {
    let start = Instant::now();
    let device = fs::metadata(root).ok()?.dev();
    let walker = Walker { device, links: Mutex::default(), progress };
    fs::read_dir(root).ok()?;
    let tree = LENS_THREADS.install(|| walker.measure(root.to_path_buf(), Box::default(), 0));
    if progress.cancelled.load(Ordering::Relaxed) {
        return None;
    }
    Some(DiskUsageReport {
        root_path: root.to_path_buf(),
        unreadable: count_unreadable(&tree),
        root: tree,
        duration_ms: start.elapsed().as_millis() as u64,
        links: walker.links.into_inner().unwrap_or_else(|e| e.into_inner()),
        retired: HashSet::new(),
    })
}

type Threads = LazyLock<rayon::ThreadPool>;
/// Two groups, so that measuring the whole disk does not hold up a cleanup scan.
static LENS_THREADS: Threads = LazyLock::new(new_threads);
static MEASURE_THREADS: Threads = LazyLock::new(new_threads);

fn new_threads() -> rayon::ThreadPool {
    // Nested work stealing on deep trees needs more stack than the default.
    rayon::ThreadPoolBuilder::new().stack_size(16 * 1024 * 1024).build().expect("start scan threads")
}

/// What a file or folder adds up to.
#[derive(Debug, Clone, Default)]
pub struct Totals {
    pub size_bytes: u64,
    pub file_count: u64,
    pub latest_mtime: Option<SystemTime>,
    pub latest_atime: Option<SystemTime>,
}

impl Totals {
    fn file(size_bytes: u64, mtime: SystemTime, atime: SystemTime) -> Self {
        Self { size_bytes, file_count: 1, latest_mtime: Some(mtime), latest_atime: Some(atime) }
    }

    pub fn plus(mut self, other: &Self) -> Self {
        self.size_bytes += other.size_bytes;
        self.file_count += other.file_count;
        self.latest_mtime = self.latest_mtime.max(other.latest_mtime);
        self.latest_atime = self.latest_atime.max(other.latest_atime);
        self
    }
}

/// Measures `path` on all cores. Returns its total and the total of each entry directly inside.
pub fn measure(path: &Path) -> (Totals, Vec<(OsString, Totals)>) {
    let Ok(meta) = fs::metadata(path) else { return Default::default() };
    let times = (meta.modified().unwrap_or(UNIX_EPOCH), meta.accessed().unwrap_or(UNIX_EPOCH));
    if !meta.is_dir() {
        return (Totals::file(meta.blocks() * 512, times.0, times.1), Vec::new());
    }
    let seen_links = Mutex::new(HashSet::new());
    let children = MEASURE_THREADS.install(|| measure_entries(path, meta.dev(), &seen_links));
    let mut total = children.iter().fold(Totals::default(), |sum, (_, t)| sum.plus(t));
    if total.latest_mtime.is_none() {
        (total.latest_mtime, total.latest_atime) = (Some(times.0), Some(times.1));
    }
    (total, children)
}

fn measure_entries(dir: &Path, device: u64, seen_links: &Mutex<HashSet<u64>>) -> Vec<(OsString, Totals)> {
    let mut entries = Vec::new();
    let mut subdirs = Vec::new();
    // A folder that cannot be read counts as empty.
    let _ = bulk::for_each_entry(dir, |entry| match entry.kind {
        bulk::Kind::Dir { is_mount } => {
            if !is_mount && entry.device == device && entry.flags & SF_DATALESS == 0 {
                subdirs.push(entry.name.to_owned());
            }
        }
        bulk::Kind::File { links, allocated } => {
            let first = links < 2 || seen_links.lock().unwrap_or_else(|e| e.into_inner()).insert(entry.inode);
            let size = if first { allocated } else { 0 };
            entries.push((entry.name.to_owned(), Totals::file(size, entry.mtime, entry.atime)));
        }
        bulk::Kind::Other => {}
    });
    let folders = subdirs.into_par_iter().map(|name| {
        let inside = measure_entries(&dir.join(&name), device, seen_links);
        let total = inside.iter().fold(Totals::default(), |sum, (_, t)| sum.plus(t));
        (name, total)
    });
    entries.par_extend(folders);
    entries
}

/// The entries directly inside a folder.
#[derive(Default)]
struct Listing {
    /// Files without other hard links.
    size_bytes: u64,
    file_count: u64,
    /// Inode and size of each file with several hard links.
    linked: Vec<(u64, u64)>,
    subdirs: Vec<(Box<OsStr>, u64)>,
    unreadable: bool,
}

fn list(dir: &Path, device: u64) -> Listing {
    let mut out = Listing::default();
    let read = bulk::for_each_entry(dir, |entry| match entry.kind {
        bulk::Kind::Dir { is_mount } => {
            let same_volume = !is_mount && entry.device == device;
            if same_volume && entry.flags & SF_DATALESS == 0 {
                out.subdirs.push((entry.name.into(), entry.inode));
            }
        }
        // Allocated blocks, so sparse files and cloud placeholders report real usage.
        bulk::Kind::File { links, allocated } if links < 2 => {
            out.size_bytes += allocated;
            out.file_count += 1;
        }
        bulk::Kind::File { allocated, .. } => out.linked.push((entry.inode, allocated)),
        bulk::Kind::Other => {}
    });
    // A folder deleted a moment ago is not a permission problem.
    out.unreadable = read.is_err_and(|e| e.kind() != io::ErrorKind::NotFound);
    out
}

/// Folders to read again, as a tree.
#[derive(Default)]
struct ChangeNode {
    here: bool,
    deep: bool,
    listing: Option<Listing>,
    below: HashMap<Box<OsStr>, ChangeNode>,
}

/// FNV-1a. The result is stored on disk, so it must not change between versions.
fn folder_key(path: &Path) -> u64 {
    path.as_os_str().as_bytes().iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

fn folder_keys(node: &FolderNode, path: &Path, out: &mut HashSet<u64>) {
    out.insert(folder_key(path));
    for child in &node.children {
        folder_keys(child, &path.join(child.name.as_ref()), out);
    }
}

fn count_unreadable(node: &FolderNode) -> u64 {
    u64::from(node.unreadable) + node.children.iter().map(count_unreadable).sum::<u64>()
}

/// The log does not tell when the user grants access, so these folders are always tried again.
/// Returns whether there are any.
fn mark_unreadable(node: &FolderNode, change: &mut ChangeNode) -> bool {
    change.here |= node.unreadable;
    for child in &node.children {
        let mut below = ChangeNode::default();
        if mark_unreadable(child, &mut below) {
            change.below.insert(child.name.clone(), below);
        }
    }
    change.here || !change.below.is_empty()
}

/// First half of an update: lists the changed folders and collects the keys of all folders that are
/// gone or read again. Only then is it known which hard links are free to be counted elsewhere,
/// for example in a folder that was moved.
fn list_changed(
    node: &FolderNode,
    path: &Path,
    device: u64,
    change: &mut ChangeNode,
    retired: &Mutex<HashSet<u64>>,
    progress: &ScanProgress,
) {
    if progress.cancelled.load(Ordering::Relaxed) {
        return;
    }
    let retire = |node: &FolderNode, path: &Path| {
        let mut keys = HashSet::new();
        folder_keys(node, path, &mut keys);
        retired.lock().unwrap_or_else(|e| e.into_inner()).extend(keys);
    };
    if change.deep {
        return retire(node, path);
    }
    let children: HashMap<&OsStr, &FolderNode> = node.children.iter().map(|c| (c.name.as_ref(), c)).collect();
    // A change in a folder we do not know means that this one changed as well.
    if change.here || change.below.keys().any(|name| !children.contains_key(name.as_ref())) {
        let listing = list(path, device);
        let now: HashMap<&OsStr, u64> = listing.subdirs.iter().map(|(n, inode)| (n.as_ref(), *inode)).collect();
        for child in &node.children {
            if now.get(child.name.as_ref()) != Some(&child.inode) {
                retire(child, &path.join(child.name.as_ref()));
            }
        }
        retired.lock().unwrap_or_else(|e| e.into_inner()).insert(folder_key(path));
        change.listing = Some(listing);
    }
    change.below.par_iter_mut().for_each(|(name, below)| {
        if let Some(child) = children.get(name.as_ref()) {
            list_changed(child, &path.join(name.as_ref()), device, below, retired, progress);
        }
    });
}

struct Walker<'a> {
    device: u64,
    /// See `DiskUsageReport::links`.
    links: Mutex<HashMap<u64, u64>>,
    progress: &'a ScanProgress,
}

impl Walker<'_> {
    fn measure(&self, dir: PathBuf, name: Box<OsStr>, inode: u64) -> FolderNode {
        let mut node = FolderNode { name, inode, ..Default::default() };
        if self.progress.cancelled.load(Ordering::Relaxed) {
            return node;
        }
        let listing = list(&dir, self.device);
        node.unreadable = listing.unreadable;
        (node.size_bytes, node.file_count) = self.own_totals(&dir, &listing);
        self.progress.bytes.fetch_add(node.size_bytes, Ordering::Relaxed);
        node.children = listing
            .subdirs
            .into_par_iter()
            .map(|(name, inode)| self.measure(dir.join(name.as_ref()), name, inode))
            .collect();
        node.add_children();
        node
    }

    /// Size and number of the files directly inside `dir`. A file with several hard links counts
    /// in the first folder that asks.
    fn own_totals(&self, dir: &Path, listing: &Listing) -> (u64, u64) {
        let mut totals = (listing.size_bytes, listing.file_count);
        if !listing.linked.is_empty() {
            let key = folder_key(dir);
            let mut links = self.links.lock().unwrap_or_else(|e| e.into_inner());
            for (inode, size) in &listing.linked {
                if let Entry::Vacant(free) = links.entry(*inode) {
                    free.insert(key);
                    totals.0 += size;
                    totals.1 += 1;
                }
            }
        }
        totals
    }

    /// Second half of an update.
    fn apply(&self, node: &mut FolderNode, path: &Path, change: &ChangeNode) {
        if self.progress.cancelled.load(Ordering::Relaxed) {
            return;
        }
        if change.deep {
            *node = self.measure(path.to_path_buf(), std::mem::take(&mut node.name), node.inode);
            return;
        }
        let below: (u64, u64) = node.children.iter().fold((0, 0), |s, c| (s.0 + c.size_bytes, s.1 + c.file_count));
        let mut own = (node.size_bytes.saturating_sub(below.0), node.file_count.saturating_sub(below.1));

        let mut known: HashMap<Box<OsStr>, FolderNode> = HashMap::new();
        let mut kept = std::mem::take(&mut node.children);
        let mut new = Vec::new();
        if let Some(listing) = &change.listing {
            own = self.own_totals(path, listing);
            node.unreadable = listing.unreadable;
            known.extend(kept.drain(..).map(|c| (c.name.clone(), c)));
            for (name, inode) in &listing.subdirs {
                match known.remove(name) {
                    Some(child) if child.inode == *inode => kept.push(child),
                    _ => new.push((name.clone(), *inode)),
                }
            }
        }
        kept.par_iter_mut().for_each(|child| {
            if let Some(change) = change.below.get(&child.name) {
                let path = path.join(child.name.as_ref());
                self.apply(child, &path, change);
            }
        });
        kept.par_extend(new.into_par_iter().map(|(name, inode)| self.measure(path.join(name.as_ref()), name, inode)));
        node.children = kept;
        (node.size_bytes, node.file_count) = own;
        node.add_children();
    }
}

impl FolderNode {
    /// Turns the totals of the files directly inside into those of everything below.
    fn add_children(&mut self) {
        for child in &self.children {
            self.size_bytes += child.size_bytes;
            self.file_count += child.file_count;
        }
        self.children.sort_by_key(|c| std::cmp::Reverse(c.size_bytes));
    }
}

/// Directory listing through `getattrlistbulk`, which returns names and sizes for many entries per
/// system call. `read_dir` plus `metadata` needs one extra call for every file.
mod bulk {
    use std::ffi::OsStr;
    use std::fs::File;
    use std::io;
    use std::mem::size_of;
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use libc::{attribute_set_t, attrlist, attrreference_t};

    // From <sys/attr.h> and <sys/vnode.h>.
    const ATTR_CMN_ERROR: u32 = 0x2000_0000;
    const VREG: u32 = 1;
    const VDIR: u32 = 2;

    pub enum Kind {
        File { links: u32, allocated: u64 },
        Dir { is_mount: bool },
        Other,
    }

    pub struct Entry<'a> {
        pub name: &'a OsStr,
        pub device: u64,
        pub inode: u64,
        pub flags: u32,
        pub mtime: SystemTime,
        pub atime: SystemTime,
        pub kind: Kind,
    }

    /// Reads the packed attributes of one entry in order.
    struct Cursor<'a> {
        entry: &'a [u8],
        pos: usize,
    }

    impl Cursor<'_> {
        /// Returns zeroes when `present` is false, or when the entry is shorter than expected.
        fn take<const N: usize>(&mut self, present: bool) -> [u8; N] {
            let mut out = [0; N];
            if present {
                if let Some(bytes) = self.entry.get(self.pos..self.pos + N) {
                    out.copy_from_slice(bytes);
                }
                self.pos += N;
            }
            out
        }

        fn u32(&mut self, present: bool) -> u32 {
            u32::from_ne_bytes(self.take(present))
        }

        fn u64(&mut self, present: bool) -> u64 {
            u64::from_ne_bytes(self.take(present))
        }

        /// A `timespec`.
        fn time(&mut self, present: bool) -> SystemTime {
            let (secs, nanos) = (self.u64(present), self.u64(present));
            let since_epoch = Duration::new(secs.min(i32::MAX as u64 * 2), nanos.min(999_999_999) as u32);
            UNIX_EPOCH + since_epoch
        }
    }

    fn parse(entry: &[u8]) -> Option<Entry<'_>> {
        let mut c = Cursor { entry, pos: size_of::<u32>() };
        let common = c.u32(true);
        let _volume = c.u32(true);
        let dir = c.u32(true);
        let file = c.u32(true);
        let _fork = c.u32(true);
        // The kernel packs only the attributes it returned: the error first, then by bit order.
        if c.u32(common & ATTR_CMN_ERROR != 0) != 0 {
            return None;
        }
        let name_ref = c.pos;
        let has_name = common & libc::ATTR_CMN_NAME != 0;
        let name_offset = c.u32(has_name) as i32;
        let name_len = c.u32(has_name) as usize;
        let device = c.u32(common & libc::ATTR_CMN_DEVID != 0);
        let object = c.u32(common & libc::ATTR_CMN_OBJTYPE != 0);
        let mtime = c.time(common & libc::ATTR_CMN_MODTIME != 0);
        let atime = c.time(common & libc::ATTR_CMN_ACCTIME != 0);
        let flags = c.u32(common & libc::ATTR_CMN_FLAGS != 0);
        let inode = c.u64(common & libc::ATTR_CMN_FILEID != 0);
        let mount_status = c.u32(dir & libc::ATTR_DIR_MOUNTSTATUS != 0);
        let links = c.u32(file & libc::ATTR_FILE_LINKCOUNT != 0);
        let allocated = c.u64(file & libc::ATTR_FILE_ALLOCSIZE != 0);

        // The length includes the terminating NUL.
        let start = name_ref.checked_add_signed(name_offset as isize)?;
        let name = entry.get(start..start + name_len.checked_sub(1)?)?;
        Some(Entry {
            name: OsStr::from_bytes(name),
            device: device as i32 as u64,
            inode,
            flags,
            mtime,
            atime,
            kind: match object {
                VREG => Kind::File { links, allocated },
                VDIR => Kind::Dir { is_mount: mount_status != 0 },
                _ => Kind::Other,
            },
        })
    }

    /// Calls `f` for every entry of `dir`. Symlinks are reported as `Other`, never followed.
    pub fn for_each_entry(dir: &Path, mut f: impl FnMut(Entry<'_>)) -> io::Result<()> {
        const _: () = assert!(size_of::<attribute_set_t>() == 20 && size_of::<attrreference_t>() == 8);
        let file = File::open(dir)?;
        // SAFETY: `attrlist` is plain data for which all zeroes is valid.
        let mut wanted: attrlist = unsafe { std::mem::zeroed() };
        wanted.bitmapcount = libc::ATTR_BIT_MAP_COUNT;
        wanted.commonattr = libc::ATTR_CMN_RETURNED_ATTRS
            | ATTR_CMN_ERROR
            | libc::ATTR_CMN_NAME
            | libc::ATTR_CMN_DEVID
            | libc::ATTR_CMN_OBJTYPE
            | libc::ATTR_CMN_MODTIME
            | libc::ATTR_CMN_ACCTIME
            | libc::ATTR_CMN_FLAGS
            | libc::ATTR_CMN_FILEID;
        wanted.dirattr = libc::ATTR_DIR_MOUNTSTATUS;
        wanted.fileattr = libc::ATTR_FILE_LINKCOUNT | libc::ATTR_FILE_ALLOCSIZE;

        // u64 elements keep the buffer aligned for the kernel.
        let mut buf = vec![0u64; 8 * 1024];
        loop {
            // SAFETY: `wanted` and `buf` are live, and the size passed is the size of `buf`.
            let count = unsafe {
                libc::getattrlistbulk(
                    file.as_raw_fd(),
                    (&raw mut wanted).cast(),
                    buf.as_mut_ptr().cast(),
                    size_of::<u64>() * buf.len(),
                    0,
                )
            };
            if count == 0 {
                return Ok(());
            }
            if count < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: any initialized u64 slice can be viewed as bytes.
            let bytes = unsafe {
                std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), size_of::<u64>() * buf.len())
            };
            let mut pos = 0;
            for _ in 0..count {
                let Some(len) = bytes.get(pos..pos + 4) else { break };
                let len = u32::from_ne_bytes([len[0], len[1], len[2], len[3]]) as usize;
                let Some(entry) = bytes.get(pos..pos + len) else { break };
                if let Some(entry) = parse(entry) {
                    f(entry);
                }
                pos += len;
            }
        }
    }
}

/// Turns `/System/Volumes/Data/Users/x` into the familiar `/Users/x` when both are the same folder.
fn display_path(path: &Path) -> PathBuf {
    if let Ok(rest) = path.strip_prefix(DATA_VOLUME) {
        let short = Path::new("/").join(rest);
        if let (Ok(a), Ok(b)) = (fs::symlink_metadata(path), fs::symlink_metadata(&short)) {
            if a.ino() == b.ino() && a.dev() == b.dev() {
                return short;
            }
        }
    }
    path.to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;
    use tempfile::tempdir;

    const MB: usize = 1_000_000;

    fn write(path: PathBuf, bytes: usize) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![7u8; bytes]).unwrap();
    }

    fn scan(root: &Path) -> DiskUsageReport {
        scan_disk_usage(root, &ScanProgress::default()).expect("scan finishes")
    }

    fn assert_close(actual: u64, expected: usize) {
        assert!(actual.abs_diff(expected as u64) < 200_000, "{actual} is not close to {expected}");
    }

    #[test]
    fn keeps_every_folder_sorted_largest_first() {
        let dir = tempdir().unwrap();
        write(dir.path().join("small/a.bin"), 2 * MB);
        write(dir.path().join("big/deep/b.bin"), 5 * MB);
        write(dir.path().join("tiny/c.bin"), 10);
        fs::create_dir(dir.path().join("empty")).unwrap();

        let report = scan(dir.path());

        assert_close(report.root.size_bytes, 7 * MB);
        assert_eq!(report.root.file_count, 3);
        let names: Vec<_> = report.root.children.iter().map(|c| c.name.to_str().unwrap()).collect();
        assert_eq!(names, ["big", "small", "tiny", "empty"]);
        let (deep, path) = report.find(&["big".into(), "deep".into()]).unwrap();
        assert_eq!(path, dir.path().join("big/deep"));
        assert_close(deep.size_bytes, 5 * MB);
        assert!(report.find(&["big".into(), "gone".into()]).is_none());
    }

    #[test]
    fn lists_only_the_files_directly_inside() {
        let dir = tempdir().unwrap();
        write(dir.path().join("tên có dấu.bin"), MB);
        write(dir.path().join("sub/hidden.bin"), MB);
        let files = list_files(dir.path()).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, "tên có dấu.bin");
        assert_close(files[0].size_bytes, MB);
        assert!(list_files(&dir.path().join("missing")).is_err());
    }

    #[test]
    fn reads_folders_larger_than_one_kernel_batch() {
        let dir = tempdir().unwrap();
        for i in 0..3000 {
            fs::write(dir.path().join(format!("file-with-a-longer-name-{i}")), b"x").unwrap();
        }
        assert_eq!(list_files(dir.path()).unwrap().len(), 3000);
        assert_eq!(scan(dir.path()).root.file_count, 3000);
    }

    #[test]
    fn removing_an_entry_updates_every_folder_above_it() {
        let dir = tempdir().unwrap();
        write(dir.path().join("a/b/f.bin"), 2 * MB);
        write(dir.path().join("a/g.bin"), MB);
        let mut report = scan(dir.path());
        let names = |path: &str| path.split('/').map(String::from).collect::<Vec<_>>();
        report.remove(&names("a/b"), 0);
        let a = report.find(&names("a")).unwrap().0;
        assert_close(a.size_bytes, MB);
        assert_eq!((a.file_count, a.children.len()), (1, 0));
        let g = a.size_bytes;
        report.remove(&names("a/g.bin"), g);
        assert_eq!((report.root.size_bytes, report.root.file_count), (0, 0));
        report.remove(&names("gone/x"), 1);
    }

    #[test]
    fn measure_adds_up_each_entry() {
        let dir = tempdir().unwrap();
        write(dir.path().join("a/b/f.bin"), 2 * MB);
        write(dir.path().join("g.bin"), MB);
        fs::hard_link(dir.path().join("g.bin"), dir.path().join("link.bin")).unwrap();
        symlink("/usr", dir.path().join("usr")).unwrap();
        let old = UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        for file in ["a/b/f.bin", "g.bin"] {
            let file = fs::File::options().write(true).open(dir.path().join(file)).unwrap();
            file.set_times(fs::FileTimes::new().set_modified(old).set_accessed(old)).unwrap();
        }
        let (total, mut children) = measure(dir.path());
        assert_close(total.size_bytes, 3 * MB);
        assert_eq!((total.file_count, total.latest_mtime), (3, Some(old)));
        children.sort_by_key(|(name, _)| name.clone());
        assert_eq!(children.iter().map(|(n, _)| n.to_str().unwrap()).collect::<Vec<_>>(), ["a", "g.bin", "link.bin"]);
        assert_close(children[0].1.size_bytes, 2 * MB);
        assert_close(measure(&dir.path().join("g.bin")).0.size_bytes, MB);
        assert_eq!(measure(&dir.path().join("gone")).0.file_count, 0);
    }

    /// Folder names with their sizes and counts, for comparing trees.
    fn flat(node: &FolderNode, path: &str, out: &mut Vec<(String, u64, u64, bool)>) {
        out.push((path.into(), node.size_bytes, node.file_count, node.unreadable));
        for child in &node.children {
            flat(child, &format!("{path}/{}", child.name.to_string_lossy()), out);
        }
        out.sort();
    }

    #[test]
    fn update_gives_the_same_tree_as_a_full_scan() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempdir().unwrap();
        let root = dir.path();
        for file in ["keep/a/x", "keep/b/x", "gone/deep/x", "moved/in/x", "swap/old/x", "swapped/x", "locked/x"] {
            write(root.join(file), MB / 10);
        }
        write(root.join("moved/in/twin"), MB);
        fs::hard_link(root.join("moved/in/twin"), root.join("moved/twin2")).unwrap();
        let lock = |mode| fs::set_permissions(root.join("locked"), fs::Permissions::from_mode(mode)).unwrap();
        lock(0o000);
        let mut report = scan(root);
        assert_eq!(report.unreadable, 1);

        lock(0o755);
        write(root.join("keep/a/x"), MB); // grows in place
        write(root.join("keep/new/sub/y"), MB / 2);
        fs::remove_dir_all(root.join("gone")).unwrap();
        fs::rename(root.join("moved"), root.join("keep/b/moved")).unwrap();
        fs::remove_dir_all(root.join("swap")).unwrap();
        fs::rename(root.join("swapped"), root.join("swap")).unwrap();
        fs::write(root.join("keep/b/x"), "").unwrap(); // the log mentions only some changes
        let changes = ["", "keep", "keep/a", "keep/b", "keep/new/sub", "gone/deep"].map(|p| (PathBuf::from(p), false));
        assert!(report.update(&changes.into(), &ScanProgress::default()));

        let (mut updated, mut fresh) = (Vec::new(), Vec::new());
        flat(&report.root, "", &mut updated);
        flat(&scan(root).root, "", &mut fresh);
        // Either folder may count the hard link, so compare the sizes that include both.
        let both = |list: Vec<(String, u64, u64, bool)>| -> Vec<_> {
            list.into_iter().filter(|f| f.0 != "/keep/b/moved/in").collect()
        };
        assert_eq!(both(updated), both(fresh));
        assert_eq!(report.unreadable, 0);

        write(root.join("keep/a/deep/er/z"), MB);
        assert!(report.update(&[(PathBuf::from("keep"), true)].into(), &ScanProgress::default()));
        assert_eq!(report.root.size_bytes, scan(root).root.size_bytes);

        let cancelled = ScanProgress::default();
        cancelled.cancelled.store(true, Ordering::Relaxed);
        assert!(!report.update(&Changes::new(), &cancelled));
    }

    #[test]
    fn progress_moves_in_steps_of_one_percent_of_the_disk() {
        const GB: u64 = 1_000_000_000;
        let disk = DiskStats { total_bytes: 500 * GB, used_bytes: 400 * GB, available_bytes: 100 * GB };
        assert_eq!(stepped_progress(4 * GB, &disk), (0, 0.0));
        assert_eq!(stepped_progress(9 * GB, &disk).0, 5 * GB);
        assert_eq!(stepped_progress(204 * GB, &disk), (200 * GB, 0.5));
        assert_eq!(stepped_progress(450 * GB, &disk), (400 * GB, 0.99));
    }

    #[test]
    fn counts_hard_links_once() {
        let dir = tempdir().unwrap();
        write(dir.path().join("a/file.bin"), 5 * MB);
        fs::create_dir(dir.path().join("b")).unwrap();
        fs::hard_link(dir.path().join("a/file.bin"), dir.path().join("b/file.bin")).unwrap();
        assert_close(scan(dir.path()).root.size_bytes, 5 * MB);
    }

    #[test]
    fn does_not_follow_symlinks() {
        let outside = tempdir().unwrap();
        write(outside.path().join("file.bin"), 5 * MB);
        let dir = tempdir().unwrap();
        write(dir.path().join("own.bin"), MB);
        symlink(outside.path(), dir.path().join("link")).unwrap();
        assert_close(scan(dir.path()).root.size_bytes, MB);
    }

    #[test]
    fn unreadable_folder_is_counted_and_does_not_stop_the_scan() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempdir().unwrap();
        write(dir.path().join("ok/a.bin"), MB);
        let locked = dir.path().join("locked");
        fs::create_dir(&locked).unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let report = scan(dir.path());
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(report.unreadable, 1);
        assert_close(report.root.size_bytes, MB);
    }

    #[test]
    fn cancelled_scan_returns_nothing() {
        let dir = tempdir().unwrap();
        write(dir.path().join("a.bin"), MB);
        let progress = ScanProgress::default();
        assert!(scan_disk_usage(dir.path(), &progress).is_some());
        progress.cancelled.store(true, Ordering::Relaxed);
        assert!(scan_disk_usage(dir.path(), &progress).is_none());
    }

    #[test]
    fn display_path_uses_the_familiar_location() {
        assert_eq!(display_path(Path::new("/System/Volumes/Data/Users")), Path::new("/Users"));
        assert_eq!(
            display_path(Path::new("/System/Volumes/Data/no-such-folder")),
            Path::new("/System/Volumes/Data/no-such-folder")
        );
        assert_eq!(display_path(Path::new("/tmp/x")), Path::new("/tmp/x"));
    }
}
