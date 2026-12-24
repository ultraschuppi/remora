# Team programs: protocol 1

A team program is a program the user names. It brings remora data that only a team can know,
without remora holding any team's code or names. remora runs it, shows its answers and never
trusts them beyond what this text allows. Agreed in #66.

Protocol 1 has three kinds of data:

- **Logins** of the team's command-line tools that are about to end, so that an agent does not
  fail in the middle of a turn. A person logs in again with one command.
- **Switches**: a feature switch with a state per stage. remora shows every pinned switch on
  its worktree's heading, quietly, and a word of news when one changed since the user last
  looked, or when a change request waits.
- **Alerts**: whether something fires for a service, per stage (#135). Shown like a
  switch, with a mark of its own when it fires.

Not in protocol 1: writes of any kind (requests, approvals), metric lines (see "Later" at the
end), rows under a session.

## Where the program is named

`team-programs.json` in remora's state folder. Only the user's own file counts:

```json
[{"id": "acme", "command": ["acme", "remora"]}]
```

- `id`: letters, digits and `-`, unique in the file. remora uses it in what it shows and keeps.
- `command`: the program and its first arguments. remora adds nothing to it except for a login
  (see below). It runs with the user's rights, in remora's state folder.

A repository's `.remora/` never names a program: a cloned repository would then run code on the
user's machine. A repository can say in its README which program to add.

remora reads the file at start and when it changes. A broken file names no programs, and the
header says once that it could not be read.

## Transport

- remora runs `command` once per call. It writes one JSON object to the program's stdin, then
  closes stdin. The program writes one JSON object to stdout and exits.
- Each request has `"protocol": 1` and `"call"`. Each reply has `"protocol"`.
- A reply counts when the program exits with 0, stdout is one JSON object, and its `protocol` is
  1. Anything else is a failed call. Every value of a failed call shows as `?`, never the last
  good value.
- A reply with another protocol number is said once in the header
  (`acme speaks protocol 2; remora knows 1`). After that its values show as `?`.
- remora reads stdout and stderr in full while the program runs, so a program that writes much
  never blocks on a full pipe. stdout is read up to 1 MiB; a longer reply is a failed call.
- stderr goes to remora's log, cut to its last 20 lines. It is never shown on the screen.
- Time limits: `describe` 5 s, `login.status` 10 s, `items` 30 s. remora stops a program that
  takes longer, and the call has failed.
- remora passes no secret to the program. The program uses its own credentials.
- At most one call of each kind runs at a time for each program. A slow call is not started
  again while it runs. A hanging or crashing program never slows the board down.

## `describe`

At start and when `team-programs.json` changes.

```json
{"protocol": 1, "call": "describe"}
```

```json
{"protocol": 1, "name": "Acme",
 "logins": [{"id": "acme-sso", "label": "acme sso"}],
 "items_every_s": 60, "logins_every_s": 300}
```

- `name`: how remora names the program on the screen.
- `logins`: the logins remora asks about. `id` is letters, digits, `-` and `.`; `label` is shown.
  A login id must be unique among all programs. remora uses the first one and says so in the
  header.
- `items_every_s` and `logins_every_s`: how often remora asks. remora asks no more often than
  every 60 s for either. Missing: 60 s for items, 300 s for logins.
- A program without `describe` (a failed call) is asked again on the next start or file change,
  and the header says that it failed.

## `login.status`

```json
{"protocol": 1, "call": "login.status", "login": "acme-sso"}
```

```json
{"protocol": 1, "state": "ends", "ends_in_s": 2400}
```

- `state`: `ok`, `ends` (soon; a person must log in again), `gone` (it ended), `unknown`.
- `ends_in_s`: with `ends`, the seconds left.
- The program refreshes a token that refreshes without a person inside this call, and then
  answers `ok`.
- remora shows nothing for `ok`. For the others one line in the header, built only from the
  label and the numbers, for example `acme sso login ends in 40m: remora login acme-sso`. It
  shows no text of the program here: a status output can hold a token.
- A failed call shows `acme sso login: ?`.

## Login

`remora login <login id>` starts `command` + `["login", "<login id>"]` in a new terminal of
remora, so that the user sees a device code or a browser prompt.

- The terminal opens in the user's home folder, belongs to no worktree, stands apart on the
  board and is shown in focus. It closes when the program exits.
- remora never starts a login by itself. Only the user's own `remora login` does.
- The next `login.status` shows the result. remora asks again right after the login program
  exits.

## `items`

```json
{"protocol": 1, "call": "items",
 "worktrees": [
   {"path": "/home/me/src/shop-wt/new-header", "branch": "new-header",
    "pr": {"repo": "owner/shop", "number": 7, "state": "merged",
           "merge_sha": "9b7c…", "merged_at": "2026-12-18T10:00:00Z",
           "thread": "https://chat.example.com/archives/C1/p2"}}
 ]}
```

- `worktrees`: the worktrees on the board that have a terminal (decision 39). `path` is the
  worktree's folder with `/` between its parts, on every system (`C:/src/shop-wt/new-header`
  on Windows). `branch` and `pr` only when remora knows them; `pr.state` is `open`, `draft`,
  `merged` or `closed`, and `merge_sha` and `merged_at` come only with `merged`. `thread` is
  the review thread's link from the pull request's body (`thread_line` in `.remora/pr.json`),
  when there is one.
