# Contributing

You are welcome to build on remora: other agents, other platforms, better terminal support,
a team program for your own tools. Bug reports and questions are welcome as issues at any
time.

## How remora is made

remora is built almost entirely by coding agents. A person gives the ideas and tries the
features; agents design, build, verify and review. That is how remora works and it is how
your contribution will be read: whether a person or an agent wrote it matters less than
what was checked, and by whom.

[CLAUDE.md](CLAUDE.md) holds the rules for everyone who changes the code. If an agent
works for you, have it read that file first; its checks are the ones your pull request
needs to pass.

## Fork, build, then share

1. **Fork the repository and build your change there.** Use it for a while. You do not
   need to ask first.
2. **When it works and others would want it, open a pull request.** Even if it never
   comes back here, your fork keeps it alive; say in its README what it adds.
3. **For something big, open an issue with a short sketch first.** Open questions are
   settled there before anything is built, which can save you work.

Pull requests are read when there is time, and some reviews are done by an agent working
for the maintainer. What is finished, verified and fits gets merged. What needs a lot of
back-and-forth, adds much to maintain or does not fit may be declined without a long
explanation. That says nothing about your work.

## What fits

remora answers one question: **which terminal needs me?** A change earns its place by
making that faster to see or to act on. When in doubt, it stays out.

- **No company code.** Nothing specific to one team or company goes into the core: no
  company names, internal URLs, tool names or stage names, also not in tests, scenarios
  or docs. A team's own data comes in through a [team program](docs/team-programs.md) or a
  launcher, which the team keeps in its own repository.
- **Cross-platform.** Windows, macOS and Linux. No tmux, and no shortcut on one platform
  without an equivalent on the others.
- **Honest lights.** A light never claims more than remora knows.
- **No HTML UI.** Everything is drawn by `render.rs`; the browser view is the same renderer.

## What a pull request that gets merged looks like

- **It does one thing.** No mass reformatting, no drive-by refactorings.
- **It passes the checks** (CI runs them too):

      cargo fmt --all
      cargo clippy -p remora -p remora-rahmen --all-targets
      cargo test -p remora -p remora-rahmen
      cargo xtask web      # when render.rs, gpu.rs, ui.rs, board.rs, keys.rs or web.rs changed

- **It shows what it does.** A change you can see comes with a scenario in `scenarios/`
  (new or extended) and the `remora shot` command that renders it, with the image in the
  pull request. A change in behaviour comes with tests next to the logic. See
  [docs/development.md](docs/development.md).
- **It says what a person tried.** Agents cannot press real keys in the window or run a
  real Claude Code session, and those are where remora breaks. Say what you tried
  yourself: which system, keys in the real window or only commands, a real agent or a
  scenario. "Not tried by hand" is a fine answer; it tells the reviewer where to look.
- **It updates the docs** users need: the README or [docs/guide.md](docs/guide.md), and
  [docs/decisions.md](docs/decisions.md) when you decide something a later change might
  undo by accident.

### Using AI tools

Using AI tools is expected here. A pull request is still yours, as a whole, whoever or
whatever wrote it:

- You own everything in it: that it works, that it is safe, that its licences fit (no
  code copied from projects with incompatible licences), and that it holds no private
  data, tokens or company names.
- You stand behind it when questions come up in review, and can answer them without
  asking your agent to guess.
- A `Co-Authored-By` line for the agent is welcome.

Pull requests that look generated and unchecked (invented APIs, changes the description
does not explain, unrelated edits, no scenario or test, no sign that anyone ran it) are
closed without discussion.

## Changes that get a closer look

Some code protects the user, and a mistake there lets someone else type into their
terminals. Changes to these are reviewed more strictly, and should say in the pull request
what they change and why it stays safe:

- The local listener (`server.rs`, `web.rs`): it binds 127.0.0.1 only and checks the key,
  Host and Origin before anything else.
- Input to terminals: remora never sends keys to a terminal on its own.
- Agent hooks (`hooks.rs`): remora never edits `~/.claude/settings.json` or any file
  outside this repository and its state folder, except through a command the user runs.
- Team programs (`team.rs`) and updates (`update.rs`).

Security problems go to private reporting, never to an issue: see [SECURITY.md](SECURITY.md).

## Reporting a bug

Please give the output of `remora --version`, your system, what you did, what happened and
what you expected. If remora was slow or stuck, the last lines of `remora.log` in the state
folder (see [docs/guide.md](docs/guide.md#state-folder)) help. Leave out anything private:
folder names, prompts and terminal output can hold more than you think.

## License

Anything you contribute is under the same licenses as remora, MIT or Apache-2.0 at the
user's choice, with no other terms (see the README).
