# Remora: behavior

> **History, not a to-do list.** This file describes an earlier app that remora was rebuilt from.
> remora is now cross-platform, owns its terminals (no tmux) and has grown its own way.
> What it does today is in the README and `docs/decisions.md`; see CLAUDE.md for how these files are used.

The companion of `2026-12-18-remora-open-source-design.md`. It says what the app does, not how.
It holds no code and no company names. Names of skills, labels, channels, stages and tools here
are examples or setup-file values, never core constants.

Clean-room rule: build only from the design file and its three companions (this file, the
provider contract, the interfaces). Never open, search or ask about an earlier
implementation of Remora.

Each rule below becomes at least one test. "Sends nothing" means: no outside call, and the user
sees why.

## 1. Hard rules

1. **No writes to GitHub or Slack**, except these, each with its own guard (section 9):
   the `gh` login (started by the user with Enter on the gh login row); one review (approve or
   comment) on another person's PR; enabling auto-merge (squash) on the user's own PR; one reply
   in a followed Slack thread; closing an issue that the board shows as a ticket row. Never
   reopen, edit, comment on issues; never merge; never turn auto-merge off.
2. **Keystroke guard.** Keys go to a terminal only after a fresh check, right before the send:
   the pane still holds the same Claude session id and the same Claude pid, and the session still
   waits on that prompt. For a line of free text, "waits" means idle at its input: the newest hook
   event is the `Stop` the user saw (only an idle-prompt notice or a `SubagentStop` may follow),
   no prompt is open, and the screen shows an empty input box. Any failed check: send nothing.
   Keys the user types into a terminal view are not keys the app sends.
3. **No `--force`, no `--delete-branch`** in any call, with these exceptions: a login CLI that
   needs `--force` to renew (provider business); user free text that is passed as data (a first
   prompt, a link), never as a flag; the force remove of a worktree after a refusal and a second
   confirm.
4. A destructive or uncertain action fails closed.
5. **Secrets** (Slack tokens, the Claude OAuth token, provider secrets) are never printed, logged,
   put in an error or sent to the UI. They reach `curl` or `security` only on stdin, never as an
   argument.
6. **`~/.claude/settings.json`:** the app edits only its own entries, keeps the content and order
   of every other entry, writes with two-space indent, atomically.
7. **Tests** never touch the real settings file, Keychain, Slack, tmux, git writes or `ps`. Every
   outside call goes through one runner that tests replace. Exceptions: the PTY tmux client of the
   terminal area, the login-shell PATH probe, the PTY tmux client of a web terminal. No test
   starts these.
8. **Provider writes** follow the safety contract of the design spec: plan first, confirm (Enter
   or a typed word), fresh check of the version token right before the send, never resend an
   unsure result. A request with a hidden value or a big payload is confirmed only after the user
   opened its details at its current version. A secret is never shown, also not in a summary.
9. **Web server** binds `127.0.0.1` only, refuses any other `Host`, and every `/api/` call needs
   the key, including the web terminal routes (they write keys into tmux). A remote listener, if
   rebuilt: off by default, HTTPS only, one allowed host, passkey sessions, CSRF token on every
   `POST` but pairing and login, which keep their code and challenge checks. Off means the port is
   closed.
10. **Answers to a question** go only through the app's own hook, only with answers the user
    submitted for that exact prompt (session id + tool use id), never after the prompt is answered
    elsewhere or closed.
11. An app self-update (if one exists) never replaces the app after a failed build or check, and
    never restarts while a write or a typed answer is in flight.

## 2. Lights

Worst light wins.

| Light | Means |
|---|---|
| red | The user must act. |
| blue | Turn done, not seen yet. Only a group is blue; its unseen session gets a bell. |
| yellow | Something runs. Wait. |
| green | Moves without the user, or done. |
| grey | Parked: quiet draft, hold label, idle, plain terminal, no events yet. |
| grey `?` | The source failed. Never show an old value. One exception: a failed GitHub poll keeps the last good read for 5 min, with the notice "GitHub not reachable, showing the last read"; then `?`. |
| dim pulsing dot | The source has not answered yet. The header lists the sources still loading. |

Lights are CSS shapes, no emoji: a hollow ring for red, a check for done, a filled dot for the
rest, `?` for unknown, a pulsing dot for loading (still under reduced motion).

## 3. Sessions

