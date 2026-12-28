//! The local listener as `remora ctl` and outsiders meet it.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;

use remora_ui::hub::{Hub, Request};
use remora_ui::scenario::Scenario;
use remora_ui::server::{self, Patient, Web};
use remora_ui::session::Clock;
use serde_json::{json, Value};

/// A browser view's socket. `Patient`: a signal does not end a read or write on it
/// (on Linux one breaks a wait with a timeout), within the time limit set on it.
type View = tungstenite::WebSocket<Patient<TcpStream>>;

const SCRIPT: &str = r#"
session one
@0 \e]0;first\x07hello
^0 {"hook_event_name":"PreToolUse","tool_name":"AskUserQuestion","cwd":"/work/shop"}
session two
@0 \e]0;second\x07
"#;

fn board() -> (Arc<Hub>, Arc<Web>) {
    let hub = Hub::new(Clock::fixed(), || {});
    Scenario::parse(SCRIPT)
        .unwrap()
        .start(&hub)
        .advance(&hub, 5000);
    let web = server::start(hub.clone(), 0).unwrap();
    (hub, web)
}

fn ask(web: &Web, body: Value) -> Result<Value, String> {
    server::ctl_request(web.port, &web.key(), &body)
}

/// Sends raw HTTP and returns the status line.
fn raw(web: &Web, request: String) -> String {
    let mut stream = Patient(TcpStream::connect(("127.0.0.1", web.port)).unwrap());
    stream.write_all(request.as_bytes()).unwrap();
    // Only the first line: an accepted WebSocket stays open.
    stream
        .0
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    let mut answer = Vec::new();
    let mut byte = [0u8; 1];
    while !answer.ends_with(b"\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
        answer.push(byte[0]);
    }
    String::from_utf8_lossy(&answer).trim().to_string()
}

fn post(web: &Web, extra_headers: &str, key: &str) -> String {
    let body = r#"{"cmd":"list"}"#;
    raw(
        web,
        format!(
            "POST /ctl HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nX-Remora-Key: {key}\r\n{extra_headers}\
             Content-Length: {}\r\n\r\n{body}",
            web.port,
            body.len()
        ),
    )
}

