# remora

A GPU-drawn home for coding-agent terminals: many terminals at once, and at a glance which
one wants you. Rebuilt from scratch; the files in `docs/specs` describe an earlier app and
are kept as inspiration, not as requirements.

## What it does today

- **Overview:** every terminal is a live tile with a light, sorted by worktree:
  **red** when an agent waits for you (a question, a permission, a plan to approve),
  yellow while it works, blue when it finished and you have not looked yet, grey when
  idle or ended. `Tab` (anywhere: `Ctrl+Shift+J`) zooms into the next one that waits.
- **The bottom line** names the keys that work right there, on every screen: the board,
  a terminal in focus, side by side, an open line, a question. Where the window is
  narrow the least needed give way, whole; `?` on the board lists every key.
- **Focus:** `Enter` or a click zooms a tile to the full window; `Ctrl+Tab` zooms back out.
  The strip at the top keeps the lights of all other terminals in sight.
- **Browser view:** the same overview and focus in a browser, on 127.0.0.1 only, with the
  same keys. `Ctrl+Shift+O` opens it on the selected terminal; `remora ctl link` prints
  the link. It is a view of its own, so it can sit on another screen.
- **Command line:** `remora ctl` lists the terminals of the running remora, starts and
  closes them, and steers the window. It never types into a terminal.
- **Agents:** `a` starts Claude Code in a new terminal with remora's hooks switched on for
  that run, so its light shows what the agent reports. Other terminals are judged by
  their output alone, which can tell working from quiet and nothing more.
- **Ended terminals stay** readable until you close them, unless you were watching.
- **Scenarios:** scripted terminals instead of real ones, to try the UI and to render it to
  images without a window. See `scenarios/five-agents.scn`.

## After a restart

remora remembers which terminals run: the folder of each, and for Claude Code the
conversation. Started again with no program named, after closing the window, a crash
or a reboot, it opens a shell or Claude Code in each of those folders, and each agent
picks up its conversation (`claude --resume`). A shell in which you started Claude Code
by hand comes back as that agent too, also without `remora hooks install`: remora finds
the `claude` running below the shell and reads its conversation from Claude Code's
`sessions/<pid>.json`. Quit it, and the shell comes back as a shell.

An agent that was in the middle of a turn when remora stopped comes back marked
**interrupted**, in red: the conversation is back, but the turn was cut off and does not
go on by itself. It counts as needing you until the agent starts a new turn; looking at
it does not clear it. A turn shorter than a few seconds may not have been written down
yet, and then comes back as plain idle.

So that this happens less: closing the window while agents are mid-turn (working, or
waiting for an answer) asks first and names them; `y` quits, any other key keeps it open.
`remora ctl restart` starts remora again and brings the terminals back. It refuses while
agents are mid-turn, naming them; `--when-idle` waits until none is and you are not busy
in remora (see below), `--yes` restarts anyway. A line of remora's that is open at a
restart (`a`, `w`, `l`, find, parent) opens again afterwards with what you had typed.

## Updating

remora is built from source; there are no downloads. The browser view shows the same notices. A build notes the commit, branch and
folder of the checkout it came from (`remora --version`: `remora 0.1.0 (main 1a2b3c4)`).
At start and every ten minutes remora runs `git fetch` there; when the branch has moved on
upstream, the overview's header says so at its right end (`3 new commits for remora:
remora update`), and the footer says it once when it comes.

There is no key for it: run `remora update` (or `remora ctl update`) in any terminal,
one inside remora too. It pulls the branch and builds remora and its browser view again
while everything keeps running; the header follows along. It never pulls over changes you
have not committed, and only moves the branch forward. Once built, the header says
`remora 4f2c9e1 is built: remora ctl restart`; that restarts into it (it asks first when
agents are mid-turn). After the restart remora says once what came in.

`remora auto-update on` lets remora do all of that by itself (`off` again; off unless
turned on; kept in `settings.json` in its state folder). When the fetch finds new
commits it pulls and builds, the header says `remora 4f2c9e1 is built: restart when
idle`, and it restarts once it is idle, every agent resumed. Idle means: no agent is in a
turn, no line of remora's is open (in the window or a browser view), and no key or click
in remora for 30 seconds. Then the header counts down (`restarting for 4f2c9e1 in 10 s:
any key waits`); a key or click puts it off until the next calm. A failed pull or
build changes nothing that runs and only says why. A checkout switched to another branch
(to try a pull request) or with changes not committed pauses it, with the reason in the
header (`auto update paused: the checkout is on try-pr-12, not main`); it never switches
a branch.

What is running inside a shell is not brought back, nor its scrollback: the terminals
themselves end with remora. A terminal you closed is forgotten; a folder that no longer
exists is skipped; a program named on the command line is not remembered. `--fresh`
starts with nothing running and leaves the remembered list alone.

remora opens on the overview, never inside a terminal, and starts nothing on its own:
with nothing to bring back the board holds the start folder's worktree, selected, and one
line on how to begin (`w new worktree with an agent · a agent here · n shell here`). Only
a program named on the command line (`remora -- COMMAND`) starts by itself; then remora
opens inside it and ends when it has ended. Otherwise the window stays until you close it. If Claude Code is not
on the PATH, name it in `REMORA_CLAUDE`.

## A team's review on the pull request

A team that reviews in a chat thread, or marks a reviewed head with a label, can tell
remora how, in `.remora/pr.json` of its repository. Each key is optional; with no file,
the badge says what GitHub says and nothing more:

    {"thread_line": "Review thread: ", "ready_label": "ready-for-merge",
     "done_comment": "## Tried on test"}

- `thread_line`: the first line of the pull request's body that starts with it holds the
  link of its review thread. `t` on the overview opens it (a plain `https://` link only).
