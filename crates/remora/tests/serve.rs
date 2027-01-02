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
        // A test that failed during a restart: the next remora may still be starting, and
        // would hold the test run open. Give it a moment to register.
        let start = Instant::now();
        while std::thread::panicking()
            && instance_pid(&self.0).is_none()
            && start.elapsed() < Duration::from_secs(20)
        {
            std::thread::sleep(Duration::from_millis(100));
        }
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

    // It goes on writing its list: a terminal opened now is in it (#186).
    let (ok, said) = ctl(&state, &["new"]);
    assert!(ok, "{said}");
    wait_until("the new terminal is written down", || saved_in(&state) == 2);
    assert!(!state.join("handover.json").exists());

    // Close them, so the new remora ends too.
    for id in [id, said.split_whitespace().next().unwrap().to_string()] {
        let (ok, said) = ctl(&state, &["close", &id]);
        assert!(ok, "{said}");
    }
    wait_until("the new remora ended", || {
        !state.join("instance.json").exists()
    });
}

/// How many terminals the state folder's saved list names.
fn saved_in(state: &std::path::Path) -> usize {
    let text = std::fs::read_to_string(state.join("sessions.json")).unwrap_or_default();
    serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| v["sessions"].as_array().map(Vec::len))
        .unwrap_or(0)
}

/// Restarts the remora of `state` and waits for the next one; its pid.
fn restart_and_wait(state: &std::path::Path, first: Option<&mut std::process::Child>) -> u64 {
    let old = instance_pid(state).unwrap();
    let (ok, said) = ctl(state, &["restart", "--yes"]);
    assert!(ok, "{said}");
    if let Some(first) = first {
        wait_until("the first remora ended", || {
            first.try_wait().unwrap().is_some()
        });
    }
    wait_until("a new remora registered", || {
        instance_pid(state).is_some_and(|pid| pid != old)
    });
    instance_pid(state).unwrap()
}

#[test]
fn a_fresh_run_keeps_its_terminals_through_restarts_and_leaves_the_list_alone() {
    // `--fresh` leaves the list of an earlier run for the next normal start; a restart
    // brings back this run's terminals, not that list (#186).
    let root = std::env::temp_dir()
        .join(remora_ui::test_dir())
        .join("serve-restart-fresh");
    let _ = std::fs::remove_dir_all(&root);
    let (state, old, new) = (root.join("state"), root.join("old"), root.join("new"));
    for dir in [&state, &old, &new] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let list = serde_json::json!({ "sessions": [
        { "dir": old.to_string_lossy(), "agent": false }
    ] })
    .to_string();
    std::fs::write(state.join("sessions.json"), &list).unwrap();
    let _stop = StopOnDrop(state.clone());
    let mut first = std::process::Command::new(env!("CARGO_BIN_EXE_remora"))
        .args(["serve", "--fresh"])
        .env("REMORA_STATE_DIR", &state)
        .current_dir(std::env::temp_dir())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    wait_until("the first remora registered", || {
        instance_pid(&state).is_some()
    });
    let (ok, said) = ctl(&state, &["new", "--cwd", new.to_str().unwrap()]);
    assert!(ok, "{said}");
    let folders = || {
        let (ok, text) = ctl(&state, &["list", "--json"]);
        assert!(ok, "{text}");
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        let all = v.as_array().or(v["sessions"].as_array()).cloned().unwrap();
        all.iter()
            .filter(|s| !s["dormant"].as_bool().unwrap_or(false))
            .map(|s| s["place"].as_str().unwrap_or_default().to_string())
            .collect::<Vec<String>>()
    };
    let only_new = |dirs: Vec<String>| {
        // The folder's name: the shell opened in `new`, not the list's `old`.
        dirs == ["new"]
    };
    restart_and_wait(&state, Some(&mut first));
    assert!(only_new(folders()), "{:?}", folders());
    // And again: the one a restart started hands over too.
    restart_and_wait(&state, None);
    assert!(only_new(folders()), "{:?}", folders());
    assert_eq!(
        std::fs::read_to_string(state.join("sessions.json")).unwrap(),
        list
    );
    assert!(
        !state.join("handover.json").exists(),
        "picked up and removed"
    );

    let (ok, text) = ctl(&state, &["list"]);
    assert!(ok, "{text}");
    let id = text.split_whitespace().next().unwrap().to_string();
    let (ok, said) = ctl(&state, &["close", &id]);
    assert!(ok, "{said}");
    wait_until("the last remora ended", || {
        !state.join("instance.json").exists()
    });
    assert_eq!(
        std::fs::read_to_string(state.join("sessions.json")).unwrap(),
        list
    );
}

