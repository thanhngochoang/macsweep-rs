use std::path::Path;
use std::process::Command;

/// Builds the web UI, so a plain `cargo run` always shows the current one.
fn main() {
    for path in ["ui/src", "ui/index.html", "ui/package.json", "ui/vite.config.ts"] {
        println!("cargo:rerun-if-changed={path}");
    }
    assert!(Path::new("ui/node_modules").exists(), "run `npm --prefix ui install` first");
    let status = Command::new("npm").args(["--prefix", "ui", "run", "build"]).status();
    assert!(status.is_ok_and(|s| s.success()), "building the web UI failed");
    tauri_build::build();
}
