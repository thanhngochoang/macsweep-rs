//! Keeps the measured disk between launches. The tree can hold a million folders, so it is stored
//! in a compact binary form: numbers as LEB128, folders in depth-first order.

use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use crate::disk_usage::{DiskUsageReport, FolderNode};
use crate::fs_changes::Checkpoint;

/// Change this when the format or the meaning of the numbers changes; old files are then ignored.
const HEADER: &[u8; 8] = b"MSLENS01";

#[derive(Debug, Clone)]
pub struct Saved {
    pub report: DiskUsageReport,
    pub checkpoint: Checkpoint,
    /// Unix ms.
    pub measured_at: i64,
}

pub fn cache_path() -> Option<PathBuf> {
    Some(dirs::cache_dir()?.join("macsweep-rs/folder-lens.bin"))
}

pub fn save(path: &Path, report: &DiskUsageReport, checkpoint: Checkpoint, measured_at: i64) -> io::Result<()> {
    let mut out = HEADER.to_vec();
    out.extend(checkpoint.log);
    for number in [checkpoint.event_id, measured_at as u64, report.duration_ms] {
        put(&mut out, number);
    }
    put_bytes(&mut out, report.root_path.as_os_str().as_bytes());
    put_node(&mut out, &report.root);
    put(&mut out, report.links.len() as u64);
    for (inode, folder) in &report.links {
        put(&mut out, *inode);
        out.extend(folder.to_le_bytes());
    }

    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    // Written aside first, so a crash never leaves half a file. It lists all folder names of the
    // user, so nobody else may read it.
    let partial = path.with_extension("part");
    let _ = fs::remove_file(&partial);
    fs::File::options().write(true).create_new(true).mode(0o600).open(&partial)?.write_all(&out)?;
    fs::rename(partial, path)
}

/// `None` if there is no usable file.
pub fn load(path: &Path) -> Option<Saved> {
    let bytes = fs::read(path).ok()?;
    let mut input = Reader(bytes.strip_prefix(HEADER)?);
    let log = input.take(16)?.try_into().ok()?;
    let event_id = input.number()?;
    let measured_at = input.number()? as i64;
    let duration_ms = input.number()?;
    let root_path = PathBuf::from(input.name()?);
    let mut unreadable = 0;
    let root = input.node(&mut unreadable, 0)?;
    let mut links = std::collections::HashMap::new();
    for _ in 0..input.number()? {
        links.insert(input.number()?, u64::from_le_bytes(input.take(8)?.try_into().ok()?));
    }
    let report = DiskUsageReport { root_path, root, unreadable, duration_ms, links, retired: Default::default() };
    input.0.is_empty().then_some(Saved { report, checkpoint: Checkpoint { log, event_id }, measured_at })
}

fn put(out: &mut Vec<u8>, mut number: u64) {
    while number >= 0x80 {
        out.push(number as u8 | 0x80);
        number >>= 7;
    }
    out.push(number as u8);
}

fn put_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    put(out, bytes.len() as u64);
    out.extend(bytes);
}

fn put_node(out: &mut Vec<u8>, node: &FolderNode) {
    put_bytes(out, node.name.as_bytes());
    put(out, node.inode);
    put(out, node.size_bytes);
    put(out, node.file_count);
    put(out, (node.children.len() as u64) << 1 | u64::from(node.unreadable));
    for child in &node.children {
        put_node(out, child);
    }
}

/// Every method returns `None` at the end of the data, so a damaged file cannot cause a panic.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        Some(taken)
    }

    fn number(&mut self) -> Option<u64> {
        let mut number = 0;
        for shift in (0..64).step_by(7) {
            let byte = self.take(1)?[0];
            number |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Some(number);
            }
        }
        None
    }

    fn name(&mut self) -> Option<&'a OsStr> {
        let len = self.number()?;
        self.take(len.try_into().ok()?).map(OsStr::from_bytes)
    }

    fn node(&mut self, unreadable: &mut u64, depth: u32) -> Option<FolderNode> {
        // Paths are at most 1024 bytes, so real trees stay far below this.
        if depth > 1024 {
            return None;
        }
        let mut node = FolderNode {
            name: self.name()?.into(),
            inode: self.number()?,
            size_bytes: self.number()?,
            file_count: self.number()?,
            ..Default::default()
        };
        let packed = self.number()?;
        node.unreadable = packed & 1 != 0;
        *unreadable += packed & 1;
        for _ in 0..packed >> 1 {
            node.children.push(self.node(unreadable, depth + 1)?);
        }
        node.children.shrink_to_fit();
        Some(node)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk_usage::{scan_disk_usage, ScanProgress};
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_saved_tree_loads_unchanged_and_damaged_files_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let tree = dir.path().join("tree");
        fs::create_dir_all(tree.join("có dấu/sub")).unwrap();
        fs::write(tree.join("có dấu/sub/a"), vec![1; 70_000]).unwrap();
        fs::hard_link(tree.join("có dấu/sub/a"), tree.join("b")).unwrap();
        let report = scan_disk_usage(&tree, &ScanProgress::default()).unwrap();
        let checkpoint = Checkpoint { log: [7; 16], event_id: u64::MAX - 1 };
        let file = dir.path().join("cache/lens.bin");
        save(&file, &report, checkpoint, 1_798_000_000_000).unwrap();
        save(&file, &report, checkpoint, 1_798_000_000_001).unwrap();
        assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);

        let saved = load(&file).unwrap();
        assert_eq!((saved.checkpoint, saved.measured_at), (checkpoint, 1_798_000_000_001));
        assert_eq!(format!("{:?}", saved.report.root), format!("{:?}", report.root));
        assert_eq!((saved.report.links, saved.report.root_path), (report.links, tree));

        let bytes = fs::read(&file).unwrap();
        for len in 0..bytes.len() {
            fs::write(&file, &bytes[..len]).unwrap();
            assert!(load(&file).is_none(), "cut to {len} bytes");
        }
        assert!(load(&dir.path().join("none")).is_none());
    }
}
