# remora: everything besides the keys

The [README](../README.md) covers how to drive remora from the keyboard. This page covers
the rest: what remora remembers, how it updates, what the badges mean, and what you can
configure. The state folder named below is described at the end.

## Lights

| Light | Means |
|---|---|
| red | an agent waits for you: a question, a permission, a plan to approve, or a turn cut off by a restart (**interrupted**) |
| yellow | working |
| blue | finished, and you have not looked yet |
| grey | idle, or ended |
| hollow | a worktree with no terminal in it |

Claude Code started with `a`, `w` or `l` reports its state through hooks, so its light
says what the agent says. Any other terminal is judged by its output alone, which can
tell working from quiet and nothing more. If Claude Code dies without its SessionEnd
hook, its tile says `quiet` and for how long after five minutes without a sign.

A terminal whose program ends stays on the board with its last output and says **ended**,
until you close it with `x`; it comes back at the next start until then. One that ends in
front of you leaves at once if you typed into it in the 10 seconds before (`exit`,
`/exit`, Ctrl+D, Ctrl+C): you ended it. Otherwise something else ended it, and it stays.

![every light](shots/states.png)

## Your own numbers

`k` on the board, then a digit, gives the selected terminal that number, say `0` for the
agent that leads and `1` for the one that designs. From then on that digit on the board,
or `Ctrl+Shift` with it in a terminal, opens exactly that terminal, wherever its tile
stands. The number stands in a bright box at the start of the terminal's title, and a row
at the top lists your numbered terminals in order, each with its light and name, on the
board and in focus: the ones you chose stay in sight without looking for their tiles. A
click on one opens it. Where ten long names do not fit, the longest are cut first; in a
very narrow window the row shows the numbers and lights alone.

![terminals with numbers](shots/numbers.png)

- The same number again takes it back. A number another terminal has moves to this one,
  and the bottom line says from which. `Esc` or any other key gives none; nothing else
  happens with that key. A tile without a terminal takes no number.
- Until you give the first number, `1`-`9` count the worktrees on the board, as the
  headings show. From then on only your numbers count (a digit nobody has opens nothing,
  and the line says so) and the headings show none; taking the last one back brings the
  counted ones back.
- The number belongs to the terminal: it stays when tiles or worktrees move, and comes back
  after a restart and an update. Closing the terminal frees it. It does not follow a
  conversation moved to another terminal. A terminal remora does not start again (a
  program other than a shell or Claude Code, or one that has ended) loses its number at a
  restart, and the line says so when you give it.
- On Windows, `Ctrl+Shift+0` is by default the system's key for switching to the
  Japanese input method, and never reaches remora, in the window or a browser. `0` on the
  board works; or take that key away in Windows' settings (Typing, Advanced keyboard
  settings, Input language hot keys).

  ![a number in the title of a terminal in focus](shots/numbers-focus.png)

## After a restart

remora remembers which terminals run: the folder of each, and for Claude Code the
conversation. Started again with no program named (after closing the window, a crash or
a reboot) it opens a shell or Claude Code in each of those folders, and each agent picks
up its conversation (`claude --resume`). A shell in which you started Claude Code by hand
comes back as that agent too, without `remora hooks install`: remora finds the `claude`
running below the shell and reads its conversation from Claude Code's
`sessions/<pid>.json`.

An agent that was mid-turn when remora stopped comes back **interrupted**, in red: the
conversation is back, but the turn was cut off and does not go on by itself. It counts as
needing you until the agent starts a new turn. A turn shorter than a few seconds may not
have been written down yet, and then comes back as plain idle.

To make that rare, closing the window while agents are mid-turn asks first and names them
(`y` quits, any other key keeps it open); it does not ask about work in the background.
`remora ctl restart` refuses while agents are mid-turn or have work in the background
(subagents, commands, schedules such as a watch loop), and names them, each as what it
is. `--when-idle` waits until no agent has either, and names the ones it waits for;
`--yes` restarts anyway, which is also the way out when remora still counts work that
already ended (see auto update below). A line that is open at a restart (`a`, `w`, `l`,
find, parent) opens again with what you had typed.

