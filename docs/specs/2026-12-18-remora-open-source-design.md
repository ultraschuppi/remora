# Remora, open source: design

> **History, not a to-do list.** This file describes an earlier app that remora was rebuilt from.
> remora is now cross-platform, owns its terminals (no tmux) and has grown its own way.
> What it does today is in the README and `docs/decisions.md`; see CLAUDE.md for how these files are used.

Status: approved approach (option 1, core first, then parity). Date: 2026-12-18.
Working name: Remora. The name is not checked for conflicts yet.
Companions: `2026-12-18-remora-behavior.md` (what the app does, rule by rule),
`2026-12-18-remora-provider-contract.md` (the provider wire format) and
`2026-12-18-remora-interfaces.md` (the files, strings and commands that outside tools use).

## Why

Remora started as a side bar and is now a full IDE for agents and the signals that their work
creates. It holds the agents' terminals (its own tmux), their worktrees, diffs and changed files.
It shows Claude Code sessions with their subagents and prompts, PRs with CI and reviews, release
stages, Slack threads, tickets and metrics, with a light on each item, so one person can run many
agents at once and see which one needs them. Build the new app as this IDE, not as a side bar.

Goal: a normal open-source app with **no company knowledge in it**. A team adds its own flows
through a setup file and an extension (a provider) that the team owns and keeps in its own repo.

## Clean room

This app is a clean-room rebuild. Build only from this file and its three companions. Never
open, search, fetch or ask about an earlier implementation, and never ask the user to paste from
one. If the four files leave a behavior open, decide it and note the call in the repo.

Until the user says the repo goes public: it stays private, with no license file.

## Goals

1. A generic core that works for any developer who runs Claude Code in tmux on macOS, with no
   setup file at all.
2. All team- or company-specific behavior comes from two places, both outside the core:
   - the **setup file** (`remora.toml`: repo, release stages, CEL rules, launchers, skill
     actions, Slack channel), and
   - **providers**: external programs that add login rows, item rows and guarded actions.
3. A team gets its company features (approvals, metrics, internal logins, environment rows)
   through a setup file plus its own provider.
4. The safety rules of the behavior file hold, and the core enforces them for every provider (see
   "Provider safety contract").

## Non-goals

- Linux or Windows. macOS first. Do not block a later port, but do not build for it.
- Other agents than Claude Code.
- A plugin system that runs code inside the app (no dylibs, no JS plugins). Providers are
  processes.
- A marketplace or plugin discovery.

## Anti-goals (a failure even if it works)

- Any company name, URL, Slack id, user id, skill name, default stage name or internal tool name
  in the repo, also in tests, fixtures and docs. Test fixtures use made-up names.
- A provider that can send keys to a terminal, write to GitHub or Slack, or skip a confirm. Only
  the core does writes it knows; a provider does only its own declared actions, through the core's
  confirm flow.
- Shipping a company's OAuth client or app registration in the core.
- Any code, text or structure taken from an earlier implementation.

## Approaches considered

1. **Fresh core + provider protocol (picked).** New repo, generic core. Company specifics are
   providers (external programs, JSON over stdio) plus the setup file. Keeps the core generic and
   still lets a team hook in its own tools.
2. **Fork and strip an earlier version.** Ruled out: not clean room.
3. **Config only, no providers.** Smallest, but a team loses approvals, metrics and environment
   rows that it uses daily.

## Architecture

A proven shape; change it only for a clear reason:

- `core/` Rust crate: all logic, all outside calls through **one runner** that tests replace.
  Board state is built from sources and is pure and testable.
- `src-tauri/`: the thin Tauri 2 shell.
- `src/`: TypeScript UI, keyboard first.
- Data folder: `~/Library/Application Support/<app>/`. Log file with the newest N lines.

### Core features (no setup file needed)

- Claude Code sessions via hooks that the app installs into `~/.claude/settings.json` (only its own
  marked entries; keep every other entry and their order; write atomically; back up once).
- Session states and lights. Rules in the behavior file.
- Answer prompts: allow or deny a permission prompt, answer an `AskUserQuestion` through its own
  hook, approve a plan, send one line to an idle session. All behind the keystroke guard.
- The app's own tmux server (`tmux -L <app>`): terminal area, panes, new windows.
- git worktrees as groups: list, create (with a Claude tab), remove (force only after a refusal
  and a second confirm), changed-files tree, diff view.
- GitHub PRs through `gh`: own PRs, PRs linked to worktrees, PRs added by hand, review state,
  CI, conflicts, threads. Release stages from the setup file.
- CEL rules from the setup file (`facts`, `stages`, `attention`, `launchers`, `actions`),
  `config check` and `explain` CLI commands.
- Sleep, pins, folds, filter, "needs me" view, keys line.
- Event files for local PR stewarding (`events/pr-<N>.jsonl`): the app appends PR, CI, review
  and thread changes, so a Claude session can wait on the file with Monitor.
- Claude cost per session from transcripts.

### Provider protocol

A provider is an executable named in the setup file:

```toml
[[providers]]
id = "acme"
command = "~/.local/bin/remora-acme"
```

The core runs it once per call (no long-lived process), with a JSON request on stdin, and reads
one JSON reply from stdout. Timeouts, size caps and exit codes are core rules. Calls:

