# remora on a machine of its own

Some people run their agents on a machine of its own, called *the box* below, and work on
another. A small computer in the basement or the desktop next to the office laptop works.
Then a closed lid or an empty battery no longer stops an agent in the middle of a turn. The
box carries the builds and the load. An agent that goes wrong reaches the box's user, not
your mail and browser sign-ins.

remora runs on the box, where the agents run. Your other machine only looks and types,
through the browser view and a private network you already have. This page sets that up
with [Tailscale](https://tailscale.com). Any HTTPS proxy on the box that only your
machines can reach works the same way. Only the refusal of public requests is made for
Tailscale.

remora's listener still binds 127.0.0.1 only. No port of remora's is open to the network:
the proxy on the box takes the requests and hands them on.

## Setting it up

On the box, with Tailscale signed in to your network and HTTPS certificates turned on
for it (in Tailscale's admin console, under DNS):

    tailscale serve --bg 47391

`47391` is remora's port; `remora ctl link` shows the one it uses. Tailscale now serves
remora at `https://box.<your-network>.ts.net`, with a real certificate, to the devices in
your network only. Then tell remora that address and the one login that may use it, the
login Tailscale shows for you, usually your email address:

    remora outside https://box.example.ts.net --login me@example.com
    remora ctl link --outside

The second command prints the link to open on your other machine. That machine needs
Tailscale and a browser, but not remora. Keep the link private. It holds the key, and
whoever has it and is in your network as that login can type into your terminals.

Through that address remora also:

- needs the key, as it always does. The login is an extra check on top of the key, never
  a replacement for it: a program on the box could send the login header too.
- lets in only requests that Tailscale marks with that login, so a person the box was
  shared with is kept out even if they have the link.
- refuses anything Tailscale marks as from the open internet (Funnel), whatever the mark
  says.
- refuses `remora ctl`, which works on the box itself only.

While an address is set, the key stays the same across restarts, so a bookmark keeps
working. The view reconnects by itself after the laptop sleeps, after a change of network
and after remora restarts.

- `remora ctl new-key` makes a new key. Every view open now is cut off, and the old link
  is refused from then on. Use it when a link may have got out.
- `remora outside off` takes the address away, and the kept key with it. A new key cuts
  off every view at once. `remora outside` shows what is set.

remora keeps the address in `outside.json` in its state folder. It keeps the key in
`web-key` next to it, readable by your user alone: mode 600 on macOS and Linux. On Windows
the file has one access rule, your user's, and none inherited from the folder. With an
address set, `remora serve` no longer prints the link with its key, in case its output
ends up in a log. `remora ctl link` prints it.

## The box itself

- **No sleep.** A box that sleeps stops its agents just as a laptop does. On Windows set
  sleep to "Never" when plugged in (Settings, System, Power). On macOS turn on
  preventing automatic sleep while the display is off (System Settings, Energy, or
  Battery, then Options). Turning the screen off is fine.
- **Signing in after a reboot.** remora runs in a signed-in session, on Windows and macOS
  alike. After a reboot, for example after a system update, someone has to sign in on the
  box before remora starts again. To start remora at sign-in, put it among the programs
  that start then: the Startup folder on Windows (`shell:startup`), Login Items on macOS,
  or your desktop's autostart on Linux.
- **A user of its own.** Give the agents a user of their own on the box, with access to
  what they work on and nothing else, rather than an administrator's account.
- **Updates.** `remora auto-update on` pulls, builds and restarts remora by itself once
  no agent is in a turn (see the guide). A box that is always busy may wait long for that
  moment. `remora ctl restart --when-idle` asks for it as well.
- **Dev servers.** A web server an agent starts on the box listens on the box. To open it
  from your other machine, give it an address of its own, for example
  `tailscale serve --bg --https=8443 3000` for a server on port 3000 (`tailscale serve
  --help` has the details for your version). remora's address
  lets only remora through.

## Names become public

A certificate for `box.<your-network>.ts.net` puts that name into a public log of
certificates ([Tailscale's note](https://tailscale.com/docs/how-to/set-up-https-certificates)). Anyone
can read there that a machine of that name exists in a network of that name. Pick names
that you do not mind being seen.
