# remora

A GPU-drawn home for coding-agent terminals. Rebuilt from scratch; the files in
`docs/specs` describe an earlier app and are kept as inspiration, not as requirements.

## Status: spike

The spike tests one assumption: a terminal can be drawn directly on the GPU, with the same
renderer in a native window, in a browser, and in an image without a window.

- `remora` opens a window with one live terminal (your shell, or `remora -- claude`).
- `Ctrl+Shift+O` opens the same terminal in a browser, served on 127.0.0.1 only.
- `remora shot --out x.png --input shots/fixture.vt --cols 70 --rows 8` renders recorded
  terminal output to an image. `docs/spike/fixture-windows.png` is that image from Windows.

Other keys: `Ctrl+Shift+V` (macOS: `Cmd+V`) pastes, `Ctrl` with `+` `-` `0` zooms, the
mouse wheel scrolls back.

## Build

Needs Rust (https://rustup.rs). On Linux also `libxkbcommon-dev libwayland-dev`.

    cargo run --release -p remora

The web view needs one more build step:

    rustup target add wasm32-unknown-unknown
    cargo install wasm-bindgen-cli --version 0.2.130 --locked
    cargo xtask web

## How it is built

- `crates/remora/src/render.rs`: the renderer (wgpu). Glyphs are rasterized on the CPU into
  one texture; a frame is one draw call of instanced quads.
- `session.rs`: a program on a pty the app owns, plus the parsed screen. No tmux.
- `app.rs`: the native window. `web.rs`: the browser build of the same renderer.
- `server.rs`: the localhost web view. The WebSocket can type into a terminal, so it needs
  the key from the link, and the Host and Origin headers must name the listener.
- `shot.rs`: a frame to a PNG, no window.

## Known gaps

- Symbols outside the two bundled fonts come from system fonts on the desktop and are
  missing in the browser. Bold and italic are drawn as regular.
- The web view mirrors the size of the host terminal and cannot resize it.
- No mouse reporting, selection or copy yet.