A tmux pane is a Claude session only when its command is `claude` or a version number like
`2.1.331`. Hook events never make a pane Claude. Known other agents (codex, gemini, aider,
opencode, cursor-agent, amp, goose) show as "other agent", grey, not counted.

| State | Light | Source |
|---|---|---|
| permission prompt | red | hook `Notification` with `permission_prompt` |
| question | red | hook `PreToolUse` with `AskUserQuestion` |
| plan | red | hook `PreToolUse` with `ExitPlanMode` |
| asks you | red | hook `Stop` whose last message starts with a fixed phrase (`Question for you:`), no prompt after it |
| working | yellow | `UserPromptSubmit` or `PostToolUse` after the last `Stop` |
| watching | yellow | `Stop`, and the transcript has a background task with no end line |
| idle | grey | `Stop` |
| done, unseen | by state + bell | the turn ended after the pane was last shown |
| no events yet | grey, dim text | Claude command, hook installed, no event; not counted |
| hook not installed | grey `?` | Claude command, no hook |
| gone | row removed | pane not in the pane list |

- A newer event always beats an older one for the same session. Events from before the tmux
  server started are dropped (pane ids restart at `%0`).
- "Last shown" lives in memory only. A pane read for the first time counts as shown then.
- Cards on the row (display only; keys still go through the guards): permission (tool, short
  summary, `y` allow, `n` deny, Enter open); question (count and first question); plan (first
  line, heading marks trimmed); asks you (text after the phrase, at most 1000 chars, tokens
  masked, `i` answer). A card with no text does not show. A row with a card has no reason line.
- State tag at the row end: red `asks · <tool>`; yellow tool and file of the last tool event;
  blue `unseen`; else dim "finished", "watching" or the reason. Never command or message text.
  The cursor row adds age and cost.
- Title: the `/rename` name from the transcript, else the pane title (without its status mark,
  not the default app title), else the window name.
- Subagents: `SubagentStart` (session id, agent id, type) and `SubagentStop`; label, type and
  model from the subagent meta file next to the transcript. Running is yellow; done shows a check
  and folds away after a short time. A contract test feeds a recorded real event.
- Cost per session from the transcripts.

## 4. Board

- Groups are git worktrees (`git worktree list` of the home checkout and folders directly under
  the worktree root). A worktree shows only with a terminal, a PR, a provider row, or as the parent
  of one that shows. A pane goes to the worktree with the longest path that holds its folder. A pane
  in a linked worktree the board does not list (another repo, a nested worktree) gets that
  worktree as its group. Panes in no worktree go to "Terminals" at the bottom. A failed worktree
  read shows "Worktrees not read" and no groups.
- Parent worktrees: a worktree goes under the worktree of the session that created its PR or ran
  `git worktree add` with its path, else under the worktree whose name is the longest `<name>-`
  prefix of its name. `P` picks a parent by hand ("Automatic", "No parent", or a group; no cycle,
  must be live); a hand pick beats the rules.
- "Other PRs": PRs no worktree, branch or session owns. A virtual group, moveable, can sleep.
  Finished PRs fold into one line ("76 merged · 56 not tested"). `x` hides a PR and stores its red
  problems as stable words; it comes back when a new red problem shows. "hidden (N)" fold; forgotten
  after 14 days unlisted. `p` adds a PR by link or `owner/repo#N`.
- "Helpers": sessions started by a launcher (`L`): paste a link, pick a matching launcher from the
  setup, a Claude tab opens with its prompt and model. The prompt is built again right before the
  call. Title "label: link", or for a public Slack thread, the first words of its first message.
- Sleep: a sleeping group is hidden; `z` shows it. Red does not wake it; the header still counts
  its waiting and red items.
- Header counts: waiting, working, red, watching, unread; "all quiet" when all zero.
- `u` "needs me": only red groups or groups with an unseen session. `g` jumps through red rows,
  then unread rows, in a cycle; group headers are skipped.
- `/` filter: every word must match, any order, over session, group, branch, PR title, `#N`,
  thread text. Merged and hidden PRs show as plain rows while filtering.
- Text zoom 0.8 to 2.0, saved.
- The cursor belongs to the user. Only Enter or a click shows a row in the terminal area. The
  shown pane (read every 0.5 s) moves the cursor only when it changes or the terminal area gets
  focus.
- Changed files: `git status --porcelain=v1 -z` every 10 s per worktree. `N files` on the header,
  a fold with a tree of changed files only (folders first, single-child chains joined). Stops at
  200 ("200+"). Failure: one grey `?` row. Enter on a file opens a diff view (untracked as added,
  at most 512 KB).
