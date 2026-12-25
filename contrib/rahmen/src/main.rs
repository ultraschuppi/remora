//! remora-rahmen: shows remora's board on an e-paper panel, through a rahmen server.
//!
//! It asks the running remora for its list (`remora ctl list --json`), makes four tiles of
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

use serde_json::Value;

use tiles::{Look, Tile};

const USAGE: &str = "\
remora-rahmen: remora's board on an e-paper panel, through a rahmen server

remora-rahmen run [OPTIONS]
    Keeps four tiles on the rahmen server up to date: how many terminals wait for you
    (<prefix>.waits), the worktrees (<prefix>.sessions), the open pull requests
    (<prefix>.prs) and the pinned worktree (<prefix>.watch.1). Sends a tile when it
    changed, and all of them every 5 minutes so that rahmen can show them as old when
    this program or the computer is off. While remora is not running it sends nothing.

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
    Prints the tiles it would send, as JSON, and sends nothing.

remora-rahmen pin [FOLDER]
    Shows the worktree of FOLDER (default: this folder) in detail in <prefix>.watch.1,
    until `unpin` or another `pin`. A person or an agent runs it inside the worktree.

remora-rahmen unpin
    Nothing is pinned any more.

What is sent: names of worktrees and branches, states, pull request numbers and counts.
Never a terminal's title or note. Its folder (pins, token): REMORA_RAHMEN_DIR, else
%APPDATA%\\remora-rahmen on Windows and ~/.config/remora-rahmen elsewhere.
";

/// All tiles again this often, changed or not: rahmen counts a tile's age from here.
const HEARTBEAT: Duration = Duration::from_secs(300);
/// A tile is old after three missed heartbeats.
const VALID_MINUTES: u32 = 15;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("run") => Options::parse(&args[1..]).and_then(run),
        Some("show") => Options::parse(&args[1..]).and_then(show),
        Some("pin") => pin(args.get(1).map(String::as_str)),
        Some("unpin") => unpin(),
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
/// that the longest key (`<prefix>.sessions`) stays within 64 characters.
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

/// This program's own folder: the pinned worktree, and by default the token.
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
        .ok_or("no folder to keep the pin in: set REMORA_RAHMEN_DIR".to_string())
}

fn pin_file() -> Result<PathBuf, String> {
    Ok(own_dir()?.join("pin.json"))
}

/// The folder of the pinned worktree, if one is pinned.
fn pinned() -> Option<String> {
    let text = std::fs::read_to_string(pin_file().ok()?).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    v["worktree"].as_str().map(str::to_string)
}

/// The worktree a folder is in: the nearest folder upwards that has `.git`.
fn worktree_of(dir: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .find(|d| d.join(".git").exists())
        .map(Path::to_path_buf)
}

fn pin(folder: Option<&str>) -> Result<(), String> {
    let start = match folder {
        Some(folder) => PathBuf::from(folder),
        None => std::env::current_dir().map_err(|e| format!("this folder: {e}"))?,
    };
    let start = std::path::absolute(&start).map_err(|e| format!("{}: {e}", start.display()))?;
    let worktree =
        worktree_of(&start).ok_or(format!("{} is not inside a git worktree", start.display()))?;
    // As remora writes a worktree's folder: `/` between its parts on every system.
    let key = worktree.to_string_lossy().replace('\\', "/");
    let file = pin_file()?;
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let text = serde_json::json!({ "worktree": key }).to_string();
    std::fs::write(&file, text).map_err(|e| format!("{}: {e}", file.display()))?;
    println!("pinned {key}");
    Ok(())
}

fn unpin() -> Result<(), String> {
    let file = pin_file()?;
    match std::fs::remove_file(&file) {
        Ok(()) => println!("nothing is pinned any more"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => println!("nothing was pinned"),
        Err(e) => return Err(format!("{}: {e}", file.display())),
    }
    Ok(())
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
    serde_json::from_slice(&out.stdout).map_err(|e| format!("remora's list is not JSON: {e}"))
}

fn show(o: Options) -> Result<(), String> {
    let list = board()?;
    let all: Vec<Value> = tiles::tiles(&list, pinned().as_deref(), &o.look)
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
        if !(url.starts_with("http://") || url.starts_with("https://")) || !plain {
            return Err(format!("{url} is not an http:// or https:// address"));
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
        let token = token.trim().to_string();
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
            .args(["--config", "-"])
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

fn run(mut o: Options) -> Result<(), String> {
    let server = Server::from(&o)?;
    let mut voice = Voice::default();
    // What rahmen has of each tile, as far as this run knows.
    let mut there: HashMap<String, String> = HashMap::new();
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
                let mut failed = None;
                let mut retry = true;
                while retry {
                    retry = false;
                    failed = None;
                    for tile in tiles::tiles(&list, pinned().as_deref(), &o.look) {
                        let body = tile.body.to_string();
                        if !due && there.get(&tile.key) == Some(&body) {
                            continue;
                        }
                        match send(&server, &tile) {
                            Sent::Ok => {
                                there.insert(tile.key, body);
                            }
                            Sent::NotThisForm(_) if !o.look.plain => {
                                voice.say(
                                    "this rahmen does not take lines with cells; sending plain lines",
                                );
                                o.look.plain = true;
                                there.clear();
                                retry = true;
                                break;
                            }
                            Sent::NotThisForm(said) => {
                                failed = Some(format!("rahmen refuses {}: {said}", tile.key));
                            }
                            Sent::Failed(why) => {
                                failed = Some(why);
                                // The same trouble meets every tile; ask again next time.
                                break;
                            }
                        }
                    }
                }
                match failed {
                    Some(why) => {
                        voice.say(&why);
                        if o.once {
                            return Err(why);
                        }
                    }
                    None => {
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

    /// A server that answers one request with `status` and gives back what it got:
    /// the request line, the headers and the body.
    fn answer_once(
        status: &'static str,
    ) -> (String, std::thread::JoinHandle<(String, String, String)>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let served = std::thread::spawn(move || {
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
        });
        (url, served)
    }

    fn tile() -> Tile {
        Tile {
            key: "remora.sessions".into(),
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
            first.starts_with("PUT /api/tiles/remora.sessions HTTP/1.1"),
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
    }

    #[test]
    fn a_pin_names_the_worktree_a_folder_is_in() {
        let root = std::env::temp_dir().join(format!("remora-rahmen-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let deep = root.join("shop").join("src").join("cart");
        std::fs::create_dir_all(&deep).unwrap();
        // A linked worktree has a file named `.git`, the main one a folder.
        std::fs::write(root.join("shop").join(".git"), "gitdir: elsewhere").unwrap();
        assert_eq!(worktree_of(&deep), Some(root.join("shop")));
        assert_eq!(worktree_of(&root.join("shop")), Some(root.join("shop")));
        let _ = std::fs::remove_dir_all(&root);
    }
}
