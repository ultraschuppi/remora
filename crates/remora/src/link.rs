//! How the browser view stands with remora, and what it does when the connection breaks
//! (#163). Pure, so the host's tests drive it; `web.rs` owns the socket and the timers.
//!
//! A break is normal: the other machine sleeps, its network changes, remora restarts. The
//! view then tries again by itself, with pauses that grow up to a cap. A refusal is not a
//! break: remora answers but will not take this link (its key is old or wrong), and trying
//! that key again changes nothing, so the view stops and says so. A browser does not tell
//! a page why a WebSocket failed, so the view asks: when the socket never opened but remora
//! serves its page, that counts as a refusal, and two in a row stop it.
//!
//! While there is no connection the board is hidden and keys are dropped, never kept for
//! later: by then they could land in another prompt.

/// Which build this is, the same in the program and in the browser view built from the
/// same source: a page whose build differs from remora's is older or newer than the
/// remora it talks to.
pub const BUILD: &str = concat!(
    env!("CARGO_PKG_VERSION"),
    " ",
    env!("REMORA_COMMIT"),
    " ",
    env!("REMORA_DIRTY")
);

/// The first pause after a break, in ms; each pause after it doubles, up to `MAX_PAUSE`.
pub const FIRST_PAUSE: u32 = 1000;
pub const MAX_PAUSE: u32 = 15_000;
/// Refusals in a row, with remora answering, after which the view stops trying.
const STRIKES: u32 = 2;
/// How often remora says something on a quiet connection (`server.rs`), and how long the
/// view waits for a word before it takes the connection for dead: after a sleep a socket
/// can look open long after the other end has gone.
pub const HEARTBEAT_MS: u64 = 5_000;
pub const STALE_MS: f64 = 20_000.0;
/// The longest a try may take, the socket's or the probe's, before it counts as a break.
pub const TRY_MS: f64 = 10_000.0;
/// How old a try must be for waking or coming online to start a new one in its place.
pub const REPLACE_MS: f64 = 2_000.0;

/// Where the view stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    /// A socket is on its way.
    Connecting,
    Open,
    /// Waiting for the next try.
    Waiting,
    /// remora refused this link; the view no longer tries.
    Refused,
}

/// What the view does next after a socket closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// Ask whether remora serves its page: then the socket was refused.
    Probe,
    /// Try again after so many ms.
    Wait(u32),
    /// Stop: refused.
    Stop,
}

/// What the veil says while the board is not live.
pub const OFFLINE: &str = "no connection to remora: trying again by itself. Keys are not sent.";
/// Not why: remora does not say, so the key, the address or the login may be what it
/// did not take.
pub const REFUSED: &str =
    "remora refused this view: an old link, or not the address and login it lets in. \
     A new link: remora ctl link (--outside).";

#[derive(Debug)]
pub struct Linker {
    pub link: Link,
    /// Pauses since the last live connection.
    tries: u32,
    /// Refusals in a row.
    strikes: u32,
    /// Whether a connection was ever live: before that, the empty board needs no veil.
    opened_once: bool,
    /// Open, and the first board of this connection was taken in, a new run of remora
    /// dealt with: only then do keys go out and the veil lift.
    live: bool,
    /// When the try now running began (ms): the socket's, or the probe's.
    since: f64,
    /// The try now running is the probe, not the socket.
    probing: bool,
}

/// A try that hangs: the socket that neither opens nor fails, or the probe's request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hung {
    Socket,
    Probe,
}

impl Default for Linker {
    fn default() -> Self {
        Linker {
            link: Link::Connecting,
            tries: 0,
            strikes: 0,
            opened_once: false,
            live: false,
            since: 0.0,
            probing: false,
        }
    }
}

impl Linker {
    /// A new socket is on its way, at `now` (ms).
    pub fn connecting(&mut self, now: f64) {
        self.link = Link::Connecting;
        self.live = false;
        self.probing = false;
        self.since = now;
    }