- A program ignores keys it does not know. remora adds keys to the request within protocol 1,
  as it added `thread`.
- remora asks at once when a worktree with a terminal comes or goes, or when a worktree's pull
  request number or thread changes, and otherwise every `items_every_s`. With no such worktree
  it does not ask.
- The program keeps which items belong to which worktree, keyed by the worktree's path. A user
  or an agent adds them with the program's own command inside the worktree (for example
  `acme remora pin widget.new-header`) and removes them the same way. remora keeps no list of
  items.

```json
{"protocol": 1,
 "items": [ ...one per item... ],
 "stage_errors": {"staging": "timeout"}}
```

- `stage_errors`: a stage whose read failed as a whole. Every cell of that stage counts as
  `unknown`. The text after the stage goes to the log only.
- Each item has `id` (stable and unique in the program), `worktree` (a `path` from the request),
  `kind`, `title` and an optional `link`.
- An item whose `worktree` was not in the request is left out. An item of a kind remora does not
  know is left out: a later protocol can add kinds.

### Kind `switch`

```json
{"id": "widget.new-header", "worktree": "/home/me/src/shop-wt/new-header",
 "kind": "switch", "title": "widget.new-header",
 "link": "https://acme.example/switches/widget.new-header",
 "cells": [
   {"stage": "test",    "state": "on",   "changed_at": "2026-12-10T08:00:00Z"},
   {"stage": "staging", "state": "some", "changed_at": "2026-12-17T14:00:00Z",
    "pending": true},
   {"stage": "live",    "state": "off",  "changed_at": "2026-11-30T09:00:00Z"},
   {"stage": "extra",   "state": "unknown"}
 ]}
```

- `cells` in stage order. `stage` is only a word to show; remora knows no stage names.
  Send the same stages in the same order for every item, with a stage that has no such
  switch as `missing` rather than left out: on the board remora shows the states as marks
  without stage names, and they only line up that way.
- `state`: `on`, `off`, `some` (on for some users), `missing` (no such switch on that stage),
  `unknown`.
- `changed_at`: when that cell last changed (RFC 3339). Without it, a cell never counts as
  changed.
- `pending: true`: a change request waits on that stage.

### Kind `alert`

The alerts of one service that the worktree changes, per stage. The user pins it in the program,
like a switch.

```json
{"id": "alerts.widget", "worktree": "/home/me/src/shop-wt/new-header",
 "kind": "alert", "title": "widget alerts",
 "link": "https://acme.example/alerts?service=widget",
 "cells": [
   {"stage": "test",    "state": "quiet"},
   {"stage": "staging", "state": "firing", "changed_at": "2026-12-23T14:00:00Z"},
   {"stage": "live",    "state": "unknown"}
 ]}
```

