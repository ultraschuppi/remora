# Remora: interfaces that outside tools use

> **History, not a to-do list.** This file describes an earlier app that remora was rebuilt from.
> remora is now cross-platform, owns its terminals (no tmux) and has grown its own way.
> What it does today is in the README and `docs/decisions.md`; see CLAUDE.md for how these files are used.

The fourth companion of `2026-12-18-remora-open-source-design.md`. A team's skills, scripts and
provider already talk to Remora through the strings and files below. The new app keeps them, so
those tools keep working. If a name must change, keep the old one working for one release or
bump a version number, and write the change in the repo's changelog: the team updates its tools
from that list.

`<app>` is the app name constant (design file, decision 6). `<data>` is the data folder: an app
default under the user's home, or the `<APP>_DATA_DIR` environment variable when set (tests and
a second instance use it).

## 1. Event files (what an agent session reads)

An agent that drives one PR (here: a "steward" session) waits on events that the app writes.

- Path: `<data>/events/pr-<N>.jsonl` for a PR of the main repo of the setup file,
  `<data>/events/pr-<owner>-<repo>-<N>.jsonl` for another repo.
- One JSON object per line, **in this field order**: `{"at":<ms>,"pr":<N>,"repo":"o/r","kind":"…","text":"…"}`.
  `repo` only for another repo. Skills cut lines with plain text tools on `"at":`, so the order
  and the compact form (no spaces) are part of the interface.
- Kinds: `ci_red`, `ci_green`, `review`, `conflict`, `decision`, `stage`, `merged`,
  `slack_reply`, `slack_reaction`, `request`, `change`. `text` is one line, at most 200 chars,
  no secret. `slack_reaction`: a setup-named reaction was added to the PR's review root (a
  reviewer can ask for work with a reaction and no reply; only this event wakes the agent).
  `request` and `change` come from providers (provider contract section 8).
- When: on the PR poll (about once a minute), only for PRs that have an event file. The first
  read of a PR is the baseline and writes nothing. At most 500 lines; then the oldest go.
- Handshake: the agent creates the empty file (`touch`) to subscribe. No `<data>/events/` folder
  means "the app is not running here, poll yourself". A file that stays empty for 2 min is normal
  (nothing happened).

## 2. tmux

- Socket: `tmux -L <app>`. Skills check that they run inside it with `$TMUX` containing
  `/<app>,`.
- A skill starts a helper session in a new window:
  `tmux -L <app> new-window -d -c <worktree> -n "<label> <PR>" "claude … \"/<skill> <PR> <brief>\""`.
  The window name has no `#`. The app shows that window on the board, in the group of
  `<worktree>`, without any other step.
- A split beside the current pane: `tmux -L <app> split-window -t $TMUX_PANE -c <worktree> …`.
- Worktree of a PR helper: `<root>/pr-<N>`. The app groups it with that PR.

## 3. Claude Code hooks

The app installs its own entries in `~/.claude/settings.json` (behavior file, hard rule 6). Each
entry is `<bin> hook # <marker>` with timeout 5 s, except the answer hook.

- Events: `Notification`, `Stop`, `UserPromptSubmit`, `PostToolUse`, `SessionStart`,
  `SessionEnd`, `SubagentStart`, `SubagentStop`, `PermissionRequest`, `PreToolUse` with matcher
  `AskUserQuestion`, `PreToolUse` with matcher `ExitPlanMode`.
- Answer hook: `PermissionRequest` with matcher `AskUserQuestion`, `<bin> hook answer`, timeout
  1800 s (design file, decision 1).
- Fields kept from the hook input: `session_id`, `name`, `tool_name`, `tool_input` (cut),
  `notification_type`, `message`, `tool_use_id`, `agent_id`, `agent_type`, `reason`, plus `at`.
  Stored in `<data>/hook-events.jsonl`, rotated at 5 MB.
- Terminal identity: `TMUX` + `TMUX_PANE` give `tmux:%N`. Other terminal apps can add their own
  env vars; a session without one shows on the board but gets no keystrokes.

## 4. What counts as a question or a start

Skills are written to trigger these, so keep them:

- Only `AskUserQuestion` shows as a question card (with options).
- A `Stop` whose last message starts with `Question for you:` makes the session "asks" (red).
- A first prompt of the form `/<skill> <PR>` links the session to that PR (the skill names come
  from the setup file, `actions`).
- Prompt markers that change where a new session opens: a line `hand-off: new-tab`. Brief lines a
  skill reads, which the app passes through untouched: `umbrella: …`, `orchestrator: …`,
  `local-review: on`, `builder: uds:<socket>`.

## 5. CLI

The binary inside the app bundle (`/Applications/<App>.app/Contents/MacOS/<app>`) is also the
CLI. Skills call it by this full path. Running it with an unknown subcommand must not start a
second app.

- `<app> version`
- `<app> config check <file>`: errors with line numbers, exit 1 on error.
- `<app> explain [<pr>] [--setup] [--json]`: per PR the facts and the rule that decided each stage
  and problem (reads the running app over the web API).
- `<app> hook` and `<app> hook answer`: the hook commands of section 3.
- `<app> <provider-id> <name> …`: forwarded to a provider (provider contract section 7). This
  replaces built-in provider commands of the previous version (for example a metric add).
- `<app> resource add <provider-id> <id>` (provider contract section 7).

## 6. Local web API

- `127.0.0.1:<port>`, default 4791, `Host` must be `127.0.0.1:<port>` or `localhost:<port>`.
- Header `x-<app>-key` with the key in `<data>/web-key` (32 hex, mode 600).
- `GET /api/state` (the board as JSON, for scripts and agents), `GET /api/explain`,
  `/api/term*` (the web terminal), `POST /api/dismiss/<n>` and `POST /api/undismiss/<n>`.
  The JSON shape of `/api/state` may change; say so in the changelog.

## 7. Data folder

`<data>` holds: `events/`, `hook-events.jsonl`, `choices.json` (user settings), `remora.log` or
`<app>.log`, `settings.json`, `web-key`, the provider store files of the core (pins, hides, seen
times, `not_mine`, `checking`). Outside tools only read `events/` and `web-key`.

## 8. Setup file features a team file uses

A team's setup file (`<app>.toml`) uses all of these. The schema is the builder's (design file,
decision 3), but each feature must exist:

- `extends = "<path or URL>"` and `off = [ … ]`: a personal file builds on the team file and
  switches single parts off.
- `repo`, a deploy workflow name, release workflows.
- `facts`: named CEL expressions over PR data: `state`, `draft`, `review_decision`, `merge_state`,
  `labels`, `copilot_requested` (a bot review was asked for), a "tested" comment match, `files`,
  `checks`, `unresolved_threads`, `base_failures`, deploy state, and `thread.*` (behavior file,
  section 11).
- `stages`: ordered, each with a CEL rule; the first that matches wins. A team uses about eight
  (draft, bot review, human review, ready to merge, merged, deployed, tested, done).
- `problems`: CEL rule + light + short text.
- `thread`: the review-thread rules (behavior file, section 11).
- `attention`: what makes a group red or yellow beyond the problems.
- `actions.<key>`: `skill`, `needs_project` and how it opens (new window or split).
- `launchers`: `id`, `label`, `match` (a pattern with holes for a pasted link), `command` with
  holes `{url}`, `{mode}`, `{text}`, `modes`, `model`.
- `[slack]`: behavior file, section 11.
- `[[providers]]`: provider contract.