Quitting ends what runs in remora's terminals. Once quitting is decided no terminal starts
any more, the list is saved, and the window goes. Then each program is told its terminal
closes and gets up to 7 seconds, all together, to save and end; what still runs then is
ended, with everything it started, servers left running in the background too. A remora
started again meanwhile waits for the one before. `remora serve` quits the same way on
Ctrl+C, and on SIGTERM or SIGHUP on macOS and Linux, unless that signal was ignored when
it started (as `nohup` does). It says in its terminal what it waits for; a second Ctrl+C
ends it at once and leaves the programs running. Asked to quit that way, or by closing
the window, a terminal whose program ended in the 5 seconds before still counts as
running, and an agent that signed off in that time keeps its conversation, unless you
closed the terminal: at a shutdown or logout the agents are often told to end first, and
so they come back. So a shell left with `exit` just before may come back once; that is on
purpose. A terminal that ended and that you did not close is still on the board, and it
comes back at the next start however long ago it ended, with the conversation its agent
ended with. So when every program has ended and `serve` ends by itself, nothing is lost.
When its console window is closed on Windows, Windows ends remora within about 5 seconds,
so the programs get 3. Logging off or shutting down Windows does not reach remora: Windows
ends the programs, and the list comes back as remora last wrote it down while running.

Once a restart is under way, no terminal starts until the next remora is there: a
terminal, agent or worktree asked for in the window, a browser view or `remora ctl` is
refused with "remora is restarting: try again in a moment", so a script can try again.
Every shell and agent remora said it started is back after the restart. A terminal
started with a command (`remora ctl new -- PROGRAM`, or the program of
`remora serve -- PROGRAM`) is ended and not run again. A restart that waits
(`--when-idle`, or for git to remove a worktree) refuses nothing until it goes. A
worktree asked for before the restart gets its terminal first, with the prompt given with
it: the restart waits while git makes it, at most 2 minutes, and the header says for which
and how long. One git takes longer for may be there afterwards without its terminal.
At a restart each program is told its terminal closes, as closing a terminal window
does, and gets up to 7 seconds, all of them together, to save and end. What still runs
then is ended, with what it started; the next remora starts the shells and agents again.
A program that does not end in time is ended with everything it started, servers it
left running in the background too; one that ends in time leaves those running.

A resumed conversation is told: a note in its context says that remora was restarted, that
background work may have stopped, and that other sessions are to be addressed by name,
since process ids and message sockets are new. The note starts no turn; the agent reads it
with your next prompt.

Not brought back: what was running inside a shell, and scrollback. A terminal you closed
is forgotten, and so is one you ended yourself by typing into it. A folder that no longer
exists is skipped, and a program named on the command line is not remembered. `--fresh`
starts with nothing running and leaves the remembered list alone. A restart or an update
of such a run brings back its own terminals, not the remembered list, and the run goes on
as a fresh one. A program named on the command line (`-- COMMAND`) is ended at a restart
and not run again; the other terminals of that run come back. If the terminals cannot be
written down for the restart, remora does not restart, and says why at the top.

remora opens on the board and starts nothing on its own. Only a program named on the
command line (`remora -- COMMAND`) starts by itself; then remora opens inside it and ends
when it ends. If Claude Code is not on the PATH, name it in `REMORA_CLAUDE`.

### A conversation that runs outside remora

Claude Code can keep a conversation running after its terminal closes. When remora finds
a saved conversation already running like that, it does not start it a second time (two
processes on one conversation would both write to it). The folder gets a shell whose
title says `agent runs outside remora, pid N`, with a grey light. To take it back, stop
that process, then run `remora ctl new --resume ID` in the folder.

## Updating