    /// The socket opened. Not live yet: the board it brings may be another run's.
    pub fn opened(&mut self) {
        self.link = Link::Open;
        self.live = false;
    }

    /// The first board of this connection was taken in, and a new run of remora dealt
    /// with (`web.rs`): from now on keys go out.
    pub fn boarded(&mut self) {
        if self.link == Link::Open {
            self.live = true;
            self.tries = 0;
            self.strikes = 0;
            self.opened_once = true;
        }
    }

    pub fn live(&self) -> bool {
        self.link == Link::Open && self.live
    }

    /// The socket closed, at `now`. One that had opened broke; one that never opened may
    /// have been refused, which only the probe tells.
    pub fn closed(&mut self, now: f64) -> Next {
        self.live = false;
        match self.link {
            Link::Refused => Next::Stop,
            Link::Open => {
                self.strikes = 0;
                self.wait()
            }
            Link::Connecting | Link::Waiting => {
                self.link = Link::Connecting;
                self.probing = true;
                self.since = now;
                Next::Probe
            }
        }
    }

    /// What the probe found: `answered` when remora itself answered, whatever it said.
    pub fn probed(&mut self, answered: bool) -> Next {
        self.probing = false;
        if self.link == Link::Refused {
            return Next::Stop;
        }
        self.strikes = if answered { self.strikes + 1 } else { 0 };
        if self.strikes >= STRIKES {
            self.link = Link::Refused;
            return Next::Stop;
        }
        // remora is there: the next try comes soon, whatever the pauses had grown to, so
        // a refusal shows within a moment of remora coming back.
        if answered {
            self.link = Link::Waiting;
            return Next::Wait(FIRST_PAUSE);
        }
        self.wait()
    }

    fn wait(&mut self) -> Next {
        self.link = Link::Waiting;
        let pause = FIRST_PAUSE
            .saturating_mul(1 << self.tries.min(8))
            .min(MAX_PAUSE);
        self.tries += 1;
        Next::Wait(pause)
    }

    /// Whether the try now running has gone on too long, at `now`: after a sleep or a
    /// change of network a socket can stay on its way, or the probe's request unanswered,
    /// for minutes. Either counts as a break.
    pub fn hung(&self, now: f64) -> Option<Hung> {
        if self.link != Link::Connecting || now - self.since <= TRY_MS {
            return None;
        }
        Some(if self.probing {
            Hung::Probe
        } else {
            Hung::Socket
        })
    }

    /// The machine woke or came online, or the tab came into sight, at `now`: a view
    /// that waits tries now, from the shortest pause again, and so does one whose try
    /// has been on its way for a while (it may hang from before).
    pub fn woke(&mut self, now: f64) -> bool {
        let again = match self.link {
            Link::Waiting => true,
            Link::Connecting => now - self.since > REPLACE_MS,
            Link::Open | Link::Refused => false,
        };
        if again {
            self.tries = 0;
        }
        again
    }

    /// Whether an open connection has said nothing for too long to still be there.
    pub fn stale(&self, quiet_ms: f64) -> bool {
        self.link == Link::Open && quiet_ms > STALE_MS
    }

    /// Keys and commands go out only over a live connection; otherwise they are dropped.
    pub fn may_send(&self) -> bool {
        self.live()
    }

    /// What the veil over the board says, if there is one.
    pub fn veil(&self) -> Option<&'static str> {
        match self.link {
            _ if self.live() => None,
            Link::Refused => Some(REFUSED),
            _ if !self.opened_once => None,
            _ => Some(OFFLINE),
        }
    }

    /// The browser tab's name while the board is not live, instead of counts that may no
    /// longer hold.
    pub fn title(&self) -> Option<&'static str> {
        self.veil().map(|_| match self.link {
            Link::Refused => "refused \u{b7} remora",
            _ => "no connection \u{b7} remora",
        })
    }
}

/// Whether a page of build `page` reloads on meeting remora of build `host`: only when
/// they differ, and only once for that remora's build (`reloaded`, what the tab noted at
/// its last reload), so a page that is still not remora's after a reload does not loop.
pub fn reload(page: &str, host: &str, reloaded: Option<&str>) -> bool {
    page != host && reloaded != Some(host)
}

