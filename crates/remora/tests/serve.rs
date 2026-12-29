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
    let state = std::env::temp_dir()
        .join(remora_ui::test_dir())
        .join("serve-ends");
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

/// Stops the remora registered in a state folder when the test ends, failed or not.
struct StopOnDrop(std::path::PathBuf);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        let Some(pid) = instance_pid(&self.0) else {
            return;
        };
        let pid = pid.to_string();
        let _ = if cfg!(windows) {
            std::process::Command::new("taskkill")
                .args(["/PID", &pid, "/T", "/F"])
                .output()
        } else {
            std::process::Command::new("kill")
                .args(["-9", &pid])
                .output()
        };
    }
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
            start.elapsed() < Duration::from_secs(60),
            "timed out: {what}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn restart_starts_a_new_remora_that_brings_the_terminals_back() {
    let state = std::env::temp_dir()
        .join(remora_ui::test_dir())
        .join("serve-restart");
    let _ = std::fs::remove_dir_all(&state);
    // Whatever happens, the remora this test started does not outlive it.
    let _stop = StopOnDrop(state.clone());
    // Your shell, remembered in the state folder.
    let mut first = std::process::Command::new(env!("CARGO_BIN_EXE_remora"))
        .args(["serve"])
        .env("REMORA_STATE_DIR", &state)
        .current_dir(std::env::temp_dir())
        // The new remora inherits these: a pipe would keep the test run waiting on it.
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    wait_until("the first remora registered", || {
        instance_pid(&state).is_some()
    });
    let old = instance_pid(&state).unwrap();
    assert_eq!(old, first.id() as u64);
    // Nothing starts on its own: open the shell, as the user would.
    let (ok, said) = ctl(&state, &["new"]);
    assert!(ok, "{said}");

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

#[test]
fn a_fresh_start_runs_nothing_and_waits_with_the_start_folders_worktree() {
    let root = std::env::temp_dir()
        .join(remora_ui::test_dir())
        .join("serve-empty");
    let _ = std::fs::remove_dir_all(&root);
    let (state, repo) = (root.join("state"), root.join("shop"));
    std::fs::create_dir_all(&repo).unwrap();
    let git = std::process::Command::new("git")
        .args(["init", "-q", "-b", "main"])
        .current_dir(&repo)
        .status()
        .unwrap();
    assert!(git.success());
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_remora"))
        .args(["serve", "--fresh"])
        .env("REMORA_STATE_DIR", &state)
        .current_dir(&repo)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let listed = || {
        let (ok, text) = ctl(&state, &["list", "--json"]);
        ok.then(|| serde_json::from_str::<serde_json::Value>(&text).ok())
            .flatten()
    };
    wait_until("the worktree tile", || {
        listed().is_some_and(|l| l["sessions"].as_array().is_some_and(|s| s.len() == 1))
    });
    // Nothing runs, nobody looks, and still it waits: there was nothing to end yet.
    std::thread::sleep(Duration::from_secs(2));
    assert!(
        child.try_wait().unwrap().is_none(),
        "serve ended on its own"
    );
    let list = listed().unwrap();
    let tile = &list["sessions"][0];
    assert_eq!(tile["state"], "dormant", "{list}");
    // For scripts: which repository the worktree is of, and that nothing stands above it.
    assert_eq!(tile["group"]["repo"], "shop", "{list}");
    assert!(tile["group"]["parent"].is_null(), "{list}");
    assert!(tile["pr"].is_null(), "{list}");
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn auto_update_is_off_until_turned_on_and_keeps_other_settings() {
    let state = std::env::temp_dir()
        .join(remora_ui::test_dir())
        .join("auto-update-setting");
    let _ = std::fs::remove_dir_all(&state);
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("settings.json"), r#"{"other": 1}"#).unwrap();
    let run = |word: &str| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_remora"))
            .args(["auto-update", word])
            .env("REMORA_STATE_DIR", &state)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).to_string(),
        )
    };
    let read = || -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(state.join("settings.json")).unwrap())
            .unwrap()
    };
    let (ok, said) = run("on");
    assert!(ok && said.contains("auto update on"), "{said}");
    assert_eq!(read()["auto_update"], true);
    assert_eq!(read()["other"], 1, "other settings stay");
    let (ok, _) = run("off");
    assert!(ok);
    assert_eq!(read()["auto_update"], false);
    assert!(!run("maybe").0);
}

