use std::num::NonZeroU16;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use remora_ui::control::{Cmd, Control};
use remora_ui::hooks;
use remora_ui::hub::Hub;
use remora_ui::render::DEFAULT_BG;
use remora_ui::scenario::Scenario;
use remora_ui::session::Clock;
use remora_ui::signals;
use remora_ui::ui::{Mode, BACKDROP};
use remora_ui::{app, server, shot};
use serde_json::json;

const HELP: &str = "\
remora [--port N | --no-web] [--fresh] [--all-worktrees] [--scenario FILE] [-- COMMAND...]
    Opens the window on the overview. With no COMMAND it starts again what ran
    when remora was last closed: a shell or Claude Code in each folder, agents with
    their conversations (claude --resume). --fresh starts with nothing running:
    the start folder's worktree, ready for w, a or n. With COMMAND remora runs it
    and opens inside it, and ends when it has ended.
    The board shows remora's own worktrees: made here, worked in from here, or
    brought in with / find. --all-worktrees shows every worktree of the repository.
    With --scenario the terminals are scripted (see scenarios/).

    Every action has one letter: alone on the board, with Ctrl+Shift inside a
    terminal. The bottom line shows the ones that work there; ? on the board all.
    h board <-> terminal   j next waiting   f find   b back   s side by side
    a agent   n shell   w new worktree   l agent from a link   t review thread
    r pull request         d split the window   g other view   z one view
    k then 0-9 give a terminal that number; 0-9 open it (until then 1-9 worktree)
    x close                on the board: arrows move, p parent, m load chart
    Ctrl+Shift+C / V  copy the marked text (drag to mark) / paste (macOS: Cmd+C / V)
    Shift+PageUp/Down scroll the terminal back and forth
    Ctrl + - 0        text size

remora serve [--port N] [--cols N --rows N] [--scenario FILE | -- COMMAND...]
    No window: run terminals and print the link to the browser view, which shows the
    same overview. Runs until the last terminal is closed, or until every program
    has ended while no browser view is open.

    The web view listens on 127.0.0.1:47391, or on any free port when that one is
    taken; a --port that is taken is an error. remora keeps its state in its own
    folder (REMORA_STATE_DIR to choose another); one remora per folder.

remora shot --out FILE.png [--software] ...
    Render to an image without a window, one of:
      --scenario FILE --at MS [--view overview|focus] [--select N] [--size WxH]
          [--do 'STEPS']
          the window as it looks MS milliseconds into a scenario, after STEPS:
          left right up down open toggle next close yes other jump:N click:X,Y scroll:N
          sibling:N work:N move:N band:N back find new-work type:TEXT erase cancel
          beside split across alone
          select:ROW,COL,ROW,COL copy meter
          offline refused  (the browser view without a connection)
          wait:MS
      --input FILE [--cols N --rows N --font-px N]
          recorded terminal output, as one bare terminal

remora ctl COMMAND
    Ask the running remora (the one started last) to do something:
      list [--json]          the terminals: number, state, title, folder
      new [--agent [--model MODEL] [--prompt TEXT] [--resume ID]] [--cwd DIR] [-- COMMAND...]
                             a new terminal, in this folder unless --cwd says otherwise:
                             your shell, Claude Code with --agent, or COMMAND; --resume
                             picks up Claude Code's conversation ID (and means --agent)
      worktree NAME [--from DIR] [--prompt TEXT] [--model MODEL] [--base here|main|origin]
                             a new worktree with a new branch NAME, off the worktree of
                             this folder (--base main: off the main worktree; origin: off
                             origin's default branch, fetched first); Claude Code with
                             the prompt, else your shell
      close N                end terminal N
      focus N                zoom the window into terminal N
      overview               zoom the window out
      next                   zoom the window into the next terminal that waits for you
      link [N]               the browser link to the overview, or to terminal N
      link --outside         the link through the outside address (remora outside)
      new-key                a new key for the browser view: every view open now is
                             cut off, and links with the old key are refused
      update                 pull remora's own source checkout and build it again; the
                             header says when it is ready to restart into
      restart [--when-idle | --yes]
                             start remora again and bring its terminals back. Refuses
                             while agents are mid-turn or have work in the
                             background, naming them; --when-idle waits until none
                             has and nobody types in remora, then warns 10 s in the
                             header; --yes cuts their turns and that work off
    Nothing here types into a terminal.

remora --version             which remora this is: version, branch and commit
remora update                pull and build remora's source checkout (through the
                             running remora when there is one)
remora auto-update on | off  let remora do that by itself: new commits on its branch
                             are pulled and built, and it restarts once no agent is in
                             a turn (off unless turned on)
