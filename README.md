# remora

A GPU-drawn home for coding-agent terminals. You run many agents at once; remora shows at
a glance which one needs you, and gets you there with one key.

![the board](docs/shots/board.png)

Every terminal is a tile with a light: **red** an agent waits for you (a question, a
permission), **yellow** working, **blue** finished and not looked at yet, **grey** idle or
ended. Tiles are grouped by git worktree; a worktree's heading carries its number, branch
and pull request. The first terminal of a worktree is its large tile, the ones started
beside it stand small next to it: one tile to find per piece of work.

The pictures here come from [`scenarios/tour.scn`](scenarios/tour.scn), a made-up setup:
a "shop" repository with work in four worktrees.

## Run it

Needs Rust (https://rustup.rs); on Linux also `libxkbcommon-dev libwayland-dev`.

    cargo run --release -p remora

remora opens on the board and starts nothing by itself. On an empty board the bottom line
says how to begin: `w` new worktree with an agent, `a` agent here, `n` shell here. After a
restart it brings back the terminals that ran, each agent with its conversation.

To try it without real agents: `cargo run --release -p remora -- --scenario scenarios/tour.scn`.

## The one rule

**Every action has one letter.** On the board you press the letter. Inside a terminal,
where letters belong to the program, you press the same letter with `Ctrl+Shift`.

`f` finds on the board, `Ctrl+Shift+F` finds from inside a terminal. `j` jumps to the next
terminal that waits, `Ctrl+Shift+J` does the same from inside one.

You do not need to remember them: **the bottom line always names the keys that work right
there**, and `?` on the board lists them all.

![every key, after ?](docs/shots/keys.png)

## Getting to the terminal that needs you

| On the board | In a terminal | Does |
|---|---|---|
| `j` or `Tab` | `Ctrl+Shift+J` | open the next terminal that waits for you (or, if none waits, the next with unseen work) |
| `Enter`, `Space` or `h` | | open the selected terminal |
| | `Ctrl+Tab` or `Ctrl+Shift+H` | back to the board |
| arrows | | move the selection |
| `Shift+Left/Right` | | move the terminal within its worktree; the first is the large tile |
| `Shift+Up/Down` | | move the worktree up or down the board, with what stands under it |
| `k`, then `0`-`9` | | give the selected terminal that number (the same number again takes it back) |
| `0`-`9` or a click in the row at the top | `Ctrl+Shift+0`-`9` | open the terminal you gave that number |
| `1`-`9` | `Ctrl+Shift+1`-`9` | until you give a number: go to that worktree's most pressing terminal; press again for its next one |
| | `Ctrl+Shift+Left/Right` | the previous / next terminal, across worktrees, round and round |
| | `Ctrl+Shift+Up/Down` | the previous / next worktree |
| `b` | `Ctrl+Shift+B` | back to the terminal you were in before |
| `f` or `/` | `Ctrl+Shift+F` | find a terminal or worktree by a few letters |

The daily loop is `j`, answer the agent, `Ctrl+Shift+J`, answer the next, and so on. The
bottom line counts how many still wait (`next waiting · 2`).

Inside a terminal, the strip along the top keeps every other terminal's light in sight,
grouped by worktree. A lighter band marks your worktree, a line under a light the
terminal you are in.

![a terminal in focus](docs/shots/focus.png)

Find takes a few letters of a worktree, branch or title. `Up`/`Down` pick, `Enter` goes
there. It also finds worktrees that are not on the board, and `Enter` brings one on.

![find](docs/shots/find.png)

## Side by side: `s`

`s` (in a terminal `Ctrl+Shift+S`) shows up to three terminals of the selected worktree
next to each other, say the agent, its tests and a shell. Each gets its column's width.
`s` again goes back to one.

The keys go to the column with the bright line under its title. `Ctrl+Shift+Left/Right`
(or a click) move them to the next column, and past the last column on to the next
worktree, still side by side.

![side by side](docs/shots/beside.png)

## Split window: `d`, `g`, `z`

On a wide screen, `d` (in a terminal `Ctrl+Shift+D`) splits the window: one more view
opens to the right, on the board. Up to three views, each at least about 70 columns wide.
Each view is a whole remora: its own board, terminal or side-by-side, with the same keys.

| On the board | In a terminal | Does |
|---|---|---|
| `d` | `Ctrl+Shift+D` | one more view, to the right |
| `g` | `Ctrl+Shift+G` | **move the keys to the next view** (round and round); a click on a view does it too |
| `z` | `Ctrl+Shift+Z` | close the other views |

Only one view takes the keys: it has a bright line along its top. The others are dimmed,
and their bottom line names only `Ctrl+Shift+G`. All other keys (arrows, `Ctrl+Shift`
arrows, `j`, numbers) act inside the view that has the keys.

A terminal is open in one view at most. Going to one that another view already shows
(with `j`, a number, find, `b` or an arrow) moves the keys to that view instead.

Here the left view holds an agent, the right view the board, and the right one has the
keys:

![a split window](docs/shots/split.png)

The split is not saved. The browser view is always one view; open another tab for another.

## Starting work

| On the board | In a terminal | Does |
|---|---|---|
| `a` | `Ctrl+Shift+A` | Claude Code in the selected terminal's worktree; a line asks for its first prompt |
| `n` | `Ctrl+Shift+N` | a shell in the selected terminal's worktree |
| `w` | `Ctrl+Shift+W` | a new git worktree off the selected one, with an agent in it |
| `l` | `Ctrl+Shift+L` | an agent from a link (chat thread, pull request, ticket), by your launchers |

These open a line over the board. In any line (find and `p` too):

| Key | Does |
|---|---|
| `Enter` | go |
| `Esc` | cancel |
| `Tab` | (`a`, `w`) next model: `default`, `opus`, `sonnet`, `haiku`, `fable`. `default` shows what it means there: `default (opus)`, or `default (last: …)` when it was only seen in your newest conversation |
| `Shift+Tab` | (`w`) where the new worktree comes off: the selected worktree, the main one, or origin's default branch |
| `Up`/`Down` | (find, `l`, `p`) pick from the list |
| `Ctrl+V` (macOS `Cmd+V`) | paste |

**`a`**: anything typed becomes the agent's first prompt. Empty, it just starts.

![the agent line](docs/shots/agent.png)

**`w`**: type a branch name, then after a space what the agent should do:
`feat/search-stats count searches without results`. remora runs `git worktree add` (the
folder goes beside the repository, in `<repository>-wt/`) and starts Claude Code there
with that prompt. With no prompt it starts a shell. remora removes a worktree only when you
ask (`Shift+D`, below).
Its heading is there at once and says what git is doing and for how long, such as
`fetching origin ··· 23 s` (grey, `scenarios/making.scn`), until the terminal takes its
place. `remora ctl worktree` and the browser view put up the same heading; `ctl` still
waits for the terminal before it answers.

![the new-worktree line](docs/shots/worktree.png)

**`l`**: paste a link and add words if you like. The launchers that match stand below,
each with the prompt it would give; `Up`/`Down` pick one, and its full prompt shows before
`Enter`. remora ships no launchers; see [docs/guide.md](docs/guide.md#launchers-l) to
write some.

![the link line](docs/shots/link.png)

Agents started with `a`, `w` or `l` report their state to remora through Claude Code
hooks, for that run only. Nothing to set up.

## Closing and tidying

| On the board | In a terminal | Does |
|---|---|---|
| `x` | `Ctrl+Shift+X` | close the selected terminal; it asks, `y` says yes (an ended one closes at once) |
| `p` | | choose which worktree the selected one stands under: "No parent" puts it at the top level, "Automatic" undoes your choice |
| `Shift+D` | | remove the selected worktree from the disk: a plan first, then you type `remove` |
| `Shift+W` | | the worktrees that could go, of every repository on the board: `Enter` opens the plan for one |
| `m` | | hide or show the load chart at the end of the bottom line |

Closing the last terminal of a worktree also takes the worktree off the board (not off
the disk; find brings it back), unless it has uncommitted or unpushed work.

On a worktree with no terminal (a hollow light): `Enter` opens a shell there, `a` an
agent, `x` takes it off the board.

**`Shift+D`** shows what removing the worktree would do: its folder, that its branch stays
with every commit, the last commit, and what goes that git does not have: ignored files
such as `.env` by name, ignored folders such as `target/` with their size. A long plan
scrolls (`Up`/`Down`, `Page Up`/`Page Down`, the wheel) and says how many lines are out of
sight: every name is there to read. Anything that
would lose work (changed or untracked files, commits on no branch, a terminal or an agent in
it, a merge under way) is said in red, and then it cannot go. Type `remove` and `Enter`:
remora checks everything once more and asks git (`git worktree remove`, never `--force`).
The heading says `removing` with the time. Any other word, or `Esc`, keeps it.
`remora ctl remove-worktree PATH` prints the same plan; the browser view only shows where
to do it.

![the plan to remove a worktree](docs/shots/removing.png)

**`Shift+W`** lists every worktree of the repositories on the board, on the board or not:
its branch, the folder it lives under, how long nothing happened in it, its pull request
and its size. One could go when nothing happened for 14 days (no commit, no changed file,
no Claude Code conversation there) and no pull request is open; those come first, largest
first. The others say the first reason against them. `Shift+Tab` narrows the list to one
folder, such as the worktrees an agent tool made inside the checkout. `Enter` opens the plan
above for the one chosen: nothing goes without it and the word. `remora ctl worktrees` prints
the same list. remora never tells you about them on its own.

![the list of worktrees that could go](docs/shots/could-go.png)

## Pull requests and the browser

| On the board | In a terminal | Does |
|---|---|---|
| `r` | `Ctrl+Shift+R` | open the worktree's pull request in the browser |
| `t` | `Ctrl+Shift+T` | open its review thread, where its pull request links one (needs `.remora/pr.json`, see the guide); the badge says `in review` until the review is done |
| | `Ctrl+Shift+O` | open remora's browser view on the selected terminal |

The browser view is the same board and terminals in a browser tab, on 127.0.0.1 only, with
the same keys. A browser keeps `Ctrl+Tab`, `Ctrl+Shift+N`, `T`, `W` and `R` for itself, so
there use `Ctrl+Shift+H` for the board and the plain letters on the board for the others.
A canvas takes no dictation by itself, so in the browser view press `Ctrl+;` first, then
start your system's dictation: the words show underlined at the cursor as in the window.
`Esc` or `Ctrl+;` stops; any other key that isn't text (`Enter`, an arrow, a `Ctrl` chord)
stops and then goes to the terminal, so `Enter` still sends.

## Inside a terminal

Everything else goes to the program, as in any terminal.

| Key | Does |
|---|---|
| `Ctrl+Shift+C` (macOS `Cmd+C`) | copy the marked text; nothing marked: everything on screen |
| `Ctrl+C` with text marked | copy it (without a mark it goes to the program) |
| `Ctrl+Shift+V` (macOS `Cmd+V`) | paste; an image is passed on as `Ctrl+V`, which Claude Code reads as an image paste |
| mouse drag | mark text |
| `Ctrl`+click (macOS `Cmd`+click) | open a link |
| `Shift+PageUp` / `Shift+PageDown` | scroll back and forth; typing returns to the end |
| mouse wheel | scroll back, or to the program if it asks for the mouse |
| `Ctrl` with `+`, `-`, `0` | text size |
| `Alt` (macOS `Option`) with `Backspace`, `←`, `→` | delete or move by a word |
| your system's dictation (macOS `Fn Fn`, Windows `Win+H`) | speak a prompt: the words show underlined at the cursor while you talk, then are typed in; you press `Enter` |

Closing the window while agents are mid-turn asks first and names them: `y` quits, any
other key stays.

## More

- [docs/guide.md](docs/guide.md): what the lights and badges mean, restarts, updating,
  launchers, pull request settings, costs, `remora ctl`, the state folder.
- [docs/team-programs.md](docs/team-programs.md): letting a team's own tools add notes.
- [docs/development.md](docs/development.md): building, scenarios, rendering shots, how
  the code is laid out, known gaps.
- [docs/decisions.md](docs/decisions.md): decisions made so far and why.
- [CONTRIBUTING.md](CONTRIBUTING.md): how to contribute, also with AI tools.
- [SECURITY.md](SECURITY.md): reporting a security problem privately.

## License

remora is under either of the [Apache License, Version 2.0](LICENSE-APACHE) or the
[MIT license](LICENSE-MIT), at your choice. Unless you say otherwise, anything you
contribute is under the same two licenses, with no other terms.
