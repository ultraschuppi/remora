# remora-rahmen: the board on an e-paper panel

A small program beside remora. It shows what remora's board shows, on an e-paper panel on
your desk: what waits for you, where agents work, your open pull requests. The panel is fed by
[rahmen](https://github.com/ultraschuppi/rahmen), a home server for e-paper displays;
this program fills three of its tiles.

remora itself knows nothing of this and sends nothing anywhere. You start this program when
you want it, and what it sends is listed below.

## What you see

| Tile | Shows |
|------|-------|
| `remora.turn` | **Your turn**: everything that waits for you, with the reason and since when. |
| `remora.working` | The worktrees where an agent works, with their pull request's number. How many others are idle stands in the title. |
| `remora.prs` | The other open pull requests, with the most pressing word for each. One that stands on another is indented under it. |

A worktree stands in one of the first two tiles, a pull request in one of the first and the
last. The number in each title is the whole number, however many lines the panel has room for.

**Your turn**, most urgent first:

| Mark | Word | Means |
|------|------|-------|
| red | `question`, `plan`, `allow?`, `input` | An agent waits for your answer. |
| red | `error`, `cut off`, `waits` | Its turn stopped with an error or was interrupted; or it waits and remora did not say why. |
| yellow | `asks you` | A question in the review waits for a person (needs a team program). |
| yellow | `done` | It finished, and you have not looked. |
| yellow | `done +bg` | The same, but something it started still runs: it may go on by itself. |
| yellow | `conflict`, `changes`, `2 fail` | A pull request needs work, and no agent is on it. Not for drafts. |
| green | `merge` | Approved, green, no conflict and no auto-merge: one click is left. |

Red is only ever an agent that waits. A pull request whose worktree has an agent at work, or a
line of its own in **Your turn**, stands in the last tile instead.

A time is there only when this program saw it begin; what was there when it started has none.
It is the time today, then the weekday, then the date, never "20 minutes ago": that would redraw
the panel although nothing happened.

In `remora.working` a yellow `quiet` is an agent from which nothing came for 20 minutes. It may
hang, or wait for something long.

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
   panel one board with `remora.turn` first and *lead tile* switched on, then
   `remora.working` and `remora.prs`. **Your turn** then takes the left half at full height.
   On a 7.3-inch panel lying on its side that is 8 lines, and 4 in each of the other two.
   The panel only redraws when something changed, so one page is calmer than two that
   take turns.
5. **Let it run.** `remora-rahmen run --url …` and leave it, for example started at login.
   It asks remora every 20 seconds, sends a tile when it changed, and all of them every
   5 minutes.

## Honest when it is off

Every tile is valid for 15 minutes. When this program, remora or the computer is off,
nothing is sent, and rahmen shows the tiles as old rather than as the last good state.

## What leaves your computer

Names of worktrees and branches, states, times, pull request numbers and counts of checks.
For a terminal outside any repository, the name of its folder: for one in your home folder
that is usually your login name. Why an agent waits goes out as one of the words above, never
as remora's own text. Never a terminal's title or note, which can carry text from a
conversation.
Names can say a lot too: `--short-names` sends initials in their place (`list-pr-fields`
becomes `lpf`, a pull request only its number).

## Coming from the four tiles

Before, this program filled `remora.waits`, `remora.sessions`, `remora.prs` and
`remora.watch.1`, and had `pin` and `unpin`. Restart remora and this program, change the
panel's page as in step 4, then delete the first, second and fourth tile in rahmen under
Info › Tiles: nobody fills them any more, and they would show as old.

## An older rahmen

Lines with marks and cells and the lead tile need a rahmen that has
them. An older one refuses the first tile; this program then says so once and sends the
same as plain lines of text for the rest of its run, 8 at most, as many as such a rahmen
keeps. `--plain` does that from the start; it is not meant for a newer rahmen, which keeps
the short summary of the last tile that had one.

## Options

`remora-rahmen --help` lists them: `--every`, `--lines`, `--prefix`, `--short-names`,
`--plain`, `--once`, and `RAHMEN_URL`, `RAHMEN_TOKEN`, `REMORA_BIN`, `REMORA_RAHMEN_DIR`.