remora costs on | off        show on each agent's tile an estimate of what its
                             conversation cost so far, at list prices (~$1.42; off
                             unless turned on)

remora outside [ADDRESS [--login LOGIN] [--port PORT] | off]
    The browser view from another machine, through an HTTPS proxy on this one such as
    Tailscale Serve (docs/box.md). ADDRESS is the one outside address, such as
    https://box.example.ts.net, and LOGIN the one login let in (needed for a .ts.net
    address). Requests from outside come in by a door of their own: a second listener,
    on 127.0.0.1 too, at PORT (47392 unless set), where the proxy hands them on. There
    they also need the key, the address and the login; requests marked as public and
    `remora ctl` are refused. While an address is set the key is kept across restarts.
    `off` takes the address and the kept key away; with nothing, it shows what is set.

remora login ID              a team program's login (docs/team-programs.md): runs it in a
                             new terminal of the running remora, where a device code or
                             a browser prompt shows; the header names ID when one ends

remora hooks show | install | uninstall [--settings FILE]
    Agents started with `a` report to remora by themselves. To get the same for
    `claude` typed into any remora terminal, `install` adds remora's hooks to Claude
    Code's settings (~/.claude/settings.json unless FILE is given); `uninstall` takes
    them out again. Only remora's own entries change. `show` prints them.

remora hook
    Called by Claude Code. Passes one hook event on to the remora it runs in.
";

struct Args {
    mode: String,
    /// The port asked for; None: the default port.
    port: Option<u16>,
    web: bool,
    cols: u16,
    rows: u16,
    font_px: f32,
    at_ms: u64,
    view: String,
    select: usize,
    size: (u32, u32),
    steps: String,
    software: bool,
    fresh: bool,
    all_worktrees: bool,
    out: Option<PathBuf>,
    input: Option<PathBuf>,
    scenario: Option<PathBuf>,
    command: Vec<String>,
}

fn parse() -> Result<Args, String> {
    let mut a = Args {
        mode: "window".into(),
        port: None,
        web: true,
        cols: 100,
        rows: 30,
        font_px: 16.0,
        at_ms: 0,
        view: "overview".into(),
        select: 0,
        size: (1280, 800),
        steps: String::new(),
        software: false,
        fresh: false,
        all_worktrees: false,
        out: None,
        input: None,
        scenario: None,
        command: Vec::new(),
    };
    let mut it = std::env::args().skip(1).peekable();
    if let Some(first) = it.peek() {
        if ["shot", "serve"].contains(&first.as_str()) {
            a.mode = it.next().unwrap();
        }
    }
    while let Some(arg) = it.next() {
        let mut value = |name: &str| it.next().ok_or(format!("{name} needs a value"));
        let num = |name: &str, v: String| {
            v.parse::<u32>()
                .map_err(|_| format!("{name}: not a number"))
        };
        match arg.as_str() {
            "--" => {
                a.command = it.collect();
                break;
            }
            "--port" => a.port = Some(num("--port", value("--port")?)? as u16),
            "--no-web" => a.web = false,
            "--fresh" => a.fresh = true,
            "--all-worktrees" => a.all_worktrees = true,
            "--cols" => a.cols = num("--cols", value("--cols")?)?.clamp(2, 500) as u16,
            "--rows" => a.rows = num("--rows", value("--rows")?)?.clamp(1, 300) as u16,
            "--font-px" => a.font_px = num("--font-px", value("--font-px")?)? as f32,
            "--at" => a.at_ms = num("--at", value("--at")?)? as u64,
            "--select" => a.select = num("--select", value("--select")?)? as usize,
            "--view" => {
                a.view = value("--view")?;
                if !["overview", "focus"].contains(&a.view.as_str()) {
                    return Err("--view is overview or focus".into());
                }
            }
            "--size" => {
                let v = value("--size")?;
                a.size = v
                    .split_once('x')
                    .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
                    .ok_or("--size looks like 1280x800")?;
            }
            "--do" => a.steps = value("--do")?,
            "--software" => a.software = true,
            "--out" => a.out = Some(value("--out")?.into()),
            "--input" => a.input = Some(value("--input")?.into()),
            "--scenario" => a.scenario = Some(value("--scenario")?.into()),
            "-h" | "--help" => return Err(String::new()),
            other => return Err(format!("unknown option {other}")),
        }
    }
    Ok(a)
}

