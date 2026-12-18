//! What is on screen: an overview of all sessions as live tiles, and one session in focus.
//! Both are the same card at different sizes, so moving between them is a zoom.

use crate::board::{Cmd, Effect, Span, State, Tile, Tone};
use crate::render::{Renderer, DEFAULT_BG};

pub const BACKDROP: [u8; 3] = [0x0c, 0x0c, 0x0f];
const STRIP: [u8; 3] = [0x1f, 0x1f, 0x26];
const BORDER: [u8; 3] = [0x2a, 0x2a, 0x33];
const SELECTED: [u8; 3] = [0xd0, 0xd0, 0xd8];
const TEXT: [u8; 3] = [0xd8, 0xd8, 0xd8];
const DIM: [u8; 3] = [0x7c, 0x7c, 0x88];

const BASE_PX: f32 = 15.0;
const ZOOM_MS: f32 = 170.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Overview,
    Focus,
}

#[derive(Clone, Copy, Debug)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    fn lerp(self, to: Rect, t: f32) -> Rect {
        let f = |a: f32, b: f32| a + (b - a) * t;
        Rect {
            x: f(self.x, to.x),
            y: f(self.y, to.y),
            w: f(self.w, to.w),
            h: f(self.h, to.h),
        }
    }

    fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

const NEED: [u8; 3] = [0xe8, 0x5d, 0x52];
/// Where a terminal was drawn: corner, cell width and height, rows and columns.
type Drawn = (f32, f32, f32, f32, u16, u16);

/// Behind marked text.
const MARK: [u8; 3] = [0x5a, 0x8c, 0xd8];

fn light(state: State) -> [u8; 3] {
    match state {
        State::NeedsYou => NEED,
        State::Working => [0xe7, 0xc5, 0x47],
        State::Unseen => [0x7a, 0xa6, 0xda],
        State::Idle | State::Ended | State::Dormant => [0x5c, 0x5c, 0x66],
    }
}

fn word(state: State) -> &'static str {
    match state {
        State::NeedsYou => "needs you",
        State::Working => "working",
        State::Unseen => "unseen",
        State::Idle => "idle",
        State::Ended => "ended",
        State::Dormant => "no terminal",
    }
}

/// The light itself: hollow where nothing runs.
fn mark(state: State) -> &'static str {
    match state {
        State::Dormant => "\u{25cb}",
        _ => "\u{25cf}",
    }
}

fn tone(tone: Tone) -> [u8; 3] {
    match tone {
        Tone::Good => [0x8f, 0xc0, 0x6f],
        // Not the red of "needs you": a failing check is news, not a question.
        Tone::Bad => [0xe0, 0x8a, 0x4a],
        Tone::Wait => [0xe7, 0xc5, 0x47],
        Tone::Dim => DIM,
    }
}

/// The few words on the right of a tile's strip: the state, and what hooks added to it.
fn label(session: &dyn Tile, state: State) -> String {
    match (state, session.note()) {
        (State::NeedsYou, Some(why)) => why,
        (State::Working, Some(tool)) => format!("working \u{b7} {tool}"),
        _ => word(state).to_string(),
    }
}

fn clip(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else if max_chars == 0 {
        String::new()
    } else {
        let mut s: String = text.chars().take(max_chars - 1).collect();
        s.push('…');
        s
    }
}

pub struct Ui {
    pub mode: Mode,
    /// Index of the selected session: the tile with the bright border, or the one in focus.
    pub cursor: usize,
    /// Display scale of the window (1.0 on a plain screen, 2.0 on a high-density one).
    pub scale: f32,
    /// The user's text zoom.
    pub zoom: f32,
    /// True while the overview asks whether to close the selected session.
    pub confirm_close: bool,
    /// Something the user should read once, shown where the key hints are.
    pub message: Option<String>,
    /// How the key that zooms in and out is called here; a browser needs another one.
    pub toggle_key: &'static str,
    /// Text marked in the terminal in focus.
    pub selection: Option<Span>,
    /// Where the terminal in focus was last drawn: corner, cell size, rows and columns.
    term: std::cell::Cell<Option<Drawn>>,
    anim: Option<(f32, u64)>,
}

impl Ui {
    pub fn new(mode: Mode, scale: f32) -> Ui {
        Ui {
            mode,
            cursor: 0,
            scale,
            zoom: 1.0,
            confirm_close: false,
            message: None,
            toggle_key: "ctrl+tab",
            selection: None,
            term: std::cell::Cell::new(None),
            anim: None,
        }
    }

