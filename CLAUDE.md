# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

MacSweep AI is a macOS-only disk cleaner for developers: a Rust crate with a web UI (React + TypeScript in `ui/`) shown in a Tauri window. The library is `macsweep` (`src/lib.rs`), the binary is `macsweep-rs` (`src/main.rs`).

## Commands

```bash
npm --prefix ui install                                 # once, before the first cargo build
cargo run                                               # build the web UI and launch the app
npm --prefix ui run dev                                 # the UI alone in a browser, with sample data (src/mock.ts)
npm --prefix ui test                                    # UI logic tests (vitest)
ui/node_modules/.bin/tauri build --bundles app          # release .app in target/release/bundle/macos
cargo run -- --check-notify                             # headless read-only scan + macOS notification (what the LaunchAgent runs)
RUST_LOG=macsweep=debug cargo run                       # override the default log filter "warn,macsweep=info"
cargo clippy --all-targets                              # reports no warnings; keep it that way

cargo test --lib -- --skip scans_at_least_one_app       # fast loop, about 1 s once built
cargo test --lib scans_at_least_one_app                 # the slow test: measures every installed app, 20 s or more
cargo test --lib cleaner::tests                         # one module
cargo test --lib blocks_symlink_escape_to_system_dir    # one test
```

- Rust is pinned to 1.101.0 (released 2026-12-24) in `rust-toolchain.toml`, and `rust-version` in `Cargo.toml` rejects older compilers. Only rustup's `cargo` reads the pin. If Homebrew's `cargo` comes first in `PATH`, commands fail with "requires rustc 1.101"; run them with `PATH="$HOME/.cargo/bin:$PATH"`.
- All tests are inline `#[cfg(test)]` modules. Several read the real machine (installed apps, disk stats, home directory).
- The tree is not `rustfmt`-clean, so a blanket `cargo fmt` produces a large unrelated diff.
- The GUI operates on the real home directory: it scans on startup by default, and Clean, Force Delete and Uninstall act on real files.
- `build.rs` runs `npm run build` whenever `ui/src` changes, so Rust-only commands also need `ui/node_modules`.
- For the dev server preview: `#light` in the URL shows the light theme.

## Architecture

### Flow: scan → classify → clean

1. `scanner::run_full_scan` turns enabled targets into `SpecTarget`s (`build_spec_targets`), measures them in parallel with rayon, and returns a `ScanReport` of `ScanItem`s. Docker items and APFS snapshots are appended separately. Items under 1 MB are dropped.
2. `ai::analyze_item` produces an `AiAnalysis` for each item. Verdicts are advisory: they do not change `ScanItem.selected`, which the scanner sets from `SafetyTier`, admin/SIP flags and running processes.
3. Every deletion, including app uninstalls, goes through `clean_queue::CleanQueue` via `Controller::enqueue`. `cleaner::execute_clean_item` or `execute_force_clean_item` dispatches on `ScanItem.action` (`CleanAction`). Runs are recorded in the history file (latest 100).

`CleanAction` decides how an item can be removed. `AdminForceRemove` is refused by the normal clean path and only works through Force Delete (native admin prompt via `osascript`). `SipManaged` can never be deleted by the app; the user is sent to System Settings.

### Cleanup queue

`clean_queue.rs` runs one `CleanTask` at a time; the UI stays usable and can add more. Queued items are keyed by ID and cannot be added twice.

- A task keeps the `DeleteMode` the user confirmed, but takes the rest of the config (exclusions, protections) when it starts.
- Stopping takes effect between items, never in the middle of one. `Controller::shutdown` signals a stop when the app quits, because dropping the tokio runtime waits for running blocking work.
- Scan data may be old when a task runs, so check a PID with `pid_still_runs` before killing it.
- The rescan happens once the queue is empty, and the UI keeps the user's checkboxes by ID (`choices`, `relatedChoices` in `ui/src/store.ts`).

### Adding a scan target

A built-in target lives in two places in `src/scanner.rs`: metadata in `BUILTIN_TARGETS` (drives the Settings toggles) and the actual paths in `build_spec_targets`, gated by `cfg.is_builtin_enabled("<id>")`. The gate ID must match the metadata ID, although one gate may emit several items with their own IDs. Item IDs also key the AI results and the learned feedback, so renaming one loses the user's feedback for it.

`proc_keywords` are case-insensitive substrings matched against each process's full command line, so short or generic words cause false "in use" matches.

