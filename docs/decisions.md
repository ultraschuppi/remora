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
11. **The hook command keeps only what the lights need** (event, tool name, folder; and,
    since 47, the folder of a worktree a command added). Prompts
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
    front of the user leaves at once only if they typed into it just before (decision
    113). Closing an ended one asks no question.
17. **"Next waiting" skips the session you are on**, so a question you cannot answer yet does
    not trap the key.
18. **The git branch is read from `.git/HEAD`**, not by running git: no process, no
    dependency, works in worktrees.
19. **Window and browser share `ui.rs` and `board.rs`.** `Ui::apply` decides what a command
    does to the view and returns what it asks of the sessions' owner (start, close). The
    window carries that out on the hub, the browser sends it over its socket. A feature
    built for one is there for the other.
20. **The browser view is its own viewer**, with its own selection and zoom. A session is
    "watched" while any viewer has it in focus.
21. **One WebSocket carries all sessions**: the list as JSON whenever it changes, and binary
    frames per session. Lights are computed by the host only.
22. **`remora ctl` uses the same listener**, with the key from a file only the user can read,
    and is refused when a request carries an Origin, so no web page can use it. It can
    list, start, close and steer the window. It cannot type into a terminal; keep it so.
23. **Ctrl+Shift+H also toggles overview and focus**, because browsers keep Ctrl+Tab.
    In the browser the modifier keys are read from the browser's own key events: winit
    reports a modifier change only after the key that came with it when input is synthetic.
24. **Worktrees are tiles, not a second list.** A worktree without a terminal is a dormant
    tile in the same grid; starting something there replaces the tile in place. Dormant
    tiles never count as "needs you" and `x` only hides them for this run. remora reads
    worktrees and branches from git's own files, so it needs no git program. When no
    terminal is left the app ends, dormant tiles or not, as before.
25. **Pull request state comes from `gh`, and is a badge, not a light.** The light answers
    "does an agent need me"; the badge says how the branch's pull request stands. A failing
    check is orange so that red keeps one meaning. When `gh` cannot answer, the badge is
    removed instead of showing something old. remora only ever runs `gh pr view` (read
    only), at most every 90 seconds per worktree. The old app's stewarding states are not
    rebuilt: remora shows what GitHub knows, nothing it would have to guess.
26. **Scripted sessions never trigger lookups.** Scenarios state worktrees and pull
    requests themselves (`worktree` and `%` lines), so images and tests need no network.
27. **Copy works without a mouse.** Dragging marks text; `Ctrl+Shift+C` copies it, and with
    nothing marked it copies everything the terminal shows. A mark is on cells of the
    visible screen, so any command that moves on (scrolling, zooming out, typing) drops it.
28. **The browser view keeps its own history and clipboard path.** It scrolls back through
    what arrived since it connected. Pasting uses the browser's paste event, so the paste
    key is left to the browser and never reaches the terminal as a key. Copying uses the
    browser's clipboard. `Ctrl+C` copies while text is marked, in window and browser.
29. **A silent "working" is called quiet, not ended.** remora cannot know that an agent
    died without its closing hook. After five minutes with neither a hook nor output the
    tile adds "quiet Nm" to what it says. The light stays as it is.
