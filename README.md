# remora

A GPU-drawn home for coding-agent terminals: many terminals at once, and at a glance which
one wants you. Rebuilt from scratch; the files in `docs/specs` describe an earlier app and
are kept as inspiration, not as requirements.

## What it does today

- **Overview:** every terminal is a live tile with a light:
  **red** when an agent waits for you (a question, a permission, a plan to approve),
  yellow while it works, blue when it finished and you have not looked yet, grey when
  idle or ended. `Tab` (anywhere: `Ctrl+Shift+J`) zooms into the next one that waits.
- **Focus:** `Enter` or a click zooms a tile to the full window; `Ctrl+Tab` zooms back out.
  The strip at the top keeps the lights of all other terminals in sight.
- **Web view:** `Ctrl+Shift+O` opens the selected terminal in a browser, on 127.0.0.1 only.
- **Agents:** `a` starts Claude Code in a new terminal with remora's hooks switched on for
  that run, so its light shows what the agent reports. Other terminals are judged by
  their output alone, which can tell working from quiet and nothing more.
- **Ended terminals stay** readable until you close them, unless you were watching.
- **Scenarios:** scripted terminals instead of real ones, to try the UI and to render it to
  images without a window. See `scenarios/five-agents.scn`.

## Agent hooks

Claude Code runs `remora hook` on its hook events. The command passes the event's name,
tool name and folder (never prompts, tool input or transcripts) to the remora it runs in,
through a file named in `REMORA_HOOK_FILE`, which remora sets in its terminals. Anywhere
else the command does nothing. The hooks only report; remora never answers a prompt for
you.

- `a` in remora needs no setup: the hooks are passed with `claude --settings` for that run.
- `remora hooks install` adds the same hooks to `~/.claude/settings.json`, so that `claude`
  typed into any remora terminal reports too. It changes only its own entries, keeps a
  copy of the file from before its first change, and `remora hooks uninstall` takes them
  out again. `remora hooks show` prints what would be added.

## Keys

| Key | Does |
|---|---|
| `Ctrl+Tab` | overview <-> the selected terminal |
| `Ctrl+Shift+N` | new terminal with your shell |
| `Ctrl+Shift+A` | new terminal with Claude Code |
| `Ctrl+Shift+J` | go to the next terminal that waits for you |
| `Ctrl+Shift+O` | open the selected terminal in a browser |
| `Ctrl+Shift+V` (macOS `Cmd+V`) | paste |
| `Ctrl` with `+` `-` `0` | text size |
| in the overview | arrows or `hjkl` move, `Enter` opens, `Tab` next waiting, `n` shell, `a` agent, `x` close, `1`-`9` jump |

## Build and run

Needs Rust (https://rustup.rs). On Linux also `libxkbcommon-dev libwayland-dev`.

    cargo run --release -p remora
    cargo run --release -p remora -- --scenario scenarios/five-agents.scn

The web view needs one more build step:

    rustup target add wasm32-unknown-unknown
    cargo install wasm-bindgen-cli --version 0.2.130 --locked
    cargo xtask web

## Looking at it without a window

    remora shot --scenario scenarios/five-agents.scn --at 12000 --out overview.png
    remora shot --scenario scenarios/five-agents.scn --at 12000 --view focus --select 0 --out focus.png
    remora shot --input shots/fixture.vt --cols 70 --rows 8 --out fixture.png

`docs/shots` holds reference images as rendered on Windows; `states.png` shows every light.

`--do` plays commands first, as a user would give them, so every state of the UI can be
looked at, also halfway through the zoom:

    remora shot --scenario scenarios/five-agents.scn --at 12000 --do "right open wait:50" --out zoom.png

`cargo test -p remora` runs the same commands against the same logic the window uses
(`control.rs`): moving, opening, clicking, closing, and how the lights change over time.

## How it is built

- `render.rs`: the renderer (wgpu). Rectangles, text and terminal screens are instanced
  quads in one draw call; glyphs are rasterized on the CPU into one texture.
- `session.rs`: one terminal: a program on a pty the app owns (no tmux), or a script.
- `hub.rs`: all sessions. `scenario.rs`: scripted sessions on a timeline, hook events
  included.
- `hooks.rs`: the link to Claude Code: the `remora hook` command and the settings entries.
- `control.rs`: what the user can do, as commands. Keys, tests and image scripts all go
  through it.
- `ui.rs`: overview and focus. Both are the same card at different sizes.
- `app.rs`: the native window and its keys. `web.rs`: the browser build of the renderer.
- `server.rs`: the localhost web view. Its WebSocket can type into a terminal, so it needs
  the key from the link, and the Host and Origin headers must name the listener.
- `shot.rs`: a frame to a PNG, no window.

## Known gaps

- Symbols outside the two bundled fonts come from system fonts on the desktop and are
  missing in the browser. Bold and italic are drawn as regular.
- The web view shows one terminal, mirrors its size and cannot resize it.
- No mouse reporting, selection or copy yet.
- The hook path is tested with a stand-in program, not yet with a real Claude Code.
- If Claude Code dies without its SessionEnd hook, its terminal keeps the last agent state.
