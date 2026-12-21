//! The contract test for team programs (`docs/team-programs.md`): remora's side against
//! the example program, and the rules remora enforces for any program.

use remora_ui::team::{self, call, Described, LoginState, Reply};
use serde_json::json;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// The example program: built once by cargo, which says where it put it.
fn example() -> PathBuf {
    static PATH: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    PATH.get_or_init(|| {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let out = std::process::Command::new(cargo)
            .args(["build", "-q", "-p", "remora", "--example", "team_program"])
            .arg("--message-format=json")
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .find_map(|v| {
                (v["target"]["name"] == "team_program")
                    .then(|| v["executable"].as_str().map(PathBuf::from))
                    .flatten()
            })
            .expect("cargo names the example's executable")
    })
    .clone()
}

fn command(mode: &str) -> Vec<String> {
    let mut c = vec![example().to_string_lossy().to_string()];
    if !mode.is_empty() {
        c.push(mode.to_string());
    }
    c
}

fn ask(mode: &str, request: serde_json::Value, limit: Duration) -> (Reply, Vec<String>) {
    let mut log = Vec::new();
    let reply = call(
        &command(mode),
        &std::env::temp_dir(),
        &request,
        limit,
        &mut |l| log.push(l.to_string()),
    );
    (reply, log)
}

#[test]
fn the_example_program_answers_every_call_of_protocol_1() {
    let (reply, _) = ask(
        "",
        json!({"protocol": 1, "call": "describe"}),
        team::DESCRIBE_LIMIT,
    );
    let Reply::Ok(v) = reply else {
        panic!("{reply:?}")
    };
    let d = Described::from(&v, "example");
    assert_eq!(d.name, "Example");
    assert_eq!(d.logins[0].id, "example-sso");

    let request = json!({"protocol": 1, "call": "login.status", "login": "example-sso"});
    let (reply, _) = ask("", request, team::LOGIN_LIMIT);
    let Reply::Ok(v) = reply else {
        panic!("{reply:?}")
    };
    assert_eq!(LoginState::from(&v), LoginState::Ends(2400));

    let worktrees = vec![(
        "/home/me/src/shop-wt/header".to_string(),
        Some("feat/header".to_string()),
        Some(json!({"number": 7, "state": "open"})),
    )];
    let (reply, _) = ask("", team::items_request(&worktrees), team::ITEMS_LIMIT);
    let Reply::Ok(v) = reply else {
        panic!("{reply:?}")
    };
    let asked = vec![worktrees[0].0.clone()];
    let items = team::switches(&v, &asked);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].title, "widget.feat-header");
    assert_eq!(items[0].cells.len(), 3);
    assert!(items[0].cells[1].pending);
    assert_eq!(
        items[0].link.as_deref(),
        Some("https://switches.example.com/widget.feat-header")
    );

    // The whole way, as the hub does it: a waiting request is the word.
    let mut t = team::Team::default();
    t.set_programs(Some(vec![team::Program {
        id: "example".into(),
        command: command(""),
    }]));
    t.take_described("example", Reply::Ok(v.clone()));
    t.take_items("example", Reply::Ok(v), &asked);
    assert_eq!(
        t.view().words[&asked[0]],
        ["widget.feat-header: staging request waits"]
    );
}

#[test]
fn a_program_that_hangs_is_stopped_at_its_limit_and_counts_as_failed() {
    // Built first, so the clock counts only the call.
    example();
    let start = Instant::now();
    let (reply, log) = ask(
        "hang",
        json!({"protocol": 1, "call": "describe"}),
        Duration::from_secs(2),
    );
    assert_eq!(reply, Reply::Failed);
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "{:?}",
        start.elapsed()
    );
    assert!(log.iter().any(|l| l.contains("longer than 2s")), "{log:?}");
}

#[test]
fn a_garbled_a_failed_and_a_too_long_reply_are_failed_calls() {
    let request = json!({"protocol": 1, "call": "describe"});
    assert_eq!(
        ask("garbled", request.clone(), team::DESCRIBE_LIMIT).0,
        Reply::Failed
    );
    let (reply, log) = ask("fail", request.clone(), team::DESCRIBE_LIMIT);
    assert_eq!(reply, Reply::Failed);
    assert!(
        log.iter().any(|l| l.contains("could not reach")),
        "stderr is logged: {log:?}"
    );
    let (reply, log) = ask("big", request, team::DESCRIBE_LIMIT);
    assert_eq!(reply, Reply::Failed);
    assert!(log.iter().any(|l| l.contains("1 MiB")), "{log:?}");
}

#[test]
fn another_protocol_is_named_and_much_on_stderr_never_blocks() {
    let request = json!({"protocol": 1, "call": "describe"});
    assert_eq!(
        ask("protocol2", request.clone(), team::DESCRIBE_LIMIT).0,
        Reply::Protocol(2)
    );
    // 2 MiB on stderr: read to its end, only the last 20 lines kept.
    let (reply, log) = ask("noisy", request, team::DESCRIBE_LIMIT);
    assert!(matches!(reply, Reply::Ok(_)), "{reply:?}");
    assert_eq!(log.len(), 20);
    assert!(
        log[19].starts_with("2047 "),
        "the last lines: {}",
        &log[19][..10]
    );
}

#[test]
fn a_program_that_cannot_be_started_is_a_failed_call() {
    let mut log = Vec::new();
    let reply = call(
        &["no-such-team-program-here".to_string()],
        &std::env::temp_dir(),
        &json!({"protocol": 1, "call": "describe"}),
        team::DESCRIBE_LIMIT,
        &mut |l| log.push(l.to_string()),
    );
    assert_eq!(reply, Reply::Failed);
    assert_eq!(log.len(), 1);
}
