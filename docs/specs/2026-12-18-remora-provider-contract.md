# Remora: provider contract

> **History, not a to-do list.** This file describes an earlier app that remora was rebuilt from.
> remora is now cross-platform, owns its terminals (no tmux) and has grown its own way.
> What it does today is in the README and `docs/decisions.md`; see CLAUDE.md for how these files are used.

The third companion of `2026-12-18-remora-open-source-design.md`. It fixes the wire format between
the core and a provider. It replaces "the exact wire format is the builder's call" in the design
file. A team's provider is built against this file by other people at the same time as the core,
so both sides need the same text. Change it only by a new `protocol` number, and write the change
down here.

All names in examples are made up (`acme`, `widget`, `box`). Stage names are setup-file or
provider values, never core constants.

Why this shape: the first real provider needs four kinds of company data on the board. Each kind
is listed below with the fields it needs. The protocol is generic, but it must carry all of them.

1. **Switches with a state per stage**, which the user pins to a worktree group. A change goes
   through a request that other people approve (no direct flip).
2. **An approvals inbox**: requests by other people that the user acks, and own approved requests
   that the user runs.
3. **Metric rows** with a one-hour sparkline, per stage, which a session adds from inside its
   worktree. Read-only monitor rows next to them.
4. **Resource rows** under a session, found from ids that the session mentioned.

Plus login rows for the provider's own CLIs.

## 1. Transport

- The core runs the provider command once per call. No long-lived process, no socket.
- Request: one JSON object on stdin, then stdin closes. Reply: one JSON object on stdout.
  stderr goes to the log, cut to the last 20 lines, never to the UI.
- Every request has `"protocol": 1` and `"call": "<name>"`. A reply with another protocol number
  is an error.
- Exit code 0 with valid JSON: the reply counts. Anything else: the call failed. For a read this
  means grey `?` (section 6). For a write it means `unsure` unless the reply says `refused`
  (section 5).
- Time limits: `describe` 5 s, `rows` 30 s, `login.status` 10 s, `login.run` 300 s,
  `action.plan` and `action.check` 20 s, `action.run` 60 s, `cli` 30 s. Over the limit: the core
  kills the process group. Reply size cap: 4 MiB.
- The provider runs with the user's login-shell environment and its own credentials. The core
  passes no secret to it.
- Calls of one provider run at most 4 at a time. A `rows` call for a source never overlaps the
  previous `rows` call for that source.

## 2. `describe`

Called at start and when the setup file changes.

```json
{"protocol": 1, "call": "describe"}
```

```json
{
  "protocol": 1,
  "name": "Acme",
  "stages": ["test", "staging", "live"],
  "logins": [{"id": "acme", "label": "acme", "every_s": 300}],
  "sources": [
    {"id": "switches", "kind": "staged", "every_s": 60, "pinnable": true,
     "picker_label": "Pin a switch"},
    {"id": "inbox", "kind": "inbox", "every_s": 60},
    {"id": "metrics", "kind": "series", "every_s": 15, "context": ["groups"]},
    {"id": "boxes", "kind": "resource", "every_s": 60, "context": ["session_text"]}
  ],
  "cli": [{"name": "metric", "help": "metric add --name <n> --filter <f>"}]
}
```

- `stages`: order is the provider's (left to right on a row). The core shows them and never
  interprets them. The inbox sorts by this order reversed (the last stage first).
- `context`: what the `rows` request of this source carries (section 3).
- `cli`: subcommands that the core forwards as `<app> <provider-id> <name> ...` (section 7).

## 3. `rows`

```json
{
  "protocol": 1, "call": "rows", "source": "switches",
  "groups": [
    {"id": "g1", "path": "/Users/me/src/app-wt/feature-x", "branch": "feature-x",
     "prs": ["owner/repo#7"], "pins": ["widget.new-header"]}
  ],
  "sessions": [{"id": "s1", "group": "g1", "text_ids": ["2f1c…-uuid"]}],
  "seen": {"widget.new-header@live": "2026-12-01T10:00:00Z"}
}
```

- `groups` is always sent: every worktree group with path, branch, linked PRs and the pins of this
  source. A pin whose group is gone moves to a group named after the source (`"switches"`), and
  the core sends it there.
- `sessions` only for a source with `context: ["session_text"]`. The core does not send
  transcripts. It sends **dashed UUIDs** found in the session's and its subagents' messages and
  tool inputs (not tool results), oldest mention first, a repeated one moved to the end. A message
  with more than 20 UUIDs adds none.
- `seen`: the core's per-cell "seen" times (section 4.1), keyed `<row id>@<stage>`.

Reply:

```json
{"protocol": 1, "rows": [ ... ], "stage_errors": {"staging": "timeout"}, "candidates": ["…"]}
```

- `stage_errors`: a stage that failed as a whole. The core shows every cell of that stage as grey
  `?`, never an older value.