remora is built from source; there are no downloads. A build notes the commit, branch and
folder of its checkout (`remora --version`). Every ten minutes remora runs `git fetch`
there; when the branch has moved on, the board's header says so (`3 new commits for
remora: remora update`).

`remora update` (also `remora ctl update`, from any terminal, one inside remora too) pulls
and builds while everything keeps running. It never pulls over uncommitted changes and
only moves the branch forward. Then the header says `remora 4f2c9e1 is built: remora ctl
restart`.

`remora auto-update on` (`off` again) does all of that by itself and restarts once remora
is idle: no agent in a turn or with work in the background, no open line, and no key or
click for 30 seconds. The header counts down, and any key puts it off. While every turn
has ended but work still runs in the background, the header says so, for example
`remora 4f2c9e1 is built: waits for background work (2 terminals)`; a dev server or a
watch loop left running holds the update until it ends, or until `remora ctl restart
--yes`. remora learns about background work when a turn ends; a turn stopped with Esc
tells it nothing, so until that agent's next turn ends it may wait for work already done,
or miss work just started. A checkout on another branch or with uncommitted changes
pauses it, and the header says why. It never switches a branch.

## Worktrees on the board

- **Which worktrees show:** the one remora started in, the repository's main worktree,
  those made with `w`, those a remora terminal worked in, and those you brought in with
  find. Others are only counted in the header (`297 other worktrees: / to find`).
  `--all-worktrees` shows every one.
- **The large tile:** the first terminal of a worktree is drawn large, those started
  after it small beside it, so each piece of work has one tile to find. On a small tile
  the title wins over the state's words; its light and border still say the state. Up
  and down go to the tile over or under the selected one. `Shift+Left/Right` on the
  board moves the selected terminal within its worktree, so you pick which one is
  large; the order is kept for the next start.

  ![many worktrees, each with one large tile](shots/parallel.png)
- **What a tile shows:** its terminal in miniature. Where that would be too small to read,
  it shows the terminal's last lines instead, at the size of its title and wrapped to the
  tile, so you can read what an agent answered or asks without opening it. An agent's
  input box is left out while nothing is typed in it. A program that lays out the whole
  screen (an editor, a monitor) stays a miniature, and so does a tile with no room for a
  sentence. A tile too small even for a miniature one can make out shows only its light
  and title. Opened, a terminal always looks as its program drew it.

  ![tiles that show the last lines](shots/previews.png)
- **Nesting:** a worktree made off another stands under it, and its heading names it
  (`beta › gamma`). remora learns this from `w`, from an agent's `git worktree add`, from
  folders inside folders, or from names (`shop-auth-tests` under `shop-auth`). `p` on the
  board overrides it: pick the worktree it should stand under, or "No parent" to put it
  at the top level as a band of its own. That choice is kept; "Automatic" in the same
  list undoes it and lets remora decide again.

  ![nested worktrees](shots/nesting.png)
- **Order:** worktrees stand in the order they came, and remora never reorders them on
  its own. `Shift+Up/Down` on the board moves the selected worktree's band one place up
  or down. At the top level the worktrees under it go with it; one under a parent moves
  only among the worktrees of that parent. The selection stays on its tile. A worktree
  with no terminal moves too. The order is kept for the next start; a new worktree comes
  in at the end, or after the worktree it came from. The colour strips follow the order,
  so a worktree's colour can change when it moves.
- **Making:** `w` runs `git worktree add`. Once git has ended, what it left running
  (a hook that starts a watcher) does not hold remora up: git's own outcome counts. When
  git has not finished after 10 minutes remora stops it and says so on the tile: the
  folder and the branch may be there in part, and what git started may still be at work.
  A worktree git still lists as `locked initializing` can be removed, once nothing runs
  in it any more, with `git worktree remove -f -f PATH`; remora does not run that.
- **Leaving:** closing the last terminal of a worktree takes the worktree off the board
  (it stays on disk; find brings it back), unless it holds work that is nowhere else; then
  it stays as a hollow tile that says `3 uncommitted` or `2 unpushed`. remora never
  removes a worktree on its own.

  ![a worktree that keeps its tile](shots/leaving.png)
- **Removing:** `Shift+D` on the board opens a plan for the selected worktree, read on the
  spot: the folder that goes (as git names it, not a link you reached it by), its branch
  (it stays, with all its commits; remora deletes no branch), the last commit, commits on
  no remote, an open pull request (it stays too), and what goes that git does not have:
  ignored files by name first (`.env`), then ignored folders with their size, and links
  (what a link points to stays; on Windows git can stop at a link and leave the rest).
  Sizes say what the folder holds, not what removing frees: on macOS and Linux they count
  blocks on disk, on Windows file sizes. They are read only while the plan is open; until
  then a folder says `reading…`, and `at least` when part of it could not be opened.
  Every name is listed; a plan longer than the window scrolls with `Up`/`Down`, `Page
  Up`/`Page Down` and the wheel, and says how many lines are above and below.

  It cannot go while it is the main worktree or the folder remora started in; while a
  terminal of remora's works in it, or Claude Code runs in it anywhere on this computer
  (read from the file Claude Code keeps for each session); while it has changed or
  untracked files, files git is told not to look at (`skip-worktree`, `assume-unchanged`),
  commits on no branch, remote branch or tag, a checked-out submodule, a rebase, merge,
  cherry-pick or bisect under way, another worktree inside, or a repository of its own
  inside an ignored folder; while it is locked; and whenever git fails, warns, does not
  answer, or a folder cannot be opened. A terminal that started elsewhere and only `cd`-ed
  into the folder is not seen: remora knows where a terminal started and where its agent
  says it works. Nor is one whose folder was moved or renamed while it ran in it (macOS,
  Linux): remora still has the old name, which is no longer there.

  The word works once all it holds is read. Typing `remove` and `Enter` reads everything
  again first; if anything differs, you get the new plan instead and nothing is removed.
  Then `git worktree remove` runs, without `--force`; no terminal can start there
  meanwhile, and a restart waits for it (the header says what for and how long; quitting
  is not held up, and git then finishes on its own). If git refuses before it begins,
  remora says why and that nothing was removed. If the folder is
  gone but git still lists it, remora says so (`git worktree prune` tidies that up). If
  git stops halfway (on Windows a file held open can do that), remora names the folder that
  is left and deletes none of it. With `remora ctl remove-worktree`, `--confirm remove`
  stands for the word: a script can give it as well as a person can, so give it only when
  you mean it.

  ![the plan to remove a worktree](shots/removing.png)

- **Worktrees that could go:** `Shift+W` on the board lists every worktree of the
  repositories on the board, also those remora does not show (made by another tool, or
  inside the checkout, such as `.claude/worktrees`). Each row: name, branch, the folder it
  lives under as it is (remora does not guess which tool made it), how long nothing
  happened in it, its pull request, and its size once read. Nothing happened means: no
  commit, no changed file git has written to, and no Claude Code conversation written
  there (from Claude Code's own folder of conversations); a refreshed git index does not
  count. One could go after 14 such days with no open pull request; those come first,
  largest first. The others say the first reason against them: the main worktree, a
  terminal or Claude Code in it, an open pull request, changed or new files, commits on
  no branch, recent activity. Pull requests are asked of `gh` only for a repository with
  a remote that may be on GitHub (github.com, a GitHub Enterprise host gh knows, or an
  ssh alias); elsewhere there are none to ask for. When `gh` cannot answer there (not
  installed, not signed in, offline, more than 30 s), whether one is open cannot be told:
  that stops every row of the repository, and the line at the top says why.

  `Up`/`Down` choose, `Shift+Tab` narrows the list to one folder at a time, `Enter` opens
  the plan above for the one chosen; after the plan the list is back. Removing stays one
  at a time, with every check of the plan: the list only says what could go. Git is asked
  about four worktrees at a time and `gh` once per repository, on a worker, so the board
  does not wait; sizes are read one folder at a time, and only while the list is open.
  There is no notice, light or message about them. `remora ctl worktrees` prints the same
  list, each with its path as you would give it to `remora ctl remove-worktree`.

  ![the list of worktrees that could go](shots/could-go.png)
- **Colour strip:** a thin strip (light mint, dark violet, light pink, in turn) marks
  each worktree's heading and its terminals, so a terminal in focus shows where it is
  from. No state uses these hues.

## Pull requests

The pull request belongs to the worktree and stands once in its heading:
`#24 checks pass · approved`, `#31 checks fail`, `#27 draft checks run`, `#7 merged`,
`#34 checks pass · conflict`. A failing check is orange, not red: red is reserved for an
agent that waits for you. remora asks `gh` about every 90 seconds per worktree with a live
terminal, and at once after an agent runs `git push` or `gh pr`. Without `gh` or a
sign-in the heading simply says nothing.

