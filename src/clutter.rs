//! Finds folders that are heavy because of what they add up to: thousands of small build files
//! spread over a project. Works on the tree Folder Lens already measured, so it needs no scan.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::cleaner::is_forbidden_path;
use crate::config::AppConfig;
use crate::disk_usage::{DiskUsageReport, FolderNode};
use crate::scanner::{
    freshest_age_days, match_processes, snapshot_processes, to_utc, ChildEntry, CleanAction,
    ItemCategory, SafetyTier, ScanItem,
};

/// Projects whose build folders add up to less are not worth showing.
const MIN_PROJECT_BYTES: u64 = 50_000_000;
/// Smaller folders are not searched, which skips most of the tree.
const MIN_FOLDER_BYTES: u64 = 1_000_000;

pub const ID_PREFIX: &str = "found-";

/// Whether `name` inside `parent` is made by a build tool. A folder name alone proves nothing, so
/// the project file that recreates the folder must be there too.
fn is_regenerable(parent: &Path, name: &str) -> bool {
    let has = |files: &[&str]| files.iter().any(|f| parent.join(f).is_file());
    match name {
        "node_modules" | ".angular" | ".nx" | ".next" | ".turbo" => has(&["package.json"]),
        "target" => has(&["Cargo.toml", "pom.xml"]),
        "build" => has(&["build.gradle", "build.gradle.kts", "pubspec.yaml"]),
        ".gradle" => has(&["settings.gradle", "settings.gradle.kts", "build.gradle", "build.gradle.kts"]),
        ".dart_tool" => has(&["pubspec.yaml"]),
        "Pods" => has(&["Podfile"]),
        ".venv" | "venv" => parent.join(name).join("pyvenv.cfg").is_file(),
        "__pycache__" => true,
        "bin" | "obj" => fs::read_dir(parent).is_ok_and(|entries| {
            entries.flatten().any(|e| {
                e.path().extension().is_some_and(|x| x == "csproj" || x == "fsproj" || x == "vbproj")
            })
        }),
        _ => false,
    }
}

struct Found {
    path: PathBuf,
    size_bytes: u64,
    file_count: u64,
}

fn collect(node: &FolderNode, path: &Path, project: Option<&Path>, out: &mut BTreeMap<PathBuf, Vec<Found>>) {
    let is_repo = node.children.iter().any(|c| c.name.to_str() == Some(".git"));
    let project = project.or(is_repo.then_some(path));
    for child in &node.children {
        let Some(name) = child.name.to_str() else { continue };
        if child.size_bytes == 0 {
            continue;
        }
        let child_path = path.join(name);
        if is_regenerable(path, name) {
            out.entry(project.unwrap_or(path).to_path_buf()).or_default().push(Found {
                path: child_path,
                size_bytes: child.size_bytes,
                file_count: child.file_count,
            });
        } else if !name.starts_with('.') && child.size_bytes >= MIN_FOLDER_BYTES {
            // Tools keep their own programs in hidden folders (editor extensions, Node versions);
            // a `node_modules` there is part of the program.
            collect(child, &child_path, project, out);
        }
    }
}

/// When someone last worked on the project, from the files next to its build folders and from git.
/// Build folders, hidden files (`.DS_Store`) and git's index do not count: Finder and editors
/// touch them on their own. Git's log changes only with a commit, checkout or pull.
fn last_worked_on(project: &Path, folders: &[Found]) -> Option<SystemTime> {
    let mut parents: Vec<&Path> = folders.iter().filter_map(|f| f.path.parent()).collect();
    parents.push(project);
    parents.sort();
    parents.dedup();
    let nearby = parents.iter().filter_map(|p| fs::read_dir(p).ok()).flatten().flatten();
    let files = nearby
        .filter(|e| !e.file_name().as_encoded_bytes().starts_with(b"."))
        .filter_map(|e| e.metadata().ok()).filter(|m| m.is_file());
    let git = fs::metadata(project.join(".git/logs/HEAD")).ok();
    files.chain(git).filter_map(|m| m.modified().ok()).max()
}