- Ticket rows: an issue a PR links (`Refs`, `Closes`, `Fixes`, `Resolves`) or the worktree names.
  No light. An `epic`-labelled issue gets no row, only a mark on the group. States: open; done
  (open, every linking PR merged: close offered with `C`); checking; closed (dim). A ticket guessed
  from a name has no `C`.
- Nudges: one dim suggestion line from state already read ("merged and tested Nd ago, sleep?",
  "green and idle Nd, move down?"). Display only, stored nowhere.
- Every row has a kind glyph (asterisk session, `>_` terminal, PR, thread). The cursor row shows
  its Enter action at the right edge.
- No emoji. Marks are small CSS shapes with a role and an aria-label. The cursor is a tint; no
  hover tint.

## 5. PRs

- Without a setup file: open, draft, review state, CI, conflict, merged, closed. No stages.
- With a setup file: stages and their facts are CEL rules there. Each open PR is in exactly one
  stage. A "deployed" stage compares the merge commit with a deployed SHA from a named workflow
  (compare API). A kept 404 for a compare pair gives `?` until the deployed SHA changes.
- Problems (worst light wins): red for CI failed by this PR (a failure also on the base branch does
  not count, unless the setup says so), conflict (`DIRTY`), changes requested, unresolved review
  threads, a stop phrase in the linked thread; yellow for behind, CI running, review pending; grey
  for a hold label.
- Linked thread: the PR body holds a line with a setup-defined prefix and a Slack link; the first
  such line counts. Thread conventions (a "done" reaction, a reply prefix of the steward, stop
  phrases) are setup values. Read through all pages, at most 5, in a 7-day window.
- Phrase drift: wherever the app matches a phrase that a skill writes, a test reads the phrase
  from that skill file, so a reword breaks the build. Prefer a label, reaction or prefix over
  free wording.

## 6. Keys and flows

| Key | Does |
|---|---|
| Enter / double click | show the pane in the terminal area and focus it; on a PR or thread, open it |
| `j` `k` / arrows | move; never show |
| `y` `n` | allow / deny a permission prompt (keystroke guard) |
| `i` | type one line to an idle session (line guard) |
| `c` | new worktree: name line (empty gives `scratch-<unix seconds>`; text with a space is a first prompt and the name is generated), first prompt line, model list; then fetch main, `worktree add --no-track -b <name>`, new tmux window with Claude |
| `o` | new Claude tab in the worktree of the cursor row: prompt line, then model |
| `O` / `B` | plain shell beside / below the shown pane |
| `r` | rename a worktree in the app's store only (no git call) |
| `x` | on a pane: close after a confirm; on a PR: hide; on a worktree: remove after a confirm |
| `P` | parent picker |
| `\|` | move the pane beside the shown pane, or back to its own window |
| `F` | open the worktree folder in the editor |
| `L` | launchers |
| `p` | add a PR |
| `C` | close a ticket (confirm) |
| `s` | sleep a session (only when its newest event is a `Stop`); wake resumes it in its folder |
| setup keys | `[actions.<key>]` start a skill in a new window or split beside the builder pane |
| `u` `g` `z` `/` | needs me, next attention, asleep, filter |
| `,` | settings: new sessions Background (default) or Front; screen reader mode; board and terminal text size; per-login check on/off |
| Cmd+[ / Cmd+] | view history back / forward (also Cmd+Option for keyboards that need Option, and mouse side buttons); 50 views, memory only |

Rules shared by the create flows: one create of a kind at a time; a failed call shows an error and
never retries; names are trimmed plain branch names (no `/`, no `--force`, no `--delete-branch`);
a prompt is trimmed, at most 4000 bytes, no NUL, no leading `-`; no tmux server means "Open the
terminal area first."; Background opens with `-d` and keeps the focus.

Pane title bars (`pane-border-status top`): `[x]` close, `[>]` shell beside, `[v]` shell below,
`[|]` break out (only with more than one pane). A click hits only the shown, unzoomed window, only
the border row, only inside the pane width, only on a button's columns. Each action reads the pane
list again before it acts.

Terminal links open only as plain `https://` with a host, no whitespace or control character, at
most 4096 bytes.

## 7. Logins

