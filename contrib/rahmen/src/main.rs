//! remora-rahmen: shows remora's board on an e-paper panel, through a rahmen server.
//!
//! It asks the running remora for its list (`remora ctl list --json`), makes three tiles of
//! it (`tiles.rs`) and gives them to rahmen with `PUT /api/tiles/<key>`. remora itself
//! knows nothing of this and sends nothing anywhere; this program is what the user starts
//! when they want the board on their desk. It uses `curl` for the request, as remora uses
//! `gh`: no network code and no certificates of its own.

#![forbid(unsafe_code)]

mod tiles;

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use chrono::{Local, NaiveDateTime, TimeDelta};
use serde_json::Value;

use tiles::{Look, Tile, Times};

const USAGE: &str = "\
remora-rahmen: remora's board on an e-paper panel, through a rahmen server

remora-rahmen run [OPTIONS]
    Keeps three tiles on the rahmen server up to date: what waits for you, why and since
    when (<prefix>.turn), the worktrees where an agent works (<prefix>.working) and the
    other open pull requests (<prefix>.prs). Sends a tile when it changed, and all of
    them every 5 minutes so that rahmen can show them as old when this program or the
    computer is off. While remora is not running it sends nothing.

      --url URL          the rahmen server, e.g. http://rahmen.local:8765
                         (or RAHMEN_URL)
      --token-file FILE  a file with the access token and nothing else. Without it:
                         RAHMEN_TOKEN, then the file `token` in this program's folder
      --every SECONDS    how often to ask remora (default 20, at least 5)
      --lines N          lines a list gets at most (default 16, rahmen's limit)
      --prefix NAME      first part of the tile keys (default remora)
      --short-names      initials in place of the names of worktrees and branches
      --plain            lines as plain text, for a rahmen without lines with cells
      --once             send once and end

remora-rahmen show [--short-names] [--plain] [--lines N] [--prefix NAME]
    Prints the tiles it would send, as JSON, and sends nothing. Without times: only
    `run` sees when something began.

What is sent: names of worktrees and branches, the folder's name for a terminal outside
a repository, states, pull request numbers and counts, times, and why an agent waits as
one of a few fixed words. Never a terminal's title, nor the text of its note. The token's
folder: REMORA_RAHMEN_DIR, else %APPDATA%\\remora-rahmen on Windows and ~/.config/remora-rahmen elsewhere.
";

/// All tiles again this often, changed or not: rahmen counts a tile's age from here.
const HEARTBEAT: Duration = Duration::from_secs(300);
/// A tile is old after three missed heartbeats.
const VALID_MINUTES: u32 = 15;
/// A look at the board that comes this much later than `--every` says leaves a gap: what is
/// new then has no known time.
const GAP: Duration = Duration::from_secs(300);

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("run") => Options::parse(&args[1..]).and_then(run),
        Some("show") => Options::parse(&args[1..]).and_then(show),
        Some("--help" | "-h" | "help") | None => {
            print!("{USAGE}");
            Ok(())
        }
        Some(other) => Err(format!(
            "unknown command {other} (see: remora-rahmen --help)"
        )),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("remora-rahmen: {why}");
            ExitCode::FAILURE
        }
    }
}

struct Options {
    url: Option<String>,
    token_file: Option<PathBuf>,
    every: Duration,
    once: bool,
    look: Look,
}

impl Options {
    fn parse(args: &[String]) -> Result<Options, String> {
        let mut o = Options {
            url: std::env::var("RAHMEN_URL").ok().filter(|u| !u.is_empty()),
            token_file: None,
            every: Duration::from_secs(20),
            once: false,
            look: Look {
                valid_minutes: VALID_MINUTES,
                ..Look::default()
            },
        };
        let mut it = args.iter();
        while let Some(arg) = it.next() {
            let mut value = |name: &str| it.next().cloned().ok_or(format!("{name} needs a value"));
            let number = |name: &str, text: String| {
                text.parse::<u64>()
                    .map_err(|_| format!("{name} needs a number, not {text}"))
            };
            match arg.as_str() {
                "--url" => o.url = Some(value("--url")?),
                "--token-file" => o.token_file = Some(value("--token-file")?.into()),
                "--every" => {
                    let seconds = number("--every", value("--every")?)?;
                    o.every = Duration::from_secs(seconds.max(5));
                }
                "--lines" => {
                    o.look.lines = number("--lines", value("--lines")?)?.clamp(2, 16) as usize
                }
                "--prefix" => o.look.prefix = key_part(&value("--prefix")?)?,
                "--short-names" => o.look.short = true,
                "--plain" => o.look.plain = true,
                "--once" => o.once = true,
                other => return Err(format!("unknown option {other}")),
            }
        }
        Ok(o)
    }
}