fn shot(a: Args) -> Result<(), String> {
    let out = a.out.ok_or("shot needs --out FILE.png")?;
    let (w, h) = if let Some(path) = &a.scenario {
        let scenario = Scenario::load(path)?;
        let hub = Hub::new(Clock::fixed(), || {});
        let mut player = scenario.start(&hub);
        let focus = a.view == "focus";
        let mut ctl = Control::new(hub, if focus { Mode::Focus } else { Mode::Overview });
        // As the window usually runs: with its browser view.
        ctl.ui.browser_key = true;
        ctl.ui.cursor = a.select;
        ctl.sync();
        let mut now = a.at_ms;
        player.advance(&ctl.hub, now);
        // Every step read before the picture is made: a bad one makes no picture.
        for word in a.steps.split_whitespace() {
            let special = ["wait:", "preedit:", "dictate:"]
                .iter()
                .any(|p| word.starts_with(p))
                || ["dictating", "offline", "refused"].contains(&word);
            if let Some(ms) = word.strip_prefix("wait:") {
                ms.parse::<u64>().map_err(|_| format!("bad step {word}"))?;
            } else if !special {
                Cmd::parse_steps(word)?;
            }
        }
        // Then the commands, as a user would give them; `wait:MS` lets time pass. A click
        // comes after a frame, as in the window: what it hits is where that frame drew it.
        let (w, h) = (a.size.0 as f32, a.size.1 as f32);
        let size = a.size;
        shot::render_png(
            a.software,
            &out,
            BACKDROP,
            |_| size,
            |r| {
                for word in a.steps.split_whitespace() {
                    if let Some(ms) = word.strip_prefix("wait:") {
                        now += ms.parse::<u64>().unwrap_or(0);
                        player.advance(&ctl.hub, now);
                        // As the window's tick: what left the board goes.
                        ctl.reap();
                    } else if let Some(text) = word.strip_prefix("preedit:") {
                        // What an input method is still putting together; `_` stands for a space.
                        ctl.ime_preedit(&text.replace('_', " "));
                    } else if let Some(text) = word.strip_prefix("dictate:") {
                        ctl.ime_commit(&text.replace('_', " "));
                    } else if word == "dictating" {
                        // The browser view after Ctrl+;, its hidden field holding the keys.
                        ctl.ui.dictating = true;
                    } else if word == "offline" || word == "refused" {
                        // The browser view without a connection to remora (#163).
                        ctl.ui.offline = Some(match word {
                            "offline" => remora_ui::link::OFFLINE,
                            _ => remora_ui::link::REFUSED,
                        });
                    } else {
                        if word.starts_with("click:") {
                            ctl.refresh();
                            r.begin(size, BACKDROP);
                            ctl.draw(r, &ctl.hub.list(), now);
                        }
                        for cmd in Cmd::parse_steps(word).unwrap_or_default() {
                            ctl.apply(cmd, w, h);
                        }
                    }
                }
                // As the window does on every change: what the hub knows about a newer remora.
                ctl.refresh();
                r.begin(size, BACKDROP);
                ctl.draw(r, &ctl.hub.list(), now);
            },
        )?
    } else if let Some(input) = &a.input {
        let bytes = std::fs::read(input).map_err(|e| format!("{}: {e}", input.display()))?;
        let mut parser = vt100::Parser::new(
            NonZeroU16::new(a.rows).unwrap(),
            NonZeroU16::new(a.cols).unwrap(),
            0,
        );
        parser.process(&bytes);
        let (cols, rows, px) = (a.cols as f32, a.rows as f32, a.font_px);
        shot::render_png(
            a.software,
            &out,
            DEFAULT_BG,
            |r| {
                let m = r.metrics(px);
                ((cols * m.cw) as u32, (rows * m.ch) as u32)
            },
            |r| r.terminal(parser.screen(), 0.0, 0.0, px, true),
        )?
    } else {
        return Err("shot needs --scenario FILE or --input FILE".into());
    };
    println!("{} {w}x{h}", out.display());
    Ok(())
}

