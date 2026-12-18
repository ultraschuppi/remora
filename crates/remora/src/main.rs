use std::num::NonZeroU16;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use remora_ui::session::{default_command, Session};
use remora_ui::{app, server, shot};

const HELP: &str = "\
remora [--port N | --no-web] [-- COMMAND...]
    Open a window with one terminal. Without COMMAND it runs your shell.
    Ctrl+Shift+O opens the web view, Ctrl+Shift+V pastes, Ctrl +/-/0 zooms.

remora serve [--port N] [--cols N --rows N] [-- COMMAND...]
    No window: run the terminal and print the link to its web view.

remora shot --out FILE.png [--cols N --rows N --font-px N] [--software]
            [--input FILE | --wait MS -- COMMAND...]
    Render a terminal to an image without a window. --input feeds recorded terminal
    output; otherwise COMMAND runs for at most --wait milliseconds (default 1500).
";

struct Args {
    mode: String,
    port: Option<u16>,
    cols: u16,
    rows: u16,
    font_px: f32,
    wait_ms: u64,
    software: bool,
    out: Option<PathBuf>,
    input: Option<PathBuf>,
    command: Vec<String>,
}

fn parse() -> Result<Args, String> {
    let mut a = Args {
        mode: "window".into(),
        port: Some(4791),
        cols: 100,
        rows: 30,
        font_px: 16.0,
        wait_ms: 1500,
        software: false,
        out: None,
        input: None,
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
            "--wait" => a.wait_ms = num("--wait", value("--wait")?)? as u64,
            "--software" => a.software = true,
            "--out" => a.out = Some(value("--out")?.into()),
            "--input" => a.input = Some(value("--input")?.into()),
            "-h" | "--help" => return Err(String::new()),
            other => return Err(format!("unknown option {other}")),
        }
    }
    if a.command.is_empty() {
        a.command = default_command();
    }
    Ok(a)
}

fn run(a: Args) -> Result<(), String> {
    match a.mode.as_str() {
        "shot" => {
            let out = a.out.ok_or("shot needs --out FILE.png")?;
            let (w, h) = if let Some(input) = a.input {
                let bytes =
                    std::fs::read(&input).map_err(|e| format!("{}: {e}", input.display()))?;
                let mut parser = vt100::Parser::new(
                    NonZeroU16::new(a.rows).unwrap(),
                    NonZeroU16::new(a.cols).unwrap(),
                    0,
                );
                parser.process(&bytes);
                shot::render_png(parser.screen(), a.font_px, a.software, &out)?
            } else {
                let session = Session::spawn(&a.command, a.cols, a.rows, || {})?;
                let end = Instant::now() + Duration::from_millis(a.wait_ms);
                while Instant::now() < end && !session.exited() {
                    std::thread::sleep(Duration::from_millis(20));
                }
                session.with_screen(|s| shot::render_png(s, a.font_px, a.software, &out))?
            };
            println!("{} {w}x{h}", out.display());
            Ok(())
        }
        "serve" => {
            let session: Arc<Session> = Session::spawn(&a.command, a.cols, a.rows, || {})?;
            let link = server::start(session.clone(), a.port.unwrap_or(4791))?;
            println!("web view: {link}");
            while !session.exited() {
                std::thread::sleep(Duration::from_millis(100));
            }
            Ok(())
        }
        _ => app::run(&a.command, a.port),
    }
}

fn main() -> ExitCode {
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
