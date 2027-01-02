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

/// The limit for calls whose test is not about the limit: far above what starting the
/// example program takes on a busy computer. remora's own limits stay as they are.
const ROOMY: Duration = Duration::from_secs(60);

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
    let (reply, log) = ask("", json!({"protocol": 1, "call": "describe"}), ROOMY);
    let Reply::Ok(v) = reply else {
        panic!("{reply:?} {log:?}")
    };
    let d = Described::from(&v, "example");
    assert_eq!(d.name, "Example");
    assert_eq!(d.logins[0].id, "example-sso");

    let request = json!({"protocol": 1, "call": "login.status", "login": "example-sso"});
    let (reply, log) = ask("", request, ROOMY);
    let Reply::Ok(v) = reply else {
        panic!("{reply:?} {log:?}")
    };
    assert_eq!(LoginState::from(&v), LoginState::Ends(2400));

    let worktrees = vec![(
        "/home/me/src/shop-wt/header".to_string(),
        Some("feat/header".to_string()),
        Some(json!({"number": 7, "state": "open"})),
    )];
    let (reply, log) = ask("", team::items_request(&worktrees), ROOMY);
    let Reply::Ok(v) = reply else {
        panic!("{reply:?} {log:?}")
    };
    let asked = vec![worktrees[0].0.clone()];
    let items = team::switches(&v, &asked);
    assert_eq!(items.len(), 2);
    assert_eq!(items[1].kind, team::Kind::Alert);
    assert!(items[1]
        .cells
        .iter()
        .all(|c| c.state == team::CellState::Quiet));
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
        ["widget.feat-header: staging request waits"],
        "a quiet alert is no news"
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
    // It would hang for ever: well under a minute is stopped, and a busy computer may
    // take a few seconds to start and end it.
    assert!(
        start.elapsed() < Duration::from_secs(30),
        "{:?}",
        start.elapsed()
    );
    assert!(log.iter().any(|l| l.contains("longer than 2s")), "{log:?}");
}

#[test]
fn a_garbled_a_failed_and_a_too_long_reply_are_failed_calls() {
    let request = json!({"protocol": 1, "call": "describe"});
    let (reply, log) = ask("garbled", request.clone(), ROOMY);
    assert_eq!(reply, Reply::Failed, "{log:?}");
    let (reply, log) = ask("fail", request.clone(), ROOMY);
    assert_eq!(reply, Reply::Failed);
    assert!(
        log.iter().any(|l| l.contains("could not reach")),
        "stderr is logged: {log:?}"
    );
    let (reply, log) = ask("big", request, ROOMY);
    assert_eq!(reply, Reply::Failed);
    assert!(log.iter().any(|l| l.contains("1 MiB")), "{log:?}");
}

#[test]
fn another_protocol_is_named_and_much_on_stderr_never_blocks() {
    let request = json!({"protocol": 1, "call": "describe"});
    let (reply, log) = ask("protocol2", request.clone(), ROOMY);
    assert_eq!(reply, Reply::Protocol(2), "{log:?}");
    // 2 MiB on stderr: read to its end, only the last 20 lines kept.
    let (reply, log) = ask("noisy", request, ROOMY);
    assert!(matches!(reply, Reply::Ok(_)), "{reply:?} {:?}", log.last());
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
        ROOMY,
        &mut |l| log.push(l.to_string()),
    );
    assert_eq!(reply, Reply::Failed);
    assert_eq!(log.len(), 1, "{log:?}");
}

/// A reply a real program sent, recorded with made-up names (`tests/fixtures/team`).
fn recorded(name: &str) -> Reply {
    let file = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/team")
        .join(format!("{name}.json"));
    Reply::Ok(serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap())
}