/// A prefix that rahmen takes in a key: `a-z`, `0-9`, `.`, `_`, `-`, and short enough
/// that the longest key (`<prefix>.working`) stays within 64 characters.
fn key_part(text: &str) -> Result<String, String> {
    let ok = !text.is_empty()
        && text.len() <= 40
        && text
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c));
    ok.then(|| text.trim_end_matches('.').to_string())
        .filter(|t| !t.is_empty())
        .ok_or(format!(
            "--prefix takes a-z, 0-9, '.', '_' and '-', up to 40 characters, not {text}"
        ))
}

/// This program's own folder, where the token is by default.
fn own_dir() -> Result<PathBuf, String> {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
    if let Some(dir) = var("REMORA_RAHMEN_DIR") {
        return Ok(dir.into());
    }
    let base = if cfg!(windows) {
        var("APPDATA").map(PathBuf::from)
    } else {
        var("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| var("HOME").map(|home| PathBuf::from(home).join(".config")))
    };
    base.map(|b| b.join("remora-rahmen"))
        .ok_or("no folder to look for the token in: set REMORA_RAHMEN_DIR".to_string())
}

/// A program this one runs, without a console window flashing up on Windows.
fn program(name: &str) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut command = Command::new(name);
        command.creation_flags(0x0800_0000);
        command
    }
    #[cfg(not(windows))]
    Command::new(name)
}

/// The remora to ask: REMORA_BIN, else the one next to this program, else on the PATH.
fn remora() -> PathBuf {
    if let Some(named) = std::env::var_os("REMORA_BIN").filter(|v| !v.is_empty()) {
        return named.into();
    }
    let name = if cfg!(windows) {
        "remora.exe"
    } else {
        "remora"
    };
    std::env::current_exe()
        .ok()
        .and_then(|me| me.parent().map(|dir| dir.join(name)))
        .filter(|beside| beside.is_file())
        .unwrap_or_else(|| name.into())
}

/// What the running remora lists. An error when none runs or it cannot be asked.
fn board() -> Result<Value, String> {
    let out = program(&remora().to_string_lossy())
        .args(["ctl", "list", "--json"])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot run remora: {e}"))?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        return Err(said
            .lines()
            .next()
            .unwrap_or("remora ctl list failed")
            .to_string());
    }
    read_list(&out.stdout)
}

/// Remora's answer as a list. Anything else is an error: an empty board would say that
/// nobody waits, which nobody knows then.
fn read_list(said: &[u8]) -> Result<Value, String> {
    let list: Value =
        serde_json::from_slice(said).map_err(|e| format!("remora's list is not JSON: {e}"))?;
    match list["sessions"].is_array() {
        true => Ok(list),
        false => Err("remora's answer is not a list of sessions".into()),
    }
}

fn show(o: Options) -> Result<(), String> {
    let list = board()?;
    let all: Vec<Value> = tiles::tiles(&list, &Times::new(), &o.look)
        .into_iter()
        .map(|t| serde_json::json!({ "key": t.key, "body": t.body }))
        .collect();
    println!(
        "{}",
        serde_json::to_string_pretty(&all).map_err(|e| e.to_string())?
    );
    Ok(())
}

/// Where the tiles go, and with what token.
struct Server {
    url: String,
    token: String,
}