#[test]
fn a_restart_of_a_run_with_a_program_keeps_the_others_and_runs_it_not_again() {
    // `remora serve -- PROGRAM`: its terminal is ended and not run again (decision 106),
    // the shell opened beside it comes back (#186).
    let root = std::env::temp_dir()
        .join(remora_ui::test_dir())
        .join("serve-restart-command");
    let _ = std::fs::remove_dir_all(&root);
    let (state, here, shell) = (root.join("state"), root.join("here"), root.join("shell"));
    for dir in [&state, &here, &shell] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let _stop = StopOnDrop(state.clone());
    let mut first = std::process::Command::new(env!("CARGO_BIN_EXE_remora"))
        .args(["serve", "--"])
        .args(closing_program(&here, false))
        .env("REMORA_STATE_DIR", &state)
        .current_dir(&here)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    wait_until("the first remora registered", || {
        instance_pid(&state).is_some()
    });
    let log = || std::fs::read_to_string(here.join("log")).unwrap_or_default();
    wait_until("the program is up", || log().contains("up"));
    let (ok, said) = ctl(&state, &["new", "--cwd", shell.to_str().unwrap()]);
    assert!(ok, "{said}");
    assert_eq!(listed(&state), 2);

    restart_and_wait(&state, Some(&mut first));
    assert_eq!(listed(&state), 1, "the shell, and not the program");
    // Long enough for a program started again to say so.
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(log().matches("up").count(), 1, "{}", log());
    assert!(std::fs::read_to_string(state.join("sessions.json")).is_err());

    let (ok, text) = ctl(&state, &["list"]);
    assert!(ok, "{text}");
    let id = text.split_whitespace().next().unwrap().to_string();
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

/// A program for the restart below that writes `up PID [CHILD]` to `log` in its folder.
/// `ignore` false: on the closing signal it takes 0.8 s and writes `saved`. True: it
/// does not end on that signal (on Windows it leaves its console, as a PowerShell still
/// starting is deaf to it), and has started a child that runs on too. Either ends by itself
/// after half a minute, so that nothing of a failed run lasts.
fn closing_program(dir: &std::path::Path, ignore: bool) -> Vec<String> {
    if cfg!(windows) {
        let script = format!(
            r#"Add-Type -TypeDefinition @'
using System; using System.IO; using System.Threading; using System.Runtime.InteropServices;
public static class Closing {{
    public delegate bool Handler(int kind);
    [DllImport("kernel32.dll")] static extern bool SetConsoleCtrlHandler(Handler h, bool add);
    [DllImport("kernel32.dll")] public static extern bool FreeConsole();
    static Handler keep;
    public static void On(string log) {{
        keep = kind => {{
            if (kind != 2) return false;
            Thread.Sleep(800); File.AppendAllText(log, "saved\n"); return true;
        }};
        SetConsoleCtrlHandler(keep, true);
    }}
}}
'@
$child = ''
if ({ignore}) {{ $child = (Start-Process ping -ArgumentList '-n','30','127.0.0.1' -WindowStyle Hidden -PassThru).Id }}
else {{ [Closing]::On("$PWD\log") }}
Add-Content log "up $PID $child"
# Off its console, as a program still starting is: the closing signal never comes.
if ({ignore}) {{ [void][Closing]::FreeConsole() }}
foreach ($i in 1..300) {{ Start-Sleep -Milliseconds 100 }}
"#,
            ignore = if ignore { "$true" } else { "$false" }
        );
        std::fs::write(dir.join("closing.ps1"), script).unwrap();
        [
            "powershell",
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            "closing.ps1",
        ]
        .map(String::from)
        .to_vec()
    } else {
        let script = match ignore {
            false => {
                "trap 'sleep 0.8; echo saved >> log; exit 0' HUP; echo \"up $$\" >> log; \
                      i=0; while [ $i -lt 300 ]; do sleep 0.1; i=$((i+1)); done"
            }
            true => {
                "trap '' HUP; sleep 30 & echo \"up $$ $!\" >> log; \
                     i=0; while [ $i -lt 300 ]; do sleep 0.1; i=$((i+1)); done"
            }
        };
        ["sh", "-c", script].map(String::from).to_vec()
    }
}

#[test]
fn a_restart_lets_programs_save_first_and_ends_those_that_do_not_end() {
    // A restart closes each terminal as closing it does, and waits: one that saves on
    // that has saved. One that ignores it is gone afterwards, with what it started (#174).
    let root = std::env::temp_dir()
        .join(remora_ui::test_dir())
        .join("serve-restart-closing");
    let _ = std::fs::remove_dir_all(&root);
    let state = root.join("state");
    let (saves, ignores) = (root.join("saves"), root.join("ignores"));
    std::fs::create_dir_all(&saves).unwrap();
    std::fs::create_dir_all(&ignores).unwrap();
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
    for (dir, ignore) in [(&saves, false), (&ignores, true)] {
        let mut args = vec!["new".to_string(), "--cwd".into()];
        args.push(dir.to_string_lossy().to_string());
        args.push("--".into());
        args.extend(closing_program(dir, ignore));
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let (ok, said) = ctl(&state, &args);
        assert!(ok, "{said}");
    }
    let log = |dir: &std::path::Path| std::fs::read_to_string(dir.join("log")).unwrap_or_default();
    wait_until("both programs are up", || {
        log(&saves).contains("up") && log(&ignores).contains("up")
    });
    let pids: Vec<u32> = log(&ignores)
        .split_whitespace()
        .skip(1)
        .filter_map(|p| p.parse().ok())
        .collect();
    assert_eq!(pids.len(), 2, "{}", log(&ignores));

    let (ok, said) = ctl(&state, &["restart"]);
    assert!(ok, "{said}");
    wait_until("the first remora ended", || {
        first.try_wait().unwrap().is_some()
    });
    assert!(log(&saves).contains("saved"), "{}", log(&saves));
    // Gone with the old remora, long before they would end by themselves: a moment for
    // the system to take them off.
    let ended = Instant::now();
    loop {
        let running = remora_ui::hooks::processes();
        let left: Vec<&u32> = pids
            .iter()
            .filter(|p| running.iter().any(|(q, _)| q == *p))
            .collect();
        if left.is_empty() {
            break;
        }
        assert!(
            ended.elapsed() < Duration::from_secs(3),
            "still running after the restart: {left:?} of {pids:?}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    wait_until("a new remora registered", || {
        instance_pid(&state).is_some_and(|pid| pid != old)
    });
}

/// Asks a `remora serve` to quit as Ctrl+C does: SIGINT on macOS and Linux; on Windows a
/// Ctrl+C in the console of its own it was started in (`own_console`), sent by a helper
/// that attaches to that console.
fn ask_to_quit(pid: u32) {
    #[cfg(unix)]
    let out = std::process::Command::new("kill")
        .args(["-INT", &pid.to_string()])
        .output()
        .unwrap();
    #[cfg(windows)]
    let out = {
        let script = format!(
            r#"Add-Type -TypeDefinition @'
using System; using System.Runtime.InteropServices;
public static class Con {{
    [DllImport("kernel32.dll")] public static extern bool FreeConsole();
    [DllImport("kernel32.dll")] public static extern bool AttachConsole(uint pid);
    [DllImport("kernel32.dll")] public static extern bool SetConsoleCtrlHandler(IntPtr h, bool add);
    [DllImport("kernel32.dll")] public static extern bool GenerateConsoleCtrlEvent(uint e, uint group);
}}
'@
[void][Con]::FreeConsole()
if (-not [Con]::AttachConsole({pid})) {{ exit 2 }}
[void][Con]::SetConsoleCtrlHandler([IntPtr]::Zero, $true)
if (-not [Con]::GenerateConsoleCtrlEvent(0, 0)) {{ exit 3 }}
exit 0
"#
        );
        std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .output()
            .unwrap()
    };
    assert!(
        out.status.success(),
        "could not ask it to quit: {:?} {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
}

/// `remora serve` on this state folder; on Windows in a console of its own, without a
/// window, so that a Ctrl+C can be sent to it alone.
fn serve_on(state: &std::path::Path) -> std::process::Child {
    let mut serve = std::process::Command::new(env!("CARGO_BIN_EXE_remora"));
    serve
        .args(["serve"])
        .env("REMORA_STATE_DIR", state)
        .current_dir(std::env::temp_dir())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: a console of its own that is not shown.
        serve.creation_flags(0x0800_0000);
    }
    serve.spawn().unwrap()
}

#[test]
fn quitting_lets_programs_save_ends_the_rest_and_a_remora_started_meanwhile_waits() {
    // Ctrl+C to `remora serve` (#180): the program that saves on the closing signal has
    // saved, the one that does not end is gone with its child, the shell comes back, and
    // a remora started while the first still ends its programs waits for it.
    quits_when("serve-quit", ask_to_quit);
}

#[cfg(unix)]
fn signal(pid: u32, name: &str) {
    let out = std::process::Command::new("kill")
        .args([&format!("-{name}"), &pid.to_string()])
        .output()
        .unwrap();
    assert!(out.status.success(), "kill -{name}: {out:?}");
}

#[cfg(unix)]
#[test]
fn a_hangup_after_a_termination_signal_still_lets_the_programs_end() {
    // At a shutdown during a session: SIGTERM, then SIGHUP as the terminal goes. Only a
    // second Ctrl+C ends remora at once (#180).
    quits_when("serve-term-hup", |pid| {
        signal(pid, "TERM");
        signal(pid, "HUP");
    });
}

#[cfg(unix)]
#[test]
fn a_hangup_ignored_when_remora_started_stays_ignored() {
    // `nohup remora serve` outlives the logout (#180).
    let root = std::env::temp_dir()
        .join(remora_ui::test_dir())
        .join("serve-nohup");
    let _ = std::fs::remove_dir_all(&root);
    let state = root.join("state");
    let _stop = StopOnDrop(state.clone());
    let mut serve = std::process::Command::new("sh")
        .args([
            "-c",
            "trap '' HUP; exec \"$0\" serve",
            env!("CARGO_BIN_EXE_remora"),
        ])
        .env("REMORA_STATE_DIR", &state)
        .current_dir(std::env::temp_dir())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    wait_until("remora registered", || instance_pid(&state).is_some());
    assert_eq!(instance_pid(&state), Some(u64::from(serve.id())));
    signal(serve.id(), "HUP");
    std::thread::sleep(Duration::from_millis(1500));
    assert!(serve.try_wait().unwrap().is_none(), "a hangup ended it");
    let (ok, said) = ctl(&state, &["new"]);
    assert!(ok, "{said}");
    // What it was not told to ignore still quits it.
    signal(serve.id(), "TERM");
    wait_until("remora ended", || serve.try_wait().unwrap().is_some());
}

/// Starts `remora serve` with a shell, a program that saves when its terminal closes and
/// one that does not end, asks it to quit with `ask`, starts another at once, and looks.
fn quits_when(name: &str, ask: impl Fn(u32)) {
    let root = std::env::temp_dir().join(remora_ui::test_dir()).join(name);
    let _ = std::fs::remove_dir_all(&root);
    let state = root.join("state");
    let (saves, ignores) = (root.join("saves"), root.join("ignores"));
    std::fs::create_dir_all(&saves).unwrap();
    std::fs::create_dir_all(&ignores).unwrap();
    let _stop = StopOnDrop(state.clone());
    let mut first = serve_on(&state);
    wait_until("the first remora registered", || {
        instance_pid(&state).is_some()
    });
    let (ok, said) = ctl(&state, &["new"]);
    assert!(ok, "{said}");
    for (dir, ignore) in [(&saves, false), (&ignores, true)] {
        let mut args = vec!["new".to_string(), "--cwd".into()];
        args.push(dir.to_string_lossy().to_string());
        args.push("--".into());
        args.extend(closing_program(dir, ignore));
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let (ok, said) = ctl(&state, &args);
        assert!(ok, "{said}");
    }
    let log = |dir: &std::path::Path| std::fs::read_to_string(dir.join("log")).unwrap_or_default();
    wait_until("both programs are up", || {
        log(&saves).contains("up") && log(&ignores).contains("up")
    });
    let pids: Vec<u32> = log(&ignores)
        .split_whitespace()
        .skip(1)
        .filter_map(|p| p.parse().ok())
        .collect();
    assert_eq!(pids.len(), 2, "{}", log(&ignores));

    ask(first.id());
    // Started again at once: it waits for the first rather than stopping.
    std::thread::sleep(Duration::from_millis(300));
    let mut second = serve_on(&state);
    std::thread::sleep(Duration::from_millis(1500));
    assert!(
        first.try_wait().unwrap().is_none(),
        "it ended without waiting"
    );
    if let Some(status) = second.try_wait().unwrap() {
        use std::io::Read;
        let mut said = String::new();
        if let Some(mut e) = second.stderr.take() {
            let _ = e.read_to_string(&mut said);
        }
        panic!("the second one stopped: {status:?} {said}");
    }
    wait_until("the first remora ended", || {
        first.try_wait().unwrap().is_some()
    });
    assert!(log(&saves).contains("saved"), "{}", log(&saves));
    let ended = Instant::now();
    loop {
        let running = remora_ui::hooks::processes();
        let left: Vec<&u32> = pids
            .iter()
            .filter(|p| running.iter().any(|(q, _)| q == *p))
            .collect();
        if left.is_empty() {
            break;
        }
        assert!(
            ended.elapsed() < Duration::from_secs(3),
            "still running after quitting: {left:?} of {pids:?}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    // The second has the folder, and what was saved: the shell.
    wait_until("the second remora registered", || {
        instance_pid(&state) == Some(u64::from(second.id()))
    });
    wait_until("the shell is back", || listed(&state) == 1);
    assert!(second.try_wait().unwrap().is_none());
}

#[test]
fn programs_ended_from_outside_leave_the_list_whole_when_serve_then_ends_by_itself() {
    // Every program ends first (at a logout, say) and `serve`, with nothing left and no
    // view open, ends by itself: what it last wrote down stays (#180).
    let root = std::env::temp_dir()
        .join(remora_ui::test_dir())
        .join("serve-ends-by-itself");
    let _ = std::fs::remove_dir_all(&root);
    let state = root.join("state");
    let _stop = StopOnDrop(state.clone());
    let mut serve = serve_on(&state);
    wait_until("remora registered", || instance_pid(&state).is_some());
    for _ in 0..3 {
        let (ok, said) = ctl(&state, &["new"]);
        assert!(ok, "{said}");
    }
    let written = || {
        let text = std::fs::read_to_string(state.join("sessions.json")).unwrap_or_default();
        serde_json::from_str::<serde_json::Value>(&text)
            .ok()
            .and_then(|v| v["sessions"].as_array().map(Vec::len))
            .unwrap_or(0)
    };
    wait_until("the three are written down", || written() == 3);
    // Ended from outside: every process serve started.
    let procs = remora_ui::hooks::processes_born();
    let children: Vec<(u32, u64)> = procs
        .iter()
        .filter(|(_, parent, _)| *parent == serve.id())
        .map(|(pid, _, born)| (*pid, *born))
        .collect();
    assert!(!children.is_empty());
    remora_ui::hooks::kill_processes(children);
    wait_until("remora ended by itself", || {
        serve.try_wait().unwrap().is_some()
    });
    assert_eq!(written(), 3);
}

#[test]
fn a_worktree_being_made_when_remora_restarts_has_its_terminal_after_it() {
    // `ctl worktree`, then a restart while git still makes it: the restart waits, the
    // command gets its answer, and the terminal is there afterwards (#179).
    let root = std::env::temp_dir()
        .join(remora_ui::test_dir())
        .join("serve-restart-making");
    let _ = std::fs::remove_dir_all(&root);
    let (main, state, go) = (root.join("shop"), root.join("state"), root.join("go"));
    std::fs::create_dir_all(&main).unwrap();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&main)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["commit", "-q", "--allow-empty", "-m", "start"]);
    // A checkout that takes until the test says so.
    let hooks = root.join("hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    let hook = hooks.join("post-checkout");
    let wait = format!(
        "#!/bin/sh\nwhile [ ! -f '{}' ]; do sleep 0.05; done\n",
        go.display()
    );
    std::fs::write(&hook, wait).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    git(&["config", "core.hooksPath", hooks.to_str().unwrap()]);

    let _stop = StopOnDrop(state.clone());
    // However the test ends, git is let go: it would hold the test run open.
    struct Go(std::path::PathBuf);
    impl Drop for Go {
        fn drop(&mut self) {
            let _ = std::fs::write(&self.0, "");
        }
    }
    let _go = Go(go.clone());
    let mut first = std::process::Command::new(env!("CARGO_BIN_EXE_remora"))
        .args(["serve"])
        .env("REMORA_STATE_DIR", &state)
        .current_dir(&main)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    wait_until("the first remora registered", || {
        instance_pid(&state).is_some()
    });
    let old = instance_pid(&state).unwrap();
    let asked = {
        let (state, main) = (state.clone(), main.clone());
        std::thread::spawn(move || {
            let main = main.to_string_lossy().to_string();
            ctl(&state, &["worktree", "feat/held", "--from", &main])
        })
    };
    let made = root.join("shop-wt").join("feat-held");
    wait_until("git is making the worktree", || made.exists());
    let (ok, said) = ctl(&state, &["restart", "--yes"]);
    assert!(ok && said.contains("once the worktree"), "{said}");
    std::thread::sleep(Duration::from_millis(1500));
    assert!(
        first.try_wait().unwrap().is_none(),
        "restarted while git ran"
    );
    std::fs::write(&go, "").unwrap();
    let (ok, said) = asked.join().unwrap();
    assert!(ok, "ctl worktree: {said}");
    wait_until("the first remora ended", || {
        first.try_wait().unwrap().is_some()
    });
    wait_until("a new remora registered", || {
        instance_pid(&state).is_some_and(|pid| pid != old)
    });
    wait_until("the worktree's terminal is back", || {
        let (ok, text) = ctl(&state, &["list", "--json"]);
        let v: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        let all = v.as_array().or(v["sessions"].as_array()).cloned();
        ok && all.unwrap_or_default().iter().any(|s| {
            !s["dormant"].as_bool().unwrap_or(false) && s["group"]["branch"] == "feat/held"
        })
    });
}