    fn target(&self) -> f32 {
        if self.mode == Mode::Focus {
            1.0
        } else {
            0.0
        }
    }

    /// 0.0 is the overview, 1.0 is focus, between is the zoom on its way.
    fn z(&self, now: u64) -> f32 {
        match self.anim {
            Some((from, start)) => {
                let t = (now.saturating_sub(start) as f32 / ZOOM_MS).clamp(0.0, 1.0);
                let eased = 1.0 - (1.0 - t).powi(3);
                from + (self.target() - from) * eased
            }
            None => self.target(),
        }
    }

    pub fn animating(&self, now: u64) -> bool {
        self.anim
            .is_some_and(|(_, start)| (now.saturating_sub(start) as f32) < ZOOM_MS)
    }

    pub fn set_mode(&mut self, mode: Mode, now: u64) {
        self.selection = None;
        if mode != self.mode {
            self.anim = Some((self.z(now), now));
            self.mode = mode;
            self.confirm_close = false;
        }
    }

    fn base_px(&self) -> f32 {
        (BASE_PX * self.scale * self.zoom).round()
    }

    fn label_px(&self) -> f32 {
        (12.0 * self.scale).round()
    }

    /// Space between a card's edge and its terminal.
    fn inset(&self) -> f32 {
        (5.0 * self.scale).round()
    }

    fn strip_h(&self, r: &Renderer) -> f32 {
        (r.metrics(self.label_px()).ch * 1.5).round()
    }

    /// The grid a session gets when it is in focus in a window of this size.
    pub fn grid(&self, r: &Renderer, w: f32, h: f32) -> (u16, u16) {
        let inset = self.inset();
        r.grid_for(
            self.base_px(),
            w - 2.0 * inset,
            h - self.strip_h(r) - 2.0 * inset,
        )
    }

    /// Columns of tiles and the tile rectangles for `n` sessions.
    fn tiles(&self, n: usize, w: f32, h: f32) -> (usize, Vec<Rect>) {
        let s = self.scale;
        let (margin, gap, top, bottom) = (18.0 * s, 14.0 * s, 44.0 * s, 36.0 * s);
        let (aw, ah) = ((w - 2.0 * margin).max(1.0), (h - top - bottom).max(1.0));
        let mut best = (1, 0.0f32);
        for cols in 1..=n.max(1) {
            let rows = n.div_ceil(cols).max(1);
            let tw = (aw - gap * (cols as f32 - 1.0)) / cols as f32;
            let th = (ah - gap * (rows as f32 - 1.0)) / rows as f32;
            let fit = (tw / w).min(th / h);
            if fit > best.1 {
                best = (cols, fit);
            }
        }
        let (cols, fit) = (best.0, best.1.min(0.62));
        let rows = n.div_ceil(cols).max(1);
        let (tw, th) = ((w * fit).floor(), (h * fit).floor());
        // The block of tiles sits centred in the area.
        let block_w = tw * cols as f32 + gap * (cols as f32 - 1.0);
        let block_h = th * rows as f32 + gap * (rows as f32 - 1.0);
        let (ox, oy) = (margin + (aw - block_w) / 2.0, top + (ah - block_h) / 2.0);
        let rects = (0..n)
            .map(|i| Rect {
                x: (ox + (i % cols) as f32 * (tw + gap)).round(),
                y: (oy + (i / cols) as f32 * (th + gap)).round(),
                w: tw,
                h: th,
            })
            .collect();
        (cols, rects)
    }

    /// How many tiles sit in one row, for moving up and down.
    pub fn columns(&self, n: usize, w: f32, h: f32) -> usize {
        self.tiles(n, w, h).0
    }

    /// The tile under a point of the overview.
    pub fn tile_at(&self, n: usize, w: f32, h: f32, x: f32, y: f32) -> Option<usize> {
        self.tiles(n, w, h).1.iter().position(|t| t.contains(x, y))
    }