Rows for `gh` and for Slack in the core; providers add more. Red when signed out or refused,
yellow when it ends within an hour, grey for an unknown Keychain error. Enter runs the login, only
on a key press. While it runs, the row says "<cli> login running, finish in the browser", and a
second Enter does nothing. A tool that is not found: the call fails naming the tool, the row is
grey. Slack refreshes its token 15 min before it ends; a refused refresh makes the row red.

## 8. Ask (`?`)

A read-only question to a cheap Claude model about the board. Exactly one call shape:
`claude -p --restricted --strict-mcp-config` with a fixed small model, a small budget cap,
`--permission-mode dontAsk`, fixed allow and deny tool lists, stream JSON output, the question on
stdin, `--resume <uuid>` on a follow-up. The fence is the call itself. An opt-in contract test
against the real `claude` shows that a chained write and a `--yes` command are refused.
"Continue" opens `claude --resume <uuid>` in a new tmux window named `ask: …`, only when no turn
runs.

## 9. Guards

Each item is a test. Each listed case sends nothing.

### Runner

- One runner for every outside call. It refuses by default; each allowed shape is exact.
- `gh`: reads only, plus the write shapes below. Refused: any other mutation (also auto-merge off
  and merge), another review event, an extra or changed argument.
- Slack: reads, plus the reply and search shapes below.
- The OAuth sign-in token POST (authorization code or refresh body, no client secret).
- Claude usage: one `curl` GET to the usage endpoint, both header lines on stdin; the token from
  `security find-generic-password -s "Claude Code-credentials" -w`. Not in arguments, errors or
  board JSON; a token with a newline is refused.
- Every unknown tool, and every cloud CLI, is refused.

### Keystrokes and lines

- Keystroke: wrong session id, wrong pid, prompt already answered, terminal gone.
- Plan keystroke: the above, plus a changed label, plus choice 3.
- Line: wrong session id, wrong pid, session working, prompt open, terminal gone, newline in text,
  empty text.
- The screen is `capture-pane -p`. A line goes on stdin into a named buffer (`load-buffer -`),
  then one bracketed paste (`paste-buffer -p -d`), then Enter. Typed text is never a tmux argument.
  A failure after the load counts as unsure.

### Answer hook and submit

- Hook gives no output with: no terminal env, no app, no matching `PreToolUse`, timeout, app gone,
  another prompt.
- Submit writes nothing with: a closed prompt, no hook, a missing answer, an unknown question, bad
  option picks, bad free text, a duplicate question.
- Answer files are mode 0600, keyed by session id and tool use id.

### Hook install

- Other hooks unchanged; install is idempotent; removal leaves only foreign entries.

### tmux

- Only on the app's own socket. Allowed verbs: list panes (excluding web sessions), display
  message, select window by session-scoped id, select pane, has-session, capture-pane,
  send-keys `Enter` / `Escape` / one digit, load and paste a named buffer, join-pane and break-pane
  for `|`, kill-pane, the name-restore pair for `|`, and the create shapes.
- `kill-pane -t %N` only after a fresh pane list shows `%N` and the tmux server start is the one
  the row showed.
- Create shapes: `new-window -t main: -c <abs dir> -n <name> -P -F #{pane_id} -- <abs claude> ...`
  (with `-d` only for the Claude shapes), `split-window -h -d -t %N ... -- <abs claude> /<skill>
  <PR url>`, and shell shapes with no command (`new-window -n shell`, `split-window -h|-v -d`).
- Refused: another socket, another verb, `kill-pane -a`, another key or buffer, an extra argument,
  an argument ending in `;`, a target that is not `%N`, a new window without `-t`, `#` in `-c` or
  `-n`, a relative `-c`, a bad model, `--resume` outside the ask and wake shapes.
- Wake: `claude --model <m> --resume <uuid>` only for a session in the asleep list and only in the
  folder the list holds for it.

### git

- Reads (with `--no-optional-locks`): status porcelain, worktree list, for-each-ref of one branch,
  diff with `--no-color --no-ext-diff --no-textconv -- :(literal)<file>`.
- Writes: `fetch --no-tags origin <branch>`, `worktree add --no-track -b <name> <root>/<name>
  origin/main`, `worktree add -b <head> <root>/pr-<n> origin/<head>`, `worktree remove <dir>`,
  `worktree remove --force <dir>`. Never `branch -d/-D`, never `worktree prune`.