A team can tell remora more in `.remora/pr.json` of its repository (each key optional):

    {"thread_line": "Review thread: ", "ready_label": "ready-for-merge",
     "done_comment": "## Tried on test",
     "deploys": [{"stage": "test", "workflow": "deploy-test.yaml"},
                 {"stage": "live", "workflow": "release-live.yaml"}]}

- `thread_line`: the line of the PR body that holds the review thread's link; `t` opens it,
  and is offered only where the selected tile has one. Until the team's review is done
  the badge says `in review`: a review was opened, nothing about how it goes.
- `ready_label`: the label that means the team's review is done (`reviewed`,
  `merge: click`, `auto-merge`).
- `done_comment`: a comment starting with it means the merged change was tried
  (`tested` / `not tested`).
- `deploys`: stages in order, each with the GitHub Actions workflow that deploys the
  commit it runs on. A merged PR then says `merged · not deployed`, `on test`, ...
  `on live`.

remora only reads these, with `gh`, and writes nothing.

![deploy stages](shots/deploys.png)

## Launchers (`l`)

remora ships no launchers. They come from two files, read again when they change:

- yours, `launchers.json` in the state folder, offered everywhere (marked `mine`);
- a repository's, `.remora/launchers.json` in its worktree, offered when a terminal of
  that worktree is selected (marked `repo`). Its prompt is someone else's words, so it is
  at most 400 characters and always shown whole before `Enter`.

