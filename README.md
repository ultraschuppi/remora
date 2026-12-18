# remora

A GPU-drawn home for coding-agent terminals: many terminals at once, and at a glance which
one wants you. Rebuilt from scratch; the files in `docs/specs` describe an earlier app and
are kept as inspiration, not as requirements.

## What it does today

- **Overview:** every terminal is a live tile with a light: yellow while output arrives,
  blue once it worked for a while and went quiet with nobody looking, grey when idle.
- **Focus:** `Enter` or a click zooms a tile to the full window; `Ctrl+Tab` zooms back out.
  The strip at the top keeps the lights of all other terminals in sight.
- **Web view:** `Ctrl+Shift+O` opens the selected terminal in a browser, on 127.0.0.1 only.
- **Scenarios:** scripted terminals instead of real ones, to try the UI and to render it to
  images without a window. See `scenarios/five-agents.scn`.

The lights come from terminal output alone for now. Knowing that an agent *asks* something
(red) needs agent hooks, which are the next step.

## Keys

| Key | Does |
|---|---|
| `Ctrl+Tab` | overview <-> the selected terminal |
| `Ctrl+Shift+N` | new terminal |
| `Ctrl+Shift+O` | open the selected terminal in a browser |
| `Ctrl+Shift+V` (macOS `Cmd+V`) | paste |
| `Ctrl` with `+` `-` `0` | text size |
| in the overview | arrows or `hjkl` move, `Enter` opens, `n` new, `x` close, `1`-`9` jump |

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

`docs/shots` holds these three images as rendered on Windows.

`--do` plays commands first, as a user would give them, so every state of the UI can be
looked at, also halfway through the zoom:

    remora shot --scenario scenarios/five-agents.scn --at 12000 --do "right open wait:50" --out zoom.png

`cargo test -p remora` runs the same commands against the same logic the window uses
(`control.rs`): moving, opening, clicking, closing, and how the lights change over time.

## How it is built

- `render.rs`: the renderer (wgpu). Rectangles, text and terminal screens are instanced
  quads in one draw call; glyphs are rasterized on the CPU into one texture.
- `session.rs`: one terminal: a program on a pty the app owns (no tmux), or a script.
- `hub.rs`: all sessions. `scenario.rs`: scripted sessions on a timeline.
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
- A terminal whose program ends disappears at once, output included.
