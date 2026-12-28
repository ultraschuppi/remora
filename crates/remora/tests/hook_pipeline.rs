//! The whole way of a hook event: a program in a remora terminal runs `remora hook`, as
//! Claude Code would, and the session's state follows.

use std::time::{Duration, Instant};

use remora_ui::hub::Hub;
use remora_ui::scenario::Scenario;
use remora_ui::session::{Clock, State};

fn wait_for(what: &str, mut check: impl FnMut() -> bool) {
    let start = Instant::now();
    while !check() {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "timed out: {what}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn an_event_from_a_program_in_the_terminal_reaches_its_session() {
    let exe = env!("CARGO_BIN_EXE_remora");
    let dir = std::env::temp_dir().join(format!("remora-hooktest-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let event = dir.join("event.json");
    // What Claude Code sends, with fields remora must not keep.
    std::fs::write(
        &event,
        r#"{"hook_event_name":"PreToolUse","session_id":"s1","cwd":"/work/shop","tool_name":"AskUserQuestion","tool_input":{"secret":"do not keep"},"transcript_path":"/x/y.jsonl"}"#,
    )
    .unwrap();

    let hub = Hub::with_hooks(Clock::real(), || {});
    // The program sends one event and then stays, like an agent waiting for an answer.
    let command: Vec<String> = if cfg!(windows) {
        let line = format!(
            "{exe} hook < {} & ping -n 30 127.0.0.1 > nul",
            event.display()
        );
        vec!["cmd.exe".into(), "/c".into(), line]
    } else {
        let line = format!("'{exe}' hook < '{}'; sleep 30", event.display());
        vec!["sh".into(), "-c".into(), line]
    };
    let session = hub.spawn(&command, None).unwrap();
    let other = hub.spawn(&[], None).unwrap();

    wait_for("the session needs the user", || {
        session.state() == State::NeedsYou
    });
    assert_eq!(session.note().as_deref(), Some("question"));
    assert_eq!(session.cwd().as_deref(), Some("/work/shop"));
    // The neighbour heard nothing.
    assert_ne!(other.state(), State::NeedsYou);
    assert_eq!(other.note(), None);

    session.kill();
    other.kill();
    wait_for("both programs ended", || session.exited() && other.exited());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn outside_a_remora_terminal_the_hook_command_does_nothing() {
    let exe = env!("CARGO_BIN_EXE_remora");
    let mut child = std::process::Command::new(exe)
        .arg("hook")
        .env_remove("REMORA_HOOK_FILE")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    // The command may end before it reads anything: then writing fails with a broken
    // pipe, which is fine. Any other error is not.
    let wrote = child
        .stdin
        .take()
        .unwrap()
        .write_all(br#"{"hook_event_name":"Stop"}"#);
    if let Err(e) = wrote {
        assert_eq!(e.kind(), std::io::ErrorKind::BrokenPipe, "{e}");
    }
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert!(out.stdout.is_empty());
}

#[test]
fn a_question_keeps_its_name_and_goes_when_the_user_cancels_it() {
    let hub = Hub::new(Clock::fixed(), || {});
    Scenario::parse("session one\n@0 hi\n")
        .unwrap()
        .start(&hub)
        .advance(&hub, 100);
    let session = hub.list()[0].clone();
    let ask = |tool: &str| {
        session.hook(&format!(
            r#"{{"hook_event_name":"PreToolUse","tool_name":"{tool}"}}"#
        ));
        session
            .hook(r#"{"hook_event_name":"Notification","notification_type":"permission_prompt"}"#);
    };
    for (tool, note, key) in [
        ("AskUserQuestion", "question", &b"\x1b"[..]),
        ("ExitPlanMode", "plan", b"\x1b"),
        ("Bash", "permission: Bash", b"\x03"),
    ] {
        ask(tool);
        assert_eq!(session.note().as_deref(), Some(note));
        // An arrow key only moves in the prompt.
        session.write(b"\x1b[B");
        assert_eq!(session.state(), State::NeedsYou);
        session.write(key);
        assert_eq!(session.state(), State::Idle, "{tool}");
        assert_eq!(session.note(), None);
    }
}

/// Claude Code runs no hook when Esc or Ctrl+C stops a turn, so the key ends it (#127).
/// Esc that only closes a slash or @ menu does not stop anything.
#[test]
fn esc_or_ctrl_c_ends_a_working_turn_but_not_when_it_only_closes_a_menu() {
    let hub = Hub::new(Clock::fixed(), || {});
    Scenario::parse("session one\n@0 hi\n")
        .unwrap()
        .start(&hub)
        .advance(&hub, 100);
    let session = hub.list()[0].clone();
    let work = || {
        session.hook(r#"{"hook_event_name":"UserPromptSubmit"}"#);
        session.hook(r#"{"hook_event_name":"PreToolUse","tool_name":"Bash"}"#);
        assert_eq!(session.state(), State::Working);
    };
    for key in [&b"\x1b"[..], b"\x03"] {
        work();
        session.write(key);
        assert_eq!(session.state(), State::Idle);
        assert_eq!(session.note(), None);
    }
    // Typed text stays in the input; Esc still stops the turn.
    work();
    session.write(b"look");
    session.write(b"\x1b");
    assert_eq!(session.state(), State::Idle);
    // A menu is open: the first Esc closes it, the second stops the turn.
    for typed in ["/he", "see @sr"] {
        session.write(b"\x03");
        work();
        session.write(typed.as_bytes());
        session.write(b"\x1b");
        assert_eq!(session.state(), State::Working, "{typed}");
        session.write(b"\x1b");
        assert_eq!(session.state(), State::Idle, "{typed}");
    }
    // Sent text leaves no draft behind.
    work();
    session.write(b"/he");
    session.write(b"\r");
    session.write(b"\x1b");
    assert_eq!(session.state(), State::Idle);
}