/// The port in the state folder's instance note.
fn instance_port(state: &std::path::Path) -> Option<u64> {
    let text = std::fs::read_to_string(state.join("instance.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    v["port"].as_u64()
}

#[test]
fn restart_on_a_fixed_port_comes_back_on_that_port() {
    // On a computer nobody sits at, a restart must not lose remora or its address (#172).
    let state = std::env::temp_dir()
        .join(remora_ui::test_dir())
        .join("serve-restart-port");
    let _ = std::fs::remove_dir_all(&state);
    let _stop = StopOnDrop(state.clone());
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut first = std::process::Command::new(env!("CARGO_BIN_EXE_remora"))
        .args(["serve", "--port", &port.to_string()])
        .env("REMORA_STATE_DIR", &state)
        .current_dir(std::env::temp_dir())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    wait_until("the first remora registered", || {
        instance_pid(&state).is_some()
    });
    let old = instance_pid(&state).unwrap();
    assert_eq!(instance_port(&state), Some(port as u64));
    let (ok, said) = ctl(&state, &["new"]);
    assert!(ok, "{said}");

    let (ok, said) = ctl(&state, &["restart"]);
    assert!(ok, "{said}");
    wait_until("the first remora ended", || {
        first.try_wait().unwrap().is_some()
    });
    wait_until("a new remora registered", || {
        instance_pid(&state).is_some_and(|pid| pid != old)
    });
    assert_eq!(instance_port(&state), Some(port as u64));
    let (ok, list) = ctl(&state, &["list"]);
    assert!(ok, "{list}");
    let id = list.split_whitespace().next().unwrap().to_string();
    assert!(list.contains("idle") || list.contains("working"), "{list}");

    let (ok, said) = ctl(&state, &["close", &id]);
    assert!(ok, "{said}");
    wait_until("the new remora ended", || {
        !state.join("instance.json").exists()
    });
}

/// How many terminals `remora ctl list` names.
fn listed(state: &std::path::Path) -> usize {
    let (ok, text) = ctl(state, &["list", "--json"]);
    assert!(ok, "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    let all = v.as_array().or(v["sessions"].as_array()).unwrap();
    all.iter()
        .filter(|s| !s["dormant"].as_bool().unwrap_or(false))
        .count()
}

#[test]
fn terminals_started_during_a_restart_are_there_after_it_or_refused() {
    // Several clients start terminals while remora restarts (#174): each one remora
    // confirmed is there afterwards; the others were told to try again.
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let state = std::env::temp_dir()
        .join(remora_ui::test_dir())
        .join("serve-restart-busy");
    let _ = std::fs::remove_dir_all(&state);
    let _stop = StopOnDrop(state.clone());
    let mut first = std::process::Command::new(env!("CARGO_BIN_EXE_remora"))
        .args(["serve"])
        .env("REMORA_STATE_DIR", &state)
        .current_dir(std::env::temp_dir())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    wait_until("the first remora registered", || {
        instance_pid(&state).is_some()
    });
    let old = instance_pid(&state).unwrap();
    let (ok, said) = ctl(&state, &["new"]);
    assert!(ok, "{said}");
    let (stop, confirmed, refused) = (
        AtomicBool::new(false),
        AtomicUsize::new(1),
        AtomicUsize::new(0),
    );
    std::thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| {
                while !stop.load(Ordering::SeqCst) {
                    let (ok, said) = ctl(&state, &["new"]);
                    if ok {
                        confirmed.fetch_add(1, Ordering::SeqCst);
                    } else if said.contains("restarting") {
                        refused.fetch_add(1, Ordering::SeqCst);
                    }
                }
            });
        }
        std::thread::sleep(Duration::from_millis(500));
        let (ok, said) = ctl(&state, &["restart"]);
        assert!(ok, "{said}");
        wait_until("the first remora ended", || {
            first.try_wait().unwrap().is_some()
        });
        wait_until("a new remora registered", || {
            instance_pid(&state).is_some_and(|pid| pid != old)
        });
        std::thread::sleep(Duration::from_millis(500));
        stop.store(true, Ordering::SeqCst);
    });
    let confirmed = confirmed.load(Ordering::SeqCst);
    assert_eq!(
        listed(&state),
        confirmed,
        "{} refused as restarting",
        refused.load(Ordering::SeqCst)
    );
}