### Project clutter

`clutter.rs` finds build and dependency folders in the tree Space Lens measured, and adds them up into one item per project (IDs start with `found-`), because thousands of small files matter as much as one large file. It runs after a disk measurement and after each scan (`Controller::add_clutter`), so it finds nothing until the disk has been measured.

- A folder counts only if the project file that recreates it is next to it. Hidden folders and `~/Library` are skipped: a `node_modules` there belongs to an installed tool.
- The items are never preselected. `display_path` is the project folder, only for display: what gets deleted is in `action`.

### Deletion safety

- `cleaner::is_forbidden_path` is the hard blocklist. It checks both the raw and the canonicalized path to stop symlink escapes. Every deletion of scan items must go through it, together with `cfg.is_path_excluded` (user exclusions; also true for a folder that contains an excluded path).
- Force Delete bypasses the blocklist only for the exact paths in `is_allowlisted_admin_cleanup_path`.
- `EmptyTrash` always deletes permanently, regardless of `DeleteMode`.
- `uninstaller.rs` is a separate deletion path. Every path must pass `uninstall_block_reason`: its own allowlist (`is_valid_app_uninstall_path`) plus `is_forbidden_path` and the user's exclusions.
- Don't add scan targets under blocked paths (e.g. `~/Library/Messages`): the cleaner refuses them, so the user sees an item that can never be cleaned.

### Space Lens (whole-disk usage)

`disk_usage.rs` (view in `ui/src/screens/Lens.tsx`, "Space Lens" in both languages) shows one folder at a time: a list of everything in it, and a bubble chart whose areas are the sizes (`packBubbles`). It is for browsing the whole tree, not a ranking of heavy folders. It is independent of the scan → classify flow. It starts only on user request, since it reads the whole disk and may trigger macOS permission prompts.

- It walks `/System/Volumes/Data`, not `/`: firmlinks expose the same folders under both, so scanning `/` counts them twice. `find` maps paths back to `/Users/...`.
- Folders are listed with `getattrlistbulk` (module `bulk`), which returns names and sizes in batches. Per-file `lstat` calls or extra calls per folder make the scan much slower.
- The tree keeps every folder but no files; a folder's files are read when it is shown (`Controller::open_lens_folder`). Nodes store only their name to limit memory.
- `measure` is the parallel version for one path without a tree; the cleanup scan and the uninstaller use it. More threads or cheaper `open` calls do not speed up the walk (measured): nearly all time is spent in the kernel.
- Sizes are allocated blocks, with hard links counted once. APFS clones are counted in full, so totals can exceed real usage.
- `SF_DATALESS` folders (cloud placeholders) are skipped because listing them makes macOS download them. Mount points are skipped too.

Navigation (`LensView` in `logic.ts`) keeps a back/forward history. The arrow buttons, ⌘[ and ⌘], and a two-finger swipe all use it. `trackSwipe` turns one swipe, with the momentum events macOS sends after it, into a single step.

Later scans read only what changed (`DiskUsageReport::update`):

- `fs_changes::Watcher` reads the macOS log of changed folders (FSEvents) and keeps running while the app is open. The tree and its position in the log (`Checkpoint`) are saved by `lens_cache` in `~/Library/Caches/macsweep-rs/`, so an update also works after a restart. Change `HEADER` in `lens_cache.rs` when the format or the meaning of the numbers changes.
- If the log has a gap or takes longer than a full scan, `start_lens_scan_of` measures the whole disk instead.
- An update must give the same tree as a full scan (`update_gives_the_same_tree_as_a_full_scan`). It cannot see files that grow while kept open, or a hard link whose counted twin was deleted; that is what "Đo từ đầu" is for.
- Never call `FSEventStreamFlushSync`: it does not return on a busy disk. The log is not reachable from a sandbox, so its test is ignored by default: `cargo test --lib reports_the_folders -- --ignored`.

Deleting from it (`Controller::delete_in_lens`):

- The UI sends folder and entry names; `browsed` looks them up in the measured folder, so the UI cannot make up a path.
- `cleaner::browse_block_reason` decides what is allowed. It is stricter than `is_forbidden_path`, because the user can point at anything: outside the home folder only listed locations are deletable.
- It goes through the queue as `CleanTask::DeleteBrowsed`. After each success `DiskUsageReport::remove` corrects the sizes and `lens_version` goes up, which makes the UI reload the shown folder without a new measurement.