- `candidates`: for a `pinnable` source, the keys the picker offers.
- `events` (optional): see section 8.

Every row has `id` (stable, unique in the source), `group` (a group id, or omitted for the
source's own group), `light` (`green` `yellow` `red` `grey` `unknown` `pending`), `title`, and
optional `detail` (one line), `link` (plain `https://` URL, rules of section 5 of the behavior
file), `secret_fields` (field names the core must not log or show). Then per kind:

### 4.1 `staged` (switches)

```json
{"id": "widget.new-header", "title": "widget.new-header", "light": "yellow",
 "detail": "owner: team-a · ends 2027-01-31",
 "cells": [
   {"stage": "test", "state": "on", "light": "green", "updated_at": "2026-12-10T08:00:00Z"},
   {"stage": "staging", "state": "targeted", "targets": 3, "light": "yellow",
    "pending": {"kind": "change", "turns_on": true, "acks": 1, "required_acks": 2,
                "created_by": "x@example.com", "expires_at": "2026-12-19T00:00:00Z"}},
   {"stage": "live", "state": "missing", "light": "grey", "publish": "behind"}
 ],
 "actions": ["request"]}
```

- `state`: `on`, `off`, `targeted`, `missing`, `failed`, `loading`. `publish`: `live`, `behind`,
  `unknown` (shown as a small mark).
- `pending_unknown: true` when the provider could not read the requests of that stage. The cell
  keeps its state and shows `?` for the request part.
- The core marks a cell **changed** when `updated_at` differs from `seen`. Enter on the cell
  marks it seen. The seen time is set when the user pins the row.
- **Settle and unpin** is the provider's call: a row may carry `settled: true` (for example: on
  in all stages, nothing pending, quiet for a week). The core unpins a settled row only from the
  source's own group, never from a worktree group, and only when every field is known.
- Staged rows do not count for the group's light.

### 4.2 `inbox` (approvals)

One board row with counts, plus a full view on a key.

```json
{"id": "inbox", "title": "approvals", "light": "red",
 "counts": [["live", 2], ["staging", 0], ["test", null]],
 "items": [
   {"id": "req-81", "stage": "live", "kind": "change", "summary": "widget.x on → off",
    "reason": "rollback", "created_by": "y@example.com", "acks": ["z@example.com"],
    "required_acks": 2, "expires_at": "…", "version": "2026-12-18T04:59:00Z",
    "mine": "ack", "run_mode": "auto", "payload": "…", "big": false, "hidden": true,
    "link": "https://acme.example/requests/req-81"}
 ]}
```

- `null` in `counts`: that stage failed (`?`).
- `mine`: `ack` (someone else's request, the user can ack) or `run` (own approved request, the
  user can run it).
- `run_mode`: `auto` (the last ack runs it), `explicit` (the creator runs it), or `null`. The
  core tags an item where this ack is the last one (`acks + 1 >= required_acks`): `runs now`,
  `last ack` or `might run`. When any marked item is not `explicit`, the confirm says that an ack
  can run the action and that other people can ack at the same time.
- `big` (payload over 40 lines or an array over 20 items) and `hidden` (the provider masked a
  value): the user must open the item (`link`) before it can be marked. The core records the
  `version` that was open. A different `version` at confirm time means open again.
- `checking: true`: the provider is not sure a write went through (section 5). Not markable.
- Marks stay inside one (stage, kind) pair. The actions are `ack` and `run` only.

### 4.3 `series` (metrics and monitors)

```json
{"id": "m-3", "group": "g1", "title": "api errors/min", "light": "green",
 "stage": "staging", "stages": ["test", "staging", "live"],
 "series": {"start_ms": 1797566400000, "step_s": 60,
            "points": [0, 2, null, 1, "… 60 values"], "last": 1},
 "monitor": null}
```

- 60 points, one per minute, the last full minute minus one (late data). `null` is no data.
  `last` is the newest point. No unit: the title says what it counts.
- `stages`: when present, `h` and `l` switch the row's stage. The core sends the chosen stage in
  the next `rows` request as `"stage_choice": {"m-3": "live"}`.
- `series: "loading"` or `"failed"` instead of the object. A good read older than 5 min shows as
  loading.
- `monitor`: `"active"`, `"paused"`, `"unknown"` or `null`. A monitor row is read-only.
- **Marks**: the core draws marks on the sparkline for events in the last 67 min of the same
  group: PR merges (core knows) and provider events of kind `change` (section 8).

### 4.4 `resource` (rows under a session)

```json
{"id": "2f1c…-uuid", "session": "s1", "title": "load test box", "light": "yellow",
 "detail": "staging · Updating", "link": "https://acme.example/boxes/2f1c…"}
```

- Only ids the request carried. An id the provider knows is not one of its resources: reply
  `{"id": …, "not_mine": true}`. The core stores that and never sends the id again, unless the
  user adds it by hand (section 7).