    #[allow(clippy::too_many_arguments)]
    fn card(
        &self,
        r: &mut Renderer,
        rect: Rect,
        session: &dyn Tile,
        selected: bool,
        z: f32,
        others: &[State],
        index: usize,
    ) {
        let s = self.scale;
        let rect = Rect {
            x: rect.x.round(),
            y: rect.y.round(),
            w: rect.w.round(),
            h: rect.h.round(),
        };
        if z < 1.0 {
            let (b, color) = if selected {
                ((2.0 * s).round(), SELECTED)
            } else if session.state() == State::NeedsYou {
                // The one thing that must not be missed gets the one loud colour.
                ((2.0 * s).round(), NEED)
            } else {
                (s.round().max(1.0), BORDER)
            };
            r.rect(
                rect.x - b,
                rect.y - b,
                rect.w + 2.0 * b,
                rect.h + 2.0 * b,
                color,
                1.0,
            );
        }
        r.rect(rect.x, rect.y, rect.w, rect.h, DEFAULT_BG, 1.0);

        // The strip: light, title, and on the right the state (or, in focus, every
        // session's light, so the others stay in sight).
        let px = self.label_px();
        let m = r.metrics(px);
        let strip_h = self.strip_h(r);
        let pad = (8.0 * s).round();
        let ty = rect.y + ((strip_h - m.ch) / 2.0).round();
        r.rect(rect.x, rect.y, rect.w, strip_h, STRIP, 1.0);
        let state = session.state();
        let mut x = rect.x + pad;
        x += r.text(x, ty, px, light(state), mark(state)) + m.cw;

        let label = label(session, state);
        // In focus the other sessions are out of sight, so say when one of them waits.
        let waiting = others
            .iter()
            .enumerate()
            .filter(|(i, st)| *i != index && **st == State::NeedsYou)
            .count();
        let mut back = 0;
        session.screen(&mut |screen| back = screen.scrollback());
        let scrolled = match back {
            0 => String::new(),
            n => format!("{n} lines back \u{b7} shift+pgdn   "),
        };
        let notice = match waiting {
            0 => String::new(),
            1 => "1 needs you \u{b7} ctrl+shift+j   ".to_string(),
            n => format!("{n} need you \u{b7} ctrl+shift+j   "),
        };
        let right_chars = if z >= 1.0 {
            scrolled.chars().count() + notice.chars().count() + others.len() * 2
        } else {
            label.chars().count()
        };
        let right_w = r.text_width(px, right_chars);
        let room = ((rect.x + rect.w - pad - right_w - m.cw - x) / m.cw)
            .floor()
            .max(0.0);
        // The pull request says more than the end of a long title, so it gets its room first.
        let badge = session.badge();
        let reserve = badge.as_ref().map_or(0, |b| b.text.chars().count() + 2);
        let room = room as usize;
        let title = clip(
            &session.title(),
            room.saturating_sub(reserve).max(room.min(12)),
        );
        x += r.text(x, ty, px, TEXT, &title) + m.cw * 2.0;
        // Where it works and how its pull request stands, as far as there is room.
        let mut used = title.chars().count() + 2;
        if let Some(place) = session.place().filter(|p| !title.contains(p.as_str())) {
            if room >= used + reserve + place.chars().count() {
                x += r.text(x, ty, px, DIM, &place) + m.cw * 2.0;
                used += place.chars().count() + 2;
            }
        }
        if let Some(badge) = badge {
            if room >= used + badge.text.chars().count() {
                r.text(x, ty, px, tone(badge.tone), &badge.text);
            }
        }
        let mut rx = rect.x + rect.w - pad - right_w;
        if z >= 1.0 {
            rx += r.text(rx, ty, px, TEXT, &scrolled);
            rx += r.text(rx, ty, px, NEED, &notice);
            for (i, other) in others.iter().enumerate() {
                let mark = if i == index { "\u{25c9}" } else { mark(*other) };
                rx += r.text(rx, ty, px, light(*other), mark) + m.cw;
            }
        } else if room > 0 {
            let color = if state == State::NeedsYou { NEED } else { DIM };
            r.text(rx, ty, px, color, &label);
        }

        // The terminal: as large as fits. In focus that is the base size; a tile gets a
        // miniature of the same grid, so zooming never reflows the text.
        let inset = self.inset();
        let (aw, ah) = (rect.w - 2.0 * inset, rect.h - strip_h - 2.0 * inset);
        let (cols, rows) = session.grid();
        let max_px = if session.fixed_size() {
            self.base_px() * 3.0
        } else {
            self.base_px()
        };
        let px = r.fit_px(cols, rows, aw, ah, max_px);
        let tm = r.metrics(px);
        // Tiles centre their miniature; in focus the grid starts at the corner.
        let slack_x = (aw - tm.cw * cols as f32).max(0.0) * 0.5 * (1.0 - z);
        let slack_y = (ah - tm.ch * rows as f32).max(0.0) * 0.5 * (1.0 - z);
        let (tx, ty) = (rect.x + inset + slack_x, rect.y + strip_h + inset + slack_y);
        session.screen(&mut |screen| r.terminal(screen, tx, ty, px, z >= 1.0 || selected));
        if z >= 1.0 {
            self.term
                .set(Some((tx.round(), ty.round(), tm.cw, tm.ch, rows, cols)));
            if let Some(((r1, c1), (r2, c2))) = self.selection {
                for row in r1..=r2.min(rows.saturating_sub(1)) {
                    let from = if row == r1 { c1 } else { 0 };
                    let to = if row == r2 { c2 + 1 } else { cols };
                    let (x, y) = (
                        tx.round() + from as f32 * tm.cw,
                        ty.round() + row as f32 * tm.ch,
                    );
                    let w = to.saturating_sub(from) as f32 * tm.cw;
                    r.rect(x, y, w, tm.ch, MARK, 0.4);
                }
            }
        }
        // What has ended steps back, but stays readable.
        if state == State::Ended && z < 1.0 {
            let (y, h) = (rect.y + strip_h, rect.h - strip_h);
            r.rect(rect.x, y, rect.w, h, DEFAULT_BG, 0.5 * (1.0 - z));
        }
    }