fn run(a: Args) -> Result<(), String> {
    match a.mode.as_str() {
        "shot" => shot(a),
        "serve" => {
            let scenario = a.scenario.as_deref().map(Scenario::load).transpose()?;
            // A scenario's terminals are made up: it keeps nothing and leaves the state
            // folder, and `remora ctl`, to the real remora.
            let _held = match scenario {
                None => Some(server::lock_state()?),
                Some(_) => None,
            };
            let hub = Hub::with_hooks(Clock::real(), || {});
            hub.resize_all(a.cols, a.rows);
            hub.set_all_worktrees(a.all_worktrees);
            // Ctrl+C and the like quit as closing the window does (#180).
            if let Err(e) = remora_ui::signals::listen() {
                eprintln!("remora: {e}");
            }
            // Listen first: a port that is taken stops remora before anything starts.
            // Only remora's own run has an outside address and a kept key (#163).
            let state = match scenario {
                None => Some(server::state_dir()?),
                Some(_) => None,
            };
            let web = server::start_on_in(hub.clone(), a.port, state.as_deref())?;
            match scenario {
                Some(scenario) => scenario.play_live(&hub),
                None => {
                    // With no program named, pick up what ran when remora was last closed;
                    // after a restart of a run without that list, what it handed over.
                    match server::pick_up(&hub, a.command.is_empty() && !a.fresh) {
                        Ok(Some(said)) => {
                            eprintln!("remora: {said}");
                            hub.set_handover_note(said);
                        }
                        Ok(None) => {}
                        Err(e) => eprintln!("remora: {e}"),
                    }
                    // Only a program named starts on its own; otherwise remora waits for
                    // `remora ctl` or the browser view.
                    if !a.command.is_empty() {
                        hub.spawn(&a.command, None)?;
                    }
                    hub.watch_places();
                    hub.watch_updates();
                    if let Some(news) = remora_ui::update::news_since_last_run() {
                        println!("{news}");
                    }
                    if let Err(e) = web.register() {
                        eprintln!("remora: remora ctl will not find this one: {e}");
                    }
                }
            }
            // A kept key lives long: not printed where a log may keep it.
            match web.outside() {
                Some(_) => println!(
                    "web view: http://127.0.0.1:{}/ (remora ctl link prints the link)",
                    web.port
                ),
                None => println!("web view: {}", web.overview_link()),
            }
            // Once a terminal has run: until the last is closed, or nothing runs and no view
            // is open. Before that it waits, however long, for work to be started.
            let mut ran = false;
            loop {
                std::thread::sleep(Duration::from_millis(100));
                hub.reap();
                // The hub's own note too: a terminal closed between two looks still ran.
                ran |= hub.ran() || hub.list().iter().any(|s| !s.dormant);
                let done = ran && (hub.deserted() || hub.done_unwatched());
                // Once decided, no terminal starts any more (#174).
                if done || signals::asked().is_some() || hub.decide_restart() {
                    break;
                }
            }
            let restart = hub.restarting();
            let asked = signals::asked().is_some();
            if !restart {
                // No remora stays behind unseen, whatever it waits for below (#180).
                signals::end_within(signals::QUIT_LIMIT);
                // A remora started again meanwhile waits for the state folder.
                if let Some(held) = &_held {
                    held.note_quitting();
                }
                hub.decide_quit();
            }
            web.unregister();
            // Both ports free before the next remora asks for them (#172), and no
            // request still comes in when the list is saved (#174).
            web.close();
            use remora_ui::hub::Ending;
            hub.save_at_end(match (restart, asked) {
                (true, _) => Ending::Restart,
                (false, true) => Ending::Asked,
                (false, false) => Ending::ByItself,
            });
            if asked && !restart {
                // Counted anew once the list is saved.
                signals::end_within(signals::QUIT_LIMIT);
            }
            // The console closing, even after Ctrl+C: Windows ends remora soon, so less
            // time for them, and none to wait after the hard end.
            let closing = || signals::asked() == Some(signals::Asked::Closing);
            let wait = || match closing() {
                true => signals::CLOSE_END_WAIT,
                false => remora_ui::hub::END_WAIT,
            };
            let settle = || match closing() {
                true => Duration::ZERO,
                false => remora_ui::hub::SETTLE,
            };
            hub.end_terminals(wait, settle, |n, wait| {
                // Only where someone may read it, and never a panic for want of a terminal.
                use std::io::{IsTerminal, Write};
                let mut err = std::io::stderr();
                if asked && err.is_terminal() {
                    let programs = if n == 1 { "program" } else { "programs" };
                    let _ = writeln!(
                        err,
                        "remora: waiting for {n} {programs} to end, at most {} s; a second \
                         Ctrl+C ends remora now and leaves them",
                        wait.as_secs()
                    );
                }
            });
            hub.cleanup();
            signals::ended();
            if restart {
                server::start_successor(hub.hands_over())?;
            }
            Ok(())
        }
        _ => {
            let scenario = a.scenario.as_deref().map(Scenario::load).transpose()?;
            let _held = match scenario {
                None => Some(server::lock_state()?),
                Some(_) => None,
            };
            app::run(
                &a.command,
                a.web,
                a.port,
                scenario,
                !a.fresh,
                a.all_worktrees,
                _held.as_ref(),
            )
        }
    }
}

