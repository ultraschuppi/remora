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

remora still listens on 127.0.0.1 only. No port of remora's is open to the network: the
proxy on the box takes the requests and hands them on. With an outside address set,
remora opens a second door for them, also on 127.0.0.1, on a port of its own (47392).
Whatever comes in there is from outside, whatever the request says about itself.

## Setting it up

On the box, with Tailscale signed in to your network and HTTPS certificates turned on
for it (in Tailscale's admin console, under DNS), tell remora the address and the one
login that may use it, the login Tailscale shows for you, usually your email address:

    remora outside https://box.example.ts.net --login me@example.com

Then point Tailscale Serve at remora's outside door, as an HTTPS proxy:

    tailscale serve --bg 47392

Tailscale now serves remora at `https://box.<your-network>.ts.net`, with a real
certificate, to the devices in your network only. `remora outside` shows the door's
port; `--port PORT` picks another one, if 47392 is taken. remora never moves to another
port by itself, since Serve points at exactly this one: if the port is taken, the outside
address is off and remora says so, while everything on the box itself goes on working.

    remora ctl link --outside

prints the link to open on your other machine. That machine needs Tailscale and a
browser, but not remora. Keep the link private. It holds the key, and whoever has it and
is in your network as that login can type into your terminals.

Use only Serve's HTTPS proxy, as above. Its plain TCP forwarding (`--tcp`,
`--tls-terminated-tcp`), or any other raw tunnel to the outside door, hands on whatever
the client sends, the login header included: then only the key protects. Point Serve at
the outside door, not at remora's own port (47391): there, requests that carry a
proxy's headers are refused while an address is set.

At the outside door remora:

- needs the key, as it always does. The login is an extra check on top of the key, never
  a replacement for it: a program on the box could send the login header too.
- lets in only requests that Tailscale marks with that login, exactly once, so a person
  the box was shared with is kept out even if they have the link.
- needs the address as the request's host, and as the browser page's origin.
- refuses anything Tailscale marks as from the open internet (Funnel), whatever the mark
  says.
- refuses `remora ctl`, which works on the box itself only.

An `ssh -L` to remora's own port, from a machine you can sign in to the box from, works
as before: it needs the key and nothing else.

While an address is set, the key stays the same across restarts, so a bookmark keeps
working. The view reconnects by itself after the laptop sleeps, after a change of network
and after remora restarts.

- `remora ctl new-key` makes a new key. Every view open now is cut off, and the old link
  is refused from then on. Use it when a link may have got out.
- A changed address or login cuts off the views that came in by the old one.
- `remora outside off` takes the address away, closes the outside door and drops the kept
  key. A new key cuts off every view at once. It tells the running remora first, so the
  door shuts even if a file cannot be removed; then it says what is left in the state
  folder, and fails if anything is. `remora outside` shows what the running
  remora lets in, or that it is off and why. If the running remora does not take a
  change, or that holds the state folder but cannot be reached, `remora outside` fails and
  says so: restart remora to be sure. It says "no remora is running" only when none
  holds the state folder. A shut outside door also shows in remora's header, and the
  views that came in by it are cut off.

remora keeps the address in `outside.json` in its state folder. It keeps the key in
`web-key` next to it, readable by your user alone: mode 600 on macOS and Linux. On Windows
the file has one access rule, your user's, and none inherited from the folder. It is
made that way and checked before the key goes in. While an address is set,
`instance.json`, which holds the key for `remora ctl`, is made yours alone the same way;
if that fails, the outside address stays off. If a kept key turns out readable by others at a
start, it is not used: remora makes a new one and says so.

While an address is set, the key lives for months, so remora prints no link but where
you ask for one: not `remora serve`, `remora outside` or `remora ctl new-key`; `remora
ctl new` and `ctl worktree` print the number alone, `ctl list` (also `--json`) has no
links, and `remora login` says `remora ctl link N`. What a terminal prints shows in the
views, and an agent that runs these keeps what they printed. `remora ctl link` prints a
link, `remora ctl link --outside` the outside one.

## The box itself

- **A box of your own.** While remora is down, another user signed in on the box could
  listen on the outside port, and a view trying to come back would hand them the key. A
  box shared with people you do not trust is not for this.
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
certificates
([Tailscale's note](https://tailscale.com/docs/how-to/set-up-https-certificates)). Anyone
can read there that a machine of that name exists in a network of that name. Pick names
that you do not mind being seen.