/// The link's fragment without `s=`: once the view opened that terminal, or before a
/// reload, the number must not stay in the address, as after a restart it names another
/// terminal (`#k=KEY&s=2` becomes `#k=KEY`).
pub fn without_session(hash: &str) -> String {
    let parts: Vec<&str> = hash
        .trim_start_matches('#')
        .split('&')
        .filter(|part| !part.is_empty() && !part.starts_with("s="))
        .collect();
    format!("#{}", parts.join("&"))
}

/// What the message line says when the page is still of another build after its reload.
pub const STILL_OTHER: &str =
    "this page is of another build than remora, and a reload did not change that";

/// What a page leaves in its tab when it reloads itself for another build: the page
/// after it starts hushed at its first board (`Hush::reloaded`).
pub const RELOAD_NOTE: &str = "remora-hush-after-reload";

/// How long no key must come after remora started again before keys count again.
pub const QUIET_MS: f64 = 1000.0;

/// Input dropped after a new run of remora (#163). The board is another one now: someone
/// who typed straight through the restart would otherwise go on typing into it, where
/// a space opens the first tile and the rest lands in that terminal. So keys, pastes and
/// dictated words are dropped until none has come for `QUIET_MS`; a click ends that at
/// once, as the user then points at what they mean.
#[derive(Debug, Default)]
pub struct Hush {
    /// While input is dropped: when the last of it came (or remora started again).
    since: Option<f64>,
}

impl Hush {
    pub fn restarted(&mut self, now: f64) {
        self.since = Some(now);
    }

    /// Input at `now`: whether it goes on. Dropped input pushes the quiet out further.
    pub fn input(&mut self, now: f64) -> bool {
        match self.since {
            Some(at) if now - at < QUIET_MS => {
                self.since = Some(now);
                false
            }
            _ => {
                self.since = None;
                true
            }
        }
    }

    /// A page that reloaded itself for another build of remora: the board it meets
    /// first is a new one, and keys typed straight through the reload are dropped as
    /// after a restart. `note` is what the page before left in the tab (`RELOAD_NOTE`);
    /// says whether it starts hushed.
    pub fn reloaded(&mut self, note: Option<&str>, now: f64) -> bool {
        if note.is_some() {
            self.restarted(now);
        }
        note.is_some()
    }

    pub fn click(&mut self) {
        self.since = None;
    }