- `ready_label`: the label that says the team's review is done. The badge says
  `reviewed`, and `merge: click` (yellow) while it is green, free of conflicts and
  auto-merge is off; `auto-merge` once it is on.
- `done_comment`: a comment that starts with it says the merged change was tried after
  the merge. A merged pull request then says `tested`, or `not tested` (yellow).
- `deploys`: the deploy stages, first to last, each with the GitHub Actions workflow that
  deploys to it:

      "deploys": [{"stage": "test", "workflow": "deploy-test.yaml"},
                  {"stage": "staging", "workflow": "release-staging.yaml"},
                  {"stage": "live", "workflow": "release-live.yaml"}]

  A merged pull request then says how far it got: `merged · not deployed` until the
  first stage has it, then `merged · on test`, `on staging`, and `on live` (green) once
  the last stage has it. A successful run of a stage's workflow means that the run's own
  commit is on that stage, so the workflow must deploy the commit it runs on (not a ref
  given to it). The furthest stage that has the merge wins. A stage whose read failed says
  `live ?`, never the last answer. remora reads each workflow's newest green run every
  three minutes at most, asks GitHub once per merge and run whether the run holds the
  merge, and stops asking once the last stage has it.

remora only reads these, with `gh`, and writes nothing.

## What a team's own tools say

A team's data that remora cannot know (a single sign-on that ends, a feature switch turned
on for some users on staging) comes from a program the user names, in
`team-programs.json` in remora's state folder:

    [{"id": "acme", "command": ["acme", "remora"]}]

remora runs it once per question, with JSON in and out, as `docs/team-programs.md`
describes (protocol 1). The header then says when a login is about to end
(`acme sso login ends in 40m: remora login acme-sso`), and `remora login ID` runs the
program's login in a new terminal, where its device code shows. A worktree's heading says
when a switch the program pinned there changed since you last looked, or a change request
waits (`widget.new-header: staging some`); zooming into one of its terminals counts as
looking. Nothing of it turns a tile red. A failed or late answer shows `?`, never the
last one. Only the user's own file names a program, never a repository.
`crates/remora/examples/team_program.rs` is one with made-up data.

## What remora itself uses

Once a minute remora adds a line to `remora.log` in its state folder, newest week kept:

    2026-12-22T08:00:00Z rss_mb=545 cpu_pct=77 terminals=12 children=31

Memory of its own process, CPU since the last line in percent of one core (as `ps`
counts), the terminals that run, and the processes below remora (shells, agents and what
they started). On Linux `threads=` follows. In the window, two lag figures follow, each
the 95th percentile over the minute: `frame_p95_ms` (drawing one frame) and `paint_p95_ms`
(output waiting for the next frame drawn). A minute without frames leaves them out. Enough
to compare a work day and to see memory grow with uptime or with terminals.

On the board, the end of the bottom line has a small chart: a bar a second for the last
half minute, remora's own CPU against one core (or the most in view, if more), then
`cpu 8% · 412M · 12ms`: CPU now, memory, and the 95th percentile of output waiting for a
frame. It turns yellow when that wait passes 100 ms. The bars may take the place of the
least needed keys (`t`, `p`, `b`, `o`, all in `?`), the label never does a key's. `m`
hides it, or shows it again, and remora keeps that choice in `settings.json`.