Asking the AI what something is (`Controller::explain_in_lens` → `ai::explain_item`): needs one of the optional backends, since the on-device model only rates junk. It sends the path and the names inside, never file contents, and only when the user asks. `cleaner::is_private_path` and the user's exclusions are refused, and left out of the names inside.

### AI classifier

`ai/ondevice_ml.rs` is a hand-weighted logistic model: 14 features with INT8 weights, plus a per-item bias learned from Mark Junk / Always Keep. The `FEATURES` table and the `x` array in `classify_on_device` are matched by position, so change them together.

It always runs first as the baseline. The optional backends (local OpenAI-compatible HTTP API, `claude` CLI, `agy` CLI) get that baseline in their prompt, must reply in the `VERDICT/CONFIDENCE/REASON/ACTION/END` line format, and fall back to the baseline on any error. Forbidden or excluded paths are never sent for classification. CLI backends are deliberately invoked read-only (`--tools ""`, `--mode plan`).

### UI

- `src/controller.rs` (`Controller`) owns the state and all background work. It knows nothing about Tauri: it reports changes through an `Emit` callback, so it can be tested without a window. `src/main.rs` only maps Tauri commands to it.
- The UI loads everything once (`snapshot`), then gets events named after the part that changed (`report`, `queue`, `apps`, `history`, `status`, `analysis`, `toast`). Rust types sent to the UI are mirrored by hand in `ui/src/types.ts`; change both together.
- The UI refers to scan items and apps by ID only. Paths to delete must always come from our own scan, never from the UI; related files of an app are matched against the scanned list.
- Never hold the state lock while doing slow work. The pattern: set the busy flag, `send_status`, drop the lock, `spawn_blocking`, then lock again for the result.
- Commands run on the main thread unless marked `async`, so anything that touches the disk or starts a process needs `#[tauri::command(async)]` or a spawned task.
- `ui/src/store.ts` holds backend state and view state together, so each screen is as the user left it. `ui/src/logic.ts` holds the pure logic (filtering, selection, Space Lens navigation) and its tests. Settings save on every change.
- User-facing text is bilingual: `t("tiếng Việt", "English")` from `useT()`, Vietnamese is the default. Texts made in Rust use `if vi { … } else { … }`.
- Large & Old, Space Lens and the Uninstaller share one layout: a list on the left, and on the right `BubbleChart` (`ui/src/bubbles.tsx`) or, once an item is chosen, its `Detail`. The chart only repeats the list, so everything must also work from the list.
- Colors are CSS variables in `ui/src/styles.css`, defined for both themes. Icons come from `lucide-react`. One gradient (`--page`) runs behind the whole window, sidebar included; everything on it is translucent (`--side`, `--panel`, `--button`).

### Version and updates

The version comes from `Cargo.toml` and the GitHub address from its `repository` field. `updates.rs` asks GitHub for the latest release (at startup if `check_updates_on_startup`, or from Settings) and only links to the download page; it installs nothing. A release needs a tag like `v0.9.0`, and its numbers must be higher for the app to notice it. Releases carry only a `.dmg` (named `MacSweep-AI-<version>-arm64.dmg`, with `LICENSE` inside), not a zip. The app is signed ad hoc and not notarized, so the release notes repeat the `xattr` step from the README.

### CI (GitHub Actions)

- `test.yml` runs on each push to `main` and on pull requests: UI tests, clippy with warnings as errors, all Rust tests that are not `#[ignore]`d. It runs on macOS, because the crate does not build elsewhere.
- `release.yml` is only started by hand: raise `version` in `Cargo.toml`, rewrite `.github/release-notes.md` (it must say "New in <version>"), push, then `gh workflow run release.yml`. It tests, builds the `.dmg` with `scripts/build-dmg.sh`, makes the tag and publishes. `-f publish=false` only builds.
- `rust-cache` keeps the compiled dependencies as long as `Cargo.lock`, the manifests and the Rust version stay the same; raising the version of the app does not count. Only runs on `main` save a cache. Tests and release have one each.

### Persistence

`config.toml`, `history.json` and `ml_feedback.json` live in `AppConfig::config_dir()`, which on macOS is `~/Library/Application Support/macsweep-rs/`.

The config structs use container-level `#[serde(default)]`, so new fields load from older files; any new nested config struct needs it too. `AppConfig::load` still falls back to full defaults on any other parse error, such as a renamed or removed enum variant.