- Remove: not the main worktree, not an unlisted path, not after a failed list.
- Force remove: only after a refused normal remove and a second confirm that lists the open
  terminals (with window names, for the eye only) and the changed and untracked files (at most 8
  shown, all compared). No force when another linked worktree is inside the folder. Right before:
  the same worktree, the same panes, the same server start, the same files. Each pane is killed
  only while the pane set is the listed one; after the last kill a fresh read must show no pane and
  the same files. `--force` only when files changed. Never twice. A new terminal or file during the
  kills stops it.
- Create with an existing local branch of the head, or a live worktree on it: nothing.

### PR review (rule 1)

- Shape: `gh api graphql -f query=<addPullRequestReview> -f id=<PR id> -f commit=<40 hex>
  -f event=APPROVE|COMMENT -F body=@-`, body on stdin.
- Only after a confirm, only for a PR the board shows as waiting on the user, only for the head
  commit the user saw in the details.
- Sends nothing: no confirm, details not loaded or not the ones on screen, a PR not waiting, a PR
  in `checking`, a changed head or PR id, closed or merged, a failed fresh read, an empty comment.
- Unsure: `checking` until a later read; an unsure comment stays `checking` until the head changes.

### Auto-merge (rule 1)

- Shape: `enablePullRequestAutoMerge` with `mergeMethod: SQUASH` and `expectedHeadOid`, empty
  stdin.
- Fresh read right before: same PR, open, not draft, auto-merge off, same head, author is the
  current `gh` account.
- Sends nothing: `checking`, moved head, draft, closed, already on, another author, a `gh` account
  that is not the author (also a read with no viewer), a failed or partial fresh read, a resend.
- Unsure: `checking` until a read shows auto-merge on or the head changes.

### Issue close (rule 1)

- Shape: `closeIssue` with `stateReason: COMPLETED`, empty stdin.
- Only for a closable ticket row, for the `updatedAt` the user saw. Fresh read: same issue, open,
  same `updatedAt`, no `epic`, every linking PR merged. After that read the board must still show
  it closable. A PR the latest poll does not show counts as not merged. No close while the PR read
  failed, runs, ran since the row was read, or shows a kept old read.
- Unsure: `checking` until a read shows it closed; each poll reads a `checking` issue.
- Refused: reopen, update, comment, another reason, an extra argument, a bad id, non-empty stdin.

### Slack reply (rule 1)

- One `chat.postMessage` thread reply to a followed thread in a public channel, only after the user
  typed it and pressed Enter. Body on stdin, only `token`, `channel`, `thread_ts`, `text`, in that
  order.
- Right before: a fresh read shows the same newest message as the card. Else send nothing and show
  the new message.
- Sends nothing: Slack off (no Keychain read either), a thread not followed, a private channel, a
  thread never read, empty text, a line break (also U+2028, U+2029), a channel-wide mention
  (`<!channel>`, `<!here>`, `<!everyone>`, `<!subteam^…>`), a failed fresh read, a resend.
- Never `reply_broadcast`, `chat.update`, `chat.delete`, `reactions.add` or any other write.
- Unsure (timeout, failure after send began, or an answer that is neither `ok: true` with a `ts`
  nor `ok: false` with a refusal word): `checking` until a read shows a message of the user newer
  than the send start and newer than the pre-send newest message; else until restart.
- Search: `assistant.search.context` with only `token`, `query`, `channel_types=public_channel`,
  `limit=20`, optional `cursor`.
- Sign-in: OAuth with PKCE S256 and a `state` check, callback on `127.0.0.1` only, no client
  secret, minimal scopes (history, public search, `chat:write`). A wrong state, a Slack error and a
  bad code give no token. The Keychain save is one exact `security -i` line. A new sign-in forgets
  the old user id; an unsure send of the old account stays unsure.

### Web

- Wrong `Host`, no key, wrong key, and `GET` on a write route each give no data and no change.
- The web terminal routes need host and key too.
- Key: 32 hex in the data folder, mode 600, made once, remade if bad.
- Remote (if rebuilt): plain HTTP, wrong host, no session, an ended session, a removed passkey, a
  missing CSRF token and the localhost key each give nothing. Tail needs a session and `GET` and
  refuses a bad handle. A used, expired or wrong pairing code registers nothing. The keystroke and
  line guards hold through the remote routes. Off closes the port.

### Providers

- No plan, no confirm. A changed version token at check: send nothing. A `typed:<word>` confirm
  without the word: nothing. A resend after unsure: nothing. A provider marking output as secret:
  not logged, not in the UI. A provider asking the core for tmux, a GitHub write or Slack: refused.

