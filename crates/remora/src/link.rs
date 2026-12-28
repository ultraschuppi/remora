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
pub const HEARTBEAT_MS: u64 = 15_000;
pub const STALE_MS: f64 = 45_000.0;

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
pub const REFUSED: &str =
    "remora refused this link: its key is old or wrong. Open a new one (remora ctl link).";

#[derive(Debug)]
pub struct Linker {
    pub link: Link,
    /// Pauses since the last open connection.
    tries: u32,
    /// Refusals in a row.
    strikes: u32,
    /// Whether a connection was ever open: before that, the empty board needs no veil.
    opened_once: bool,
}

impl Default for Linker {
    fn default() -> Self {
        Linker {
            link: Link::Connecting,
            tries: 0,
            strikes: 0,
            opened_once: false,
        }
    }
}

impl Linker {
    pub fn connecting(&mut self) {
        self.link = Link::Connecting;
    }

    pub fn opened(&mut self) {
        self.link = Link::Open;
        self.tries = 0;
        self.strikes = 0;
        self.opened_once = true;
    }

    /// The socket closed. One that had opened broke; one that never opened may have
    /// been refused, which only the probe tells.
    pub fn closed(&mut self) -> Next {
        match self.link {
            Link::Refused => Next::Stop,
            Link::Open => {
                self.strikes = 0;
                self.wait()
            }
            Link::Connecting | Link::Waiting => Next::Probe,
        }
    }

    /// What the probe found: `answered` when remora served its page.
    pub fn probed(&mut self, answered: bool) -> Next {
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

    /// The machine woke, or came online: a view that waits tries now, from the shortest
    /// pause again.
    pub fn woke(&mut self) -> bool {
        let now = self.link == Link::Waiting;
        if now {
            self.tries = 0;
        }
        now
    }

    /// Whether an open connection has said nothing for too long to still be there.
    pub fn stale(&self, quiet_ms: f64) -> bool {
        self.link == Link::Open && quiet_ms > STALE_MS
    }

    /// Keys and commands go out only over an open connection; otherwise they are dropped.
    pub fn may_send(&self) -> bool {
        self.link == Link::Open
    }

    /// What the veil over the board says, if there is one.
    pub fn veil(&self) -> Option<&'static str> {
        match self.link {
            Link::Open => None,
            Link::Refused => Some(REFUSED),
            Link::Connecting if !self.opened_once => None,
            Link::Connecting | Link::Waiting => Some(OFFLINE),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_break_tries_again_with_pauses_that_grow_to_a_cap() {
        let mut l = Linker::default();
        l.opened();
        assert_eq!(l.closed(), Next::Wait(1000));
        // Remora is not there: its page does not come.
        l.connecting();
        assert_eq!(l.closed(), Next::Probe);
        assert_eq!(l.probed(false), Next::Wait(2000));
        let mut pauses = Vec::new();
        for _ in 0..5 {
            l.connecting();
            assert_eq!(l.closed(), Next::Probe);
            match l.probed(false) {
                Next::Wait(ms) => pauses.push(ms),
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(pauses, [4000, 8000, 15_000, 15_000, 15_000]);
        // Back: the next break starts from the shortest pause.
        l.connecting();
        l.opened();
        assert_eq!(l.closed(), Next::Wait(1000));
    }

    #[test]
    fn a_link_remora_refuses_twice_stops_and_says_so() {
        let mut l = Linker::default();
        assert_eq!(l.closed(), Next::Probe);
        // Remora answers, yet the socket never opened: refused, but once may be chance.
        assert_eq!(l.probed(true), Next::Wait(1000));
        assert!(l.veil() == Some(OFFLINE));
        l.connecting();
        assert_eq!(l.closed(), Next::Probe);
        assert_eq!(l.probed(true), Next::Stop);
        assert_eq!(l.link, Link::Refused);
        assert_eq!(l.veil(), Some(REFUSED));
        assert_eq!(l.title(), Some("refused \u{b7} remora"));
        // Nothing wakes it again: the key will not get better.
        assert!(!l.woke());
        assert_eq!(l.closed(), Next::Stop);
        assert!(!l.may_send());
    }

    #[test]
    fn a_refusal_shows_soon_after_remora_comes_back_with_another_key() {
        let mut l = Linker::default();
        l.opened();
        l.closed();
        // remora is gone for a while: the pauses grow to the cap.
        for _ in 0..6 {
            l.connecting();
            l.closed();
            l.probed(false);
        }
        // It is back, with a new key: the second try comes after the shortest pause.
        l.connecting();
        l.closed();
        assert_eq!(l.probed(true), Next::Wait(FIRST_PAUSE));
        l.connecting();
        l.closed();
        assert_eq!(l.probed(true), Next::Stop);
    }

    #[test]
    fn a_refusal_counts_only_in_a_row() {
        let mut l = Linker::default();
        assert_eq!(l.closed(), Next::Probe);
        assert!(matches!(l.probed(true), Next::Wait(_)));
        l.connecting();
        l.closed();
        // Gone in between: remora was restarting.
        assert!(matches!(l.probed(false), Next::Wait(_)));
        l.connecting();
        l.closed();
        assert!(matches!(l.probed(true), Next::Wait(_)));
        l.connecting();
        l.opened();
        l.closed();
        l.connecting();
        l.closed();
        assert!(matches!(l.probed(true), Next::Wait(_)));
    }

    #[test]
    fn keys_go_out_only_over_an_open_connection_and_the_veil_says_why() {
        let mut l = Linker::default();
        // The first connection on its way: an empty board, nothing to veil yet.
        assert!(!l.may_send());
        assert_eq!(l.veil(), None);
        assert_eq!(l.title(), None);
        l.opened();
        assert!(l.may_send());
        assert_eq!(l.veil(), None);
        l.closed();
        assert!(!l.may_send());
        assert_eq!(l.veil(), Some(OFFLINE));
        assert_eq!(l.title(), Some("no connection \u{b7} remora"));
        // Trying again after a break is still veiled.
        l.connecting();
        assert!(!l.may_send());
        assert_eq!(l.veil(), Some(OFFLINE));
    }

    #[test]
    fn waking_tries_at_once_from_the_shortest_pause() {
        let mut l = Linker::default();
        l.opened();
        l.closed();
        for _ in 0..4 {
            l.connecting();
            l.closed();
            l.probed(false);
        }
        assert!(l.woke());
        l.connecting();
        l.closed();
        assert_eq!(l.probed(false), Next::Wait(1000));
        // Open or on its way: nothing to do.
        l.connecting();
        assert!(!l.woke());
    }

    #[test]
    fn a_quiet_open_connection_is_taken_for_dead() {
        let mut l = Linker::default();
        assert!(!l.stale(STALE_MS * 2.0));
        l.opened();
        assert!(!l.stale(HEARTBEAT_MS as f64 * 2.0));
        assert!(l.stale(STALE_MS + 1.0));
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
}
