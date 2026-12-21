//! `remora serve` as a whole program.

use std::time::{Duration, Instant};

/// A program that ends at once.
fn quick_program() -> Vec<&'static str> {
    if cfg!(windows) {
        vec!["cmd", "/c", "exit"]
    } else {
        vec!["sh", "-c", "exit 0"]
    }
}

#[test]
fn serve_ends_when_its_program_ends_and_nobody_looks() {
    let state = std::env::temp_dir().join("remora-test").join("serve-ends");
    let _ = std::fs::remove_dir_all(&state);
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_remora"))
        .args(["serve", "--fresh", "--"])
        .args(quick_program())
        .env("REMORA_STATE_DIR", &state)
        // Outside any repository, so no worktree tiles.
        .current_dir(std::env::temp_dir())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success(), "serve failed: {status}");
            break;
        }
        if start.elapsed() > Duration::from_secs(15) {
            let _ = child.kill();
            panic!("serve still runs after its only program ended");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    // It said goodbye properly: `remora ctl` no longer finds it.
    assert!(!state.join("instance.json").exists());
}