impl Server {
    fn from(o: &Options) -> Result<Server, String> {
        let url = o
            .url
            .clone()
            .ok_or("no server: give --url or set RAHMEN_URL")?;
        let url = url.trim().trim_end_matches('/').to_string();
        let plain = url
            .chars()
            .all(|c| c.is_ascii_graphic() && c != '"' && c != '\\');
        let host = url
            .strip_prefix("https://")
            .or_else(|| url.strip_prefix("http://"))
            .filter(|_| plain)
            .ok_or("the server's address is not a plain http:// or https:// address")?;
        // It is printed when the tiles arrived, and rahmen knows no such sign-in.
        if host.split('/').next().is_some_and(|h| h.contains('@')) {
            return Err("leave name and password out of the server's address".into());
        }
        let from_file = |file: &Path| {
            std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))
        };
        let token = match (&o.token_file, std::env::var("RAHMEN_TOKEN").ok()) {
            (Some(file), _) => from_file(file)?,
            (None, Some(token)) if !token.is_empty() => token,
            _ => {
                let file = own_dir()?.join("token");
                from_file(&file).map_err(|why| {
                    format!("no token: give --token-file, set RAHMEN_TOKEN or write it to {why}")
                })?
            }
        };
        // Some editors on Windows put a byte order mark in front.
        let token = token.trim_start_matches('\u{feff}').trim().to_string();
        // It goes into a header: nothing that could end the line or the quotes around it.
        let plain = token
            .chars()
            .all(|c| c.is_ascii_graphic() && c != '"' && c != '\\');
        if token.is_empty() || !plain {
            return Err("the token is empty or has characters no token has".into());
        }
        Ok(Server { url, token })
    }

    /// Gives one tile to rahmen. The answer's status, or why there was none.
    fn put(&self, tile: &Tile) -> Result<(u16, String), String> {
        // curl reads everything from its standard input, so the token never shows in the
        // list of running programs. In a quoted value `\` and `"` are escaped.
        let quoted = |text: &str| text.replace('\\', "\\\\").replace('"', "\\\"");
        let config = format!(
            "url = \"{}/api/tiles/{}\"\nrequest = \"PUT\"\n\
             header = \"Authorization: Bearer {}\"\n\
             header = \"Content-Type: application/json\"\n\
             data-binary = \"{}\"\n\
             silent\nshow-error\nmax-time = 15\nwrite-out = \"\\n%{{http_code}}\"\n",
            self.url,
            tile.key,
            self.token,
            quoted(&tile.body.to_string()),
        );
        let mut curl = program("curl")
            // `-q` first: not the user's own curl settings, which could log the token.
            .args(["-q", "--config", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot run curl: {e}"))?;
        if let Some(mut stdin) = curl.stdin.take() {
            // curl may end before it read everything; its own message says why.
            let _ = stdin.write_all(config.as_bytes());
        }
        let out = curl.wait_with_output().map_err(|e| format!("curl: {e}"))?;
        let said = String::from_utf8_lossy(&out.stdout).to_string();
        let (body, code) = said.rsplit_once('\n').unwrap_or(("", &said));
        match code.trim().parse::<u16>() {
            Ok(code) if code > 0 => Ok((code, body.chars().take(200).collect())),
            _ => {
                let why = String::from_utf8_lossy(&out.stderr);
                Err(why.lines().next().unwrap_or("no answer").trim().to_string())
            }
        }
    }
}

/// What happened to a tile that was to be sent.
enum Sent {
    Ok,
    /// rahmen does not take this form: lines with cells came later.
    NotThisForm(String),
    Failed(String),
}

fn send(server: &Server, tile: &Tile) -> Sent {
    match server.put(tile) {
        Ok((200..=299, _)) => Sent::Ok,
        Ok((400 | 422, said)) => Sent::NotThisForm(said),
        Ok((401 | 403, _)) => {
            Sent::Failed("rahmen refuses the token (it needs reach `tiles` and this prefix)".into())
        }
        Ok((429, _)) => Sent::Failed("rahmen says: too many calls this hour".into()),
        Ok((code, said)) => Sent::Failed(format!("rahmen answers {code}: {said}")),
        Err(why) => Sent::Failed(why),
    }
}

/// Since when each line of "Your turn" stands there, as far as this run saw it begin.
/// remora does not say it, and what was there at the first look has no time: when it
/// began nobody knows.
struct Memory {
    since: HashMap<String, Option<NaiveDateTime>>,
    looked: Option<NaiveDateTime>,
    /// The longest time between two looks that is no gap.
    gap: TimeDelta,
}

impl Memory {
    /// For a board looked at this often.
    fn new(every: Duration) -> Memory {
        Memory {
            since: HashMap::new(),
            looked: None,
            gap: TimeDelta::from_std(every.saturating_add(GAP)).unwrap_or(TimeDelta::MAX),
        }
    }

    /// Takes in what stands there at `now` and gives the times to show.
    fn look(&mut self, ids: Vec<String>, now: NaiveDateTime) -> Times {
        // After a longer gap (a remora that was off, a computer that slept) a new line
        // began at any time within it. One that was there before keeps its time.
        let gap = self.looked.map(|at| now - at);
        let watched = gap.is_some_and(|gap| gap >= TimeDelta::zero() && gap <= self.gap);
        let old = std::mem::take(&mut self.since);
        self.since = ids
            .into_iter()
            .map(|id| {
                let since = old.get(&id).copied().unwrap_or(watched.then_some(now));
                (id, since)
            })
            .collect();
        self.looked = Some(now);
        let known = self.since.iter().filter_map(|(id, at)| Some((id, (*at)?)));
        known.map(|(id, at)| (id.clone(), when(at, now))).collect()
    }
}

/// A moment as the panel shows it: never how long ago, which would redraw it for nothing.
/// The time today, the weekday within the last days, else the date.
fn when(at: NaiveDateTime, now: NaiveDateTime) -> String {
    let form = match (now.date() - at.date()).num_days() {
        0 => "%H:%M",
        1..=6 => "%a",
        _ => "%m-%d",
    };
    at.format(form).to_string()
}

/// Says a thing once, and again only after something else was said.
#[derive(Default)]
struct Voice {
    last: String,
}

impl Voice {
    fn say(&mut self, text: &str) {
        if self.last != text {
            eprintln!("remora-rahmen: {text}");
            self.last = text.to_string();
        }
    }
}

/// Sends the tiles rahmen does not have yet, or all of them when `due`. `there` is what
/// rahmen has of each tile, as far as this run knows. Turns `look` to plain lines when
/// this rahmen takes no others, and starts over.
fn deliver(
    server: &Server,
    list: &Value,
    times: &Times,
    due: bool,
    look: &mut Look,
    there: &mut HashMap<String, String>,
    voice: &mut Voice,
) -> Result<(), String> {
    let mut refused = None;
    let mut todo = tiles::tiles(list, times, look).into_iter();
    while let Some(tile) = todo.next() {
        let body = tile.body.to_string();
        if !due && there.get(&tile.key) == Some(&body) {
            continue;
        }
        // Until it says yes nobody knows which one it has.
        there.remove(&tile.key);
        match send(server, &tile) {
            Sent::Ok => {
                there.insert(tile.key, body);
            }
            Sent::NotThisForm(_) if !look.plain => {
                voice.say("this rahmen does not take lines with cells; sending plain lines");
                look.plain = true;
                there.clear();
                todo = tiles::tiles(list, times, look).into_iter();
            }
            Sent::NotThisForm(said) => {
                refused = Some(format!("rahmen refuses {}: {said}", tile.key));
            }
            // The same trouble meets every tile; ask again next time.
            Sent::Failed(why) => return Err(why),
        }
    }
    refused.map_or(Ok(()), Err)
}

fn run(mut o: Options) -> Result<(), String> {
    let server = Server::from(&o)?;
    let mut voice = Voice::default();
    let mut there: HashMap<String, String> = HashMap::new();
    let mut memory = Memory::new(o.every);
    let mut all_sent: Option<Instant> = None;
    loop {
        match board() {
            Err(why) => {
                // Nothing is sent: the tiles age on the panel, which is the truth.
                voice.say(&format!("{why}; sending nothing"));
                if o.once {
                    return Err(why);
                }
            }
            Ok(list) => {
                let due = all_sent.is_none_or(|at| at.elapsed() >= HEARTBEAT);
                let sent = deliver(
                    &server,
                    &list,
                    &memory.look(tiles::turn_ids(&list), Local::now().naive_local()),
                    due,
                    &mut o.look,
                    &mut there,
                    &mut voice,
                );
                match sent {
                    Err(why) => {
                        voice.say(&why);
                        if o.once {
                            return Err(why);
                        }
                    }
                    Ok(()) => {
                        if due {
                            all_sent = Some(Instant::now());
                        }
                        voice.say(&format!("the tiles are on {}", server.url));
                    }
                }
            }
        }
        if o.once {
            return Ok(());
        }
        std::thread::sleep(o.every);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read};
    use std::net::TcpListener;

    /// What a request brought: its first line, the headers and the body.
    type Got = (String, String, String);

    fn answer_once(status: &'static str) -> (String, std::thread::JoinHandle<Got>) {
        let (url, served) = answer(vec![status]);
        let one = std::thread::spawn(move || served.join().unwrap().remove(0));
        (url, one)
    }

    /// A server that answers one request after the other with these and gives back what it got.
    fn answer(statuses: Vec<&'static str>) -> (String, std::thread::JoinHandle<Vec<Got>>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let one = move |status: &str| {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            let (mut headers, mut length) = (String::new(), 0usize);
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line.trim().is_empty() {
                    break;
                }
                if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                    length = n.trim().parse().unwrap();
                }
                headers.push_str(&line);
            }
            let mut body = vec![0u8; length];
            reader.read_exact(&mut body).unwrap();
            let said = r#"{"error":"no"}"#;
            let reply = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{said}",
                said.len()
            );
            reader.get_mut().write_all(reply.as_bytes()).unwrap();
            (first, headers, String::from_utf8(body).unwrap())
        };
        let served = std::thread::spawn(move || statuses.into_iter().map(one).collect());
        (url, served)
    }

    fn tile() -> Tile {
        Tile {
            key: "remora.turn".into(),
            // Quotes, a backslash and letters beyond ASCII must arrive as they are.
            body: serde_json::json!({"kind": "list", "label": "Sessions",
                                     "lines": [{"text": "a \"b\" \\ c \u{fc}\u{b7}"}]}),
        }
    }

    #[test]
    fn a_tile_arrives_as_it_was_with_the_token_in_a_header() {
        let (url, served) = answer_once("200 OK");
        let server = Server {
            url,
            token: "rt_made-up".into(),
        };
        assert!(matches!(send(&server, &tile()), Sent::Ok));
        let (first, headers, body) = served.join().unwrap();
        assert!(
            first.starts_with("PUT /api/tiles/remora.turn HTTP/1.1"),
            "{first}"
        );
        let headers = headers.to_lowercase();
        assert!(
            headers.contains("authorization: bearer rt_made-up"),
            "{headers}"
        );
        assert!(
            headers.contains("content-type: application/json"),
            "{headers}"
        );
        let got: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(got, tile().body);
    }

    #[test]
    fn what_rahmen_answers_decides_what_happens_next() {
        // An older rahmen refuses lines with cells: the sender falls back to plain lines.
        let (url, served) = answer_once("400 Bad Request");
        let token = String::from("rt_made-up");
        let old = Server { url, token };
        assert!(matches!(send(&old, &tile()), Sent::NotThisForm(said) if said.contains("no")));
        served.join().unwrap();

        let (url, served) = answer_once("401 Unauthorized");
        let token = String::from("rt_made-up");
        let refused = Server { url, token };
        assert!(matches!(send(&refused, &tile()), Sent::Failed(why) if why.contains("token")));
        served.join().unwrap();

        // Nobody listens there: said, not hidden, and never counted as sent.
        let free = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("http://127.0.0.1:{}", free.local_addr().unwrap().port());
        drop(free);
        let token = String::from("rt_made-up");
        assert!(matches!(
            send(&Server { url, token }, &tile()),
            Sent::Failed(_)
        ));
    }

    #[test]
    fn options_are_checked_before_anything_is_sent() {
        let args = |text: &str| text.split(' ').map(String::from).collect::<Vec<_>>();
        let o = Options::parse(&args(
            "--every 1 --lines 99 --prefix work.remora --short-names",
        ))
        .unwrap();
        assert_eq!(o.every, Duration::from_secs(5));
        assert_eq!(o.look.lines, 16);
        assert_eq!(o.look.prefix, "work.remora");
        assert!(o.look.short && !o.look.plain && !o.once);
        assert_eq!(o.look.valid_minutes, 15);
        assert!(Options::parse(&args("--prefix Remora")).is_err());
        assert!(Options::parse(&args("--every soon")).is_err());
        assert!(Options::parse(&args("--loud")).is_err());

        let with = |url: &str| Options {
            url: Some(url.into()),
            token_file: None,
            every: Duration::from_secs(20),
            once: true,
            look: Look::default(),
        };
        // Only an address curl can be given whole; a token is never read for a bad one.
        assert!(Server::from(&with("ftp://frame.example")).is_err());
        assert!(Server::from(&with("http://frame.example/\" -o x")).is_err());
        let why = Server::from(&with("http://me:secret@frame.example"))
            .err()
            .unwrap();
        assert!(!why.contains("secret"), "{why}");
    }

    #[test]
    fn an_older_rahmen_gets_plain_lines_and_an_unchanged_board_sends_nothing() {
        let list = serde_json::json!({"sessions": [{"id": 1, "state": "working", "pr": null,
            "group": {"key": "/src/shop", "name": "shop", "branch": "main", "repo": "shop"}}]});
        // The first list is taken, the second refused, then all three go again as plain.
        let ok = "200 OK";
        let (url, served) = answer(vec![ok, "400 Bad Request", ok, ok, ok]);
        let token = String::from("rt_made-up");
        let server = Server { url, token };
        let (mut look, mut there, mut voice) = (Look::default(), HashMap::new(), Voice::default());
        let times = Times::new();
        let mut go = |due| {
            deliver(
                &server, &list, &times, due, &mut look, &mut there, &mut voice,
            )
        };
        assert_eq!(go(true), Ok(()));
        let got = served.join().unwrap();
        let body = |at: usize| serde_json::from_str::<Value>(&got[at].2).unwrap();
        assert!(body(1)["lines"][0].is_object());
        assert_eq!(body(3)["lines"], serde_json::json!(["shop: working"]));
        // Nobody listens any more: an unchanged board does not even ask.
        assert_eq!(go(false), Ok(()));
        assert!(go(true).is_err());
        assert!(look.plain);
        // The first one failed, so nobody knows whether rahmen has it.
        assert!(!there.contains_key("remora.turn") && there.contains_key("remora.working"));
    }

    #[test]
    fn an_answer_that_is_no_list_is_an_error_and_not_an_empty_board() {
        assert!(read_list(br#"{"sessions": []}"#).is_ok());
        for said in ["null", r#"{"error": "x"}"#, "half"] {
            assert!(read_list(said.as_bytes()).is_err(), "{said}");
        }
    }

    #[test]
    fn a_time_is_shown_only_for_what_this_run_saw_begin() {
        let at = |text: &str| NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S").unwrap();
        let ids = |all: &[&str]| all.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        let mut memory = Memory::new(Duration::from_secs(20));
        // There before the first look: nobody knows since when.
        let first = memory.look(ids(&["old"]), at("2026-03-02 17:20:00"));
        assert!(first.is_empty());
        let next = memory.look(ids(&["old", "new"]), at("2026-03-02 17:20:20"));
        assert_eq!(next, Times::from([("new".into(), "17:20".into())]));
        // It keeps its time while it stands there, and says the day once that is another.
        let later = memory.look(ids(&["new"]), at("2026-03-02 17:24:00"));
        assert_eq!(later["new"], "17:20");
        // A night of sleep: what was there keeps its time, what came since has none.
        let morning = memory.look(ids(&["new", "night"]), at("2026-03-03 08:00:00"));
        assert_eq!(morning, Times::from([("new".into(), "Mon".into())]));
        // Gone and back is a new beginning.
        memory.look(ids(&[]), at("2026-03-03 08:00:20"));
        let back = memory.look(ids(&["new"]), at("2026-03-03 08:00:40"));
        assert_eq!(back["new"], "08:00");
        // Asked to look only every 10 minutes: that is no gap, an hour is one.
        let mut slow = Memory::new(Duration::from_secs(600));
        slow.look(ids(&[]), at("2026-03-02 17:00:00"));
        let next = slow.look(ids(&["new"]), at("2026-03-02 17:10:03"));
        assert_eq!(next["new"], "17:10");
        let after = slow.look(ids(&["late"]), at("2026-03-02 18:10:03"));
        assert!(after.is_empty());
        assert_eq!(
            when(at("2026-03-02 17:20:00"), at("2026-03-09 08:00:00")),
            "03-02"
        );
    }
}