/// `remora ctl ...`: asks the running remora to do something.
fn ctl_command(args: &[String]) -> Result<(), String> {
    let word = args.first().map(String::as_str).unwrap_or("");
    let rest = args.get(1..).unwrap_or(&[]);
    let id = || {
        rest.first()
            .and_then(|v| v.parse::<u32>().ok())
            .ok_or(format!(
                "ctl {word} needs a terminal number (see: remora ctl list)"
            ))
    };
    let mut json_out = false;
    let body = match word {
        "list" => {
            json_out = rest.first().is_some_and(|a| a == "--json");
            json!({"cmd": "list"})
        }
        "new" => {
            let mut agent = false;
            let mut cwd = std::env::current_dir().map_err(|e| e.to_string())?;
            let mut command: Vec<String> = Vec::new();
            let (mut prompt, mut model, mut resume) = (None, None, None);
            let mut it = rest.iter();
            while let Some(arg) = it.next() {
                match arg.as_str() {
                    "--agent" => agent = true,
                    "--resume" => {
                        resume = Some(it.next().ok_or("--resume needs a session id")?.clone());
                        agent = true;
                    }
                    "--prompt" => prompt = Some(it.next().ok_or("--prompt needs a text")?.clone()),
                    "--model" => model = Some(it.next().ok_or("--model needs a model")?.clone()),
                    // Relative to where the command was typed, not to where remora runs.
                    "--cwd" => cwd = cwd.join(it.next().ok_or("--cwd needs a folder")?),
                    "--" => {
                        command = it.cloned().collect();
                        break;
                    }
                    other => return Err(format!("unknown option {other}")),
                }
            }
            json!({"cmd": "new", "agent": agent, "cwd": cwd, "command": command,
                   "prompt": prompt, "model": model, "resume": resume})
        }
        "worktree" => {
            // Off the worktree the command is typed in: an agent there makes a child of its own.
            let mut from = std::env::current_dir().map_err(|e| e.to_string())?;
            let (mut name, mut prompt, mut model, mut base) = (None, None, None, None);
            let mut it = rest.iter();
            while let Some(arg) = it.next() {
                match arg.as_str() {
                    "--from" => from = from.join(it.next().ok_or("--from needs a folder")?),
                    "--prompt" => prompt = Some(it.next().ok_or("--prompt needs a text")?.clone()),
                    "--model" => model = Some(it.next().ok_or("--model needs a model")?.clone()),
                    "--base" => {
                        base = Some(
                            it.next()
                                .ok_or("--base needs here, main or origin")?
                                .clone(),
                        )
                    }
                    other if name.is_none() && !other.starts_with('-') => {
                        name = Some(other.to_string())
                    }
                    other => return Err(format!("unknown option {other}")),
                }
            }
            let name = name.ok_or("ctl worktree needs a name for the branch")?;
            json!({"cmd": "worktree", "name": name, "from": from, "prompt": prompt, "model": model,
                   "base": base})
        }
        "remove-worktree" => {
            // A folder of its own, as the shell gave it; after `--` one that starts with `-`.
            let (mut path, mut confirm, mut plan, mut ended) = (None, None, None, false);
            let mut it = rest.iter();
            while let Some(arg) = it.next() {
                match arg.as_str() {
                    "--" if !ended => ended = true,
                    "--confirm" if !ended => {
                        confirm = Some(it.next().ok_or("--confirm needs the word remove")?.clone())
                    }
                    "--plan" if !ended => {
                        plan = Some(
                            it.next()
                                .ok_or("--plan needs the id the plan printed")?
                                .clone(),
                        )
                    }
                    other if path.is_none() && (ended || !other.starts_with('-')) => {
                        path = Some(other.to_string())
                    }
                    other => return Err(format!("unknown option {other}")),
                }
            }
            let path = path.ok_or("ctl remove-worktree needs the worktree's folder")?;
            let path = std::env::current_dir()
                .map_err(|e| e.to_string())?
                .join(path);
            // One kind of separator, as the system writes it: `shop-wt/fix` on Windows too.
            let path: PathBuf = path.components().collect();
            json!({"cmd": "remove-worktree", "path": path, "confirm": confirm, "plan": plan})
        }
        "worktrees" => {
            let (mut sizes, mut under) = (false, None);
            let mut it = rest.iter();
            while let Some(arg) = it.next() {
                match arg.as_str() {
                    "--json" => json_out = true,
                    "--sizes" => sizes = true,
                    "--under" => under = Some(it.next().ok_or("--under needs a folder")?.clone()),
                    other => return Err(format!("unknown option {other}")),
                }
            }
            json!({"cmd": "worktrees", "sizes": sizes, "under": under})
        }
        "close" | "focus" => json!({"cmd": word, "id": id()?}),
        "overview" | "next" | "update" => json!({"cmd": word}),
        "login" => {
            let login = rest.first().ok_or("remora login needs a login id")?;
            json!({"cmd": "login", "login": login})
        }
        "restart" => {
            let mut body = json!({"cmd": "restart", "when_idle": false, "yes": false});
            for arg in rest {
                match arg.as_str() {
                    "--when-idle" => body["when_idle"] = json!(true),
                    "--yes" => body["yes"] = json!(true),
                    other => return Err(format!("unknown option {other}")),
                }
            }
            body
        }
        "link" if rest.first().is_some_and(|a| a == "--outside") => {
            json!({"cmd": "link", "outside": true})
        }
        "link" if rest.is_empty() => json!({"cmd": "link"}),
        "link" => json!({"cmd": "link", "id": id()?}),
        "new-key" => json!({"cmd": "new-key"}),
        _ => return Err(
            "ctl needs list, new, worktree, close, focus, overview, next, link, new-key, update \
             or restart"
                .into(),
        ),
    };
    let (port, key) = server::registered()?;
    let answer = server::ctl_request(port, &key, &body)?;
    if json_out {
        println!("{answer}");
    } else if let Some(sessions) = answer["sessions"].as_array() {
        if let Some(note) = answer["update"].as_str() {
            println!("remora: {note}");
        }
        for s in sessions {
            let text = |key: &str| s[key].as_str().unwrap_or("");
            let mut state = text("state").to_string();
            if !text("note").is_empty() {
                state = format!("{state} ({})", text("note"));
            }
            println!(
                "{:<3} {:<24} {}  {}  {}",
                s["id"],
                state,
                text("title"),
                text("place"),
                s["badge"]["text"].as_str().unwrap_or("")
            );
        }
    } else if let Some(rows) = answer["worktrees"].as_array() {
        print_worktrees(&answer, rows);
    } else if let Some(plan) = answer["plan"].as_array() {
        for line in plan {
            println!("{}", line.as_str().unwrap_or(""));
        }
        println!();
        let (id, path) = (
            answer["id"].as_str().unwrap_or(""),
            answer["path"].as_str().unwrap_or(""),
        );
        match answer["can_go"].as_bool() {
            Some(true) => println!(
                "plan {id}; to remove it:\n  remora ctl remove-worktree --confirm remove --plan {id} -- \"{path}\""
            ),
            _ => println!("plan {id}: it cannot go now, nothing was removed"),
        }
    } else if let Some(said) = answer["said"].as_str() {
        println!("{said}");
    } else if answer.get("link").is_some() {
        // No link while an address is set (`Web::link_to_show`): then the id alone.
        match (answer["id"].as_u64(), answer["link"].as_str()) {
            (Some(id), Some(link)) => println!("{id}  {link}"),
            (Some(id), None) => println!("{id}"),
            (None, Some(link)) => println!("{link}"),
            (None, None) => {}
        }
    }
    Ok(())
}