#[test]
fn list_tells_state_title_and_place_of_every_session() {
    let (_hub, web) = board();
    let answer = ask(&web, json!({"cmd": "list"})).unwrap();
    let sessions = answer["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 2);
    assert_eq!(sessions[0]["title"], "first");
    assert_eq!(sessions[0]["state"], "needs-you");
    assert_eq!(sessions[0]["note"], "question");
    assert_eq!(sessions[0]["place"], "shop");
    assert_eq!(sessions[1]["state"], "idle");
    assert!(sessions[1]["link"].as_str().unwrap().ends_with("&s=2"));
}

/// Two pull requests, one on top of the other, each in its own worktree, and a terminal
/// with neither. All names are made up.
const STACK: &str = r#"
session cart
^0 {"hook_event_name":"SessionEnd","cwd":"/work/shop"}
branch feat/cart
%0 {"number":41,"state":"open","checks":"pending","counts":{"passed":2,"pending":1},"repo":"owner/shop"}
session coupons
^0 {"hook_event_name":"SessionEnd","cwd":"/work/shop-coupons"}
branch feat/coupons
%0 {"number":42,"state":"draft","base":"feat/cart"}
session plain
@0 hello
"#;

#[test]
fn list_gives_scripts_the_pull_request_as_fields_and_what_a_worktree_stands_under() {
    let hub = Hub::new(Clock::fixed(), || {});
    Scenario::parse(STACK)
        .unwrap()
        .start(&hub)
        .advance(&hub, 5000);
    let web = server::start(hub.clone(), 0).unwrap();
    let answer = ask(&web, json!({"cmd": "list"})).unwrap();
    let sessions = answer["sessions"].as_array().unwrap();
    let of = |branch: &str| {
        sessions
            .iter()
            .find(|s| s["group"]["branch"] == branch)
            .unwrap_or_else(|| panic!("no {branch} in {answer}"))
    };

    let cart = of("feat/cart");
    assert_eq!(cart["pr"]["number"], 41);
    assert_eq!(cart["pr"]["state"], "open");
    assert_eq!(cart["pr"]["checks"], "pending");
    assert_eq!(
        cart["pr"]["counts"],
        json!({"passed": 2, "failed": 0, "pending": 1})
    );
    assert_eq!(cart["pr"]["repo"], "owner/shop");
    // What remora does not know is left out, not guessed.
    assert!(cart["pr"].get("base").is_none(), "{cart}");
    assert!(cart["pr"].get("comments").is_none(), "{cart}");
    assert!(cart["group"]["parent"].is_null(), "{cart}");

    // The second stands on the first: by its base as GitHub has it, and as a worktree.
    let coupons = of("feat/coupons");
    assert_eq!(coupons["pr"]["base"], "feat/cart");
    assert_eq!(coupons["group"]["depth"], 1);
    assert_eq!(coupons["group"]["parent"], cart["group"]["key"]);
    // The words for people stay as they were.
    assert!(coupons["badge"]["text"]
        .as_str()
        .unwrap()
        .starts_with("#42"));

    let plain = sessions.iter().find(|s| s["title"] == "plain").unwrap();
    assert!(plain["pr"].is_null(), "{plain}");
}

#[test]
fn close_ends_a_session_and_unknown_numbers_are_an_error() {
    let (hub, web) = board();
    ask(&web, json!({"cmd": "close", "id": 2})).unwrap();
    hub.reap();
    assert_eq!(hub.list().len(), 1);
    let error = ask(&web, json!({"cmd": "close", "id": 9})).unwrap_err();
    assert_eq!(error, "no session 9");
    assert!(ask(&web, json!({"cmd": "close"})).is_err());
    assert!(ask(&web, json!({"cmd": "type", "id": 1, "text": "rm -rf"})).is_err());
}

#[test]
fn window_commands_wait_for_the_window_and_say_so_when_there_is_none() {
    let (hub, web) = board();
    let error = ask(&web, json!({"cmd": "focus", "id": 1})).unwrap_err();
    assert_eq!(error, "this remora has no window");
    hub.set_has_window();
    ask(&web, json!({"cmd": "focus", "id": 2})).unwrap();
    ask(&web, json!({"cmd": "next"})).unwrap();
    assert!(ask(&web, json!({"cmd": "focus", "id": 7})).is_err());
    assert_eq!(hub.take_requests(), [Request::Focus(2), Request::Next]);
}

#[test]
fn new_starts_a_program_in_the_given_folder() {
    let (hub, web) = board();
    let dir = std::env::temp_dir();
    let command: Vec<&str> = if cfg!(windows) {
        vec!["cmd.exe", "/c", "ping -n 20 127.0.0.1 > nul"]
    } else {
        vec!["sleep", "20"]
    };
    let answer = ask(&web, json!({"cmd": "new", "cwd": dir, "command": command})).unwrap();
    let id = answer["id"].as_u64().unwrap() as u32;
    assert!(hub.get(id).is_some());
    let missing = dir.join("remora-no-such-folder");
    assert!(ask(
        &web,
        json!({"cmd": "new", "cwd": missing, "command": command})
    )
    .is_err());
    hub.get(id).unwrap().kill();
}

#[test]
fn new_resumes_a_conversation_by_its_id() {
    // A stand-in for Claude Code that only shows how it was called.
    let hub = Hub::with_hooks(Clock::real(), || {});
    let shell = remora_ui::session::default_command();
    hub.set_agent_program(Some(vec![shell[0].clone()]));
    let web = server::start(hub.clone(), 0).unwrap();
    let dir = std::env::temp_dir();
    let id = "0b9c-41aa_e7";
    let answer = ask(
        &web,
        json!({"cmd": "new", "agent": true, "cwd": dir, "resume": id, "model": "opus"}),
    )
    .unwrap();
    let session = hub.get(answer["id"].as_u64().unwrap() as u32).unwrap();
    let command = session.command.join(" ");
    assert!(
        command.ends_with("--model opus --resume 0b9c-41aa_e7"),
        "{command}"
    );
    session.kill();
    // Never an option or a path in its place, and only for Claude Code.
    for bad in ["--dangerously-skip-permissions", "../x", "a b", ""] {
        let body = json!({"cmd": "new", "agent": true, "cwd": dir, "resume": bad});
        assert!(ask(&web, body).is_err(), "{bad}");
    }
    let shell_with_id = json!({"cmd": "new", "cwd": dir, "resume": id});
    assert!(ask(&web, shell_with_id).is_err());
    hub.cleanup();
}

#[test]
fn outsiders_are_refused() {
    let (_hub, web) = board();
    let ok = "HTTP/1.1 200 OK";
    let no = "HTTP/1.1 403 Forbidden";
    assert_eq!(post(&web, "", &web.key()), ok);
    // A wrong key, or a web page (which always sends an Origin on a POST).
    assert_eq!(post(&web, "", "0123456789abcdef0123456789abcdef"), no);
    let origin = format!("Origin: http://127.0.0.1:{}\r\n", web.port);
    assert_eq!(post(&web, &origin, &web.key()), no);
    assert_eq!(
        post(&web, "Origin: http://evil.example\r\n", &web.key()),
        no
    );
    // Another name for the same address (DNS rebinding).
    let rebound = format!(
        "POST /ctl HTTP/1.1\r\nHost: evil.example:{}\r\nX-Remora-Key: {}\r\nContent-Length: 2\r\n\r\n{{}}",
        web.port,
        web.key()
    );
    assert_eq!(raw(&web, rebound), no);
    // The browser socket without its key, and with a foreign Origin.
    let ws = |origin: &str, key: &str| {
        raw(
            &web,
            format!(
                "GET /ws HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: {origin}\r\nUpgrade: websocket\r\n\
                 Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Protocol: {key}\r\n\r\n",
                web.port
            ),
        )
    };
    let here = format!("http://127.0.0.1:{}", web.port);
    assert_eq!(ws(&here, "wrong"), no);
    assert_eq!(ws("http://evil.example", &web.key()), no);
    assert_eq!(ws(&here, &web.key()), "HTTP/1.1 101 Switching Protocols");
}

#[test]
fn list_says_whether_work_runs_on_behind_an_ended_turn_and_nothing_where_unknown() {
    let (hub, web) = board();
    let background = |event: Option<&str>| {
        if let Some(event) = event {
            hub.list()[0].hook(event);
        }
        let list = ask(&web, json!({"cmd": "list"})).unwrap();
        list["sessions"][0].get("background").cloned()
    };
    // In a turn (it asked a question): only the end of a turn says it.
    assert_eq!(background(None), None);
    let stop = r#"{"hook_event_name":"Stop","background":2}"#;
    assert_eq!(background(Some(stop)), Some(json!(true)));
    let turn = r#"{"hook_event_name":"UserPromptSubmit"}"#;
    assert_eq!(background(Some(turn)), None);
    let stop = r#"{"hook_event_name":"Stop"}"#;
    assert_eq!(background(Some(stop)), Some(json!(false)));
    let end = r#"{"hook_event_name":"SessionEnd"}"#;
    assert_eq!(background(Some(end)), None);
}

#[test]
fn restart_names_the_agents_it_would_cut_off_and_waits_when_asked() {
    let (hub, web) = board();
    // Session one is in a turn: it asked a question.
    let refused = ask(&web, json!({"cmd": "restart"})).unwrap_err();
    assert!(refused.contains("1 agent is mid-turn: first"), "{refused}");
    assert!(refused.contains("--when-idle"), "{refused}");
    assert!(!hub.restart_due());

    let said = ask(&web, json!({"cmd": "restart", "when_idle": true})).unwrap();
    let waits = "restarting once no agent is mid-turn or has work in the background (now: first)";
    assert_eq!(said["said"], waits);
    assert!(!hub.restart_due());
    // The turn ended, but a subagent still runs: asked again, it still waits.
    hub.list()[0].hook(r#"{"hook_event_name":"Stop","background":1}"#);
    let said = ask(&web, json!({"cmd": "restart", "when_idle": true})).unwrap();
    assert_eq!(said["said"], waits);
    assert!(!hub.restart_due());
    hub.list()[0].hook(r#"{"hook_event_name":"Stop"}"#);
    // Every turn ended: first the warning in the header, then the restart.
    assert!(!hub.restart_due());
    assert!(hub.restart_note().unwrap().contains("any key waits"));
    hub.clock
        .set(hub.clock.now() + remora_ui::hub::RESTART_WARN_MS);
    assert!(hub.restart_due());
}

#[test]
fn a_plain_restart_also_refuses_while_work_runs_in_the_background() {
    let (hub, web) = board();
    let restart = json!({"cmd": "restart"});
    // A turn only: said as before, the way the quit question says it.
    let refused = ask(&web, restart.clone()).unwrap_err();
    assert_eq!(
        refused,
        "1 agent is mid-turn: first. Restarting cuts its turn off. \
         Run again with --when-idle to wait, or --yes to restart anyway."
    );

    // A turn, and another agent with a subagent still running: both named, each as what
    // it is.
    let list = hub.list();
    let [first, second] = &list[..] else {
        panic!("two sessions")
    };
    second.hook(r#"{"hook_event_name":"UserPromptSubmit"}"#);
    second.hook(r#"{"hook_event_name":"Stop","background":1}"#);
    let refused = ask(&web, restart.clone()).unwrap_err();
    assert_eq!(
        refused,
        "1 agent is mid-turn: first; 1 agent has work in the background: second. \
         Restarting cuts both off. Run again with --when-idle to wait, or --yes to restart \
         anyway."
    );

    // Background work only: refused too, and never called mid-turn.
    first.hook(r#"{"hook_event_name":"Stop","background":2}"#);
    let refused = ask(&web, restart.clone()).unwrap_err();
    assert_eq!(
        refused,
        "2 agents have work in the background: first, second. Restarting cuts that work \
         off. Run again with --when-idle to wait, or --yes to restart anyway."
    );
    assert!(!hub.restart_due());

    // --when-idle still waits, --yes still restarts.
    let said = ask(&web, json!({"cmd": "restart", "when_idle": true})).unwrap();
    assert_eq!(
        said["said"],
        "restarting once no agent is mid-turn or has work in the background \
         (now: first, second)"
    );
    assert!(!hub.restart_due());
    let said = ask(&web, json!({"cmd": "restart", "yes": true})).unwrap();
    assert_eq!(said["said"], "restarting");
    assert!(hub.restart_due());
}

#[test]
fn list_tells_about_a_newer_remora_and_update_needs_a_checkout() {
    let (hub, web) = board();
    assert_eq!(
        ask(&web, json!({"cmd": "list"})).unwrap()["update"],
        Value::Null
    );
    hub.set_update(remora_ui::hub::Update::Behind(2));
    let list = ask(&web, json!({"cmd": "list"})).unwrap();
    assert_eq!(list["update"], "2 new commits for remora: remora update");
    // A scenario has no checkout to pull: refused, nothing started.
    let refused = ask(&web, json!({"cmd": "update"})).unwrap_err();
    assert!(
        refused.contains("not built from a git checkout"),
        "{refused}"
    );
    assert_eq!(hub.update(), remora_ui::hub::Update::Behind(2));
}

#[test]
fn the_browser_view_hears_about_a_newer_remora_with_the_list() {
    use tungstenite::client::IntoClientRequest;
    let (hub, web) = board();
    hub.set_update(remora_ui::hub::Update::Ready("4f2c9e1".into()));
    let here = format!("http://127.0.0.1:{}", web.port);
    let mut request = format!("ws://127.0.0.1:{}/ws", web.port)
        .into_client_request()
        .unwrap();
    let headers = request.headers_mut();
    headers.insert("Origin", here.parse().unwrap());
    headers.insert("Sec-WebSocket-Protocol", web.key().parse().unwrap());
    let stream = TcpStream::connect(("127.0.0.1", web.port)).unwrap();
    let (mut ws, _) = tungstenite::client(request, Patient(stream)).unwrap();
    // The list comes first, before any screen.
    let first = ws.read().unwrap();
    let list: Value = serde_json::from_str(first.to_text().unwrap()).unwrap();
    assert_eq!(
        list["update"],
        "remora 4f2c9e1 is built: remora ctl restart"
    );
    assert_eq!(list["sessions"].as_array().unwrap().len(), 2);
}

#[test]
fn the_browser_view_finds_worktrees_off_the_board_and_brings_one_in() {
    use tungstenite::client::IntoClientRequest;
    let (hub, web) = board();
    let dir = std::path::PathBuf::from("/home/me/src/shop-wt/spike cache");
    hub.set_others(vec![(dir.clone(), Some("spike/cache".into()))]);
    let mut request = format!("ws://127.0.0.1:{}/ws", web.port)
        .into_client_request()
        .unwrap();
    let headers = request.headers_mut();
    let here = format!("http://127.0.0.1:{}", web.port);
    headers.insert("Origin", here.parse().unwrap());
    headers.insert("Sec-WebSocket-Protocol", web.key().parse().unwrap());
    let stream = TcpStream::connect(("127.0.0.1", web.port)).unwrap();
    let (mut ws, _) = tungstenite::client(request, Patient(stream)).unwrap();
    let list = next_list(&mut ws, |_| true);
    let others = list["others"].as_array().unwrap();
    assert_eq!(others.len(), 1);
    assert_eq!(others[0]["name"], "spike cache");
    assert_eq!(others[0]["branch"], "spike/cache");
    let key = others[0]["key"].as_str().unwrap().to_string();
    // A folder name with a space comes through whole.
    ws.send(tungstenite::Message::text(format!("bring {key}")))
        .unwrap();
    let on_board = next_list(&mut ws, |list| {
        list["sessions"].as_array().unwrap().len() == 3
    });
    assert!(on_board["others"].as_array().unwrap().is_empty());
    assert_eq!(hub.list().len(), 3);
}

/// A browser view's socket to this listener, as the page opens it.
fn view(web: &remora_ui::server::Web) -> View {
    use tungstenite::client::IntoClientRequest;
    let mut request = format!("ws://127.0.0.1:{}/ws", web.port)
        .into_client_request()
        .unwrap();
    let headers = request.headers_mut();
    let here = format!("http://127.0.0.1:{}", web.port);
    headers.insert("Origin", here.parse().unwrap());
    headers.insert("Sec-WebSocket-Protocol", web.key().parse().unwrap());
    let stream = TcpStream::connect(("127.0.0.1", web.port)).unwrap();
    tungstenite::client(request, Patient(stream)).unwrap().0
}

#[test]
fn a_view_that_comes_back_learns_whether_it_is_the_same_remora_and_build() {
    let (hub, web) = board();
    let first = next_list(&mut view(&web), |_| true);
    let again = next_list(&mut view(&web), |_| true);
    // The same run: the page keeps its place; the same build: no reload.
    assert_eq!(first["build"], remora_ui::link::BUILD);
    assert!(first["instance"].as_str().is_some_and(|i| i.len() == 32));
    assert_eq!(first["instance"], again["instance"]);
    // Another run (after a restart) is told apart, whatever its session numbers.
    let other = remora_ui::server::start(hub, 0).unwrap();
    let after = next_list(&mut view(&other), |_| true);
    assert_ne!(after["instance"], first["instance"]);
}

#[test]
fn a_quiet_view_still_hears_from_remora_so_it_can_tell_a_dead_connection() {
    let (_hub, web) = board();
    let mut ws = view(&web);
    next_list(&mut ws, |_| true);
    // Nothing changes on this board: what comes now is the heartbeat, an empty object.
    let wait = remora_ui::link::HEARTBEAT_MS;
    ws.get_ref()
        .0
        .set_read_timeout(Some(std::time::Duration::from_millis(wait + 5000)))
        .unwrap();
    let start = std::time::Instant::now();
    loop {
        let message = ws.read().expect("a word within the heartbeat");
        if message.to_text().ok() == Some("{}") {
            break;
        }
        assert!(start.elapsed().as_millis() < u128::from(wait) + 5000);
    }
    assert!(start.elapsed().as_millis() >= u128::from(wait) - 1000);
}

/// The next list of sessions the browser view gets that `wanted` accepts.
fn next_list(ws: &mut View, wanted: impl Fn(&Value) -> bool) -> Value {
    loop {
        let message = ws.read().unwrap();
        let Ok(list) = serde_json::from_str::<Value>(message.to_text().unwrap_or("")) else {
            continue;
        };
        if list["sessions"].is_array() && wanted(&list) {
            return list;
        }
    }
}

#[test]
fn a_worktree_made_with_ctl_stands_under_the_one_it_was_made_off() {
    let root = std::env::temp_dir()
        .join(remora_ui::test_dir())
        .join("ctl-worktree-parent");
    let _ = std::fs::remove_dir_all(&root);
    let main = root.join("shop");
    std::fs::create_dir_all(&main).unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "start",
        ],
    ] {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&main)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let hub = Hub::new(Clock::real(), || {});
    let web = server::start(hub.clone(), 0).unwrap();
    // A terminal in the main checkout, then `remora ctl worktree feat/auth` typed there.
    ask(&web, json!({"cmd": "new", "cwd": main})).unwrap();
    ask(
        &web,
        json!({"cmd": "worktree", "name": "feat/auth", "from": main}),
    )
    .unwrap();
    let list = ask(&web, json!({"cmd": "list"})).unwrap();
    let groups: Vec<(String, u64)> = list["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            let group = &s["group"];
            (
                group["name"].as_str().unwrap().to_string(),
                group["depth"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        groups,
        [("shop".to_string(), 0), ("feat-auth".to_string(), 1)]
    );
    for s in hub.list() {
        s.kill();
    }
}
