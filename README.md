# MacSweep AI (`macsweep-rs`)

macOS developer disk cleaner with a Rust core and a web UI (React in a Tauri window), **100% on-device quantized INT8 ML junk classifier** (0 MB external weights, <1 ms, zero MCP), deep macOS Spotlight/lsof/LaunchAgents forensics, and native `launchd` recurring cleanup reminders.

## On-Machine Intelligence (Zero MCP, Zero Cloud Required)

- **On-Device INT8 ML Classifier (~50 KB embedded weights)**: Evaluates 14 engineered features (path signatures, build artifacts, package registries, small-file density, APFS physical size, `mdls kMDItemLastUsedDate` true last-opened age, `lsof` open handles, active `ps` processes, `LaunchAgents` references) with explainable factor scores and **online learning** from your `Mark Junk / Always Keep` feedback (`~/Library/Application Support/macsweep-rs/ml_feedback.json`).
- **Optional Local Fallbacks**: Local HTTP API (`Ollama / LM Studio / llama-server` on `localhost`) or direct non-MCP read-only CLI (`claude -p --tools ""` / `agy -p --mode plan`).
- **Native Recurring Check**: Optional macOS user `LaunchAgent` (`macsweep-rs --check-notify`) that scans read-only every N days and sends a native macOS Notification when reclaimable space crosses your threshold.
- **4-Layer System Safety**: Hardcoded Rust OS/credential blocklist + `canonicalize()` symlink-escape protection + Move-to-Trash default + confirmation modal + active-process protection.

## Install

Needs macOS 13 or later on Apple silicon.

1. Download `MacSweep-AI-<version>-arm64.dmg` from the latest release and open it.
2. Drag `MacSweep AI.app` onto the Applications shortcut.
3. The app is not notarized by Apple, so macOS blocks the first launch. To allow it, run this once in Terminal:

   ```bash
   xattr -dr com.apple.quarantine "/Applications/MacSweep AI.app"
   ```

   It removes the "downloaded from the internet" mark from this app only, so macOS skips its first-launch check. Run it only if you downloaded the app from this repository.

   Without Terminal: open the app once, then allow it in System Settings → Privacy & Security → Open Anyway.

MacSweep deletes files. Items go to the Trash by default; check the list before you confirm.

## Build

Needs Node.js and [rustup](https://rustup.rs), which installs the Rust version set in `rust-toolchain.toml`.

```bash
npm --prefix ui install
cargo run                                        # development
ui/node_modules/.bin/tauri build --bundles app   # target/release/bundle/macos/MacSweep AI.app
```

## License

[MIT](LICENSE)