```json
[
  {"label": "Help", "match": "https://chat.example.com/archives/",
   "prompt": "/thread-helper {url} {text}"},
  {"label": "Steward", "match": "https://github.com/acme/shop/pull/{n}",
   "prompt": "/steward {n}", "model": "opus"}
]
```

- `match`: the start of the link, with holes like `{n}` (letters, digits, `.`, `_`, `-`).
- `prompt`: the first prompt; may use `{url}`, `{text}` (words after the link) and holes.
- `model`: `opus`, `sonnet`, `haiku`, `fable` or `default` (also when left out): no `--model`,
  so Claude Code picks. The list shows what that is in the worktree, as Claude Code would
  find it: `ANTHROPIC_MODEL`, then `model` in the worktree's `.claude/settings.local.json`
  and `.claude/settings.json`, then in `~/.claude/settings.json`; with none of them the
  model of your newest conversation, as `default (last: …)`, since your plan or account
  can change it. remora only reads these files.

## Costs and load

- `remora costs on` (`off` again) shows an estimate of each agent's conversation cost on
  its tile (`working · Bash · ~$3.18`) and the sum on its worktree, priced from Claude
  Code's transcripts at list prices. It is not your bill. Off, no transcript is read.

  ![costs](shots/costs.png)
- The end of the board's bottom line has a small load chart: remora's own CPU for the
  last half minute, then `cpu 8% · 412M · 12ms` (CPU, memory, 95th percentile of output
  waiting for a frame; yellow past 100 ms). `m` hides or shows it. A tile whose processes
  used more than one core for half a minute says `busy cpu 180%`.

  ![the load chart and a busy tile](shots/load.png)
- Once a minute remora appends a line to `remora.log` in the state folder (memory, CPU,
  terminals, child processes, frame times), keeping the newest week.

## A team's own tools

A program you name in `team-programs.json` in the state folder can tell remora things it
cannot know: a single sign-on about to end, a feature switch that changed. See
[team-programs.md](team-programs.md). Nothing from it turns a tile red.

![team program notes](shots/team.png)

