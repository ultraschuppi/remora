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
use remora_ui::ui::{Mode, BACKDROP};
use remora_ui::{app, server, shot};

const HELP: &str = "\
remora [--port N | --no-web] [--scenario FILE] [-- COMMAND...]
    Open the window. Without COMMAND the first terminal runs your shell.
    With --scenario the terminals are scripted (see scenarios/).

    Ctrl+Tab          overview <-> the selected terminal
    Ctrl+Shift+N      new terminal running your shell
    Ctrl+Shift+O      open the selected terminal in a browser
    Ctrl+Shift+V      paste (macOS: Cmd+V)
    Ctrl + - 0        text size
    Ctrl+Shift+A      new terminal running Claude Code, reporting to remora
    Ctrl+Shift+J      go to the next terminal that waits for you
    In the overview:  arrows or hjkl move, Enter opens, Tab next waiting,
                      n shell, a agent, x close, 1-9 jump

remora serve [--port N] [--cols N --rows N] [-- COMMAND...]
    No window: run one terminal and print the link to its web view.

remora shot --out FILE.png [--software] ...
    Render to an image without a window, one of:
      --scenario FILE --at MS [--view overview|focus] [--select N] [--size WxH]
          [--do 'STEPS']
          the window as it looks MS milliseconds into a scenario, after STEPS:
          left right up down open toggle next close yes other jump:N click:X,Y
          wait:MS
      --input FILE [--cols N --rows N --font-px N]
          recorded terminal output, as one bare terminal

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
    port: Option<u16>,
    cols: u16,
    rows: u16,
    font_px: f32,
    at_ms: u64,
    view: String,
    select: usize,
    size: (u32, u32),
    steps: String,
    software: bool,
    out: Option<PathBuf>,
    input: Option<PathBuf>,
    scenario: Option<PathBuf>,
    command: Vec<String>,
}

fn parse() -> Result<Args, String> {
    let mut a = Args {
        mode: "window".into(),
        port: Some(4791),
        cols: 100,
        rows: 30,
        font_px: 16.0,
        at_ms: 0,
        view: "overview".into(),
        select: 0,
        size: (1280, 800),
        steps: String::new(),
        software: false,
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
            "--no-web" => a.port = None,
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
        ctl.ui.cursor = a.select;
        ctl.sync();
        let mut now = a.at_ms;
        player.advance(&ctl.hub, now);
        // Then the commands, as a user would give them; `wait:MS` lets time pass.
        let (w, h) = (a.size.0 as f32, a.size.1 as f32);
        for word in a.steps.split_whitespace() {
            if let Some(ms) = word.strip_prefix("wait:") {
                now += ms.parse::<u64>().map_err(|_| format!("bad step {word}"))?;
                player.advance(&ctl.hub, now);
            } else {
                ctl.apply(Cmd::parse(word)?, w, h);
            }
        }
        let list = ctl.hub.list();
        let ui = &mut ctl.ui;
        shot::render_png(
            a.software,
            &out,
            BACKDROP,
            |_| a.size,
            |r| ui.draw(r, &list, now),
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
            let hub = Hub::new(Clock::real(), || {});
            hub.resize_all(a.cols, a.rows);
            let session = hub.spawn(&a.command)?;
            let web = server::start(hub.clone(), a.port.unwrap_or(4791))?;
            println!("web view: {}", web.link(session.id));
            while !session.exited() {
                std::thread::sleep(Duration::from_millis(100));
            }
            Ok(())
        }
        _ => {
            let scenario = a.scenario.as_deref().map(Scenario::load).transpose()?;
            app::run(&a.command, a.port, scenario)
        }
    }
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
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("hook") => {
            hooks::run_hook();
            return ExitCode::SUCCESS;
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