    /// The cell of the terminal in focus under a point of the window, as row and column.
    /// Points outside count as the nearest cell. None before the first frame in focus.
    pub fn cell_at(&self, x: f32, y: f32) -> Option<(u16, u16)> {
        let (ox, oy, cw, ch, rows, cols) = self.term.get().filter(|_| self.mode == Mode::Focus)?;
        let cell = |at: f32, size: f32, count: u16| {
            ((at / size).floor().max(0.0) as u16).min(count.saturating_sub(1))
        };
        Some((cell(y - oy, ch, rows), cell(x - ox, cw, cols)))
    }

    /// Paints the whole window. The caller has started the frame.
    pub fn draw<T: Tile>(&mut self, r: &mut Renderer, sessions: &[T], now: u64) {
        let (w, h) = r.size();
        let s = self.scale;
        let z = self.z(now);
        if !self.animating(now) {
            self.anim = None;
        }
        let px = (13.0 * s).round();
        let m = r.metrics(px);
        if sessions.is_empty() {
            let text = "no terminals    n  shell    a  agent";
            let tw = r.text_width(px, text.chars().count());
            r.text((w - tw) / 2.0, (h - m.ch) / 2.0, px, DIM, text);
            return;
        }
        self.cursor = self.cursor.min(sessions.len() - 1);
        let states: Vec<State> = sessions.iter().map(|s| s.state()).collect();
        let (_, tiles) = self.tiles(sessions.len(), w, h);
        let full = Rect {
            x: 0.0,
            y: 0.0,
            w,
            h,
        };

        if z < 1.0 {
            // Header: what needs a look, counted.
            let margin = 18.0 * s;
            let y = ((44.0 * s - m.ch) / 2.0).round();
            let mut x = margin;
            x += r.text(x, y, px, DIM, "remora") + m.cw * 3.0;
            for state in [
                State::NeedsYou,
                State::Unseen,
                State::Working,
                State::Idle,
                State::Ended,
                State::Dormant,
            ] {
                let count = states.iter().filter(|st| **st == state).count();
                if count > 0 {
                    x += r.text(x, y, px, light(state), mark(state)) + m.cw;
                    let word = match (state, count) {
                        (State::NeedsYou, 2..) => "need you",
                        _ => word(state),
                    };
                    x += r.text(x, y, px, TEXT, &format!("{count} {word}")) + m.cw * 3.0;
                }
            }
            for (i, session) in sessions.iter().enumerate() {
                if i != self.cursor || z == 0.0 {
                    let selected = i == self.cursor;
                    self.card(r, tiles[i], session, selected, 0.0, &states, i);
                }
            }
            // Footer: the keys, or the question in progress.
            let hint = if self.confirm_close {
                format!(
                    "close \"{}\"?    y  yes    any other key  no",
                    clip(&sessions[self.cursor].title(), 40)
                )
            } else if let Some(message) = &self.message {
                message.clone()
            } else {
                format!(
                    "enter  open    arrows  move    tab  next waiting    n  shell    a  agent    x  close    {}  back here",
                    self.toggle_key
                )
            };
            let loud = self.confirm_close || self.message.is_some();
            let color = if loud { TEXT } else { DIM };
            r.text(margin, h - (36.0 * s + m.ch) / 2.0, px, color, &hint);
        }
        if z > 0.0 {
            let rect = tiles[self.cursor].lerp(full, z);
            self.card(
                r,
                rect,
                &sessions[self.cursor],
                true,
                z,
                &states,
                self.cursor,
            );
        }
    }
}