/// One item per project under `home`, largest first. `known` are paths other items already clean.
pub fn find_clutter(report: &DiskUsageReport, home: &Path, known: &[PathBuf], cfg: &AppConfig) -> Vec<ScanItem> {
    if !cfg.is_builtin_enabled("project-builds") {
        return Vec::new();
    }
    let Some(names) = report.names_of(home) else { return Vec::new() };
    let Some((home_node, _)) = report.find(&names) else { return Vec::new() };
    let mut projects = BTreeMap::new();
    for child in &home_node.children {
        let Some(name) = child.name.to_str() else { continue };
        if name != "Library" && !name.starts_with('.') {
            collect(child, &home.join(name), None, &mut projects);
        }
    }

    let procs = snapshot_processes();
    let mut items = Vec::new();
    for (project, mut folders) in projects {
        folders.retain(|f| {
            !known.iter().any(|k| f.path.starts_with(k) || k.starts_with(&f.path))
                && !cfg.is_path_excluded(&f.path)
                && !is_forbidden_path(&f.path)
        });
        let size_bytes = folders.iter().map(|f| f.size_bytes).sum();
        if size_bytes < MIN_PROJECT_BYTES {
            continue;
        }
        folders.sort_by_key(|f| std::cmp::Reverse(f.size_bytes));
        let mut kinds: Vec<&str> = Vec::new();
        for name in folders.iter().filter_map(|f| f.path.file_name()?.to_str()) {
            if !kinds.contains(&name) {
                kinds.push(name);
            }
        }
        let name = project.file_name().unwrap_or_default().to_string_lossy();
        let count = folders.len();
        let worked_on = last_worked_on(&project, &folders);
        let path_text = project.to_string_lossy();
        // With the slash, so `app` does not match processes of `app-two`.
        let in_project = format!("{path_text}/");
        items.push(ScanItem {
            id: format!("{ID_PREFIX}{path_text}"),
            name: format!("{name}: {}", kinds.join(", ")),
            category: ItemCategory::ProjectBuild,
            safety: SafetyTier::Safe,
            description_vi: format!("{count} thư mục build và thư viện của dự án {name}. Mã nguồn không bị đụng tới; lần build sau sẽ tạo lại."),
            description_en: format!("{count} build and dependency folders of project {name}. Source code is not touched; the next build recreates them."),
            size_bytes,
            file_count: folders.iter().map(|f| f.file_count).sum(),
            last_modified: to_utc(worked_on),
            last_accessed: None,
            days_since_used: freshest_age_days(worked_on, None),
            used_by_summary: path_text.to_string(),
            active_processes: match_processes(&procs, &[&in_project]),
            top_children: folders
                .iter()
                .take(8)
                .map(|f| ChildEntry {
                    name: f.path.strip_prefix(&project).unwrap_or(&f.path).to_string_lossy().into_owned(),
                    path: f.path.clone(),
                    size_bytes: f.size_bytes,
                    days_since_used: None,
                })
                .collect(),
            action: CleanAction::RemovePaths(folders.into_iter().map(|f| f.path).collect()),
            display_path: project,
            // The user did not point us at these folders, so they choose.
            selected: false,
            requires_admin: false,
            is_sip_restricted: false,
        });
    }
    items.sort_by_key(|i| std::cmp::Reverse(i.size_bytes));
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk_usage::{scan_disk_usage, ScanProgress};

    fn write(path: PathBuf, bytes: usize) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![7u8; bytes]).unwrap();
    }

    #[test]
    fn many_small_build_files_add_up_to_one_item_per_project() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap();
        let app = home.join("code/app");
        write(app.join(".git/logs/HEAD"), 10);
        write(app.join(".DS_Store"), 10);
        for module in 0..30 {
            write(app.join(format!("m{module}/x.csproj")), 10);
            for file in 0..20 {
                write(app.join(format!("m{module}/bin/{file}.dll")), 100_000);
            }
        }
        write(app.join("web/package.json"), 10);
        write(app.join("web/node_modules/a/index.js"), 4_000_000);
        write(app.join("web/src/video.mp4"), 3_000_000);
        // No project file beside them: could be anything.
        write(home.join("photos/build/a.jpg"), 60_000_000);
        write(home.join(".editor/ext/package.json"), 10);
        write(home.join(".editor/ext/node_modules/a"), 60_000_000);
        write(home.join("tiny/package.json"), 10);
        write(home.join("tiny/node_modules/a"), 2_000_000);

        let old = SystemTime::now() - std::time::Duration::from_secs(100 * 86_400);
        let project_files = (0..30).map(|m| format!("m{m}/x.csproj"));
        for file in project_files.chain([".git/logs/HEAD".into(), "web/package.json".into()]) {
            fs::File::options().write(true).open(app.join(file)).unwrap().set_modified(old).unwrap();
        }

        let report = scan_disk_usage(&home, &ScanProgress::default()).unwrap();
        let mut cfg = AppConfig { excluded_paths: vec![], ..Default::default() };
        let items = find_clutter(&report, &home, &[], &cfg);
        assert_eq!(items.len(), 1, "{items:?}");
        let item = &items[0];
        assert_eq!(item.name, "app: node_modules, bin");
        assert_eq!((item.file_count, item.days_since_used, item.selected), (601, Some(100), false));
        assert!(item.size_bytes > 60_000_000);
        let CleanAction::RemovePaths(paths) = &item.action else { panic!() };
        assert_eq!(paths.len(), 31);
        assert!(paths.iter().all(|p| p.ends_with("bin") || p.ends_with("web/node_modules")));

        cfg.excluded_paths = vec![app.join("m0/bin").to_string_lossy().into_owned()];
        let CleanAction::RemovePaths(paths) = &find_clutter(&report, &home, &[app.join("web")], &cfg)
            .first().map(|i| i.action.clone()).unwrap_or(CleanAction::RemovePaths(vec![])) else { panic!() };
        assert!(!paths.contains(&app.join("m0/bin")) && !paths.contains(&app.join("web/node_modules")));
    }
}
