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

/// Runs `remora ctl ARGS` against the remora of this state folder.
fn ctl(state: &std::path::Path, args: &[&str]) -> (bool, String) {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_remora"))
        .arg("ctl")
        .args(args)
        .env("REMORA_STATE_DIR", state)
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    (out.status.success(), text)
}

/// The pid in the state folder's instance note, once there is one.
fn instance_pid(state: &std::path::Path) -> Option<u64> {
    let text = std::fs::read_to_string(state.join("instance.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    v["pid"].as_u64()
}

fn wait_until(what: &str, mut check: impl FnMut() -> bool) {
    let start = Instant::now();
    while !check() {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "timed out: {what}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn restart_starts_a_new_remora_that_brings_the_terminals_back() {
    let state = std::env::temp_dir()
        .join("remora-test")
        .join("serve-restart");
    let _ = std::fs::remove_dir_all(&state);
    // Your shell, remembered in the state folder.
    let mut first = std::process::Command::new(env!("CARGO_BIN_EXE_remora"))
        .args(["serve"])
        .env("REMORA_STATE_DIR", &state)
        .current_dir(std::env::temp_dir())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    wait_until("the first remora registered", || {
        instance_pid(&state).is_some()
    });
    let old = instance_pid(&state).unwrap();
    assert_eq!(old, first.id() as u64);

    let (ok, said) = ctl(&state, &["restart"]);
    assert!(ok, "{said}");
    wait_until("the first remora ended", || {
        first.try_wait().unwrap().is_some()
    });
    wait_until("a new remora registered", || {
        instance_pid(&state).is_some_and(|pid| pid != old)
    });
    // It brought the shell back.
    let (ok, list) = ctl(&state, &["list"]);
    assert!(ok, "{list}");
    let id = list.split_whitespace().next().unwrap().to_string();
    assert!(list.contains("idle") || list.contains("working"), "{list}");

    // Close it, so the new remora ends too.
    let (ok, said) = ctl(&state, &["close", &id]);
    assert!(ok, "{said}");
    wait_until("the new remora ended", || {
        !state.join("instance.json").exists()
    });
}