- `describe` → what the provider offers: login checks, row sources (with poll interval), actions.
- `login.status` / `login.run` → a login row (green / yellow "ends soon" / red).
- `rows` → rows for a source: id, group hint (worktree path, PR, session, or a provider group),
  light, text, detail, optional sparkline points, optional link.
- `action.plan` → the dry run of an action: the text the user confirms, plus an opaque
  `version` token of the thing it acts on.
- `action.check` → a fresh read right before the write: still the same `version`?
- `action.run` → the write. Reply: done, failed, or unsure.

The wire format is fixed in `2026-12-18-remora-provider-contract.md`. A team builds its provider
against that file at the same time as the core, so change it only with a new protocol number.

### Provider safety contract (enforced by the core)

Generalizes hard rules 1, 4, 5 and 8 of the behavior file:

- Each action declares a confirm level: `enter`, or `typed:<word>` (for example `typed:live`).
  The provider says which level a given target needs; the core shows the question and waits.
- The core always calls `action.plan` first and shows its text. No plan, no confirm.
- Right before `action.run`, the core calls `action.check` with the confirmed `version`. Any
  difference or failure: send nothing, say why.
- An unsure result is never sent again. The row shows `checking` until a later `rows` read.
- Every action, refusal and result goes to the log. Providers never get secrets from the core,
  and the core never logs provider output that the provider marks as secret.
- A provider cannot reach tmux, GitHub writes or Slack through the core. The runner refuses it.

### Setup-file keys

Skill actions bind to keys in the setup file (`[actions.<key>]`: skill, options, new window or a
split beside the builder pane). The core has no hard-coded skill keys.

## Phases

Each phase ends usable.

0. **Repo and guards.** Private repo, Tauri 2 skeleton, the runner with its refusal list and its
   tests, CI. No feature before the runner exists.
1. **Core.** Sessions, hooks, prompts and the keystroke guard, tmux terminal area, worktrees,
   PRs through `gh`, setup file + CEL, lights, log. Done when the user works a full day in it, with
   Claude and PRs only.
2. **Providers.** Protocol, safety contract, a tiny example provider in the repo (made-up data)
   for tests and docs. Company providers are built elsewhere, not in this repo.
3. **Slack. Open: the builder decides.** Input: behavior file, section 11 (how the previous
   version did it, what was fragile, the limits). A generic integration (its own app manifest, a client id
   that the user brings), or none in the core with Slack left to providers. Either way, the Slack
   guards and token rules of the behavior file apply.
4. **Web.** A worktrees page first: one page lists worktrees, each opens a page with its tmux
   panes in a browser terminal (one tmux client per tab). A board web view and a remote listener
   (phone, passkeys) are optional, designed fresh, and follow hard rule 9.
5. **Parity rest.** Ask (`?`), PR review and auto-merge writes, ticket close, launchers, the rest
   of the keys. Each write comes with its guard and tests.

## Decisions from the builder check

Marked *(call)* where the spec author decided without the user. Change them if they are wrong.

1. **Hooks and answers.** Hook commands (`<app> hook ...`) append events to files in the data
   folder, and the app reads them. Allow and deny, plan approval and the line send are tmux
   keystrokes behind the keystroke guard. `AskUserQuestion` is answered by the app's own
   `PermissionRequest` hook (matcher `AskUserQuestion`, timeout 1800 s). The hook blocks and waits
   for an answer file that the app writes, mode 0600, keyed to the session id and the tool use id.
   If the app is gone, the hook times out, or no answer comes, the hook prints nothing, and Claude
   asks in the terminal as usual. Sessions outside the app's tmux still show from their hook
   events, but they get no keystrokes.
2. **No setup file = the plain flow.** PR rows show open/draft/review/CI/conflict and
   merged/closed. No release cells, no stage hints, no Slack channel. Stages exist only in a setup
   file. `typed:<word>` is a provider convention; the core knows no stage names.
3. **The setup schema is the builder's** *(call)*. Keep it small and documented. `config check`
   reports errors with line numbers; `explain` shows per PR the facts and the rule that decided
   each stage and problem.
4. **Rows are pull-only** *(call)*. The `rows` request carries the board context: worktree paths and
   branches, PR refs, and, for a source that asks for it in `describe`, the session texts. The
   provider never calls the core. An `unsure` action clears on the first `rows` read after the send
   that shows the item in a definite state. Until then, the row says `checking`.
5. **Providers are trusted, like any CLI the user installs** *(call)*. A provider runs with the
   user's login-shell environment and can run its own subprocesses. It uses its own credentials.
   The safety contract binds the core path: what the core sends, when, after which confirm. The
   core cannot stop a provider that writes behind its back. The docs say this plainly.
6. **Builds: local ad hoc signed builds until the repo is public** *(call)*. No notarization or
   update channel before phase 4. The app name is one constant (bundle id, data folder, tmux socket
   `-L <name>`), so a rename is one change.
7. **Tests from the behavior file** *(call)*. Each guard item becomes a test. The app starts with
   clean data.
8. **The no-company-names check lives outside the public repo** *(call)*. Phase 0 adds a CI step
   that greps for patterns from a CI secret or private variable, so the list never shows in the
   repo. Before going public, run it locally with the full list.

## Left to the builder

- Repo name and folder. The owner is decided: the user's personal GitHub account. Private until
  the user says otherwise.
- The Slack approach (phase 3).
- UI structure. Keyboard first; a dense list with lights on the left of a terminal area.
- Test order beyond the guard tests.