impl Ui {
    /// Changes the mode. With no session there is nothing to focus.
    pub fn go(&mut self, mode: Mode, sessions: usize, now: u64) {
        let mode = if sessions == 0 { Mode::Overview } else { mode };
        self.set_mode(mode, now);
    }

    /// Zooms into the next session after the selected one that waits for the user, or,
    /// when none waits, the next with unseen work. Returns false when there is neither.
    fn next_waiting(&mut self, states: &[State], now: u64) -> bool {
        let n = states.len();
        let after = |want: State| {
            (1..n)
                .map(|step| (self.cursor + step) % n)
                .find(|i| states[*i] == want)
        };
        let Some(i) = after(State::NeedsYou).or_else(|| after(State::Unseen)) else {
            return false;
        };
        self.cursor = i;
        self.go(Mode::Focus, n, now);
        true
    }

    /// Carries out one command in a view of `w` x `h` pixels showing sessions in these
    /// states. In focus only `Toggle` and `Next` do something: every other key belongs to
    /// the terminal. What the command asks of the sessions' owner comes back as an effect.
    pub fn apply(&mut self, cmd: Cmd, states: &[State], w: f32, h: f32, now: u64) -> Effect {
        let n = states.len();
        self.message = None;
        // Anything but marking and copying moves on: what was marked may no longer be shown.
        if !matches!(cmd, Cmd::Select(..) | Cmd::Copy) {
            self.selection = None;
        }
        if cmd == Cmd::Next {
            if !self.next_waiting(states, now) && self.mode == Mode::Overview {
                self.message = Some("nothing is waiting for you".into());
            }
            return Effect::None;
        }
        if cmd == Cmd::Toggle {
            let mode = match self.mode {
                Mode::Focus => Mode::Overview,
                Mode::Overview => Mode::Focus,
            };
            self.go(mode, n, now);
            return Effect::None;
        }
        if self.mode == Mode::Focus && self.cursor < n {
            match cmd {
                Cmd::Select(r1, c1, r2, c2) => {
                    // In reading order, whichever way it was dragged.
                    let (a, b) = ((r1, c1), (r2, c2));
                    self.selection = Some((a.min(b), a.max(b)));
                    return Effect::None;
                }
                Cmd::Copy => return Effect::Copy(self.cursor, self.selection.take()),
                _ => {}
            }
        }
        if let (Cmd::Scroll(pages), Mode::Focus, true) = (cmd, self.mode, self.cursor < n) {
            return Effect::Scroll(self.cursor, pages);
        }
        if self.mode == Mode::Focus {
            return Effect::None;
        }
        if self.confirm_close {
            self.confirm_close = false;
            return match cmd {
                Cmd::Yes if self.cursor < n => Effect::Close(self.cursor),
                _ => Effect::None,
            };
        }
        match cmd {
            Cmd::New => return Effect::Start(false),
            Cmd::Agent if n > 0 && states[self.cursor.min(n - 1)] == State::Dormant => {
                return Effect::StartAt(self.cursor.min(n - 1), true)
            }
            Cmd::Agent => return Effect::Start(true),
            _ if n == 0 => return Effect::None,
            _ => {}
        }
        let cols = self.columns(n, w, h);
        let cursor = self.cursor.min(n - 1);
        match cmd {
            Cmd::Left if cursor > 0 => self.cursor = cursor - 1,
            Cmd::Right if cursor + 1 < n => self.cursor = cursor + 1,
            Cmd::Up if cursor >= cols => self.cursor = cursor - cols,
            Cmd::Down if cursor + cols < n => self.cursor = cursor + cols,
            // A dormant tile has nothing to zoom into: opening it starts a shell there.
            Cmd::Open if states[cursor] == State::Dormant => return Effect::StartAt(cursor, false),
            Cmd::Open => self.go(Mode::Focus, n, now),
            // Nothing runs in an ended session any more, so there is nothing to ask.
            Cmd::Close if matches!(states[cursor], State::Ended | State::Dormant) => {
                return Effect::Close(cursor)
            }
            Cmd::Close => self.confirm_close = true,
            Cmd::Jump(i) if (1..=n).contains(&i) => {
                self.cursor = i - 1;
                if states[i - 1] == State::Dormant {
                    return Effect::StartAt(i - 1, false);
                }
                self.go(Mode::Focus, n, now);
            }
            Cmd::Click(x, y) => {
                if let Some(i) = self.tile_at(n, w, h, x, y) {
                    self.cursor = i;
                    if states[i] == State::Dormant {
                        return Effect::StartAt(i, false);
                    }
                    self.go(Mode::Focus, n, now);
                }
            }
            _ => {}
        }
        Effect::None
    }
}