- `cells` follow the rules of a switch: the same stages in the same order in every reply.
- `state`: `quiet`, `firing` or `unknown`. One cell stands for all alerts of the item on that
  stage: `firing` when at least one fires. Any other word counts as `unknown`, a switch's
  `on` too.
- `unknown` is for "could not ask". A program never sends `quiet` for a stage it could not read.
- `changed_at`: when the state last changed. A `firing` cell must have it; without it, it is
  never news. When another alert starts while one already fires, the program moves it
  forward, so that it is news again.
- The program smooths alerts that flap, remora does not: a program should hold `firing` until
  the alert has been quiet for a while it chooses.

### Kind `review`

Whose turn it is in the review of the worktree's pull request (#146). The program reads the
review thread with its own credentials; remora itself never reads the chat (decision 58).
Nobody pins it: a review is there once the pull request links a thread.

```json
{"id": "review.acme/shop.7", "worktree": "/home/me/src/shop-wt/new-header",
 "kind": "review", "title": "review",
 "link": "https://chat.example.com/archives/C1/p2",
 "state": "asks", "changed_at": "2026-12-24T09:48:00Z"}
```

- No `cells`: a review has no stages. `stage_errors` say nothing about it.
- `state`: `waiting` (the reviewer's turn), `points` (points are open, the agent's turn),
  `asks` (a question waits for a person), `done` (the reviewer is done) or `unknown` (the
  thread could not be read). Any other word counts as `unknown`. A program that cannot read
  the thread answers `unknown` for that item; it does not fail the call.
- `changed_at`: when the state last changed. It is required for `asks`: without it, an
  `asks` is never news. It moves forward when another question comes,
  so that it is news again.
- At most one per worktree. Only for an open or draft pull request; a program sends none for
  one without a `thread`.
- A review answers for the pull request named in the request. Once the worktree's pull
  request changes, remora shows none until the program has answered for the new one.
- No chat text reaches remora: only the state and the link.

## What remora shows for switches

The program sends data; remora picks the words, so the rule lives in one place.

- **Seen times.** remora keeps a seen time per `<program id>/<item id>@<stage>` in its state
  folder. The first time it sees a cell, the seen time is that cell's `changed_at`, so a new pin
  shows nothing new.
- **Changed.** A cell is changed when its `changed_at` is newer than its seen time.
- **Looking.** Zooming into a terminal of the item's worktree, in the window or in a browser
  view, sets the seen time of every cell of its items to their `changed_at`.
- **The word.** At most one word per item on the worktree's heading, the most pressing first:
  1. a change request waits: `widget.new-header: staging request waits`
  2. a changed cell (the furthest stage first): `widget.new-header: staging some`
  3. a cell is `unknown`, or the call failed, while the item had a changed cell or a waiting
     request before: `widget.new-header: ?`
  4. otherwise nothing.