### Data honesty

- A failed source gives grey `?`, not the last value (GitHub: the 5-minute exception).
- A sleeping group's red item stays asleep, and its folded line shows red when `z` shows it.

### Contract tests

- Recorded `tmux capture-pane` screens and `git worktree list --porcelain -z` output.
- Recorded hook events, also `SubagentStart` and `SubagentStop`.
- Skill phrases read from the skill files.

## 10. Screens

Keep a script that renders fixture boards in headless Chromium and saves screenshots, so a UI
change can be checked without the real app. Fixture data uses made-up names only.

## 11. Slack: how the previous version did it

Input for the phase 3 decision, not a design to copy. It says what worked, what was fragile, and
which limits any new approach must keep. Section 9, "Slack reply", still binds.

### Sign-in

- No own Slack app. The previous version borrowed the **public client id** of an AI assistant's
  Slack app that the workspace already had installed, with a user-only OAuth v2 flow: PKCE S256,
  a `state` check, a team parameter to pick the workspace, no client secret, redirect to a fixed
  `localhost` port `/callback`, 300 s to finish in the browser.
- Scopes: `channels:history`, `search:read.public`, `chat:write`. User token only, no bot token.
- Rotating user token: the access token lives 12 h, the app refreshes it 15 min before it ends.
  The refresh token is single use, so one refresh at a time (a lock), and the new pair is saved
  before the old one is dropped. On `invalid_auth`: refresh once, retry once. After 30 days
  without a refresh: sign in again (row red).
- Keychain: service `<app>`, account `slack-user`, value
  `v1 <expires_ms> <access> <refresh> [scopes]`, written with one `security -i` line on stdin.

### Two kinds of thread

**A. Team review threads, linked to a PR.** The team posts each PR for review as a root message
in one channel. The app reads that channel with `conversations.history` every 10 s, 7 days back,
`limit=200`, at most 5 pages. A root counts if it holds a PR URL and is not a broadcast reply.
Replies are fetched again only when the root's `reply_count` or `latest_reply` changed. How a PR
finds its thread, strongest first:

1. a PR-body line with a setup-defined prefix and the thread permalink (for example
   `Review thread: <permalink>`);
2. the newest root that starts with a setup-defined prefix (the agent's own posts) and names the
   PR;
3. the newest root that names the PR.

The thread then feeds facts to the setup rules: reactions on the root, messages (with a bot flag),
labels, the last text of the agent, and whether a human wrote after the agent. Setup rules turn
these into a stage or a problem (for example a "done" reaction, a stop phrase).

**B. Followed assistant threads.** Threads where the user talked to an AI assistant in Slack. The
app found them with `assistant.search.context`, query `from:<@me> <@assistant_user>`, every 60 s,
at most 3 pages; the user can also paste a thread link to follow it. Lights: red when someone
else mentioned the user after the user's last message and after the last time the user marked it
seen; yellow when the thread has had no message for a set time (a user setting, default 4 h);
green otherwise. The card shows the messages after the user's newest one, or, with none, the root
and the last 5. From the card the user replies (the guarded send), opens the thread, marks it
seen, or unfollows it.

### Setup keys used

`[slack]` with `channel`, the agent's root prefix, `assistant_user`, the PR-body link prefix. No
key: no Slack rows, no Slack calls, no Keychain read.

### What was fragile

- A borrowed client id: the owner can rotate or restrict it at any time, and the consent screen
  names someone else's app.
- A fixed callback port: a busy port breaks the sign-in.
- A token of another workspace shows only as grey rows, with no clear message.
- Search can be off for a workspace or a plan. Then mechanism B is empty, with no error.
- Links used a fixed workspace host. Build them from the `team` answer instead.
- Linking by root text prefix breaks when someone posts by hand. The PR-body line is the strong
  link; keep the text match only as a fallback.
- The 7-day window drops long reviews.
- No backoff on `ratelimited` (`Retry-After`).

### Limits for any new approach

- User token only, the minimal scopes above, one write (`chat.postMessage` reply), the guards of
  section 9.
- Tokens only on stdin and in the Keychain. Never in a log, an error, the UI or an event.
- Slack off means no call and no Keychain read.
- A failed read is grey `?`, never the last value.
- Options for the core: its own app manifest with a client id the user brings (the user or the
  workspace admin installs it), or no Slack in the core and Slack only through a provider. A
  provider gets no Slack write through the core (provider contract, section 9).
