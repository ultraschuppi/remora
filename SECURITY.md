# Security

remora runs your terminals, and its local listener (the browser view and `remora ctl`)
can type into them. A hole there can mean someone else's keys in your shell, so please
report it privately.

## Reporting

Use **Report a vulnerability** on the repository's Security tab (GitHub's private
vulnerability reporting). Please do not open a public issue or pull request for it.

Say what an attacker needs (a page open in your browser, another user on the machine,
a crafted file or terminal output), what they get, and the steps or a scenario that
shows it. remora has one maintainer, so an answer may take some days. A fix lands on
`main` with credit unless you would rather not be named.

## What counts

remora is built to keep the rules below. A way to break one of them counts:

- remora's listeners bind 127.0.0.1 only. Without the key they give out only the browser
  view's own files, which hold nothing about the user, and take no input. remora's own
  listener refuses a request whose Host (and, for the browser, Origin) header does not
  name it; while an outside address is set, it also refuses any request that carries a
  proxy's headers. The second listener, for requests from outside, is open only while an
  address is set with `remora outside`. It refuses every request whose Host (and Origin)
  is not that address, that lacks the login set for it, or that is marked as public, and
  it never takes `remora ctl`.
- remora never sends keys to a terminal on its own; input comes from the user's keys.
- Output from a program, a hook or a team program must not make remora run a command,
  write a file outside its data folder, or show a secret it was handed.
- `remora update` only fetches and builds the checkout it came from, and never waits
  for a password.

## Versions

remora is built from source and has no releases. Fixes go to `main`; update with
`remora update` or `git pull` and a rebuild.