    /// Whether input is being dropped now.
    pub fn on(&self, now: f64) -> bool {
        self.since.is_some_and(|at| now - at < QUIET_MS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A view on its way to live: socket open and first board in.
    fn live(l: &mut Linker, now: f64) {
        l.connecting(now);
        l.opened();
        l.boarded();
    }

    #[test]
    fn a_break_tries_again_with_pauses_that_grow_to_a_cap() {
        let mut l = Linker::default();
        live(&mut l, 0.0);
        assert_eq!(l.closed(0.0), Next::Wait(1000));
        // Remora is not there: its page does not come.
        l.connecting(0.0);
        assert_eq!(l.closed(0.0), Next::Probe);
        assert_eq!(l.probed(false), Next::Wait(2000));
        let mut pauses = Vec::new();
        for _ in 0..5 {
            l.connecting(0.0);
            assert_eq!(l.closed(0.0), Next::Probe);
            match l.probed(false) {
                Next::Wait(ms) => pauses.push(ms),
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(pauses, [4000, 8000, 15_000, 15_000, 15_000]);
        // Back: the next break starts from the shortest pause.
        live(&mut l, 0.0);
        assert_eq!(l.closed(0.0), Next::Wait(1000));
    }

    #[test]
    fn a_link_remora_refuses_twice_stops_and_says_so() {
        let mut l = Linker::default();
        assert_eq!(l.closed(0.0), Next::Probe);
        // Remora answers, yet the socket never opened: refused, but once may be chance.
        assert_eq!(l.probed(true), Next::Wait(1000));
        l.connecting(0.0);
        assert_eq!(l.closed(0.0), Next::Probe);
        assert_eq!(l.probed(true), Next::Stop);
        assert_eq!(l.link, Link::Refused);
        assert_eq!(l.veil(), Some(REFUSED));
        assert_eq!(l.title(), Some("refused \u{b7} remora"));
        // Nothing wakes it again: the key will not get better.
        assert!(!l.woke(60_000.0));
        assert_eq!(l.closed(0.0), Next::Stop);
        assert!(!l.may_send());
    }

    #[test]
    fn a_refusal_shows_soon_after_remora_comes_back_with_another_key() {
        let mut l = Linker::default();
        live(&mut l, 0.0);
        l.closed(0.0);
        // remora is gone for a while: the pauses grow to the cap.
        for _ in 0..6 {
            l.connecting(0.0);
            l.closed(0.0);
            l.probed(false);
        }
        // It is back, with a new key: the second try comes after the shortest pause.
        l.connecting(0.0);
        l.closed(0.0);
        assert_eq!(l.probed(true), Next::Wait(FIRST_PAUSE));
        l.connecting(0.0);
        l.closed(0.0);
        assert_eq!(l.probed(true), Next::Stop);
    }

    #[test]
    fn a_refusal_counts_only_in_a_row() {
        let mut l = Linker::default();
        assert_eq!(l.closed(0.0), Next::Probe);
        assert!(matches!(l.probed(true), Next::Wait(_)));
        l.connecting(0.0);
        l.closed(0.0);
        // Gone in between: remora was restarting.
        assert!(matches!(l.probed(false), Next::Wait(_)));
        l.connecting(0.0);
        l.closed(0.0);
        assert!(matches!(l.probed(true), Next::Wait(_)));
        live(&mut l, 0.0);
        l.closed(0.0);
        l.connecting(0.0);
        l.closed(0.0);
        assert!(matches!(l.probed(true), Next::Wait(_)));
    }

    #[test]
    fn keys_go_out_only_once_the_first_board_of_a_connection_is_in() {
        let mut l = Linker::default();
        // The first connection on its way: an empty board, nothing to veil yet.
        assert!(!l.may_send());
        assert_eq!(l.veil(), None);
        assert_eq!(l.title(), None);
        // Open, but no board yet: nothing goes out.
        l.opened();
        assert!(!l.may_send());
        l.boarded();
        assert!(l.may_send());
        assert_eq!(l.veil(), None);
        l.closed(0.0);
        assert!(!l.may_send());
        assert_eq!(l.veil(), Some(OFFLINE));
        assert_eq!(l.title(), Some("no connection \u{b7} remora"));
        // Back, after a restart perhaps: the socket is open, but until its board is in
        // (and a new run dealt with) the selection may name another terminal. Veiled,
        // and nothing goes out.
        l.connecting(0.0);
        assert_eq!(l.veil(), Some(OFFLINE));
        l.opened();
        assert!(!l.may_send());
        assert_eq!(l.veil(), Some(OFFLINE));
        l.boarded();
        assert!(l.may_send());
        assert_eq!(l.veil(), None);
        // A board can only make an open connection live.
        l.closed(0.0);
        l.boarded();
        assert!(!l.may_send());
    }

    #[test]
    fn a_socket_or_probe_that_hangs_counts_as_a_break_after_ten_seconds() {
        let mut l = Linker::default();
        live(&mut l, 0.0);
        l.closed(1000.0);
        l.connecting(2000.0);
        assert_eq!(l.hung(2000.0 + TRY_MS), None);
        assert_eq!(l.hung(2001.0 + TRY_MS), Some(Hung::Socket));
        // The socket given up: the probe, with its own limit.
        assert_eq!(l.closed(13_000.0), Next::Probe);
        assert_eq!(l.hung(20_000.0), None);
        assert_eq!(l.hung(23_001.0), Some(Hung::Probe));
        assert!(matches!(l.probed(false), Next::Wait(_)));
        // Waiting, open or refused: nothing hangs.
        assert_eq!(l.hung(1e9), None);
        l.connecting(0.0);
        l.opened();
        assert_eq!(l.hung(1e9), None);
    }

    #[test]
    fn waking_tries_at_once_and_replaces_a_try_that_has_been_on_its_way() {
        let mut l = Linker::default();
        live(&mut l, 0.0);
        l.closed(0.0);
        for _ in 0..4 {
            l.connecting(0.0);
            l.closed(0.0);
            l.probed(false);
        }
        assert!(l.woke(0.0));
        l.connecting(0.0);
        l.closed(0.0);
        assert_eq!(l.probed(false), Next::Wait(1000));
        // A try just begun goes on; one older than a moment is replaced.
        l.connecting(10_000.0);
        assert!(!l.woke(11_000.0));
        assert!(l.woke(10_001.0 + REPLACE_MS));
        // A probe on its way too.
        l.closed(20_000.0);
        assert!(!l.woke(20_500.0));
        assert!(l.woke(23_000.0));
        // Open: nothing to do.
        l.connecting(0.0);
        l.opened();
        assert!(!l.woke(1e9));
    }

    #[test]
    fn a_quiet_open_connection_is_taken_for_dead_soon() {
        let mut l = Linker::default();
        assert!(!l.stale(STALE_MS * 2.0));
        live(&mut l, 0.0);
        // Several heartbeats may be missed by chance; twenty seconds of nothing are not.
        assert!(!l.stale(HEARTBEAT_MS as f64 * 3.0));
        assert!(l.stale(STALE_MS + 1.0));
        const { assert!(STALE_MS <= 20_000.0) };
    }

    #[test]
    fn a_page_reloads_once_for_each_remora_it_does_not_match() {
        assert!(!reload("1 a false", "1 a false", None));
        assert!(reload("1 a false", "1 b false", None));
        // Reloaded for b already: the page served is still not b's (built apart).
        assert!(!reload("1 a false", "1 b false", Some("1 b false")));
        // A later remora gets one reload of its own.
        assert!(reload("1 a false", "1 c false", Some("1 b false")));
        assert!(!BUILD.is_empty());
    }

    #[test]
    fn a_page_reloaded_for_another_build_starts_hushed_at_its_first_board() {
        let mut h = Hush::default();
        assert!(!h.reloaded(None, 0.0));
        assert!(h.input(10.0));
        assert!(h.reloaded(Some("1"), 1000.0));
        assert!(!h.input(1200.0));
        assert!(h.input(2300.0));
    }

    #[test]
    fn after_a_restart_keys_count_again_only_after_a_quiet_second_or_a_click() {
        let mut h = Hush::default();
        assert!(h.input(0.0));
        h.restarted(10_000.0);
        assert!(h.on(10_000.0));
        // Typing straight on: every key dropped, and each one pushes the end out.
        for t in [10_200.0, 10_900.0, 11_800.0, 12_700.0] {
            assert!(!h.input(t), "{t}");
        }
        assert!(h.on(13_600.0));
        // A second without a key: the next one counts, and so do those after it.
        assert!(!h.on(13_701.0));
        assert!(h.input(13_701.0));
        assert!(h.input(13_750.0));
        // A click ends it at once.
        h.restarted(20_000.0);
        assert!(!h.input(20_100.0));
        h.click();
        assert!(!h.on(20_150.0));
        assert!(h.input(20_150.0));
    }

    #[test]
    fn the_address_keeps_the_key_but_not_the_terminal_number() {
        assert_eq!(without_session("#k=ab12&s=2"), "#k=ab12");
        assert_eq!(without_session("#s=2&k=ab12"), "#k=ab12");
        assert_eq!(without_session("#k=ab12"), "#k=ab12");
        assert_eq!(without_session(""), "#");
        assert_eq!(without_session("#k=ab12&s=2&s=3"), "#k=ab12");
    }
}