#[test]
fn a_real_programs_recorded_replies_read_as_the_contract_says() {
    let mut team = team::Team::default();
    team.set_programs(Some(vec![team::Program {
        id: "acme".into(),
        command: vec!["acme".into(), "remora".into()],
    }]));
    team.take_described("acme", recorded("describe"));
    let due = team.logins_due(0);
    assert_eq!(due.len(), 1);
    let ids: Vec<&str> = due[0].1.iter().map(|l| l.id.as_str()).collect();
    assert_eq!(ids, ["acme-sso", "acme-metrics", "acme-gate", "acme-chat"]);

    // One login ends soon, one has ended; the others have not answered yet.
    team.take_login("acme", "acme-sso", recorded("login-status-ends"));
    team.take_login("acme", "acme-gate", recorded("login-status-gone"));
    assert_eq!(
        team.view().header,
        [
            "acme-sso login ends in 40m: remora login acme-sso",
            "acme-gate login ended: remora login acme-gate"
        ]
    );

    // Three switches on one worktree, a stage that failed as a whole, a waiting
    // request, `some` and `missing` cells. First sight: only the waiting request speaks.
    let worktree = "/home/me/src/shop-wt/new-header".to_string();
    team.take_items("acme", recorded("items"), std::slice::from_ref(&worktree));
    assert_eq!(
        team.view().words_of(&worktree),
        ["widget.new-header: staging request waits"]
    );
    // The next call fails: `?` where there was news, silence where there was none.
    team.take_items("acme", Reply::Failed, std::slice::from_ref(&worktree));
    assert_eq!(team.view().words_of(&worktree), ["widget.new-header: ?"]);
}

#[test]
fn a_review_programs_recorded_reply_puts_whose_turn_it_is_on_the_badge() {
    use remora_ui::board::Tone;
    use remora_ui::git::{Pr, ReviewState};
    let mut team = team::Team::default();
    team.set_programs(Some(vec![team::Program {
        id: "acme".into(),
        command: vec!["acme".into(), "remora".into()],
    }]));
    let asked: Vec<String> = "abcde"
        .chars()
        .map(|c| format!("/home/me/src/shop-wt/{c}"))
        .collect();
    team.take_items("acme", recorded("review"), &asked);
    let states: Vec<_> = asked
        .iter()
        .map(|w| team.review(w, None).map(|r| (r.state, r.news)))
        .collect();
    assert_eq!(
        states,
        [
            Some((ReviewState::Waiting, false)),
            Some((ReviewState::Points, false)),
            // A question to a person is news on its first sight, as a firing alert is.
            Some((ReviewState::Asks, true)),
            Some((ReviewState::Done, false)),
            Some((ReviewState::Unknown, false)),
        ]
    );
    // On the badge only: no word on the heading, nothing pinned.
    let view = team.view();
    assert!(asked.iter().all(|w| view.words_of(w).is_empty()));
    assert!(view.pins.values().all(|p| p.is_empty()));

    // The badge of each, for an open pull request with passing checks and a thread.
    let pr = Pr::from_short(&json!({"number": 24, "state": "open", "checks": "passing",
        "thread": "https://chat.example.com/archives/C1/p1700000000000003"}))
    .unwrap();
    let badges: Vec<String> = asked
        .iter()
        .map(|w| pr.badge_with(team.review(w, None)).text)
        .collect();
    assert_eq!(
        badges,
        [
            "#24 checks pass \u{b7} in review",
            "#24 checks pass \u{b7} review: points open",
            "#24 checks pass \u{b7} review asks you",
            "#24 checks pass",
            "#24 checks pass \u{b7} review ?",
        ]
    );
    let c = &asked[2];
    assert_eq!(pr.badge_with(team.review(c, None)).tone, Tone::News);
    assert_eq!(
        pr.short_badge_with(team.review(c, None)).text,
        "#24 review asks you"
    );

    // Looking takes the colour away; the word stays until the state changes.
    team.look(&|w| w == c);
    assert_eq!(team.review(c, None).map(|r| r.news), Some(false));
    assert_eq!(pr.badge_with(team.review(c, None)).tone, Tone::Good);
    assert!(pr
        .badge_with(team.review(c, None))
        .text
        .ends_with("review asks you"));

    // A failed call says `review ?` for every one, never the last good state.
    team.take_items("acme", Reply::Failed, &asked);
    assert!(asked
        .iter()
        .all(|w| team.review(w, None).map(|r| r.state) == Some(ReviewState::Unknown)));
    assert_eq!(
        pr.badge_with(team.review(c, None)).text,
        "#24 checks pass \u{b7} review ?"
    );
}