- **Always there.** Every pinned item shows for as long as it is pinned, news or not (#132):
  nothing at all would look the same as a pin that did not take or a program that does not
  answer. An item without news gets a quiet word in the colour of the branch: its title, cut
  in the middle to 16 characters, and a mark per stage in stage order, `●` on, `◐` some,
  `○` off, `–` missing, `?` unknown (`widget.n…-header ●◐○`); one `?` when nothing is known,
  as after a failed call. The marks never give way.
- Quiet words come after the words of news. What does not fit is counted, `+2`, with ` ?`
  when one of those is not known (`+2 ?`); while a worktree has pins, the count is the least
  its heading shows.
- **In focus**, a band over the terminals shows each pinned item of the worktree on a line
  of its own, with every stage by name (`● test  ◐ staging  ○ live`): at most 3, then
  `+2 more`, those with news first, the others in the program's order. A stage with news
  is in the colour for news. Looking makes it seen at once, so the band keeps that colour
  until the user leaves focus; the word on the board goes.
- The words come after the pull request's badge. The first one keeps up to 32 characters
  before the branch and the whole badge do: what changed needs the user more than either.
  Where room is short, the title gives way in the middle and what changed stays whole
  (`billing…voices: live request waits`); a word whose title would be under 8 characters
  is left out. Without news, the first pinned item's quiet word keeps that room instead:
  the user pinned it.
- The item's `link` is for the full picture; the grid of stages stays there. remora keeps it
  but has no key to open it yet.
- None of it turns a tile red or counts as "needs you" (decision 15). Its words are plain text,
  in the colour for news.

## What remora shows for alerts

As for switches, with these differences:

- **Marks.** `▲` firing, `○` quiet, `?` unknown.
- **Seen times.** A cell that is `firing` when remora first sees it gets no seen time, so it is
  news until the user looks.
- **The word**, the most pressing first:
  1. a cell fires and was not seen (the furthest stage first): `widget alerts: staging fires`
  2. a cell that was firing is now `unknown`, or the call failed while it fired:
     `widget alerts: ?`, until it can be read again
  3. otherwise the quiet word with its marks, `widget alerts ○▲○`. An `unknown` cell always
     shows its `?` there.
- A cell that went quiet again is no news; only its mark changes.
- Across items on one heading: a firing alert, then a waiting request, then a changed switch,
  then a `?`.
- No red, and it does not count as "needs you" (decision 15).

## What remora shows for reviews

A review is a word on the pull request's badge, not on the heading or in the pin area:

| `state` | Word on the badge |
|---|---|
| `waiting` | `in review` |
| `points` | `review: points open` |
| `asks` | `review asks you` |
| `done` | none; `reviewed` still comes from the label |
| `unknown` | `review ?` |

- **A failed call** shows `review ?` for every review the program had, never the last good
  state. Without a program, or for a pull request it sends no item for, the badge says
  `in review` for a linked thread as before.
- **`asks`** is news on its first sight, as a firing alert is: the badge takes the colour for
  news (never over the colour of a failing check or of changes asked). Looking at the
  worktree takes the colour away; the word stays until the state changes, since looking does
  not answer a question in the chat. No red, and it does not count as "needs you" (decision 15).
- **The label wins.** Once the pull request has the ready label (`reviewed`), only `asks` still
  shows: a question to a person waits whatever the label says.
- **Short badge.** `review asks you` comes right after `conflict` and `changes asked`. The other
  words come last, where `in review` is, before `checks pass`.
- Merged or closed: no review word.

## Rules for any program

remora enforces these, with tests:

- A failed, late or garbled reply shows `?`. Never the last good value. A stage fails on its own.
- A hanging or crashing program does not slow the board down.
- A program cannot reach a terminal, keys or a GitHub write through remora: the protocol has no
  call for it.
- The program's text is shown on one line, with control characters removed. Stage words,
  labels and names are cut to 40 characters at the end. Item titles may be up to 60
  characters; a longer one is cut in the middle (`a.b.canCre…ConfigX`), since ids often
  differ only at the end.
- Only plain `https://` links with a host open, on a key of the user's, as in decision 50.
- The example program in `crates/remora/examples/team_program.rs` answers every call with
  made-up data, and misbehaves on purpose with a first argument (`hang`, `garbled`,
  `protocol2`, `fail`, `noisy`, `big`). `crates/remora/tests/team.rs` runs it: that is the
  contract test. Recorded replies of real programs, with made-up names, are in
  `crates/remora/tests/fixtures/team` and run there too.
- To see it on the board without a program: a scenario's `team` line (`scenarios/team.scn`).

## Later

- **Protocol 2: metric lines.** For each worktree, a number for the service it changes (errors
  per minute, a latency). The program says when a number needs a person (an alert word, the
  program knows the thresholds). After an event of the worktree itself, its pull request merged
  and deployed or a switch on it changed, the line also shows for a watch window (2 hours, for
  example): watching the number is then the step that waits on the user. Outside the window
  only the alert word shows. To be settled in its own ticket once protocol 1 works.
- A `forget` call, so that a key in remora can unpin an item.