30. **Outside the window, the title carries the answer.** Window and browser tab are named
    after how many terminals wait. The window asks the system for attention once when one
    more starts waiting and the user is elsewhere; no sounds, no notification popups, which
    would need permissions and settings.
    The browser tab also names the selected session (#161): `(2) NAME · remora`. The
    count stays first and short, so a narrow tab still says who needs you; the name
    comes from terminal output, so control characters go and a long one is cut. The
    window keeps its title as it was; that was asked for the browser tab only.
31. **Terminals come back by being started again, not by being kept alive.** remora writes
    down the folder of each terminal and, for Claude Code, the conversation its hooks name;
    the next start opens them again, agents with `claude --resume`. This also survives a
    reboot, which a background process holding the terminals would not, and it needs no
    tmux. The price: what ran inside a plain shell is gone, and so is the scrollback.
32. **Only what the user closed is forgotten.** A terminal closed with `x` leaves the list
    at once. Any other change is written once it has lasted a few seconds, and nothing is
    written while remora closes: when the machine shuts down terminals die just before
    remora does, and that must not empty the list. Starting an agent again is starting a
    program, not typing into a terminal; remora still never sends keys on its own.
33. **The worktree is the unit of the overview, the terminal the thing inside it.** One
    person runs several terminals on one piece of work: an agent, a shell, a second agent
    for tests. So terminals stand under the heading of their worktree, and the heading
    carries what belongs to the work rather than to a terminal: branch, pull request, the
    most pressing light. A pull request is shown once per worktree, not on every tile.
    Worktrees keep the order in which they appeared; they are not re-sorted by urgency,
    because a thing that moves cannot be found by habit. `Tab` is what follows urgency.
34. **A worktree is under another only when remora knows it.** Either remora made it off
    that worktree (kept in `worktrees.json` in the state folder) or its folder lies inside
    the other. Branch names and history are not consulted: they would guess, and a wrong
    tree is worse than a flat list.
35. **remora makes worktrees, and never removes them.** `w` and `remora ctl worktree` run
    `git worktree add -b NAME` and put the folder at `<repository>-wt/<name>` beside the
    repository. This is the one place where remora runs git to change something. Removing
    a worktree can lose work, so that stays with the user.
    Narrowed by decision 103: remora removes one when the user asks, after a plan.
36. **A first prompt is an argument, not typed text.** The new agent is started as
    `claude "<prompt>"`. remora still never sends keys to a terminal on its own.
37. **Numbers mean worktrees; the same number again walks its terminals.** With one
    number per terminal nine are used up by two busy worktrees. A number goes to the
    terminal that presses most in that worktree, which is nearly always the one wanted;
    pressing it again goes on to the next. Beyond nine worktrees the find line takes over.
    `Ctrl+Shift` with arrows does the same by steps, from inside a terminal too, so that
    going from one terminal to its neighbour never needs the overview.
    Narrowed by decision 111: once the user gives a terminal a number, digits mean those
    numbers, and walking a worktree's terminals is left to counted numbers.
38. **While the line is open, every key is text.** Find and new worktree use one line
    drawn by the renderer; nothing typed there reaches a terminal or a shortcut.
39. **Pull requests are looked up only where a terminal lives.** A repository can have
    hundreds of worktrees, and every `gh` call spends the user's GitHub quota. A tile
    without a terminal shows no badge. The lookups run apart from the worktree watcher,
    so slow `gh` calls never hold up new tiles.
40. **Own state folder and port, one remora per folder.** An earlier tool with the same
    name used `remora` and port 4791; sharing its files would let each overwrite the
    other's `instance.json` and `sessions.json`. remora uses `remora-terminals` and port
    47391, and holds a lock on `lock` in the folder for as long as it runs (the system
    lets go after a crash too). Scenario runs take no lock and do not register, so a demo
    never takes `remora ctl` away from the real app.
41. **A cut-off turn comes back as "interrupted", and looking does not clear it.** The
    saved list notes whether a turn was open (`turn_open`). A restored agent with an open
    turn counts as needing the user until the agent reports a new turn. Looking at it is
    not enough: the work was not done, and a resumed conversation does not go on by
    itself. The mark is saved again, so a second restart before the user goes on keeps
    it. Keeping terminals alive across restarts (a separate process) is the real fix;
    see the follow-up ticket.
42. **`serve` ends when nothing runs and nobody looks.** An ended terminal stays on the
    board so its last output can be read, which kept `serve` running forever when nobody
    was watching. Now `serve` also ends once every terminal has ended (or is a tile
    without one) and no browser view is open. The window keeps the old rule: it is
    itself someone looking.
43. **Terminals do not outlive remora (#13 parked); quitting asks instead.** A keeper
    process holding the ptys would work on all three systems, but costs a frozen IPC
    protocol, a second thing to secure and ~1500 lines, and restore is still needed for
    reboots. tmux and the like are Unix-only. What hurt was losing a turn without
    warning, so: closing the window asks while agents are mid-turn, and `ctl restart`
    refuses, waits (`--when-idle`) or cuts off (`--yes`). An agent waiting for an answer
    is mid-turn too. A restart writes the saved list at once, starts the same program
    with the same arguments, and the new one waits up to 15 s for the old one to let go
    of the state folder. A run without a saved list (`--fresh`, `-- COMMAND`) hands its
    terminals over instead, and the next one goes on as a fresh run (decision 112).
44. **No downloads: remora updates from its own source checkout.** Until remora is
    public there are no CI builds or releases (the repository is private, and its CI
    minutes are a quota). A build notes its checkout (`build.rs`); remora fetches there
    every ten minutes (owner, after #42; first hourly) and counts new commits upstream. An update pulls fast-forward only and never
    over uncommitted changes, then runs `cargo build --release` and `cargo xtask web`; a
    browser view that cannot be built is said, not fatal. On Windows the running
    `remora.exe` is renamed aside first, since it cannot be overwritten. Only a real run
    can start an update: the hub learns the checkout from `watch_updates`, which
    scenarios and tests never call, so a test can never pull or build the checkout it
    was built from.
    There is no key for updating or restarting (the owner's call): the header names the
    command for the next step, and news is said once in the footer when it comes.
45. **The board shows remora's own worktrees, not every worktree of the repository**
    (changes 24). A repository used for a while has hundreds of worktrees from other
    tools; showing them all buried the user's own work on the first start. A worktree
    is remora's own when remora made it, a terminal of remora's worked in it (noted when
    the worktree watcher sees it), or the user brought it in through find. The list is
    `own-worktrees.json` in the state folder; worktrees in `worktrees.json` (made by
    remora before the list existed) count too. The start folder and its repository's
    main worktree are always shown. The rest are counted in the header and offered by
    find only once something is typed, never as tiles or lights. `x` on a dormant tile
    takes it off the list for good; the worktree is never touched. `--all-worktrees`
    gives the old behaviour; there `x` hides for the run, as before.
46. **remora starts on the board and starts nothing on its own** (#22). The shell it used
    to open on an empty start was the first thing a new user saw, and since it was saved
    it came back on every start. Now only a program named on the command line starts by
    itself; remora opens inside it and ends with it, as before. Otherwise remora opens on
    the overview, also after a restore, and the window stays until the user closes it,
    even with no terminal left. `serve` ends on its own only once a terminal has run;
    before that it waits for `ctl` or the browser view.
47. **Which worktree stands under which: what remora knows, then the name** (#26-#29,
    changes 34). The owner wants the tree to show how work came about. A worktree made
    off the main one now stands under it too. An agent that runs `git worktree add`
    makes the new worktree a child of its own: the hook reads the folder from the
    command and passes on only that folder, never the command (decision 11:
    tool input stays out); a folder it cannot read for sure (variable, `~`, a `cd` it
    cannot follow) gives no parent, never a guess from timing. Last comes a name rule,
    the owner's call: in the same folder, the longest other name followed by `-` that
    begins the name. Known parents win over folders, folders over names. Parents are
    saved on every change and forgotten when the worktree's folder is gone.
48. **The user's choice of parent beats every rule** (#30). `p` opens a picker:
    Automatic, No parent, or any group but the worktree and those under it. A choice,
    No parent included, wins over known parents, folders and names; Automatic deletes
    it. Kept in `parent-choices.json` apart from `worktrees.json`, so the rules keep
    learning underneath and Automatic gives back what they know now. A loop is refused
    in the hub too, not only left out of the list, because the browser can send any
    group.
49. **A Claude Code started by hand is found by its process, not guessed** (#31). Without
    hooks remora saw such an agent only in its output and never learned the
    conversation. Claude Code keeps `sessions/<pid>.json` (in `CLAUDE_CONFIG_DIR` or
    `~/.claude`) for each running session; remora reads only the file of a process
    below its own terminal, and only when the file names that same process, every
    five seconds and right before a restart. No guess from folders or times; the file
    is not documented, so when it changes this finds nothing and the shell comes back
    as a shell, as before. `sysinfo` (process part only) gives the process tree on all
    three systems.
50. **Links open on Ctrl+click (Cmd+click), only web links, never through a shell** (#39).
    A plain click and a drag stay what they were: focus and marking. The link is read
    from what the terminal shows, joined over rows the terminal wrapped (not over line
    breaks the program wrote: those may be a new line). Only `http`/`https` with a
    host, no user part, no whitespace or control character, at most 4096 bytes. The
    window hands it as one argument to `rundll32 url.dll,FileProtocolHandler`, `open`
    or `xdg-open`; the browser view calls `window.open(url, "_blank", "noopener")`.
    OSC 8 links (Claude Code's "PR #123" in its footer) open too. The terminal parser
    does not keep them, so remora notes them as they pass, and opens one only while its
    cells still hold the text it marked. A browser tab that connects later gets them
    after the screen snapshot: their cells drawn again between the OSC 8 marks, then the
    cursor and attributes put back (#143).
51. **The tree shows as families, the parent in the heading** (#41). A `└` for every depth
    could not tell a child from a grandchild, and families mixed on one line. Now each
    family with children keeps its lines and gets a band; roots without children still
    share lines. A heading under another reads `parent › name`; no indent, no lines
    between tiles, no sidebar (they break the grid or cost width). When room is short
    the parent gives way first, as the owner asked, but only down to six characters:
    below that the branch goes first, because `g… › delta` names nothing.
52. **Auto update is the owner's opt-in, and only ever moves forward on its own branch**
    (#42; earlier the owner wanted no update shortcut, and updates by hand stay the
    default). `remora auto-update on` writes `settings.json` in the state folder; the
    look (every ten minutes) reads it, so no restart is needed to switch. It pulls only on the
    branch the running remora was built from and only without uncommitted changes;
    anything else pauses it with the reason. After a build it asks for the same
    restart as `ctl restart --when-idle`, so no turn is cut off. A failed build stays a
    header line; nothing restarts.

53. **A pull request stays one badge per worktree; it grows by words, not by rows** (#46,
    from the old app's notes: its PR rows, 15 named problems and per-repo rules became a
    second dashboard). Added only `conflict` (`mergeable: CONFLICTING`; `UNKNOWN` says
    nothing) and a look right after a push or `gh pr` command, so a new pull request or a
    red check shows in seconds instead of up to 90. The hook passes on `pr_touched: true`
    only. Where room is short the badge's most pressing word beats the worktree's full
    name, parent and branch, since it says whether the work needs you. Left out on
    purpose: PRs without a terminal, stages, review threads, PR lights.

54. **Launchers are the user's file, not the repository's** (#47). The earlier
    app's helpers started skills from a pasted link; those skills and prompts belong to a
    team. remora only matches the link and types the prompt the user wrote into
    `launchers.json` in the state folder; scenarios and tests use made-up launchers.
    JSON, not TOML, because `serde_json` is already there. Left out for now: the
    earlier app's "Helpers" group (a helper stands in the worktree it was started in,
    like any agent), its `modes` (write two launchers), and reading a chat thread for a
    title.

55. **A repository can bring launchers too, and its prompts are shown whole** (#49;
    widens 54). A team wants the same launchers for its repository, so
    `.remora/launchers.json` in a worktree on the board counts as well, offered only
    while that worktree is selected and marked `repo`; the user's own are marked
    `mine` and come first. A repository's file is someone else's text that becomes an
    agent's first prompt, so the picked launcher's whole prompt stands under the list,
    wrapped, never clipped, before Enter starts it. The file is read, never written,
    and read again only when it changed. A file cannot say where it comes from:
    `repo` is set by remora.

56. **Side by side is a layout of the focus view, not a state of its own** (#53, from the
    old app's split panes: a multiplexer underneath, two kinds of state for one
    terminal, title bar buttons with careful click rules, and an overview that could
    not say which pane belonged where). `Ctrl+Shift+S` shows the selected terminal's
    worktree in columns, at most three, and nothing is saved: no panes, no hosts, the
    overview unchanged. Each shown terminal gets its column's grid, so programs
    reflow; leaving focus gives every terminal the whole window again. The terminal
    that takes the keys keeps the "N need you" notice, since columns must not hide
    which session needs you. The browser view does not size ptys, so there the columns
    are scaled.

57. **Idle means the user too, and a restart when idle warns first** (#55; corrects 52).
    Auto update restarted while the owner typed a prompt in remora's own line, and the
    prompt was lost. A restart when idle (auto update and `ctl restart --when-idle`)
    now also waits for no open line of remora's, in the window or any browser view, and
    30 s with no key or click; then the header counts down 10 s, and a key or click
    puts it off to the next calm. Typing into a terminal counts as a key. A forced
    restart (`--yes`) keeps the open line in `line.json` in the state folder, and the
    next remora opens it again, once. Scenarios can show the warning
    (`update restarting COMMIT`) but never ask for a restart, since a scenario can run
    in a live window.

58. **A team's review state comes from GitHub, never from the chat** (from the old app,
    which read the review channel with a borrowed chat token). The team's agent already
    mirrors the review onto the pull request: a link line in the body, a label on a
    reviewed head, a comment after a test. `.remora/pr.json` in the team's repository
    names those words, so remora holds no team's names and needs no chat sign-in. `t`
    opens the thread link; the badge gains `reviewed`, `merge: click`, `auto-merge`,
    `tested` and `not tested`. Comments are fetched only when `done_comment` is set.
    This is about what remora itself reads and signs in to. A team program may bring a
    review state (kind `review`, #146): it reads the thread with its own credentials and
    sends only a state and a link, as an `alert` does. remora still has no chat sign-in,
    makes no chat call and gets no chat text. `asks` is never red and not counted by `j`
    (decision 15); with the ready label only `asks` still shows, since the label is GitHub's.

59. **What an agent cost is an opt-in estimate** (#60). It does not answer "which
    session needs me?", lengthens the state label, and on a subscription the list price
    is not what the user pays; so it is off until `remora costs on`, and always written
    `~$`. Prices are the pricing page's, with one-hour cache writes at twice the input
    and Haiku 5.5's long-prompt price. A reply of a model with no price makes the whole
    cost unknown (`?`), never zero: a sum without it would pass for the whole. A new
    model needs a row in `cost.rs`.

60. **The keys live in one place: a line at the bottom of every screen** (the owner lost
    track of the old app's keys and asked for every relevant key in the bottom line).
    The board, a terminal in focus, side by side, an open line and a question each name
    the keys that work there and on the selection, and only those (no `1-9` with one
    worktree, no side by side alone in a worktree). A line too short for all drops whole
    keys, the least needed first, never a key cut in half; `?` on the board lists every
    key until the next key. In focus the terminals give up one row for it. Chords are
    written `ctrl+shift +` once, then their letters. The browser view leaves out the
    chords the browser keeps (`N`, `T`, `W`). News that stood in the focus strip moved
    there too, and the strip's "needs you" no longer repeats the key. Agreed next: one
    letter per action, the same on the board and with Ctrl+Shift in a terminal; then
    ordering and joining a worktree's terminals instead of the side-by-side toggle.

61. **A merged pull request says how far its deploy got, as a badge word** (#67; decision 53
    left stages out as rows). Only when `.remora/pr.json` names `deploys`, from GitHub
    Actions alone: the newest green run of each stage's workflow, and GitHub's compare of
    the merge with that run's commit. The furthest stage that has the merge wins (a
    hotfix straight to live); `not deployed` only once the first stage was read; a failed
    read or a 404 is `?` (a 404 is kept until the run's commit changes), never the last
    answer. A newer run is compared again, so a rollback takes the word back. The last
    stage turns the badge green and ends the questions for that merge. remora does not
    try to detect a workflow that deploys another ref than its own commit: the README
    says a stage's workflow must not.

62. **One letter per action: alone on the board, with Ctrl+Shift in a terminal** (the
    owner's choice over a leader key: one press, the letters already known). The shared
    letters live in one function, `keys::letter_cmd`, which both the board and the
    terminal chords use, and a test holds the bottom line to it. `h` board, `j` next
    waiting, `f` find, `b` back (was Ctrl+Shift+L), `l` agent from a link (was `L`),
    `s` side by side (on the board it opens the worktree so), `a` `n` `w` `t` as before.
    `hjkl` no longer move on the board; arrows do, and `Tab` and `/` stay as second ways.
    Only symbols are left out of the rule: `/`, `?` need Shift or AltGr on many layouts.
    `x` and `p` stay on the board, where the tile they act on is in sight. Ctrl+Shift+A
    now opens the agent's line as `a` does, instead of starting an agent at once, and
    `a`, `n`, `l` and `t` work from a terminal. A pending "close?" takes the next key
    whatever it is, as the line says. Ctrl+Shift+C and V stay copy and paste.

63. **Each test run keeps its files in its own folder**, `remora-test-<pid>` in the temp
    folder (`test_dir()`). With one fixed folder, two runs at once (agents in two
    checkouts, `cargo test` beside `cargo xtask ci`) removed each other's repositories,
    and git tests failed in turn. A run leaves about 1.5 MB behind, and every run has a
    new pid, so the first `test_dir()` call removes the run folders (and the old fixed
    `remora-test`) untouched for a day. Never sooner: a folder of a run still going
    must stay, and one test run is far shorter than a day.

64. **A new worktree can come off the main worktree or origin** (#65). `Shift+Tab` in
    the `w` line, one creation at a time; the selected worktree stays the default.
    Origin's default branch is fetched first and a failed fetch refuses with the reason,
    rather than cutting from a ref that may be old: the user asked for what origin has
    now; the ticket's author agreed.

65. **Team programs, protocol 1: a program the user names brings a team's data** (#66,
    contract in `docs/team-programs.md`, agreed with the ticket's author). No team's code
    in remora: one process per call, JSON in and out, a time limit per call, at most one
    call of each kind per program at a time, a failed answer is `?`. Logins in the header,
    built from labels and numbers only (a status output can hold a token); switches as
    words on the worktree heading, chosen by remora from cells (`changed_at` per stage),
    so the "most pressing first" rule lives in one place. The first word keeps room before
    the branch and the whole badge, as it is what needs the user; the title gives way in
    the middle. Metric lines wait for protocol 2. Pins live in the program, seen times in
    remora. `remora login` is the only way a login starts.

66. **Deep in a family, a heading names the family's root** (#71 item 4). A chain of
    worktrees agents made off each other reached depth 6 and was slow to scan. The owner
    kept decision 47 (the tree shows who made what) and chose not to cut the tree: the
    board has no indent (decision 51), so depth costs nothing there but the heading. Up
    to two levels under the top a heading names its direct parent; deeper, the root:
    `alpha › … › delta`, so a tile says whose family it is in. Find and the bar over a
    terminal read the same.

67. **A worktree leaves the board with its last terminal, unless it holds unfinished work**
    (#74). The owner closed hollow tiles of finished work by hand, eleven in a day. Now
    the worktree goes when its last terminal leaves the board (`x`), not when the process
    ends: an ended terminal keeps its last words (decision 42). One git check then, never
    a poll: `status --porcelain` and commits on no remote; unpushed counts only until the
    pull request is merged (squash merges), and not at all without a remote. Unfinished
    work keeps a hollow tile that says what, as one more word after the badge; `x` on it
    still takes it off. A failed check takes it off: it must not keep a tile for ever.
    The main worktree and where remora started keep theirs. The parent is dropped (the
    owner's call), and the reason is not kept across a restart. A terminal the user
    closed no longer counts as live while its process ends.

68. **remora logs what it uses, once a minute, to `remora.log`** (#82). No data existed on
    the cost of terminals, rendering and the web view in one process. One line a minute:
    own memory, CPU since the last line (percent of one core, as `ps`), running
    terminals, processes below remora; threads only where `sysinfo` knows them (Linux),
    never a made-up number. Newest week kept, trimmed only past a tenth over, so the
    file is not rewritten every minute. No user interface: it is for comparing and for
    spotting leaks.

69. **Lag is measured and logged, not charted on the board** (#87). A global chart says
    remora is busy, not which session needs the user, and costs a redraw a second on an
    idle board. So: frame time (around `gpu.frame`) and output → paint (the first chunk
    no frame has drawn yet, to the next frame drawn) go into the `remora.log` line as the
    minute's p95, and a minute without frames leaves them out rather than writing 0.
    Proposed, waiting for the ticket's author: live numbers in the `?` box only, and a
    `busy cpu` word on a tile whose process tree burns more than a core for 30 s.

70. **A new worktree from the window does not wait for git.** `git worktree add` (and
    the fetch for "off origin") ran on the window's thread: seconds in a big repository,
    a minute on a slow disk, and the window froze. `start_worktree` checks the name and
    folder at once, puts a dormant tile there that says what happens, runs git on a
    thread of its own, and starts the terminal in the tile's place. The watcher leaves
    that tile alone, and no terminal starts in it, while the folder is being made. What
    git refuses stays in the tile until `x`. `ctl` and the web view keep the waiting
    `new_worktree`: they are not the window's thread.

71. **The load chart is in the bottom line after all, and tiles say `busy cpu`** (#87).
    The owner chose the chart over numbers only in `?`, revising 69. To keep its cost and
    its claim small: a bar a second, the redraw only while it shows (`m` hides it, kept
    in `settings.json`), drawn after the keys and taking the place of rank-4 keys only
    (`ui::CHART_OUTRANKS`); in a terminal in focus it rarely fits, and that is fine. It
    turns yellow past a fixed 100 ms of output waiting for a frame, not by a guess of
    what is normal. `busy cpu N%` needs more than one core for 30 s (`BUSY_SECS`),
    measured every 5 s, since listing every process each second would be load itself.
    The browser view shows the host's chart; its `m` is its own and not kept.

72. **One sysinfo `System` per pace** (#91). sysinfo gives a process's CPU over the time
    since its `System` last looked (on Linux, the whole `System`'s time base), so the
    one-second refresh of remora's own process made the five-second tree readings about
    five times too high, and the minute line's `cpu_pct` only covered a second. The
    chart, the trees and the log line now each keep a `System`. On Windows a `System`
    must list the CPUs first, or every process reads about 0%; and its first look at a
    new process sets no starting point, so that reading is off once.

73. **A group's key goes through links** (#94). On macOS `/var` is `/private/var`: git
    and the process table give the second, a user or a test the first, and the string
    keys of `own` and `parents` missed each other (a worktree left the board instead of
    keeping its tile; a new worktree stood at the top). `group_key` resolves the longest
    part that exists (`real`), cached since the board asks every frame, never a root
    alone (a made-up scenario folder stays as written), without Windows' `\\?\`. Keys
    saved before are put through it when loaded.

74. **Hue says the state; bright neutral says where you are.** The light row in focus
    marked the terminal in focus with `◉` in its state colour and its worktree with dim
    brackets: at 12 px that read as one more dot. Every other "here" on screen is
    neutral brightness (the white border of the selected tile, the white line under the
    column that takes the keys), so the row now says it the same way: a raised band
    behind this worktree (`HERE_BAND`) and a line under this terminal's light, white
    when its card takes the keys, dim in a column beside it. The light itself keeps the
    plain mark of its state. Don't mark a position with a state hue or a glyph alone.

75. **MIT OR Apache-2.0, held by "the remora authors".** The usual pair for Rust, and
    what nearly every dependency uses: Apache-2.0 adds a patent grant and covers
    contributions, MIT keeps the code usable in GPLv2 projects. The copyright line names
    "the remora authors" and no person, as the rule against personal names asks; git
    history says who wrote what. The bundled fonts keep their own licenses (OFL-1.1,
    Ubuntu Font Licence, through `epaint_default_fonts`): a binary that is ever handed
    out must carry those too.

76. **Left and right walk every light, not one worktree.** `Ctrl+Shift+Left/Right`
    went round inside the worktree in focus, so with one terminal per worktree (the
    common case) it did nothing, while the strip shows a row of lights that invites
    stepping along it. Now the arrows walk that row in its order, across worktrees and
    round from the last to the first; up/down still jump by worktree, so the two are a
    fine and a coarse step along one row. In focus a worktree without a terminal is
    passed by, since there is nothing to show there; on the board every tile counts.
    Side by side, the step moves the keys from column to column and past the last on
    to the next worktree.

77. **A wide window splits into views, each a whole remora** (the owner's idea, over a
    docked board or a pinned layout). `d` adds a view right of the one with the keys,
    on the board, up to `VIEWS_MAX` (3) and no narrower than `VIEW_MIN`; `g` moves the
    keys to the next, `z` closes the others. A view is a `Ui` of its own (as a browser
    view already was), so every key works there unchanged; `Control` keeps the one with
    the keys in `ui` and the others in `rest`, and draws each into its strip
    (`Renderer::region`). Rules that keep it honest:
    - A terminal is open in one view at most. A pty has one size, and two views of one
      terminal would fight over it and over the keys. Going to a terminal another view
      has open moves the keys there and puts this view back as it was; side by side
      leaves out what other views have open (`Ui::taken`).
    - Which view takes the keys must be impossible to miss: a bright line along its
      top; the others are dimmed and their bottom line names only `Ctrl+Shift+G`. A
      click in another view only moves the keys, so a click cannot type or open
      something by surprise. Each view keeps "N need you" and the lights, so no view
      hides who waits; a light open in another view gets a dim line.
    - Window matters are said once: the quit question asks in the view with the keys,
      news (footer) goes there too, and a restart when idle waits for an open line
      in any view.
    - Nothing is saved, as for side by side (56): a restart opens one view. The
      browser view stays one view; another tab is another.
78. A cancelled prompt is read from the user's own key. Claude Code 2.1.355 runs no hook when
    Esc dismisses a question (seen with every hook event logged), so Esc or Ctrl+C sent to a
    terminal with an open prompt clears it. No screen reading: the wording changes too easily.
79. **A worktree gets a quiet hue by its place on the board, not by its name** (#104). A
    3 px strip at the left of its heading and of each of its terminals' title lines, so a
    terminal in focus matches its place on the board. Three hues (light mint, dark violet, light pink),
    each at least 30 degrees from every state and badge hue and duller than all of them
    (a test checks), so the strip never reads as a light (74 still holds: no state hue
    marks anything else). A hash of the name kept a worktree's hue across runs but, with
    three hues, often gave neighbours the same one; by place, neighbours always differ,
    and a worktree's hue changes only when the board order does. Never a tint of text or
    of the terminal: only the strip.
    The first three (teal, violet, orchid) were all dull and equally bright, and the owner
    could not tell them apart at 3 px: neighbours now differ in brightness too (a test
    checks), and the strip is 4 px.
80. **A conversation already running elsewhere is never started a second time** (#103).
    Claude Code can hand a running session to a background process of its own when its
    terminal closes; a restart then found it in `sessions.json` and would have started
    `claude --resume ID` beside it. Before resuming, remora asks whether a live Claude Code
    holds that id: its `sessions/PID.json` names it and that pid still runs Claude Code,
    or it was started with `--resume ID` / `--session-id ID`. A process of the remora that
    just ended gets 2 s to go. If one holds it, the folder gets a shell marked `agent runs
    outside remora, pid N`, grey (no hooks reach us from there), and stays saved so the
    next start looks again. Unit tests skip the machine's processes (they share ids);
    `holder_of` and `restore_with` are tested on their own. Not yet: a list of such
    sessions remora never knew, which the ticket sketches.
81. **The README is a keyboard guide; everything else lives in `docs/`** (the owner asked
    for docs focused on keyboard use, with pictures). The README goes by what you want to
    do (get to the terminal that needs you, side by side, split, start work, close) and
    names the board letter and its `Ctrl+Shift` form side by side in each table.
    Configuration, restarts, updates, badges and `ctl` are in `docs/guide.md`; build,
    shots, module map and known gaps in `docs/development.md`. Every README picture is
    rendered from `scenarios/tour.scn`, whose header holds the command for each, so a UI
    change can bring them up to date in one go. Keep new key docs in the README, the rest
    out of it.

82. **`main` takes pull requests only; actions are pinned to a commit.** A ruleset on the
    default branch refuses direct pushes, force-pushes and deletion, and asks for a pull
    request with no approvals (one maintainer cannot approve their own). Nobody may
    bypass it, admins included (the owner's call on 2026-12-23): while admins could,
    `gh pr merge --auto` merged a pull request at once with a check still queued, so an
    agent on the owner's login skipped the checks without meaning to (#119). In a real
    emergency the owner turns the ruleset off in Settings → Rules, then on again. The
    checks of `checks.yml` are required (`fmt`, `test (…)` on Windows and Linux, `web`;
    macOS runs but is not required, as GitHub often has no macOS runner to give for a
    quarter of an hour, the owner's call on 2026-12-22; a renamed job must be renamed in
    the ruleset too, or every pull request waits for a check that never comes): merge
    with `gh pr merge --auto --merge` and let them pass. Only GitHub's own actions,
    verified creators and `dtolnay/rust-toolchain`,
    `Swatinem/rust-cache` and `taiki-e/install-action` may run; a new one needs adding
    in the repository's Actions settings first. Each `uses:` names a commit with its tag
    as a comment, which Dependabot keeps current (`.github/dependabot.yml`), so a moved
    tag cannot change what runs. Crates get Dependabot security updates only, no routine
    ones. Secret scanning with push protection refuses a push that holds a token, so
    real terminal output pasted into a scenario or fixture fails loudly.

83. **Pull requests and `main` run the pre-commit checks on GitHub** (`checks.yml`, once
    the repository went public and its minutes stopped being a quota). fmt, clippy with
    warnings as errors and `cargo test -p remora` run on Windows, macOS and Linux;
    `cargo xtask web` runs once on Linux. The local checks in CLAUDE.md stay: CI catches
    the platforms a change was not tried on, it does not replace looking at the shots.
    Its first Linux run found that sysinfo lists threads as processes, so a terminal's
    busy threads were counted twice. `build.yml` stays manual, for downloadable builds.
    There are still no releases, and updates still come from the source checkout
    (decision 44); releases would change that.
84. **A heading names its direct parent at any depth, not the family's root** (#113,
    replaces 66). On a full board nearly every deep heading began with the same
    `alpha › … ›`, which said nothing, and hid the worktree this one came from: the one
    the user looks for. The faint band already says which family a worktree is in. One
    rule now: `gamma › delta`, in headings, find and the bar over a terminal. No `… ›`
    hint for more above, as level 2 has none either.
85. **A worktree being made shows it is alive, in grey** (#112). Its heading says the
    step (`fetching origin`, `making the worktree`, `starting the terminal`), dots that
    move once a second and the seconds so far, so slow and stuck look different. Grey,
    not yellow: making a worktree is not an agent at work, and yellow would count it as
    "working". A thread wakes the board once a second only while one is being made.
    `ctl worktree` and the browser view now take the same path as `w` in the window
    (decision 70): the heading is there at once; `ctl` waits for the terminal (up to 10
    minutes, and its client waits past that) so its answer stays the same. No git
    progress percentage: `git worktree add` prints it only to a terminal.

86. **Speaking to an agent goes through the system's dictation, and the user presses
    Enter** (#125). The window accepts text from input methods (`set_ime_allowed`): a
    committed text is typed into the terminal in focus, or into the open line, like keys;
    words still being put together show underlined at the cursor on a grey ground, not a
    light's colour, and keys wait while they do. remora records and transcribes nothing
    itself, as the owner preferred: no microphone code, no model download, no audio
    leaving the machine through remora. The owner asked for "sent at once", but remora
    cannot know when someone has stopped speaking (dictation hands words over in pieces and
    may still correct them), and an Enter it pressed itself would be a key it sent on its
    own: a misheard sentence would run. So line breaks in dictated text become spaces and
    Enter stays the user's. The overview drops dictated text, as its letters are commands.
    The browser view takes dictation since #144: a canvas takes none, so `Ctrl+;` gives the
    keys to a textarea hidden under the cursor (transparent, never clicked; no visible HTML
    UI, as everything is drawn by `render.rs`). Its compositions feed the same preedit, and
    its words go through `Ui::ime_commit`, the rule the window uses too, so they are typed,
    not pasted. `Esc` stops; any other key that isn't text stops it, gives the keys back to
    the canvas and then goes to the terminal, so Enter is still the user's own; `Cmd`/`Win`
    chords stay with the system (`Win+H` starts its dictation there). A text bar in
    `index.html`, as the first proof of concept had, was turned down as HTML UI. Tried in
    Chrome and Edge on Windows through their input method path (composition and commit
    driven over the debugging port); not tried: Safari, Firefox, real `Win+H` speech.
    Not verified here: real dictation on macOS and Windows. Tried on a Mac, macOS
    dictation did not start at all: winit 0.30 tells it there is no insertion point
    (`selectedRange` is `{NSNotFound, 0}`). `dictation.rs` replaces that one answer of
    winit's view with `{0, 0}` on macOS, the change that made it work there; chosen over a
    fork of winit, and to be removed once winit answers it itself. That was not enough:
    winit drops `insertText:` when no marked text came first, and dictation can insert
    that way. `dictation.rs` now marks the words first, except while a key is handled
    (else typed keys would come twice). Tried on a Mac: dictation fails without this and
    works with it, and typing still comes once. It still showed no microphone on a second
    display: macOS finds the window that takes the words by the app's bundle identifier,
    and a bare program has none, so it searched for 6 seconds and gave up (seen in its log
    and by reading its search). `dictation.rs` gives the process one at start, with a call
    that is not in Apple's headers and is skipped where it is missing; chosen over an
    `.app` folder, which every way of starting and updating remora would have to go
    through. An Info.plist inside the program was tried and is not enough. The cursor's
    place is now told with every frame, not only after the first words, so the microphone
    stands beside the cursor.
87. **Esc or Ctrl+C on a working agent ends its turn, unless Esc only closes a menu** (extends
    78). Seen with Claude Code 2.1.357 and every hook event logged: Esc or Ctrl+C during a
    plain turn shows "Interrupted" and runs no hook, so the tile stayed "working" until the
    next prompt. The key now sets the agent idle. Esc with a slash or @ menu open (judged
    from what the user typed since the last Enter, never from the screen) only closes the
    menu, which does not stop the turn (seen), so the first Esc leaves it working; the
    next one stops it. If this guesses wrong, the next hook corrects it.
    Not verified: Ctrl+C with a menu open, and other dialogs (`/model`).
88. **Terminals get a new grid once the window has kept its size for 150 ms.** A move to a
    screen of another scale told them two sizes in a row, the second often the old one. The
    first cut the lines below the cursor off the screen; Claude Code, which looks at the
    size later, saw no change and painted only what differed from before, so its status
    line kept holes. Seen with the real program in a pty: undone at once, no repaint; with
    2 ms between, a full one (idle; a busy one needs longer). Commands (side by side, text
    size) still take effect at once.
89. **A pinned item always shows; news stands out from it** (#132, agreed with the ticket's
    author; refines decision 65). With nothing shown, "nothing changed", "the pin did not
    take" and "the program does not answer" looked the same, a light claiming more than
    remora knew. The rule is now: only what the user pinned, and news apart from the rest.
    No rows on the board (decision 53 holds there: rows per tile take terminal lines from
    what says who needs you), but a quiet word per item on the heading: title cut early,
    marks per stage that never give way, then `+N` (` ?` when one is not known) as a floor
    that never goes. The first item keeps its room before the branch. The stages by name
    only in focus, in a band over the terminals that takes their rows (a refit when it
    grows or shrinks); it keeps news in its colour until the user leaves focus, since
    looking makes it seen at once. No setting. Alerts come as their own kind later.
    Not verified: a real program's board in daily use; the author will report on the ticket.
90. **Team programs bring alerts as a kind of their own, still protocol 1** (#135, contract
    text by the ticket's author). A remora that does not know a kind leaves it out, so no
    new protocol number. `▲` for firing, never a switch's `●`: on an alert "on" is bad
    news, and shapes differ without colour. A firing alert is news on first sight (a switch
    is not), and comes first on a heading, before a waiting request: something broken
    outranks an approval. A stage that fired and cannot be read says `?` in a word until it
    can: "could not ask" must never look like "quiet". The program smooths flapping,
    since it knows its alerts; remora shows what it is told. Still no red (decision 15).
    Built from replies the author wrote by hand; real recorded ones are to follow.
91. **The first terminal of a worktree is its large tile** (the owner's idea, for boards
    with many worktrees at once). With every tile the same size, a board of nine worktrees
    was twenty tiles of equal weight, and the shells beside an agent took as much room as
    the agent. Now the first terminal spans two small tiles each way; the others fill the
    two rows beside it, then whole rows below. One size for every lead, so the board is
    still a grid, and a worktree with one terminal looks as before (the lead keeps the
    old bounds: at most half the window wide). "First" is the order on the board, which
    never moves (decision 33): no guessing which terminal is the agent, and no tile that
    grows when its state changes. No setting. Small tiles are true miniatures still
    (decision 6), often too small to read; their light, border and title say what they
    did before. So on a narrow tile the label gives way to the title a piece at a time
    (`working · Edit · ~$1.20`, `working`, then nothing: the light says it); only why a
    terminal needs you beats its title. Up and down now go to what stands wholly over
    or under a tile, the one most in line with it, since rows no longer line up.
    Not verified: real key events in the window.
92. **The user picks the large tile by moving a terminal within its worktree** (the
    owner, after decision 91; decision 60 had ordering as agreed next). `Shift+Left/Right`
    on the board moves the selected terminal one place among its worktree's terminals;
    the selection goes with it. Never into another worktree (the folder decides that),
    never a tile without a terminal, and not from inside a terminal: like `x` and `p`
    it acts on a tile that should be in sight. The order is the hub's list, which the
    saved sessions follow, so it holds over a restart with no file of its own. remora
    still never reorders on its own (decision 33). `remora shot --do move:N` and the
    browser view (`move ID STEP`) take the same path.
    Not verified: real key events in the window.

93. **The icon is a board of four tiles, one lit in the colour of "needs you"**, drawn
    in code (`icon.rs`), not kept as an image file. It is the app's question, it stays
    legible at 16 pixels (a remora fish does not), and its colours are the app's own, so
    a change of palette is one place. Tile edges sit on whole pixels so small sizes stay
    sharp. Windows gets it in the program itself (a resource compiled in `build.rs` with
    `embed-resource`) and on the window; Linux on the window; macOS in the dock, set at
    start-up, as macOS ignores window icons and remora has no `.app` bundle yet; the
    browser view as `/favicon.png`, which like the page needs only the right Host.
    Not verified: the macOS dock and the Linux window (built by CI only), and the icon
    on the running window here.
94. **`default` shows what it means, found the way Claude Code finds it** (#145):
    `default (opus)` in the `a`, `w` and `l` pickers. First hit: `ANTHROPIC_MODEL` of
    remora, `model` in the worktree's `.claude/settings.local.json`, then
    `.claude/settings.json`, then in Claude Code's own `settings.json`. Values show as
    written, alias or full id. With none, the model of the newest reply in the newest
    transcript, but as `default (last: …)`: it was seen, not set, and the plan or account
    can change it, so the label must not claim more. Nothing found: `default (Claude
    Code's own)`. remora reads these files, never writes them, and adds no default
    of its own that could drift from Claude Code's. It looks when a picker opens (the
    browser view asks the host with `models`), not on every frame, and only for real
    worktrees: a scenario says `default-model`, a test has nothing, so shots never show
    the real home folder. For `w` the selected worktree's `settings.local.json` is left
    out: it is untracked, so the new worktree will not have it. Its tracked
    `settings.json` stands in for the one on the branch the new worktree comes off.
    Not verified: a real Claude Code session started on `default` reporting that model.
95. **`remora ctl list --json` is an interface for scripts, and it carries the pull
    request as fields.** A script used to get the badge's words and had to take them
    apart; words for people change. Now `pr` holds the pull request's state, with the
    counts of checks behind the one word, and `base`, the branch the pull request is to be
    merged into (`baseRefName`, in the same `gh pr view` call): only that says honestly
    that one pull request stands on another. `group.parent` is a different fact, the
    worktree a worktree stands under on the board, and is given as well, with
    `group.repo`, the repository's name, so a script can sort by repository. Rules, so
    that later changes do not break scripts by accident: keys are only added; a value
    remora does not know is left out, never 0 or false; the number of comments is given
    only where the repository's rules already read the comments (`done_comment`), because
    fetching every comment of every pull request on every lookup for one number was ruled
    out when `done_comment` came. The fields are added in `ctl list` only, not in the list
    the browser view gets on every change: it draws from the badge and the depth, and
    counts of running checks would send it again for nothing. remora still sends nothing
    anywhere by itself: a script that shows the board elsewhere asks for the list. Checked
    against a real `gh`: `gh pr view` gives `baseRefName` with the other fields. Checked
    later on a running board: a real pull request that stands on another gave the other's
    branch as `base`, with its counts.
96. **The board on an e-paper panel is a program beside remora, `contrib/rahmen`** (the
    owner's wish and decision). remora gets no network code, holds no token of another
    service and does not know the panel exists: `remora-rahmen` asks for the list like any
    script (decision 95), makes four tiles of it and gives them to a rahmen server with
    `curl`, as remora uses `gh`. It lives in this repository because it hangs on the
    list's shape: a change there is checked against it by CI (`checks.yml` runs its tests
    too, and one of them makes the tiles from the list remora itself gives). It is the one
    place that names another product; the core stays free of it, and deleting the folder
    and its workspace entry removes it whole. What it may send is fixed and tested: names
    of repositories, worktrees and branches, the folder's name for a terminal outside a
    repository, states, pull request numbers and counts, never `title` or `note`;
    `--short-names` sends initials. What it does not know it says, or sends nothing: never
    "nobody waits" from an answer that is no list. It sends every tile again every 5
    minutes with 15 minutes of validity, so a stopped sender shows on the panel as old
    tiles, not as the last good state (honest lights, on someone else's screen). Pinning a
    worktree is the sender's command, as with a team program: an agent can start it, only
    a running program can keep a tile fresh. Polling every 20 s instead of remora calling
    the sender on change: the sender has to loop for the 5 minutes anyway, and the panel
    redraws in minutes. Checked on rahmen's side: the tiles `show` prints for a made-up
    board went through its storing and its drawing unchanged, in the version that takes
    lines with cells. Checked against a real rahmen server and a 7.3-inch panel on mains
    power: `run` filled the four tiles from a running board with a pull request standing
    on another, the server took the lines with cells without the fallback, and the owner
    saw the page with the sessions on the panel. Not verified: the fallback to plain lines
    against a real older server (it is tested against a listener in the tests), and the
    panel through days of use.
97. **After a restart the hook tells a resumed conversation, and a restart when idle waits
    for background work** (the owner's calls; adds to 12 and 57). An auto update restarted
    remora while subagents and watch loops ran behind ended turns; they were cut off, no
    session knew, and messages to the old sockets (Claude Code names them by process id)
    failed.
    - `restore` sets `REMORA_RESTARTED` to the conversation's id, and `remora hook` answers
      the SessionStart of exactly that conversation (source `resume`) with a note for its
      context. It is the one thing the hook ever prints. It types nothing and starts no
      turn, so an idle agent reads it with its next prompt.
    - "Idle" now also needs every agent's last Stop to name no `background_tasks` and no
      `session_crons`; only their number leaves the hook. An update can stay pending for as
      long as a watch loop runs; `ctl restart --yes` forces it.
    - A plain `ctl restart` refuses on background work too, not only on open turns (the
      owner's call, on the architect's advice): any agent can run it, and it cut other
      sessions' subagents and commands off without a word. The refusal names the
      terminals and says which is which: mid-turn, work in the background, or both.
      Closing the window still asks about open turns only; that is the stated limit, and
      its question keeps its text.
    - So that a calm board holding an update is not a riddle, the header says what holds
      it when no agent is in a turn: `remora X is built: waits for background work (2
      terminals)`. One hub function builds the note for the window, the browser view and
      `ctl list`; a switch between it and `restart when idle` is no news in the footer.
    - Known limit: only a Stop says what runs in the background, and it holds until the
      next Stop. Work that ends usually wakes the agent into a turn that ends with one,
      but a turn cut off with Esc brings none. After a Stop with background work and Esc in
      the wake-up turn, the restart keeps waiting though nothing may be left; after a Stop
      without and Esc in a turn that started background work, it does not wait and cuts
      that work off, as before. The flag is not cleared on Esc: that would turn the safe
      case into the unsafe one. A stale flag can also make a plain `ctl restart` refuse;
      `--yes` is the way out.
    - A stable address stays Claude Code's: names survive a restart, sockets do not.
    - The remora a restart starts gets no output when the terminal the first one was
      started from is gone: `println!` panicked there, and remora stayed down.
98. **The user orders the worktree bands with `Shift+Up/Down`; remora still never does**
    (#159 step 1, the owner's call; adds to 33 and 92). With some twenty worktrees, work
    that matters now sat among idle and finished work, and only the order they came in
    was offered. On the board `Shift+Up/Down` moves the selected worktree's band one place
    among its siblings: at the top level with all that stands under it, under a parent
    only among that parent's worktrees. At either end nothing moves; the selection stays
    on its tile. A worktree with no terminal moves too, those only counted in the header
    do not. Not from inside a terminal, like `Shift+Left/Right`, `x` and `p`.
    - The order is the list of group keys `tree` is given, so families and `p` keep
      working: a worktree detached with "No parent" is a top-level band and moves there.
      `board::band_moved` makes the new order for the hub and for the board's check alike;
      the browser view sends `band ID STEP`, the same hub call.
    - Kept in `board-order.json` in the state folder, a JSON list of group keys, written
      only when the user moves a band. Keys it does not name come after, in the order
      they came, and one under a parent after its parent: a new worktree enters where it
      did before. A move writes the board's new order merged with the old one: a band
      not on the board at that moment (right after a start, with `--fresh` or
      `-- COMMAND`) keeps its place right behind the band it followed. A key whose
      folder is gone drops out when read; a worktree taken off the board for good drops
      out at once. A missing or broken file is the order they came in, with no error.
    - Known limit: after a restart, worktrees without a terminal that nobody placed by
      hand come after those with one, as before this change.
    - In a split window every view stays on its terminal when the order changes (a band
      or a terminal moved, a parent chosen); before, the other view stayed on its place
      and the keys went to another terminal there.
    - The colour strip follows the board order, so a worktree's colour can change after
      a move. Pins, folds, groups and sort modes were proposed in #159 and left out.
    Not verified: real key events in the window.
99. **The browser view comes back by itself after a break, and stops on a refusal**
    (#163 step 1, first part). A view on another machine loses its connection whenever
    that machine sleeps, its network changes or remora restarts, and stayed dead until it
    was opened again. Now it tries again with pauses of 1, 2, 4 and 8 s, then every 15 s;
    coming online, waking or bringing the tab back tries at once. Over `https://` the
    socket is `wss://`. The rules are in `link.rs`, pure and tested; `web.rs` holds the
    socket and the timers.
    - A refusal is not a break: trying a dead key again changes nothing. A browser does
      not tell a page why a socket failed, so the view asks for `/`: a socket that never
      opened while remora serves its page was refused. Two in a row and the view stops
      and says to open a new link. Through a proxy whose remora is gone the answer is the
      proxy's error, not remora's page, so that is a break. Once remora answers, the next
      try comes after 1 s, so a refusal shows within a moment of remora coming back.
    - While there is no connection nothing of the board shows, not a light, not a count:
      it may no longer hold. A dimmed board was tried; at any veil short of opaque, text
      and red lights still read (blending happens in linear light). The tab is named
      `no connection · remora` or `refused · remora`.
    - Keys, clicks, pastes and dictated words while there is no connection are dropped,
      never kept for later: by then they could land in another prompt.
    - An open socket is not yet a live connection. Keys go out and the veil lifts only
      once the first list of that connection is in and a new run of remora (below) was
      dealt with; the first `watch` and `line open` go out then. Until that list comes,
      the selection may name a terminal of the run before, and the number may now belong
      to another one.
    - remora sends `build` (version, commit, uncommitted changes) and `instance` (new at
      each start) with the board. A page of another build reloads, once for that build,
      noted in the tab's own storage; without that storage it never reloads, so it cannot
      loop. If the page is still of another build after that, the message line says so.
      Another instance means session numbers start again: the view goes back to the
      board with nothing selected, so no key goes to a terminal the user did not choose.
    - The link's `s=` (start on that terminal) leaves the address once the page has read
      it. A reload after a restart, by hand or for a new build, would otherwise open the
      terminal that now has that number.
    - A quiet connection gets an empty `{}` every 5 s; a view that hears nothing for 20 s
      takes the connection for dead, veils the board, stops sending and opens another.
      After a sleep a socket can look open long after the other end has gone.
    - A try may take 10 s, the socket's and the probe's alike; one that takes longer
      counts as a break. After a sleep or a change of network either can hang for
      minutes. Coming online or waking replaces a try that has been on its way for more
      than 2 s.
    - Without a kept key (#163, second part) a restart still makes a new key, so a view
      open across a restart now says it was refused instead of only "no connection".

100. **One outside address, one login, on top of the key, by a door of its own; both
    listeners bind 127.0.0.1 only** (#163 step 1, second part; the owner chose the login
    check). The browser view from another machine goes through an HTTPS proxy on the
    box, such as Tailscale Serve. remora never listens on the network itself: one mistake
    there lets someone else type into the terminals. `remora outside ADDRESS --login
    LOGIN [--port PORT]` sets the one address and login, kept in `outside.json` in the
    state folder. A `.ts.net` address without a login is an error. Only remora's own run
    reads it, never a scenario or a test (`server::start_on_in`).
    - **The door decides, never the request.** Outside requests come in by a second
      listener, on 127.0.0.1 too, open only while an address is set. `handle` is told
      by its listener which door a request came in by (`Door`), and never works it out
      from the request. A first version told them apart by their Host. But Serve passes
      the client's Host on unchanged (the architect read this in its source), so a
      client could send `Host: 127.0.0.1:PORT` and get the local checks: no login, no
      Funnel refusal, `ctl` open.
    - **The outside door's port is fixed:** 47392 or the one set, never any free port,
      as Serve points at exactly that one. If it is taken, the outside address is off,
      remora says why, and everything at its own door works as ever.
    - **At the outside door**, on every path: the Host, once, must be the address (any
      case; `:443` is the same). With a login set, exactly one `Tailscale-User-Login`
      equal to it. Any `Tailscale-Funnel-Request` is refused, whatever its value. `/ctl`
      is refused with any key. `/ws` also needs exactly one Origin equal to the address,
      in the form a browser sends it, and the key. `X-Forwarded-*` is never read.
    - **At remora's own door**, without an address, nothing changes: the code is what
      it was, and `tests/outside.rs` pins its answers. With an address, one more layer,
      against a Serve pointed at the wrong port: a request with any of
      `Tailscale-User-Login`, `Tailscale-Funnel-Request`, `X-Forwarded-For`,
      `X-Forwarded-Host` or `X-Forwarded-Proto` is refused, on every path. These headers
      only ever refuse; nothing is granted for them. An `ssh -L` to this door is the
      key alone, as before: programs on the box can forge any header, and the key is
      what stops them.
    - **The login comes on top of the key and never replaces it:** a program on the box
      can send the same header to the outside door. It keeps out the people a machine
      was shared with, even with the link. Serve's plain TCP modes, or any raw tunnel to
      the outside door, let a client write the header itself; then only the key
      protects. `docs/box.md` shows only Serve's HTTPS proxy form.
    - **A refusal at the outside door is marked** (`X-Remora: refused`) and says
      nothing of why. The page's probe counts it as remora answering, as it counts
      its page: so a wrong login or address ends in "refused", not in trying forever.
      A proxy's own error page, its remora gone, is neither and is tried again. Since
      the page cannot know which it was, the refusal names all three: an old link, or
      not the address and login remora lets in. The veil wraps that text between
      words rather than cut it, as its end says what to do.
    - **Keys after a restart.** When remora started again the board is another one,
      and keys typed straight through would go on into it: a space opens the first
      tile, the rest lands in its terminal. So keys, pastes and dictated words are
      dropped until none has come for 1 s, and "remora started again" stays up
      meanwhile. A page that reloads itself for another build leaves a note in the
      tab, and the page after it starts hushed the same way at its first board. A click ends it at once: the user then points at what they mean. The
      rule is `link::Hush`.
    - **The kept key.** While an address is set the key is kept across restarts in
      `web-key`, so a bookmark goes on working. It is kept in no other case: at a start
      without the setting a kept key is deleted. `remora outside off` goes to the
      running remora first, which shuts the door and makes a new key whatever the state
      folder allows; then the setting and the kept key are removed, and what is left is
      said and makes it fail (a held file once left the door open and the views live). `remora ctl new-key` makes a new key,
      re-registers it for `ctl` and cuts off every view opened with the old one. A
      changed address or login cuts off the views that came in by the outside door.
    - **Readable only by the user.** `web-key` is created with its rights, so it is
      never readable by others, not even for a moment; then they are read back and
      checked, and only then does the key go in. On unix: mode 0600. On Windows,
      through its own security calls (`windows-sys`): the user's SID comes from the
      process token, the file is made by `CreateFileW` with the rights
      `D:P(A;;FA;;;<SID>)` (inheritance off, one rule, full control), and the check
      reads them back from that same open file (`GetSecurityInfo`), before the key goes
      in: a DACL present (a NULL one lets everyone in), protected, exactly one allow
      rule, full control, its SID `EqualSid` to the user's. A disk that keeps no rights
      (FAT, exFAT, some network drives) may take a rule and drop it; only that check
      catches it, and refuses. One function, `is_private`, checks a new file and a key
      kept from before: at a start, a kept key that others may read is never used, and
      a new key is made and said. A file there already gets the
      same rights with `SetNamedSecurityInfoW`, then the same check. No program runs
      and no account name is read: an earlier version used `icacls` and `whoami`, and
      broke twice on what text they gave. Names came out in the console's code page
      (`NT-AUTORITÄT\SYSTEM` on a German Windows), and SDDL writes some SIDs short (CI
      runs as the built-in administrator, `LA`), so a text compare took the user's own
      rule for another's. Ids are compared as ids; a test gives a file the system's
      rule (`SY`) alone and finds it by its id. A file an elevated program makes has
      rules of its own for the system and administrators, which no inheritance brought;
      replacing the whole list takes them away too. If any step fails, the file is
      removed and the key is not kept. `instance.json`, which holds the key for `ctl`,
      is created the same way while an address is set; if that fails it is written as
      without one, the outside address stays off, and `ctl` works as today.
      Administrators can still take any file; that is outside what a program can stop.
    - **Never printed by itself:** what a terminal prints is mirrored into the views,
      and agents run remora's commands, so what they print stays in their transcripts.
      With an address set the key lives for months, so `remora serve` prints the
      listener without the key; `remora outside` and `ctl new-key` print no link;
      `ctl new` and `ctl worktree` print the id alone; `ctl list`, also as JSON, has no
      links; and `remora login` says `remora ctl link N` instead. `remora ctl link` is
      the one command that prints a link, `--outside` the outside one. Without an
      address nothing changes.
    - **Taking access away never stops halfway.** A request reads both counts (new keys,
      changes of the address) before the address, the login and the key. The writer
      changes those first and then the count, so a view let in under the old ones is
      always cut off. A view also reads them again after each of its messages, before it
      is acted on: a view that stopped reading holds remora in its write, and what it
      sent meanwhile must not reach a terminal once its access is gone. A write to a
      view waits 30 s at most. Whenever the outside door shuts, for whatever reason,
      its views are cut off. `ctl new-key` changes the key and the counts before anything
      that can fail. Then it deletes the kept key before it writes the new one; if the
      old one cannot be deleted, the error says that it is valid again after a restart.
    - **`remora outside` says what the running remora did**, not what the file says:
      open, off and why, or no remora running. "No remora running" is said only when no remora
      holds the state folder's lock: one that holds it but is not reached (its note
      gone) may still have its door open, and the command fails and says so. A running remora that did not take a
      change is a failure, which says that the old door may still be open. A shut
      door also shows in the header: the window's user sees no error output.
    - Not tried with Tailscale itself yet; that is the owner's step.
    - Found on the way: an error the browser view caused ("nowhere to move it") was
      written but not sent until the next change of the board. It is sent at once now.

101. **A signal never ends a wait on a socket: every socket with a time limit is a
    `server::Patient`** (2026-12-28)
    - On Linux a read or write on a socket with a timeout fails with `Interrupted` when
      a signal comes, even with SA_RESTART (signal(7)). It ended views in tests on CI
      twice, in two places; which signal it was is not known, as remora sets no handlers.
    - `Patient` tries such a call again, for no longer than the socket's own limit from
      when the call began; past that it says `TimedOut`, as the limit would have, so a
      caller never sees `Interrupted` and needs no arm of its own for it.
    - It wraps the request reader and the views' WebSocket in the app, and every view
      and raw request in the tests (`type View`). A new socket with a time limit goes
      through it too, unless it only uses `read_exact`, `write_all` or
      `read_to_string`, which try again by themselves; a plain `read` and tungstenite
      do not.
102. **The e-paper panel answers "what waits for me?" on one page** (the owner's call after a
    look at a real board of 26 worktrees; replaces the four tiles of 96). The old page cut off
    a working worktree, counted its own `+ 14 more` line as one ("+ 9" for 20 left out), and
    showed the same work twice, as a session and as a pull request under another name. Now a
    worktree or a pull request stands once: in **Your turn** with a reason, or in what works,
    or among the other pull requests. The whole number is in the label, because only the panel
    knows how many lines fit. Red is only an agent that waits (decision 15). A pull request is
    the user's when no agent is in a turn there; work left in the background does not count as
    one, since a server that never ends would hide it for ever. For the same reason `done +bg`
    stays in **Your turn**. Drafts are left out there: on a board where most checks are red the
    list would always be full. `merge` needs an approval or the ready label, green checks and
    no auto-merge. The reason comes from the note through a fixed list of words, so the rule of
    96 holds: the note itself never leaves. Since when is kept by the sender, by the wall clock:
    remora does not know it, a line there before the first look has no time, and an age instead
    of a time would redraw the panel for nothing. The pinned worktree and `pin` are gone.
    `ctl list` gained `background`, left out during a turn, when nobody knows it. chrono came
    in for the local time; only the sender has it. Left out on purpose: cost, load, the tool in
    use (stale before it is drawn), titles, and a team program's alerts and logins.
103. **remora removes a worktree only when asked, after a plan and a typed word** (#170,
    narrowing 35). `Shift+D` (never `d`, which splits) or `remora ctl remove-worktree PATH`
    shows a plan; only the word `remove` carries it out, and `ctl` needs the plan's id too, so
    a yes belongs to one plan. Right before git runs everything is read again; any difference
    gives a new plan and removes nothing. When in doubt it refuses: its own checks fail
    closed (any git error, time-out or unknown answer is a no), unlike `git::unfinished`, which
    only colours a light. Git does the removing, `git worktree remove -- PATH`, never with
    `--force`, and only a worktree its own list names. remora deletes nothing itself, no
    branch, and not what git leaves when it stops halfway: it names that folder instead.
    Ignored files go with the worktree without git asking, so the plan names them, single
    files first. Sizes are read only while a plan is open, on a worker that a closed plan
    stops, without following links; by blocks on Unix, by file size on Windows, where the
    blocks are not to be had cheaply. The browser view does not remove: its protocol is
    unchanged, and `D` there says where it works.
    After review (#171): git that warns is no answer either, since `status` that cannot open
    a folder warns and calls it clean. Files under `skip-worktree` or `assume-unchanged` are
    against it when they are on disk, since their edits are not in the status. The plan's id
    covers all git said, ignored folders and the main worktree too. The same walk that reads
    sizes looks for a `.git` below an ignored folder and for folders it cannot open; the
    word waits for it, and runs it again before git does. Claude Code running in the folder
    anywhere on the machine is read from its `sessions/PID.json`; a file that is there and
    cannot be read counts against. A place that is not there is judged by where it would
    be: a worktree whose folder was deleted blocks no other removal. A place that is there
    and cannot be resolved counts against, and the plan says it cannot be told. A
    terminal's start and a removal's claim on the folder pass one gate, so neither misses
    the other. A restart waits while git removes. "Refused" is said only when the folder is
    whole; gone but still listed, and halfway, have words of their own. Through `ctl` the
    word does not prove that a person typed it: a script can pass `--confirm remove`; the
    plan id only proves that someone read that plan.
    Second review (#171): the walk reads the folder git names, never a link to it, and a
    root that is a link or no folder is never read through. "Refused, nothing was
    removed" needs git's exit code 128 too; git that stopped while it emptied a folder
    exits otherwise, and that is halfway. Git runs with long paths allowed. A session
    file counts only while its pid is Claude Code, as `holder_of` tells it. A plan put in
    place after the word is shown from its top, where its note is.

104. **Before a restart, remora lets go of its ports itself; the next one waits a little
    for them** (#172). The next remora waited for the state folder's lock, which the old
    one let go of before its process ended, while its listeners stayed until the very
    end. So the new one found its port taken and gave up: `remora serve --port` was
    gone, the window moved to another port and its links broke, and the outside door
    stayed shut. Now `Web::close` shuts both listeners and returns once their ports are
    free, before the next remora starts. A remora that a restart started also gives a
    taken port time, until 5 s after it took the state folder. A port another program
    holds is still an error, after those 5 s. Later (`remora outside --port` long after
    a restart), and in a remora started any other way, it is an error at once. Each half
    alone fixes the case seen. Do not drop one because the other suffices: closing
    guards what the next one cannot see, and waiting guards a slow end.

105. **The list of worktrees that could go says what could go; only the plan removes**
    (#170 step 2). `Shift+W` lists every worktree of the repositories on the board, on
    the board or not, since most of a full disk is worktrees other tools made. remora
    shows the folder each lives under as it is and never guesses which tool made it.
    - **Could go:** 14 days with no commit, no changed file written, and no Claude Code
      conversation written there, and no open pull request. Claude Code's folder of
      conversations stands for hook events, because remora's own hooks only see remora's
      terminals. A refreshed index never counts: it made old worktrees look new.
    - **Removing:** one at a time, through step 1's plan and word, with all its checks.
      There is no "remove all" and no archive branch or tarball: refusing is simpler.
    - **Reasons:** a row that cannot go says its first reason, with remora's reasons
      first (the same `add_reasons` as the plan). What cannot be told is a reason: an
      unknown pull request blocks like an open one.
    - **Pull requests:** only a repository with a remote that may be on GitHub has any
      to ask for. That means github.com, a host gh knows, a name with "github" in it, or
      an ssh alias, which gh resolves. Without such a remote, or when gh itself says none
      is on a host it knows, there is no reason against: otherwise nothing could ever go
      in a GitLab or local repository. Open pull requests are asked for on their own, and
      a full page of them (1000) cannot be told. gh gets 30 s.
    - **Reading:** on a worker, at most four gits at a time, one `gh pr list` per
      repository, and one walk at a time for sizes, only while the list is open. Opening
      it waits for none of that.
    - **Quiet:** no notice, light or message.
    The same push makes two of the plan's checks more exact. A worktree git lists on a
    path whose very root is not there (a drive not connected) lies outside every folder
    that is (`listed_within`), so it blocks no other removal. Anything that runs now on
    such a path (a terminal, Claude Code, where remora started, a worktree being made)
    cannot be told (`surely_within`): a drive that was a `subst` of the worktree may be
    gone while the program still works in it. Do not merge the two. A session file
    whose pid runs with arguments that cannot be read cannot be told, rather than
    counting as no Claude Code. Every program `run_within` starts, gh too, loses the
    variables that point git at another repository, and its pipes count within its
    time limit.

106. **A restart, once decided, refuses new terminals before it saves; then it ends the
    old ones itself** (#174). Terminals asked for while remora restarted were confirmed
    and then lost: the list was saved first and the listener closed last, so requests
    accepted in between still started terminals. Now the hub decides the restart
    (`decide_restart`): it waits for any terminal half started to be in the list, and
    from then on every start is refused ("remora is restarting"). Closing the listener
    alone would not do: a request it already accepted still runs. Then the listener
    closes, then the list is saved. A restart that waits (when idle, for a removal) is
    decided only when it goes. The decision is kept, not asked again: a restart when idle
    could stop being due between the loop and the save. After saving, remora ends its
    programs itself (`end_terminals`): left to end with remora, one started a moment
    before sometimes ran on unseen on Windows (2 of 4 tries). First as closing the
    terminal does, all at once, so a program can save: on Windows the pseudo console is
    closed (CTRL_CLOSE_EVENT), on macOS and Linux it gets SIGHUP. remora waits until the
    system says every program ended, at most `END_WAIT` (7 s), then ends what still runs
    with all it started, by process: the children are found by parent and start time in
    one snapshot, and each is ended only while its number still has that start time.
    `END_WAIT` is more than the about 5 s Windows gives a program slow in its close
    handler before it ends it; at 5 s chance decided which came first, and with it
    whether that program's detached children lived. A program that does not end in time
    is ended with everything it started, detached servers too; one that ends in time
    leaves those running. Not the hard end alone: a program ended at once cannot save.
    Not the close alone: closing the console did not end some PowerShells started a
    moment before (6 of 6 loaded tries left one or two; why they miss the signal is not
    known). It waits for the programs, not their terminals: a closed console ends the
    terminal's output at once while its program may run on. With both, 8 of 8 loaded
    tries left nothing, and a restart where every program ends by itself waits about
    0.15 s. The next remora is started only after that and waits 15 s for the state
    folder, which covers the rest of the exit; it is kept above twice `END_WAIT`
    (checked when it builds). A test has a program save on the signal and one ignore
    it, with a child: the first has saved, the second and its child are gone. What
    comes back is what was saved, as before: shells and agents. A terminal started with
    a command is ended and not run again.

107. **Whether a program works in a worktree is judged by what the folders are, not only
    how they are written** (#176). The removal plan compared resolved paths, and Windows
    keeps the network form of a path: Claude Code working through a share of the same
    computer (`\\localhost\C$\...`) was not counted as inside. Now, when the paths say
    elsewhere, the folder's file identity (volume and file number on Windows, device and
    inode on macOS and Linux) is compared with those of the program's folder and its
    parents (`git::same_within`). A `subst` drive is caught the same way (tried by the
    architect, there and removed); a drive mapped to such a share was not tried. A file
    number of 0 or all ones is no number (some network file systems give it for every
    folder): such an identity counts as unreadable. An identity that cannot be read
    changes nothing: the paths decide, so working on a real network drive blocks no
    removal. A false match could only block a removal, never let one through. git's own
    entry for the worktree is picked by path first and by identity only when no path
    fits, so that a plan never names another folder than the one asked for. A known
    gap: a share or a bind mount whose root lies inside the worktree is not seen, since
    the parents of a program's folder there never reach the worktree.

    With it, every program `git.rs` starts goes through `run_within` (a test checks the
    source): `fetch_pr`, the deploy `gh api`, `add_worktree`, the tile's `unfinished` and
    the fetch of origin's main branch no longer follow a `GIT_DIR` or `GH_REPO` remora
    was started with. Their limits: 30 s for gh and for reads, 2 min for the fetch, 10
    min to make a worktree (a large checkout and its hooks), so only a git that hangs
    reaches them. A pipe still open after a program ended is no answer, except for `git
    worktree add`: a hook that starts a watcher (`npm run watch &`) holds its pipes after
    the worktree is complete, so there the pipes get 5 s, then git's exit code decides,
    and what git said may be missing. When `git worktree add` reaches its limit the tile
    says what may be left: the folder and the branch in part, and what git started still
    at work. remora removes none of it; the guide names `git worktree remove -f -f PATH`
    for a worktree git keeps as `locked initializing`. A worktree that could not be made
    keeps its tile until it is closed, and nobody starts a terminal there; the removal
    plan says it could not be made, not that it is still being made.

108. **A restart waits for a worktree being made, at most 2 minutes** (#179). A restart
    asked for while git made a worktree went on: the worktree was there afterwards, its
    terminal and the prompt handed over were not, and `ctl worktree` did not get its
    answer. Now `start_worktree` notes the folder (`starting`) until its terminal is in
    the list or it could not be made, and a restart is not due meanwhile, as for a
    removal. The note is made under the spawn gate and `decide_restart` looks again
    under it, so a worktree asked for between the two is waited for too, never cut off.
    Unlike a removal the wait has a limit (`RESTART_MAKE_WAIT_MS`): a fetch or a hook
    that hangs must not hold remora for ever. After it the restart goes, and the worktree
    may be there without its terminal. The header and `ctl restart` say what it waits
    for. A worktree whose tile was closed while git ran is waited for too: git still
    works in it.

109. **Quitting ends the programs as a restart does** (#180). Quitting (closing the window,
    Ctrl+C to `remora serve`) left the programs to end with remora's process: one that
    left its console on Windows, or ignores SIGHUP elsewhere, ran on unseen, with what
    it started (tried on Windows). Now quitting is decided as a restart is
    (`decide_quit`, under the spawn gate: no terminal starts any more), the list is
    saved, and `end_terminals` asks the programs to end and ends what does not. It waits
    for nothing else: not for a worktree being made, not for idle agents, and git
    removing a worktree still finishes on its own.
    - The window is hidden first (`set_visible(false)`: dropping it alone left it on
      screen until remora ended), so it does not seem to hang; anything that asks the
      user (agents mid-turn) is asked before.
    - No invisible remora: once quitting starts, a thread ends remora after
      `QUIT_LIMIT` (20 s), whatever it waits for (the gate, writing files); counted
      anew once the list is saved.
    - The one quitting writes a note in the state folder (`quitting`) before anything
      that may wait, while it still holds the folder; a remora started again meanwhile
      waits for the folder rather than stopping, and the next to hold it removes it.
    - What is saved depends on why remora ends (`Hub::save_at_end`). Asked to quit (the
      window closed, by the user or by the system at a logout; a signal; the console
      closing), a terminal whose program ended within `RECENTLY_ENDED` (5 s) is saved
      as running, unless the user closed it: at a shutdown the agents get SIGTERM with
      remora and often end first. The hub keeps such terminals for that long after
      they leave the board. A conversation that ended within that time (SessionEnd, or
      no longer found below the shell) is kept too, unless another terminal runs it now
      (it was moved there): it comes back once, where it runs. So a shell left with `exit` just
      before comes back once, on purpose. Ended by itself (`serve` once every program
      ended and no view is open, the window once the program named on its command line
      ended), remora wrote nothing: what `persist` last wrote stayed, which waits 4 s for
      a change to settle. Since #189 it writes the list as it is (decision 113). A
      restart saves the list as it is.
    - `serve` hears Ctrl+C, SIGTERM and SIGHUP through `signal-hook` on macOS and Linux,
      which says which signal came. Not `ctrlc`: it does not say, so a SIGHUP after a
      SIGTERM ended remora at once, and it replaced an ignored SIGHUP, so `nohup remora
      serve` died at logout. Only a second SIGINT ends remora at once, and a signal
      ignored at start stays ignored.
    - On Windows remora has its own console handler, because `ctrlc` returns at once,
      and Windows ends a process as soon as its handler returns from the console
      closing (CTRL_CLOSE_EVENT), and about 5 s later at the latest. remora holds that
      event until its programs are ended, at most 4.5 s, and gives them 3 s instead of
      7 (`CLOSE_END_WAIT`), so that what does not end is still ended. The wait is asked
      again as it goes: a console closed after Ctrl+C shortens it. Tried by closing a
      console window of `serve`: the program that saves had saved, the one that does
      not end was ended with its child, and remora ended after 3.7 s. remora also turns
      hearing Ctrl+C back on at start: whatever started it may have turned it off, and
      children inherit that on Windows.
    - Log-off and shutdown events would be held the same way, but Windows does not send
      them to a program that has loaded user32 or gdi32, as remora has. Then Windows
      ends the programs, `serve` ends by itself or is ended, and the list stays as
      `persist` last wrote it.
    - After the hard end, `end_terminals` waits up to a second (`SETTLE`) for the
      system to say the programs ended (for a restart too), but not while the console
      closes: with 30 shells that came close to Windows' 5 s.
    - Known, not done: on macOS and Linux the programs remora runs for git share its
      process group, so a Ctrl+C in the terminal of `serve` reaches a git removing a
      worktree as well. A process group of their own would keep them out of it.

110. **A tile too small for a readable miniature shows the terminal's last lines** (#182;
    the owner chose this over filling the empty space on the board). On a board of nine
    worktrees a tile is about a fifth of the window, so its text was 3 px high, and no
    packing changes that: filling the lines before a family made tiles at most 12 %
    wider, and no wider at the owner's window size. Narrows decisions 6 and 91.
    - Under `READABLE_PX` (9 px before scaling) a tile shows what `preview::tail` picks,
      at the size of its title. Above it the miniature stays. A tile with no room for 16
      columns and 3 lines keeps the miniature too: there the light and title speak.
    - A miniature under `MINIATURE_PX` (2 px) is not drawn: the tile shows only its
      light and title. On a board of 36 worktrees a small tile is about 90 px wide, and a
      1 px miniature of its grid was a smudge that told nobody anything. Fewer last lines
      were tried there (8 columns and 2 lines) and showed pieces of words ("ntly (esc)"),
      less than the red frame and the title already say, so `READABLE_GRID` stays 16x3.
    - Nothing a card draws leaves it: `Renderer::clip` cuts what reaches over its edge,
      a glyph too. Before, a miniature that did not fit even at 1 px ran over the tiles
      beside and below it, in the window, the browser view and `shot`.
    - It wraps the cells on the screen and changes nothing in the terminal: its grid, and
      so what the program draws, stays as in focus. Lines the terminal wrapped are joined
      first. Rules and borders are cut, not wrapped; blank lines in a row become one.
    - An agent's input box is left out while it is empty (a prompt between two rules, a
      dim suggestion counts as empty, also with the cursor the program draws on its first
      letter). With it, the smallest tiles showed nothing else. Found by its shape on the
      screen, so another shape simply stays in sight. What stands under it goes too (up
      to 16 rows: hints, a status line, agents in the background), unless the terminal's
      cursor shows there: then the agent has quit and a shell goes on below.
    - A program with the alternate screen is laid out as a whole and stays a miniature
      (under the same 2 px limit), but not an agent, which may draw there too. The hub
      decides (`Tile::whole_screen`) and the list tells the browser: a snapshot does not
      carry the alternate screen.
    - The price: opening a tile is no longer one smooth zoom, since the text is laid out
      anew once it is large enough to read.
    - Not done, of the ticket: families that start in the line before (tidier, hardly
      larger; to be looked at again with readable tiles), small tiles as tall as the
      large one (empty space inside the frame), and tiles that grow with their state
      (decision 33: what moves cannot be found by habit).
    Not verified: a real Claude Code's screen, and the native window itself.
111. **The user's own numbers, 0 to 9, belong to a terminal** (#185, decided by the owner;
    narrows decision 37). Counted numbers shift as worktrees come and go, and with thirty
    worktrees most have none, so nobody can keep "my lead agent is on 0" in mind.
    - `k` then a digit gives the selected terminal that number; the same again takes it
      back; a number another terminal has moves, and the line names that one. While
      remora waits for the digit no other key acts (`Ui::asking`), in the window and the
      browser view alike, and a modifier alone does not count as the key.
    - Once any number is given, digits go only to given numbers (a digit nobody has opens
      nothing, and the line says how to give it) and headings show no counted ones.
      Walking a worktree's terminals with the same digit stays for counted numbers only.
    - One call gives numbers while remora runs, `Hub::give_number`, under the list's
      lock; window and browser view both go through it, so they agree and no two
      terminals have one number. Restoring gives a number only if no terminal has it.
    - Saved in the terminal's own entry (`number`, a plain JSON number, left out when there
      is none). Read with the range checked before narrowing: 10, -1, "3" and 259 are no
      number; 0 is a number. An entry whose folder is gone is skipped and leaves its number
      to the next. Of a terminal that ended just before a quit from outside (#180), the
      number is saved only if no terminal in the list has it, and of two such, the one
      that ended later keeps it. Going back to an older remora drops the numbers, nothing
      worse: it reads the file as before.
    - Shown as a bright neutral box at the start of the title, on every tile and in focus.
      No hue: hue says state (decision 74) or worktree.
    - `Ctrl+Shift+0` never reaches remora on Windows with its default settings: it is the
      system's key for switching to the Japanese input method (found with a test window
      that sent it to itself; `Ctrl+Shift+5` and `Ctrl+0` arrived). `0` on the board works.
    Not verified: real key events in the window, and the keys in browsers on macOS and
    Linux.
    Step 2 (#185): a row at the top lists the numbered terminals in the order of their
    numbers, each with its number's box, its light and its name; none while no number is
    given. On the board it stands under the header, which keeps its counts and notes on
    a line of their own; in focus over the terminal, which gives up that row (as for the
    band of pinned items). Names are cut, the longest first and all to one length, down
    to four letters; below that the row shows numbers and lights alone, so ten always
    fit. A line under the selected one. A click opens it: the row is laid out again
    from the list as it is, with where and how large the last frame drew it
    (`Ui::row_at`), so a number moved since opens the terminal that has it now.
112. **A run without a saved list hands its terminals over at a restart** (#186). A run
    started with `--fresh` or `-- COMMAND` writes no `sessions.json`, and a restart left
    `--fresh` out "to bring everything back": the next remora read the list of an earlier
    run, so this run's terminals were lost and old ones came back. An update restarts the
    same way.
    - Such a run writes `handover.json` in the state folder at a restart, in the format
      of the saved list. The next remora gets `--fresh` and `REMORA_HANDOVER`, picks the
      terminals up, removes the file and goes on as a fresh run: it hands over again at
      its own restart, and the earlier list stays as `--fresh` promises. A handover that
      is missing or damaged starts nothing and says so; it never falls back to the list.
      A handover left over (no restart started this remora) is removed, never picked up.
    - A run with a saved list restarts as before: same arguments, no handover.
    - `-- COMMAND` is left out for the next remora, with what follows it: that terminal
      is ended and not run again (decision 106), and the others come back. An update that
      restarts by itself once idle must not run `remora -- ./deploy.sh` twice.
    - The list is written when the restart is decided (`decide_restart`), while window,
      listener and programs all still run. If it cannot be written, the restart is taken
      back, the header says why with the file and the system's error, and remora goes
      on; `persist` is not frozen, so a run with a list keeps saving. `ctl restart`
      writes once before it answers, so the caller hears the refusal. It is written again
      as remora ends; if that fails, the first one stands. This also closes the failed
      write that was ignored before, for runs with a list too.
    - `REMORA_HANDOVER` is read and removed first thing in `main`, before any terminal
      starts: a remora started from one of its terminals must not look for a handover.
    - The hub gets the file from `main`/`app` (`server::pick_up`), never from the state
      folder itself: a scenario holds no lock there, and hub tests must not write there.
    - The update that brings this is still restarted by the old code: a `--fresh` run
      loses its terminals that one last time.
    Not verified: the window's own restart path (the same calls as `serve`).
113. **What stands on the board comes back until the user closes it** (#189, decided by
    the owner). `persist` wrote the list without programs that had ended, and only a quit
    asked for counted the last 5 s: whatever ended more than 5 s before remora did was
    lost, at a logout too (shells end at once, an agent takes seconds to save).
    - A terminal whose program ended and that is still on the board counts as running
      in the saved list, with no time limit, until the user closes it. Its conversation
      is the one that ended at most 5 s before the terminal did (`LEFT_BEFORE_END`),
      measured against the terminal's end, not against now. `RECENTLY_ENDED` stays for
      what already left the board (#180).
    - A program that ends in front of the user leaves the board only if they typed into
      it in the 10 s before (`TYPED_BEFORE_END_MS`): `exit`, `/exit`, Ctrl+D and Ctrl+C
      are all typed. Otherwise nobody asked it to end: it stays, says "ended" (on its
      tile, and in focus on the title line), and the first rule applies. Not the exit
      status: on Windows `taskkill /F` on `cmd` gives 1 and so does `exit 1`, and an
      agent that saves and ends with 0 at a logout looks like `/exit`.
    - Typing is what `Session::write` gets, from the session's clock, less mouse reports
      (SGR, X10, UTF-8) and focus reports; a paste counts, and so do arrow keys a wheel
      sends on the alternate screen, which cannot be told from keys. The terminal's own
      answers to a program's questions go to the pty from the reader thread and never
      pass `write`; a test keeps it so.
    - A program of its own (`Kind::Other`, `remora -- COMMAND`) leaves in front of the
      user as before and is never saved. Closed by the user or by `close_when_ended`: as
      before.
    - A conversation is saved once (`Session::claim_on`): where a program runs it, else
      where a program ended with it last; a terminal that only had it before gives way
      to both. The one that gives way comes back without a conversation.
    - Left: whoever types into a terminal and logs out within 10 s can still lose that
      one, if it ends more than 5 s before remora. A shell running `sleep 60; exit` in
      front of the user stays and comes back. One terminal too many is the better
      mistake.
    - Ended by itself (decision 109), remora now writes the list as it is, as a restart
      does: it is exactly what stands on the board. Before, what `persist` last wrote
      stayed, so a terminal closed in the 4 s before `serve` ended would have come back.
    - `remora shot` now reaps after each `wait:`, as the window's tick does, so a
      terminal that left is gone from the picture. A scenario terminal is a program of
      its own unless it says `shell`.
    Not verified: a real logout, and real keys in the window (they go through the same
    `write` as the browser view's).
