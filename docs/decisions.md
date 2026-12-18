# Decisions

Calls made by agents while building remora, newest last. One short entry each: what, why.

1. **Rust with wgpu, own renderer, no UI toolkit.** The content is almost only monospace
   text and rectangles. One instanced draw call covers it, and the same code runs in a
   window, in a browser (wasm) and offscreen for images. A toolkit would decide the look.
2. **The app owns ptys; no tmux.** tmux does not run natively on Windows, and owning the
   terminal removes the screen scraping and key injection the earlier app needed guards for.
3. **vt100 crate for terminal parsing.** Small, pure Rust, runs in wasm too, and can replay
   a screen as bytes (used for the web view). Swap it when it proves too limited.
4. **Glyphs rasterized on the CPU (fontdue), one bundled font.** Identical text on every
   machine, which keeps images comparable. System fonts fill in missing symbols for now.
5. **Fractional cell metrics, cells rounded to pixels when drawn.** Otherwise small sizes
   lose a pixel per cell and the overview tiles stay half empty.
6. **Overview and focus are the same card at different sizes.** Sessions keep the grid they
   have in focus, so a tile is a true miniature and zooming never reflows text.
7. **The web view carries its key in the link's fragment and the WebSocket subprotocol**,
   so it never appears in a request line or a log.
8. **Controls are commands (`control.rs`), separate from the window.** Tests and
   `shot --do` drive the same code as the keyboard, so an agent can try the UI.
9. **Scenarios are plain text on a timeline** with a fixed clock for images. They stand in
   for real agents in tests, images and demos.
10. **Hook events travel through a file per session**, named in `REMORA_HOOK_FILE`. The
    hook command appends a line, the hub reads new lines. No socket, no port, no key to
    protect, and it works the same on every platform. The variable also tells the command
    which session it belongs to, so nothing has to be matched up afterwards.
11. **The hook command keeps only what the lights need** (event, tool name, folder). Prompts
    and tool input never leave Claude Code.
12. **Hooks only report.** remora does not answer permission prompts, although Claude Code
    would let a hook do that. The user answers in the terminal.
13. **`a` passes the hooks with `claude --settings` for that run** instead of editing the
    user's settings. `remora hooks install` exists for those who want it everywhere, and
    is the only code that writes outside the repo and the temp folder. Hook entries use
    the exec form (`command` + `args`), so no shell quoting is involved.
14. **With hooks, output no longer decides the light.** An agent that thinks quietly is
    still working, and typing at its prompt is not work.
15. **Red is for "an agent waits for you" and nothing else**, and it is the only state that
    colours a tile's border.
16. **A session that ended while nobody watched stays** until closed; one that ended in
    front of the user leaves at once. Closing an ended one asks no question.
17. **"Next waiting" skips the session you are on**, so a question you cannot answer yet does
    not trap the key.
18. **The git branch is read from `.git/HEAD`**, not by running git: no process, no
    dependency, works in worktrees.