A tile whose processes (its shell and everything below it) burned more than one core for
half a minute says so: `working · busy cpu 180%`. It is measured every 5 seconds and the
word goes as soon as the load drops.

![The load chart and a busy tile](docs/shots/load.png)

## What the agents cost

`remora costs on` (`off` again; off unless turned on, kept in `settings.json` in its
state folder) shows on each agent's tile an estimate of what its conversation cost so
far, subagents included: `working · Bash · ~$3.18`, and the sum on its worktree's
heading. It reads the token counts in Claude Code's transcripts every few seconds and
prices them at the list prices remora knows. That is not the bill: on a subscription you
pay the plan, and discounts or US-only inference change the figure. A model remora has
no price for gives `?`, never a part that would pass for the whole; a worktree's sum then
ends in `+`. Off, no transcript is read.

## Agents from a link

`l` on the board (inside a terminal `Ctrl+Shift+L`) opens a line for a link: a chat
thread, a pull request, a ticket. Paste it (`Ctrl+V`, on macOS `Cmd+V`) and add words if you want. Below the
line stand your launchers that take the link, each with the first prompt it would give;
arrows pick one, and the picked one's prompt stands under the list in full. `Enter`
starts Claude Code with that prompt and model beside the selected terminal (or in the
worktree without one).

remora brings no launchers. They come from two places, read again when they change, so
an edit counts at once; a broken entry is left out:

- yours, in `launchers.json` in the state folder, offered everywhere (marked `mine`);
- a repository's, in `.remora/launchers.json` of its worktree, offered only when a
  terminal of that worktree is selected (marked `repo`). Commit it, and the team has the
  same launchers. A repository's prompt is someone else's words, so it is at most 400
  characters and always shown whole before `Enter`.

    [
      {"label": "Help", "match": "https://chat.example.com/archives/",
       "prompt": "/thread-helper {url} {text}"},
      {"label": "Steward", "match": "https://github.com/acme/shop/pull/{n}",
       "prompt": "/steward {n}", "model": "opus"}
    ]

- `match` is the start of the link, literal, with holes like `{n}`. A hole takes letters,
  digits, `.`, `_` and `-`. The link may go on after it.
- `prompt` is the first prompt: a skill (`/name ...`) or plain words. It can use `{url}`,
  `{text}` (the words after the link) and the holes.
