# Working on remora

See also [CLAUDE.md](../CLAUDE.md) for the rules, and [decisions.md](decisions.md) for
the calls made so far and why.

## Build

Needs Rust (https://rustup.rs). On Linux also `libxkbcommon-dev libwayland-dev`.

    cargo run --release -p remora
    cargo run --release -p remora -- --scenario scenarios/tour.scn

The browser view needs `cargo xtask web` (see [guide.md](guide.md#the-browser-view)).

## Scenarios and shots

A scenario (`scenarios/*.scn`) plays scripted terminals instead of real ones: output, hook
events and pull request states on a timeline. `scenarios/tour.scn` is the setup the
README's pictures come from; its header lists the command for each.

`remora shot` renders a scenario to an image without a window. `--do` plays commands
first, as a user would give them, so every state of the UI can be looked at:

    remora shot --scenario scenarios/tour.scn --size 1400x860 --at 9000 --out shots/board.png
    remora shot --scenario scenarios/tour.scn --size 1400x860 --at 9000 --do "next wait:400" --out shots/focus.png
    remora shot --input shots/fixture.vt --cols 70 --rows 8 --out shots/fixture.png

The words of `--do` are in `Cmd::parse` (`board.rs`): `open`, `next`, `beside`, `split`,
`across`, `find`, `new-work`, `launch`, `jump:N`, `sibling:N`, `type:some+text`,
`wait:MS` and more. `shots/*.png` is ignored by git; reference images live in
`docs/shots`, rendered on Windows.

`cargo test -p remora` runs the same commands against the same logic the window uses
(`control.rs`).

## How it is built

- `render.rs`: the renderer (wgpu). Rectangles, text and terminal screens are instanced
  quads in one draw call; glyphs are rasterized on the CPU into one texture.
- `session.rs`: one terminal: a program on a pty the app owns, or a script.
- `hub.rs`: all sessions. `scenario.rs`: scripted sessions on a timeline.
- `hooks.rs`: the `remora hook` command and the Claude Code settings entries.
- `cost.rs`: what a conversation cost so far, from its transcript and list prices.
- `model.rs`: what `default` means (no `--model`): from Claude Code's settings, read only.
- `git.rs`: worktrees and branches from git's files, pull requests from `gh`.
- `control.rs`: what the user can do, as commands. Keys, tests and shots all go through it.
- `dictation.rs` (macOS only): lets the system's dictation into winit's view (#125).
- `icon.rs`: the app's icon, drawn in code at any size, and as a Windows `.ico`. The
  window, the browser tab (`/favicon.png`), the macOS dock (`dock.rs`) and, through
  `build.rs`, the Windows program all take it from here. No dependencies: `build.rs`
  compiles the same file.
- `board.rs`: what window and browser share: states, commands, what a tile needs.
- `ui.rs`: board and focus, and what each command does to them. Built for the window and
  the browser.
- `keys.rs`: which key means which command, and keys encoded for the terminal.
- `app.rs`: the native window and its events. `web.rs`: the browser build.
- `server.rs`: the local listener: the browser view's files and WebSocket, and the `ctl`
  endpoint. Every request needs the key, and the Host (and Origin) must name the listener.

## Known gaps

- Symbols outside the two bundled fonts come from system fonts on the desktop and are
  missing in the browser. Bold and italic are drawn as regular.
- The browser view cannot resize terminals, its history starts when it connects, and tiny
  tiles are harder to read there.
- Marking and copying work on what the terminal shows right now, not on scrollback.
- The `Ctrl+Shift` keys are tested as commands and, in the browser view, as key presses;
  in the window itself they are not covered by tests.
- Text typed by an input method does not reach a terminal in the browser view.
- Resuming a conversation and the hook path are tested with stand-ins, not with a real
  Claude Code.
- The pull request lookup was tried against few real pull requests; checks and reviews
  mostly against recorded `gh` answers.