/// `remora outside`: the one outside address and login (#163). Written to the state
/// folder; a running remora takes it at once.
fn outside_command(args: &[String]) -> Result<(), String> {
    use remora_ui::outside;
    use server::Unanswered;
    let dir = server::state_dir()?;
    // The running remora, if there is one: it takes the change now, and its word is
    // what holds, not the file's.
    // "Not running" only when no remora holds the state folder: one that holds it but
    // was not reached (its note gone, or another port) may still have its door open.
    let ask = |cmd: &str| {
        let answer = match server::registered() {
            Err(_) => Err(Unanswered::NotRunning),
            Ok((port, key)) => server::ctl_reach(port, &key, &json!({ "cmd": cmd })),
        };
        match answer {
            Err(Unanswered::NotRunning) if server::state_locked(&dir) => Err(Unanswered::Failed(
                "a remora is running with this state folder, but could not be reached".into(),
            )),
            other => other,
        }
    };
    let usage = "remora outside ADDRESS [--login LOGIN] [--port PORT]";
    match args.first().map(String::as_str) {
        // What is set, never the link: what a terminal prints is mirrored into the views.
        None => {
            return match (ask("outside-state"), outside::load(&dir)?) {
                (Ok(answer), _) => {
                    println!("{}", answer["said"].as_str().unwrap_or(""));
                    Ok(())
                }
                (Err(Unanswered::NotRunning), None) => {
                    println!("no outside address");
                    Ok(())
                }
                (Err(Unanswered::NotRunning), Some(o)) => {
                    let login = o.login.as_deref().unwrap_or("anyone with the link");
                    println!(
                        "{} for {login}, by 127.0.0.1:{}: set, but no remora is running",
                        o.origin, o.port
                    );
                    Ok(())
                }
                (Err(Unanswered::Failed(e)), _) => {
                    Err(format!("the running remora did not say: {e}"))
                }
            };
        }
        // To the running remora first: its door shuts and its key changes even if a
        // file cannot be removed. Then what is left on disk is said, and is an error.
        Some("off") if args.len() == 1 => {
            let left = |left: Vec<String>, said: &str| match left.is_empty() {
                true => Ok(()),
                false => Err(format!(
                    "{said}; still in the state folder: {}",
                    left.join("; ")
                )),
            };
            return match ask("outside-off") {
                Ok(answer) => {
                    let said = answer["said"].as_str().unwrap_or("").to_string();
                    println!("{said}");
                    let rest: Vec<String> = answer["left"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|e| e.as_str().map(str::to_string))
                        .collect();
                    left(rest, "the outside door is shut")
                }
                Err(Unanswered::NotRunning) => {
                    left(outside::remove(&dir), "no remora is running")?;
                    println!("no outside address from the next start on; no remora is running");
                    Ok(())
                }
                // Not shut by it: the files go anyway, so that a restart shuts it.
                Err(Unanswered::Failed(e)) => {
                    let said = format!(
                        "the running remora did not turn it off: {e}. Its outside door may \
                         still be open; restart remora to shut it"
                    );
                    left(outside::remove(&dir), &said)?;
                    Err(said)
                }
            };
        }
        Some(address) => {
            let (mut login, mut port) = (None, None);
            let mut rest = args[1..].iter();
            while let Some(flag) = rest.next() {
                let value = rest.next().ok_or(usage)?;
                match flag.as_str() {
                    "--login" if login.is_none() => login = Some(value.as_str()),
                    "--port" if port.is_none() => port = Some(value.as_str()),
                    _ => return Err(usage.into()),
                }
            }
            let mut o = outside::Outside::parse(address, login)?;
            if let Some(port) = port {
                o = o.on_port(port)?;
            }
            outside::save(&dir, &o)?;
        }
    }
    match ask("outside") {
        Ok(answer) => {
            println!("{}", answer["said"].as_str().unwrap_or(""));
            Ok(())
        }
        Err(Unanswered::NotRunning) => {
            println!("set; no remora is running, the next one takes it when it starts");
            Ok(())
        }
        // Written, but the running remora did not take it: what it lets in is unknown.
        Err(Unanswered::Failed(e)) => Err(format!(
            "the setting is written, but the running remora did not take it: {e}. \
             Its outside door may still be open as before; restart remora to be sure"
        )),
    }
}