- `model` is `opus`, `sonnet`, `haiku`, `fable` or `default` (Claude Code's own; also when left out).

The skills a launcher names stay where they are (your `~/.claude` or a project's
`.claude`): remora only types their name into the first prompt.

## When remora is not in front

The window and the browser tab are named after who waits: `2 need you · remora`. When
one more terminal starts waiting while the window is not in front, the window asks for
attention the way the system does it (a flashing taskbar entry, a bouncing dock icon).
It does so once per new wait, not again for the same one.

## Worktrees and pull requests

The overview is sorted by the work, not by the terminal. Each git worktree is a block:
a heading with its name, its branch, its pull request and the most pressing light of its
terminals, and below it the terminals that run there. Terminals outside any repository
stand together by folder.

![overview sorted by worktree](docs/shots/worktrees.png)

- **A worktree that came from another** follows it, and its heading names it:
  `beta › gamma` (also in find and in the bar over a terminal in focus); three levels down
  and deeper it names the family's root instead: `alpha › … › delta`. A worktree and
  all under it are one family: it starts on a line of its own, shares its lines with no
  other, and sits on a faint band, so a family that wraps still reads as one
  (`scenarios/nesting.scn`, `docs/shots/nesting.png`). remora goes
  by what it knows, in this order: it made the worktree off another (`w`, `ctl worktree`,
  the main worktree included); an agent made it with `git worktree add` in another (the
  hook passes on only the folder it added, never the command; a folder in a variable is
  not read); its folder lies inside another; or, in the same folder, its name begins
  with another's name and `-` (`shop-auth-tests` under `shop-auth`). What remora learns
  is kept in its state folder, so the tree is the same after a restart.
- **Only remora's own worktrees are on the board:** the one remora started in and its
  repository's main worktree, those remora made (`w`), those a terminal of remora's
  worked in, and those you brought in. The others (other tools, older work, hundreds
  perhaps) are only counted in the header: `297 other worktrees: / to find`. `/` finds
  them by folder or branch, marked `not on the board`; `Enter` puts one on the board.
  remora keeps the list in its state folder, so the board is the same after a restart.
  `--all-worktrees` puts every worktree of the repository on the board.
- **A worktree nobody is in** is its heading alone, with a hollow light. `Enter` starts a
  shell there, `a` Claude Code, `x` takes it off the board (the worktree stays; `/` brings
  it back). Worktrees added or removed while remora runs appear and disappear within a
  few seconds.
- **A worktree leaves the board with its last terminal**: `x` on the last terminal there
  takes the worktree off too, as a second `x` would (the worktree stays; `/` brings it
  back, and the header counts it among the other worktrees). Not when it holds work that
  is nowhere else: then it stays as a hollow tile that says what, `3 uncommitted` or
  `2 unpushed` (unpushed counts only until its pull request is merged, since a squash
  merge leaves its commits on no remote). The main worktree and where remora started
  always keep their tile (`scenarios/leaving.scn`, `docs/shots/leaving.png`).
- **`n` and `a` start beside the selected terminal**, in its worktree.
- **`w` makes a new worktree.** A line opens; type a branch name and, after a space, what
  the agent should do first: `feat/search add a search box`. remora runs
  `git worktree add -b feat/search` off the selected worktree, puts the folder beside
  the repository (`<repository>-wt/feat-search`) and starts Claude Code there with the
  text as its first prompt. Without a prompt it starts a shell. `Shift+Tab` in that line
  picks where it comes off from, for this one worktree: the selected worktree (first), the
  repository's main worktree, or origin's default branch, fetched first (a fetch that
  fails says why and makes nothing). It then stands under that worktree, or the main one.
  `Tab` in that line picks
  the model the agent starts with (`default`, `opus`, `sonnet`, `haiku`, `fable`; `default` is
  Claude Code's own choice); remora offers the last one picked first, and an agent that
  comes back after a restart keeps its model. `a` (an agent beside the selected
  terminal, or in a worktree without one) opens the same line: `Tab` picks the model,
  anything typed is its first prompt, `Enter` starts it. `remora ctl worktree NAME
  --model sonnet` and `remora ctl new --agent --model sonnet --prompt TEXT` do the same
  from the command line. It stands under the
  worktree it was made off. `p` on a worktree picks what it stands under by hand:
  **Automatic** (remora's own rules), **No parent**, or another worktree, never one
  that stands under it. The choice beats every rule and is kept across restarts.
  remora never removes a worktree.

Getting around, on the board with the letter, inside a terminal with `Ctrl+Shift` and
the same letter:

- `1`-`9` go to a worktree, to whichever terminal presses most there. The same number
  again goes on to the next terminal of that worktree.
- `Ctrl+Shift+Left/Right` step along the lights in a terminal's top strip, one terminal at
  a time, on across worktrees and round from the last to the first; worktrees without a
  terminal are passed by. `Ctrl+Shift+Up/Down` step through the worktrees.
- `f` finds a terminal by a few letters of worktree, branch or title, and the worktrees
  that are not on the board.
- `b` goes back to the terminal you were in before.
- `s` shows the worktree's terminals side by side (up to three), say a builder and the
  agent that watches its pull request; in focus again for one. Each gets the width of its
  column, so its program reflows to it. The keys go to the one with the bright line under
  its strip: `Ctrl+Shift+Left/Right` or a click moves them, and past the last column on
  to the next worktree. It is a choice of the moment, not saved, and it follows you to
  the next worktree. The one that takes the keys still says when a terminal elsewhere
  needs you. In the browser view the columns show the terminals as the window sizes
  them, scaled down.
- On a wide screen `d` splits the window: one more view, right of the one you are in,
  on the board, up to three, each at least about 70 columns wide. Each view is a whole
  remora of its own: board, terminal, side by side, the same keys. The keys go to the
  one with the bright line along its top; the others are dimmed and their bottom line
  names only `Ctrl+Shift+G`, which (as `g` on the board, or a click) moves the keys to
  the next view. `z` closes the other views. A terminal is open in one view at most:
  going to one that another view has open (an arrow, `j`, a number, find, back) moves
  the keys to that view, and the view you were in stays as it was. In the lights such
  a terminal has a dim line under it. Nothing of it is saved, and the browser view
  stays one view (another tab is another).
- In a terminal's top strip the lights stand together by worktree; a lighter band marks
  the worktree you are in, and a line under a light the terminal you are in.
- A thin strip of quiet colour (light mint, dark violet, light pink, in turn down the board) stands at
  the left of each worktree's heading and of each of its terminals' title lines, so a
  terminal in focus shows which worktree it is from. Two worktrees next to each other
  never share one; no state or badge uses these hues.

The pull request belongs to the worktree and stands once, in its heading:
`#24 checks pass · approved`, `#31 checks fail`, `#27 draft checks run`, `#7 merged`,
`#34 checks pass · conflict` (GitHub cannot merge it as it is). Where the heading is
short it keeps the most pressing word (`#34 conflict`), then the number alone in its
colour; the name and branch give way first.
remora asks the `gh` command for it only for worktrees with a live terminal: about every
90 seconds per worktree, and at once when a terminal opens there or the branch switches.
When an agent there runs `git push` or a `gh pr` command, remora looks at once and again
15 seconds later (the hook says only that such a command ran, never the command).
A worktree without a terminal shows no badge and costs no `gh` call. The lookups run on
their own thread, so a new worktree gets its tile within seconds even while `gh` is slow. Without `gh`, without a sign-in or without network the heading
simply says nothing. A failing check is orange, not red: red stays reserved for "an
agent waits for you".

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

One rule: every action has one letter. On the board you press the letter; inside a
terminal, where letters belong to the program, the same letter with `Ctrl+Shift`. The
bottom line shows the letters that work right there, and `?` on the board shows them all.

| Letter | Does | Where |
|---|---|---|
| `h` | board <-> the selected terminal (`Ctrl+Tab` too in the window; `Enter` opens on the board) | both |
| `j` | the next terminal that waits for you (`Tab` too on the board) | both |
| `f` | find a terminal by a few letters (`/` too on the board) | both |
| `b` | back to the terminal you were in before | both |
| `s` | the worktree's terminals side by side; in focus again: one | both |
| `d` | split the window: one more view, on the board (up to three; in the window only) | both |
| `g` | the keys to the next view of a split window (a click does it too) | both |
| `z` | this view alone: the others close | both |
| `a` | an agent beside the selected terminal: a line for its model and first prompt | both |
| `n` | a shell beside the selected terminal | both |
| `w` | new worktree, with a first prompt for its agent | both |
| `l` | an agent from a link, by your launchers | both |
| `r` | the worktree's pull request, in the browser | both |
| `t` | the review thread of the worktree's pull request | both |
| `1`-`9` | go to that worktree; again: its next terminal | both |
| `p` | pick what the selected worktree stands under | board |
| `x` | close the selected terminal (it asks; `y` says yes; an ended one closes at once) | both |
| `?` | every key | board |
| arrows | move on the board; with `Ctrl+Shift` in a terminal: left/right along the lights, across worktrees, up/down the worktrees | both |
| `o` with `Ctrl+Shift` | open the browser view on the selected terminal (in the window only; it says so when there is no browser view or it is not built) | both |

The browser keeps `Ctrl+Shift+N`, `T`, `W` and `R` (reload) for itself, so in the
browser view those four work only as letters on the board; its bottom line leaves them
out.

What a terminal needs keeps its usual keys:

| Key | Does |
|---|---|
| `Ctrl+Shift+V` (macOS `Cmd+V`) | paste (in an open line `Ctrl+V` too); an image goes to the program as `Ctrl+V`, which Claude Code reads as an image paste |
| `Ctrl+Shift+C` (macOS `Cmd+C`) | copy the marked text; with nothing marked, everything the terminal shows |
| `Ctrl+C` while text is marked | copy it (otherwise it goes to the program, as always) |
| drag with the mouse | mark text in the terminal in focus |
| `Ctrl`+click (macOS `Cmd`+click) on a link | open it in the browser: `http`/`https` only, whole also where the terminal wrapped it |
| `Shift+PageUp` / `Shift+PageDown` | scroll the terminal back and forth (typing returns to the end) |
| mouse wheel in a terminal | scrolls back; a program that asks for the mouse (Claude Code's fullscreen view, vim, less) gets it instead, and one on the alternate screen without the mouse gets arrow keys, as in xterm |
| `Ctrl` with `+` `-` `0` | text size |
| on a worktree without a terminal | `Enter` shell there, `a` agent there, `x` off the board |

## Build and run

Needs Rust (https://rustup.rs). On Linux also `libxkbcommon-dev libwayland-dev`.

    cargo run --release -p remora
    cargo run --release -p remora -- --scenario scenarios/five-agents.scn

After the first build, remora updates itself from this checkout (see Updating).

The web view needs one more build step:

    rustup target add wasm32-unknown-unknown
    cargo install wasm-bindgen-cli --version 0.2.130 --locked
    cargo xtask web

## A conversation that runs outside remora

Claude Code can keep a conversation running after its terminal closes (in a background
process of its own). When remora starts again and finds a saved conversation already
running like that, it does not start it a second time: two processes on one
conversation would both write to it. The folder gets a shell instead, and its title says
`agent runs outside remora, pid N`. Its light stays grey, because remora gets no word
from that process. To take it back into remora, stop that process, then
`remora ctl new --resume ID` in the folder (`scenarios/outside.scn`). The note goes once
the process ends, and the next start looks again.

## From outside

    remora ctl list                    # number, state, title, folder
    remora ctl new --agent             # Claude Code in the folder you are in
    remora ctl new --resume ID         # Claude Code picking up conversation ID
    remora ctl new --cwd ../other -- npm test
    remora ctl worktree feat/search --prompt "add a search box"
                                       # a new worktree off the one you are in, with its agent
    remora ctl focus 3                 # zoom the window into terminal 3
    remora ctl next                    # ... into the next one that waits for you
    remora ctl close 3
    remora ctl link                    # the browser link

`remora ctl` talks to the remora of its state folder, through the local listener. The
key for it is in a file only you can read (`instance.json` in remora's state folder).
`remora serve` runs terminals without a window, for the browser view and `ctl` alone.
Started with nothing to run, it waits for `ctl` or the browser view. Once a terminal has
run, it ends when the last terminal is closed, or once every program in it has ended while
no browser view is open; with a view open, ended terminals stay there to be read.

The state folder is `remora-terminals` in the system's place for app state
(`%LOCALAPPDATA%`, `~/Library/Application Support`, `$XDG_STATE_HOME` or
`~/.local/state`); `REMORA_STATE_DIR` picks another. One remora runs per state folder: a
second one stops with a message and writes nothing. To run two side by side, give the
second its own `REMORA_STATE_DIR`. The listener uses port 47391, or any free port when
that is taken; a `--port` that is taken is an error. A scenario run keeps nothing and
leaves the state folder and `remora ctl` to the real remora.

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
- `cost.rs`: what an agent's conversation cost so far, from its transcript and list prices.
- `git.rs`: worktrees and branches read from git's files, and the pull request of a branch
  from `gh`.
- `control.rs`: what the user can do, as commands. Keys, tests and image scripts all go
  through it.
- `board.rs`: what window and browser share about sessions: states, commands, what a tile
  needs to be drawn.
- `ui.rs`: overview and focus, and what each command does to them. Both are the same card
  at different sizes. Compiled for the window and for the browser.
- `app.rs`: the native window and its keys. `web.rs`: the browser build of the renderer.
- `server.rs`: the local listener: the browser view's files and WebSocket, and the `ctl`
  endpoint. Both can act on terminals, so every request needs the key, and the Host (and
  for the browser the Origin) header must name the listener.

## Known gaps

- Symbols outside the two bundled fonts come from system fonts on the desktop and are
  missing in the browser. Bold and italic are drawn as regular.
- The browser view cannot resize terminals, its history starts when it connects, and tiny
  tiles are harder to read there than in the window.
- No mouse reporting. Marking and copying work on what the terminal shows right now.
- The keys with `Ctrl+Shift` are tested as commands and, in the browser view, as key
  presses; in the window itself nobody has pressed them yet. A new worktree was made
  for real, but its first prompt only reached a stand-in, not a real Claude Code.
- The pull request lookup was tried against one real draft pull request and a branch
  without one; checks and reviews only against recorded `gh` answers.
- Text typed by an input method does not reach a terminal in the browser view. Pasting
  there was tried with a made-up paste event, not with the real paste key.
- Restoring is tried with shells across a hard stop. Resuming a conversation is tested
  only up to the command remora starts, not with a real Claude Code.
- The hook path is tested with a stand-in program, not yet with a real Claude Code.
- If Claude Code dies without its SessionEnd hook, its terminal keeps the last agent state;
  after five minutes without a sign the tile says "quiet" and for how long.

## License

remora is under either of the [Apache License, Version 2.0](LICENSE-APACHE) or the
[MIT license](LICENSE-MIT), at your choice. Unless you say otherwise, anything you
contribute is under the same two licenses, with no other terms.
