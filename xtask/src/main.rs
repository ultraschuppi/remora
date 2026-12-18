//! Build helpers. `cargo xtask web` builds the browser view into web/dist.

use std::path::Path;
use std::process::{Command, ExitCode};

const BINDGEN: &str = "0.2.130";

fn run(cmd: &mut Command) -> Result<(), String> {
    let name = cmd.get_program().to_string_lossy().to_string();
    match cmd.status() {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("{name} failed ({s})")),
        Err(e) => Err(format!("cannot run {name}: {e}")),
    }
}

fn web(root: &Path) -> Result<(), String> {
    run(Command::new("cargo").current_dir(root).args([
        "build",
        "-p",
        "remora",
        "--lib",
        "--release",
        "--target",
        "wasm32-unknown-unknown",
    ]))
    .map_err(|e| {
        format!("{e}\nIs the target installed? rustup target add wasm32-unknown-unknown")
    })?;
    let dist = root.join("web/dist");
    std::fs::create_dir_all(&dist).map_err(|e| e.to_string())?;
    run(Command::new("wasm-bindgen")
        .current_dir(root)
        .args([
            "--target",
            "web",
            "--no-typescript",
            "--out-name",
            "remora",
            "--out-dir",
        ])
        .arg(&dist)
        .arg("target/wasm32-unknown-unknown/release/remora_ui.wasm"))
    .map_err(|e| {
        format!("{e}\nInstall it with: cargo install wasm-bindgen-cli --version {BINDGEN} --locked")
    })?;
    std::fs::copy(root.join("web/index.html"), dist.join("index.html"))
        .map_err(|e| e.to_string())?;
    println!("web view built in {}", dist.display());
    Ok(())
}

fn main() -> ExitCode {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let result = match std::env::args().nth(1).as_deref() {
        Some("web") => web(root),
        _ => Err("usage: cargo xtask web".into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("xtask: {e}");
            ExitCode::FAILURE
        }
    }
}
