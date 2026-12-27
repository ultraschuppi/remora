# remora-rahmen: the board on an e-paper panel

A small program beside remora. It shows what remora's board shows, on an e-paper panel on
your desk: which terminals wait for you, your worktrees, your open pull requests. The
panel is fed by [rahmen](https://github.com/ultraschuppi/rahmen), a home server for e-paper
displays; this program fills four of its tiles.

remora itself knows nothing of this and sends nothing anywhere. You start this program when
you want it, and what it sends is listed below.

## What you see

| Tile | Shows |
|------|-------|
| `remora.waits` | How many terminals wait for you. A problem as soon as one does. |
| `remora.sessions` | One line per worktree, the ones that want you first, under a heading per repository when there is more than one. A mark says why: waiting for you, finished and not looked at, working. |
| `remora.prs` | One line per open pull request: checks (how many passed), review, and the number of comments where remora knows it. One that stands on another is indented under it. |
| `remora.watch.1` | The worktree you pinned, in detail: its terminals, its pull request line by line. |

When the lines run out, the quietest worktrees are left out first and the last line says
how many. That holds for the lines this program sends, 16 at most. A panel that shows
fewer cuts off at the bottom, and a quiet worktree can then stand where a working one is
missing. So say how many lines your panel shows of the sessions: `--lines 8` for a
7.3-inch panel lying on its side with the sessions as lead tile.

## Set it up

1. **Build it.** In remora's checkout: `cargo build --release -p remora -p remora-rahmen`,
   then restart remora. Both are built because the remora that runs must tell of pull
   requests (`pr` in `remora ctl list --json`); with an older one the tile says so. The
   program is `target/release/remora-rahmen` and asks the `remora` next to it, or the one on
   your `PATH`. It needs `curl`, which Windows, macOS and most Linux systems bring along. The
   commands below want its whole path, or copy it to a folder on your `PATH`.
2. **A token.** In rahmen's web app under Settings › Access › Scripts and assistants, make
   a token with reach `tiles` and the prefix `remora.`. Write it into a file only you can
   read: `token` in this program's folder (`%APPDATA%\remora-rahmen` on Windows,
   `~/.config/remora-rahmen` elsewhere), or anywhere and name it with `--token-file`.
   Not into remora's own folder, and not onto the command line. The file is plain UTF-8
   text; `>` in Windows PowerShell 5.1 writes another form, `Set-Content` does not.
3. **Try it.** `remora-rahmen show` prints the tiles and sends nothing.
   `remora-rahmen run --url http://rahmen.local:8765 --once` sends them once.
4. **Pages for the panel.** In rahmen under Settings › Frame › Pages and schedule, give the
   panel a board with `remora.sessions` first and *lead tile* switched on, then
   `remora.waits` and `remora.prs`. The sessions then take the left half at full height.
   Beside a lead tile a list is short: on a 7.3-inch panel lying on its side about two
   lines. So put what you want to read in full on a second page, for example
   `remora.prs` as its lead tile with `remora.watch.1` beside it, and let the schedule
   change between the two every few minutes. All four tiles on one page work too, only
   tightly; a panel standing upright has more room. The panel only redraws when something
   changed.
5. **Let it run.** `remora-rahmen run --url …` and leave it, for example started at login.
   It asks remora every 20 seconds, sends a tile when it changed, and all of them every
   5 minutes.

## Honest when it is off

Every tile is valid for 15 minutes. When this program, remora or the computer is off,
nothing is sent, and rahmen shows the tiles as old rather than as the last good state.
That is why the tile for the pinned worktree is filled even with nothing pinned.

## Pinning a worktree

    remora-rahmen pin            # inside the worktree; or: remora-rahmen pin FOLDER
    remora-rahmen unpin

You can ask an agent to do it ("keep this worktree in view on my panel"): it runs `pin` in
its worktree. An agent cannot keep a tile fresh by itself, since it only writes while it
works; this program does that.

## What leaves your computer

Names of repositories, worktrees and branches, states, pull request numbers and the
counts of checks and comments. For a terminal outside any repository, the name of its
folder: for one in your home folder that is usually your login name. Never a terminal's
title or note, which can carry text from a conversation.
Names can say a lot too: `--short-names` sends initials in their place (`list-pr-fields`
becomes `lpf`, a pull request only its number).

## An older rahmen

Lines with marks and cells, a state on the number and the lead tile need a rahmen that has
them. An older one refuses the first tile; this program then says so once and sends the
same as plain lines of text for the rest of its run, 8 at most, as many as such a rahmen
keeps. `--plain` does that from the start; it is not meant for a newer rahmen, which keeps
the short summary of the last tile that had one.

## Options

`remora-rahmen --help` lists them: `--every`, `--lines`, `--prefix`, `--short-names`,
`--plain`, `--once`, and `RAHMEN_URL`, `RAHMEN_TOKEN`, `REMORA_BIN`, `REMORA_RAHMEN_DIR`.
