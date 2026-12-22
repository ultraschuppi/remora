# Working on remora

remora is a GPU-drawn home for coding-agent terminals: one person runs many agents and
sees at a glance which one needs them. The owner gives ideas and tries features. Agents do
the rest: design, build, verify, and propose what comes next.

## Principles

- **The core question is "which session needs me?"** A feature earns its place by making
  that faster to see or to act on. When unsure, leave it out.
- **Start small, verify, then grow.** `docs/specs` describes an earlier app. Use it as a
  catalogue of situations and of mistakes, never as a list of requirements.
- **No HTML UI.** Everything is drawn by `render.rs`. The browser view is the same renderer.
- **Cross-platform.** Windows, macOS and Linux. No tmux, no platform-only shortcuts
  without an equivalent.
- **The app owns its terminals** (ptys). State comes from agent hooks where there are any,
  from terminal output otherwise.
- **Honest lights.** A light never claims more than the app knows.

## You verify your own work

Never ask the owner to check something you can check. Every feature must be drivable and
visible without a window:

1. Put the behaviour in `control.rs`, `ui.rs`, `session.rs` or `hub.rs`, not in `app.rs`.
   `app.rs` only translates window events and draws.
2. Add or extend a scenario in `scenarios/` that shows the feature.
3. Add tests next to the logic (`cargo test -p remora`).
4. Render it and look at the image:
   `remora shot --scenario FILE --at MS --do "STEPS" --out shots/x.png`
   (`shots/*.png` is ignored by git; reference images live in `docs/shots`).
5. Before a commit: `cargo fmt --all`, `cargo clippy -p remora --all-targets`,
   `cargo test -p remora`, and `cargo xtask web` when `render.rs`, `gpu.rs`, `ui.rs`,
   `board.rs`, `keys.rs` or `web.rs` changed. Then open the browser view
   (`remora serve --scenario FILE`) and try it there too.

Say plainly what you could not verify (usually: real key events in the window, and
anything that needs a real agent).

## Rules that protect the user

- The web listener binds 127.0.0.1 only and checks key, Host and Origin before anything
  else. Its WebSocket can type into a terminal.
- Never edit `~/.claude/settings.json` (or any file outside this repo and the app's data
  folder) except through an explicit command the user runs, and then only the app's own
  entries.
- The app never sends keys to a terminal on its own. Input comes from the user's keys.
- No company or personal names in code, scenarios or docs. Scenarios use made-up names.

## Where things are

`README.md` is the keyboard guide; `docs/guide.md` the rest for users; `docs/development.md`
describes the modules and how to render shots. `docs/decisions.md` records the calls agents made and
why; add to it when you decide something a later agent might undo by accident.
`CONTRIBUTING.md` is what outside pull requests are held to; review them against it.

`checks.yml` runs fmt, clippy, tests and the web build on every pull request and on
`main` (Windows, macOS, Linux). Run the checks locally anyway; CI does not look at shots.