/// `remora update`: through the running remora when there is one, so its header follows
/// along; otherwise here, saying each step.
fn update_command() -> Result<(), String> {
    if let Ok((port, key)) = server::registered() {
        if let Ok(answer) = server::ctl_request(port, &key, &json!({"cmd": "update"})) {
            println!("{}", answer["said"].as_str().unwrap_or("updating"));
            return Ok(());
        }
    }
    let build = remora_ui::update::Build::this();
    let source = build
        .source
        .ok_or("this remora was not built from a git checkout")?;
    let commit =
        remora_ui::update::update(&source, &remora_ui::update::cargo_build, &mut |doing| {
            println!("{doing}")
        })?;
    println!(
        "built {}; start remora again to use it",
        &commit[..commit.len().min(7)]
    );
    Ok(())
}

fn hooks_command(args: &[String]) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe = exe.to_string_lossy();
    let path = match args.get(1).map(String::as_str) {
        Some("--settings") => PathBuf::from(args.get(2).ok_or("--settings needs a file")?),
        Some(other) => return Err(format!("unknown option {other}")),
        None => hooks::default_settings_path()?,
    };
    match args.first().map(String::as_str) {
        Some("show") => {
            let text = serde_json::to_string_pretty(&hooks::fragment(&exe));
            println!("{}", text.map_err(|e| e.to_string())?);
        }
        Some("install") => println!("{}", hooks::edit_settings(&path, &exe, true)?),
        Some("uninstall") => println!("{}", hooks::edit_settings(&path, &exe, false)?),
        _ => return Err("hooks needs show, install or uninstall".into()),
    }
    Ok(())
}