A switch you pin to a worktree stays on its heading for as long as it is pinned: its name
and a mark per stage (`●` on, `◐` some, `○` off, `–` missing, `?` unknown), `+2` for
what does not fit. In focus, a band over the terminal names every stage. The alerts of a
service can be pinned the same way: `▲` where one fires, `○` where all is quiet.

![pinned switches on the board](shots/pins.png)
![pinned switches in focus](shots/pins-focus.png)

A team program can also say whose turn it is in a pull request's review, on its badge:
`in review` (the reviewer's), `review: points open` (the agent's), `review asks you` (a
question waits for you, in the colour of news until you look), or `review ?` when it could
not read the thread. remora itself never reads the chat; the program does, with its own
sign-in.

## When remora is not in front

The window and browser tab are named after who waits: `2 need you · remora`. The
browser tab also names the selected terminal (or worktree, when it has none), after a
short count: `(2) fix the build · remora`, or `fix the build · remora` when nobody
waits. The count comes first so that a narrow tab still says it.

When one more terminal starts waiting while the window is not in front, it asks for
attention the way the system does (a flashing taskbar entry, a bouncing dock icon), once
per new wait.

## Agent hooks

Claude Code runs `remora hook` on its hook events. It passes the event name, tool name and
folder (never prompts, tool input or transcripts) to the remora it runs in. Anywhere else
it does nothing. The hooks only report, except for the note after a restart (see
[After a restart](#after-a-restart)); remora never answers a prompt for you.

- Agents started with `a`, `w` or `l` need no setup: the hooks are passed with
  `claude --settings` for that run.
- `remora hooks install` adds the same hooks to `~/.claude/settings.json`, so `claude`
  typed by hand in a remora terminal reports too. It changes only its own entries and
  keeps a backup; `remora hooks uninstall` removes them, `remora hooks show` prints them.

## From the command line

    remora ctl list                    # number, state, title, folder
    remora ctl new --agent             # Claude Code in the folder you are in
    remora ctl new --agent --prompt "plan the search" --model opus
                                       # ... with a first message and a model;
                                       # no --model: the folder's default
    remora ctl new --resume ID         # Claude Code picking up conversation ID
    remora ctl new --cwd ../other -- npm test
    remora ctl worktree feat/search --prompt "add a search box" --model sonnet
    remora ctl worktrees               # the worktrees that could go; --sizes adds
                                       # what each holds (slow), --under FOLDER one
                                       # folder, --json for scripts
    remora ctl remove-worktree ../shop-wt/feat-search
                                       # the plan and its id; changes nothing
    remora ctl remove-worktree --confirm remove --plan ID -- ../shop-wt/feat-search
                                       # removes it, if that is still the plan
    remora ctl focus 3                 # zoom the window into terminal 3
    remora ctl next                    # ... into the next one that waits for you
    remora ctl close 3
    remora ctl link                    # the browser view's link
    remora ctl restart [--when-idle | --yes]

`remora ctl` never types into a terminal. `remora serve` runs terminals without a window,
for the browser view and `ctl` alone.

### For scripts

`remora ctl list --json` is meant for scripts: a status bar, a desk display, a check before
you shut down. Keys are only ever added, so a script should ignore the ones it does not
know. Each entry of `sessions` is a terminal, or a worktree on the board without one
(`"state": "dormant"`):

- `state`: `needs-you`, `working`, `unseen`, `idle`, `ended` or `dormant`.
- `background`: whether an agent's last turn ended with work still running (subagents,
  commands, schedules). Missing without an agent and during a turn, when remora does not
  know.
- `group`: the worktree it belongs to. `key` is its folder, `name` and `branch` as the
  heading shows them, `depth` how deep it stands under other worktrees and `parent` the
  `key` of the one directly above it (`null` at the top). `repo` is the repository's name,
  the same for all its worktrees: the folder of its main worktree, or of the repository
  itself when it is bare (`null` outside a repository).
- `pr`: the pull request of its branch. `null` means remora knows of none, which is not
  the same as none: it asks only for worktrees that have a terminal, needs a signed-in
  `gh`, and the first answer takes a moment. `number`; `state` (`open`, `draft`,
  `merged`, `closed`); `checks` (`passing`, `failing`, `pending`, `none`) with `counts` of
  the checks behind that word (`passed`, skipped ones too, `failed`, cancelled ones too,
  and `pending`); `review` (`approved`, `changes`, `none`); `auto_merge` as true or false.
  When remora knows them: `conflict` (not while GitHub still works it out), `ready` (only
  when `.remora/pr.json` names a `ready_label`), `repo`, `url`, `base` (the branch it is to be merged into; when that is
  another pull request's branch, it stands on that one), `thread`, `merged_at`, `tested`,
  `turn` (whose turn a team program says it is in the review: `waiting`, `points`, `asks`,
  `done`, `unknown`) and `comments`. A key that is missing means remora does not know,
  never zero or false. `comments` is only there when the repository's `.remora/pr.json`
  names a `done_comment`, because only then does remora read the comments at all.
- `badge` is the same in words for people, with a word more here and there; do not take
  it apart.
- `link` opens the browser view and holds its key: whoever has it can type into your
  terminals. It must never leave the machine. `title` and `note` can carry text from a
  conversation, and `cwd` and `group.key` are paths on your disk. Take the fields you need
  for anything a script sends off the machine, never the whole list.

One such script comes with remora: [`contrib/rahmen`](../contrib/rahmen/README.md) shows
the board on an e-paper panel on your desk. It is a program of its own that you start
yourself; remora sends nothing anywhere.

## The browser view

The same board and terminals in a browser, served on 127.0.0.1 only. `Ctrl+Shift+O` in
the window opens it on the selected terminal; `remora ctl link` prints the link. Every
request needs the key, and the Host and Origin headers must name the listener. Building
it needs one more step:

    rustup target add wasm32-unknown-unknown
    cargo install wasm-bindgen-cli --version 0.2.130 --locked
    cargo xtask web

When the connection breaks (the machine slept, its network changed, remora restarted)
the view says so and tries again by itself, and the board comes back. Until then nothing
of the board shows, and keys are not sent: they are dropped, not kept for later. A
connection that has said nothing for 20 s counts as broken. If remora answers but no
longer takes the view (after a restart, which makes a new key, or from outside a wrong
login or address) the view stops and says so; open a new link. Right after remora
started again keys are dropped until you stop typing for a second, or click: the board
is another one now. A view whose page is older than the remora it reaches reloads
itself once. A link with `s=` opens that terminal once: the number leaves the address,
as after a restart it may name another terminal.

From another machine, through Tailscale or another HTTPS proxy on this one, see
[remora on a machine of its own](box.md).

Dictation needs one key more there. A canvas takes no dictation, so `Ctrl+;` hands the
keys to a text field hidden under the terminal's cursor; the bottom line says dictation is
on. Then start your system's dictation (`Win+H` on Windows, `Fn Fn` on macOS) and speak.
The words show underlined at the cursor while you talk and are typed in as keys, line
breaks as spaces, with no `Enter`: into the terminal in focus, or into an open line. `Esc`
or `Ctrl+;` again stops. Any other key that isn't text (`Enter`, an arrow, `Backspace`, a
`Ctrl` or `Alt` chord) stops it and then goes to the terminal as usual, so `Enter` sends
what you said. `Cmd` and `Win` chords stay the system's. A click elsewhere, or another tab,
stops it too. On the board, with no line open, `Ctrl+;` only says where dictation goes.
Tried in Chrome and Edge on Windows; not yet in Safari or Firefox.

## State folder

`remora-terminals` in the system's place for app state (`%LOCALAPPDATA%`,
`~/Library/Application Support`, `$XDG_STATE_HOME` or `~/.local/state`);
`REMORA_STATE_DIR` picks another. One remora runs per state folder; to run two, give the
second its own. It holds `settings.json`, `launchers.json`, `team-programs.json`,
`remora.log`, the remembered terminals and the key for `ctl` (`instance.json`, readable
only by you). With an outside address it holds `outside.json` and the kept key
(`web-key`, readable only by you too; see [remora on a machine of its own](box.md)).
The listener uses port 47391, or any free port when that is taken.