- The core shows the first 4 under a session and folds the rest into `+N more`. Keys: copy id,
  open link, hide, hide everywhere, move to another group. Resource rows do not count for the
  group's light.

## 5. Actions

Same three calls for every action: `action.plan` → confirm → `action.check` → `action.run`.

```json
{"protocol": 1, "call": "action.plan", "source": "switches", "row": "widget.new-header",
 "stage": "staging", "action": "request", "input": {"target": "on", "reason": "ship it"}}
```

```json
{"protocol": 1, "plan": {
   "title": "Request: widget.new-header on staging, off → on",
   "lines": ["Needs 2 approvals", "Reason: ship it"],
   "confirm": "enter", "version": "opaque-token"}}
```

or `{"protocol": 1, "refused": "Already on. Change it in the Acme UI."}` (shown as is, one line,
no send).

- `confirm`: `enter` or `typed:<word>`. The provider picks it per target (for example
  `typed:live` for the last stage). The core shows the plan text verbatim and waits.
- `input` fields come from a small form the action declares in `describe` (`"actions":
  [{"id": "request", "row_kind": "staged", "fields": [{"name": "reason", "max": 500,
  "one_line": true}, {"name": "target", "choices": ["on", "off"]}]}]`). The core checks the
  limits before `action.plan`.
- `action.check` gets the same request plus `"version"`. Reply `{"ok": true}` or
  `{"changed": "<why>"}`. Changed or failed: send nothing, show why.
- `action.run` gets the same request plus `"version"`. Reply:
  - `{"result": "done", "id": "…", "link": "…"}`
  - `{"result": "refused", "why": "…"}`: surely not done (validation, auth, the provider's own
    guard). May be tried again by the user.
  - `{"result": "unsure", "why": "…"}`: anything else, including a timeout. The core never sends
    it again. The row or item shows `checking` until a `rows` read shows it in a definite state.
- For a batch (inbox marks), `action.run` carries `"items": [...]` and replies per item:
  `{"done": [[id, status]], "refused": [[id, why]], "unsure": [[id, why]]}`.
- A provider is expected to dry-run its own write inside `action.plan` and to compare it with the
  real write in `action.run`. The core cannot see this; the provider's docs must say it does.

## 6. Logins

`login.status` → `{"state": "ok" | "ends" | "gone" | "unknown", "ends_in_s": 2400, "text": "acme
login expires in 40m"}`. The core shows a row only when the state is not `ok`. `ends` is yellow,
`gone` red, `unknown` grey. `text` must be built from fixed words and numbers, never from command
output (it can hold a token): the core cuts it to 80 chars, one line.

`login.run` runs only after Enter on the row. While it runs the row says "<label> login running,
finish in the browser", and a second Enter does nothing. Errors show as the fixed text
"login failed, try again". The user can switch each provider login off; then no call, no row.

## 7. CLI forwarding and the user's adds

`<app> <provider-id> <name> <args...>` (from a terminal or a skill) calls the provider:

```json
{"protocol": 1, "call": "cli", "name": "metric", "args": ["add", "--name", "x"],
 "cwd": "/Users/me/src/app-wt/feature-x", "group": "g1"}
```

- `group`: the deepest worktree group that is the cwd or a parent of it, or `null`.
- Reply `{"exit": 0, "out": "…"}`. The core prints `out` and exits with `exit`.
- The provider keeps its own store of what was added (for example metric definitions per group).
  The core keeps only pins, hides, seen times and the `not_mine` list, in its data folder.
- One core-side add: `<app> resource add <provider-id> <id>` from a worktree adds an id to the
  session list of that group, also an id the provider said `not_mine` for before.

## 8. Events

A `rows` reply may carry events that the core appends to the steward event files of the PRs in
that group (interfaces file, section 1):

```json
"events": [{"group": "g1", "kind": "change", "text": "widget.new-header turned on in staging"}]
```

Kinds the core accepts from a provider: `change` (a switch changed state, or changed without a
request), `request` (a new pending request on a row of that group). The core adds `at` and `pr`.
Text is one line, at most 200 chars.

## 9. Core rules for every provider (tests)

- A failed or late read is grey `?`. Never the last value. Each stage fails on its own.
- No plan, no confirm. No check, no run. A changed version: nothing.
- `typed:<word>` without the word: nothing.
- An unsure result is never sent again, also not after a restart (the core keeps the `checking`
  list in its data folder until a read clears it).
- `secret_fields` and anything the provider marks hidden: not logged, not in the UI, not in an
  event.
- A provider asking for tmux, a GitHub write or Slack: refused (it has no call for it).
- A provider that hangs, crashes or answers garbage: its rows go grey, the board keeps working.
- An example provider in the repo (made-up data, all four kinds, a login, one action) is the
  contract test.