fn main() -> ExitCode {
    // Before any terminal or thread starts, so that none inherits it (#186).
    remora_ui::server::take_handover_flag();
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("hook") => {
            hooks::run_hook();
            return ExitCode::SUCCESS;
        }
        Some("--version" | "-V") => {
            println!("{}", remora_ui::update::Build::this().describe());
            return ExitCode::SUCCESS;
        }
        Some("update") => {
            return match update_command() {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("remora: {e}");
                    ExitCode::FAILURE
                }
            };
        }
        // A team program's login, in a terminal of the running remora.
        Some("login") => {
            return match ctl_command(&args) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("remora: {e}");
                    ExitCode::FAILURE
                }
            };
        }
        Some("ctl") => {
            return match ctl_command(&args[1..]) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("remora: {e}");
                    ExitCode::FAILURE
                }
            };
        }
        Some("auto-update") => {
            let on = match args.get(1).map(String::as_str) {
                Some("on") => true,
                Some("off") => false,
                _ => {
                    eprintln!("remora: auto-update needs on or off");
                    return ExitCode::FAILURE;
                }
            };
            return match remora_ui::update::set_auto_update(on) {
                Ok(said) => {
                    println!("{said}");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("remora: {e}");
                    ExitCode::FAILURE
                }
            };
        }
        Some("costs") => {
            let on = match args.get(1).map(String::as_str) {
                Some("on") => true,
                Some("off") => false,
                _ => {
                    eprintln!("remora: costs needs on or off");
                    return ExitCode::FAILURE;
                }
            };
            return match remora_ui::update::set_costs(on) {
                Ok(said) => {
                    println!("{said}");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("remora: {e}");
                    ExitCode::FAILURE
                }
            };
        }
        Some("outside") => {
            return match outside_command(&args[1..]) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("remora: {e}");
                    ExitCode::FAILURE
                }
            };
        }
        Some("hooks") => {
            return match hooks_command(&args[1..]) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("remora: {e}");
                    ExitCode::FAILURE
                }
            };
        }
        _ => {}
    }
    match parse().and_then(run) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.is_empty() => {
            print!("{HELP}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("remora: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `remora ctl worktrees`: the list of worktrees that could go, as the window shows it.
fn print_worktrees(answer: &serde_json::Value, rows: &[serde_json::Value]) {
    let text = |r: &serde_json::Value, k: &str| r[k].as_str().unwrap_or("").to_string();
    println!("{}", answer["head"].as_str().unwrap_or(""));
    println!();
    let here = std::env::current_dir().ok();
    let cells = |r: &serde_json::Value| {
        let why = match r["against"].as_str() {
            None => "could go".to_string(),
            Some(why) => why.to_string(),
        };
        [
            pasteable(&text(r, "path"), here.as_deref()),
            text(r, "branch"),
            text(r, "idle"),
            text(r, "pr"),
            text(r, "size"),
            why,
        ]
    };
    let all: Vec<[String; 6]> = rows.iter().map(cells).collect();
    let head = ["path", "branch", "idle", "pull request", "size", ""];
    let mut widths = head.map(str::len);
    for row in &all {
        for (w, cell) in widths.iter_mut().zip(row) {
            *w = (*w).max(cell.chars().count());
        }
    }
    let line = |cells: &[String]| {
        let padded: Vec<String> = cells
            .iter()
            .zip(widths)
            .map(|(c, w)| format!("{c:w$}"))
            .collect();
        println!("{}", padded.join("  ").trim_end());
    };
    line(&head.map(String::from));
    for row in &all {
        line(row);
    }
    if rows.iter().any(|r| r["against"].is_null()) {
        println!();
        println!("To remove one: remora ctl remove-worktree PATH shows its plan first.");
    }
}

/// A worktree's folder as one pastes it after `remove-worktree`: from here when it is
/// inside this folder, else whole; in quotes when it holds a space.
fn pasteable(path: &str, here: Option<&std::path::Path>) -> String {
    let whole = remora_ui::git::shown(path);
    let from_here = here
        .and_then(|h| std::path::Path::new(&whole).strip_prefix(h).ok())
        .filter(|r| !r.as_os_str().is_empty())
        .map(|r| r.to_string_lossy().to_string());
    let path = from_here.unwrap_or(whole);
    match path.contains(' ') {
        true => format!("\"{path}\""),
        false => path,
    }
}

#[cfg(test)]
mod tests {
    use super::pasteable;
    use std::path::Path;

    #[test]
    fn a_worktree_is_printed_as_one_pastes_it() {
        let here = Path::new(if cfg!(windows) {
            r"C:\src\shop"
        } else {
            "/src/shop"
        });
        let inside = if cfg!(windows) {
            "C:/src/shop/.claude/worktrees/a1"
        } else {
            "/src/shop/.claude/worktrees/a1"
        };
        let away = if cfg!(windows) {
            "C:/src/shop-wt/fix"
        } else {
            "/src/shop-wt/fix"
        };
        let spaced = if cfg!(windows) {
            "C:/my src/fix"
        } else {
            "/my src/fix"
        };
        let from_here = Path::new(".claude").join("worktrees").join("a1");
        assert_eq!(pasteable(inside, Some(here)), from_here.to_string_lossy());
        assert_eq!(pasteable(away, Some(here)), remora_ui::git::shown(away));
        assert_eq!(pasteable(away, None), remora_ui::git::shown(away));
        assert_eq!(
            pasteable(spaced, Some(here)),
            format!("\"{}\"", remora_ui::git::shown(spaced))
        );
    }
}
