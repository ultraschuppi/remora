//! The browser build: the same overview and focus as the window, drawn by the same code on
//! a canvas, fed by the WebSocket of `server.rs`. It is a view of its own: it has its own
//! selection and zoom, and the host counts it as one more viewer of what it shows.

use std::cell::{Cell, RefCell};
use std::num::NonZeroU16;
use std::rc::Rc;
use std::sync::Arc;

use serde_json::Value;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{BinaryType, HtmlCanvasElement, MessageEvent, WebSocket};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState};
use winit::platform::web::{EventLoopExtWebSys, WindowAttributesExtWebSys};
use winit::window::{Window, WindowId};

use crate::board::{
    copy_text, items, paste_bytes, tab_name, tab_title, Badge, Cmd, Effect, Group, Item, Other,
    State, Tile, Tone,
};
use crate::gpu::WindowGpu;
use crate::keys;
use crate::ui::{Mode, Typed, Ui, BACKDROP};

// The kinds of binary message, as in `server.rs`.
const FRAME_OUTPUT: u8 = 0;
const FRAME_SIZE: u8 = 1;
const FRAME_SCREEN: u8 = 2;

/// Hands text to the browser's clipboard. It may refuse, outside a key press or click.
/// A link in a new tab, by the browser's own handling; the page gets no hold on it.
fn open_link(url: &str) {
    if let Some(window) = web_sys::window() {
        let open = js_sys::Reflect::get(&window, &"open".into())
            .ok()
            .and_then(|f| f.dyn_into::<js_sys::Function>().ok());
        if let Some(open) = open {
            let _ = open.call3(&window, &url.into(), &"_blank".into(), &"noopener".into());
        }
    }
}

fn write_clipboard(text: &str) {
    let clipboard = web_sys::window()
        .and_then(|w| js_sys::Reflect::get(&w, &"navigator".into()).ok())
        .and_then(|n| js_sys::Reflect::get(&n, &"clipboard".into()).ok());
    let write = clipboard
        .as_ref()
        .and_then(|c| js_sys::Reflect::get(c, &"writeText".into()).ok())
        .and_then(|f| f.dyn_into::<js_sys::Function>().ok());
    if let (Some(write), Some(clipboard)) = (write, clipboard) {
        let _ = write.call1(&clipboard, &text.into());
    }
}

fn nz(v: u16) -> NonZeroU16 {
    NonZeroU16::new(v.max(1)).unwrap()
}

/// What the hidden dictation field heard, until the view takes it (#144).
enum Heard {
    /// Words the system is still putting together.
    Preedit(String),
    /// Words it handed over.
    Commit(String),
    /// Dictation ended: a key that stops it, or the field lost the keys.
    Stop,
}

/// System dictation in a browser: a canvas takes none, so a text field does, hidden under
/// the terminal's cursor, and only while the user dictates (`Ctrl+;`). It shows nothing
/// itself: its words go into the preedit, drawn at the cursor like the window's, and are
/// typed through `Ui::ime_commit` (#144, decision 86).
struct Dictation {
    field: web_sys::HtmlTextAreaElement,
    canvas: HtmlCanvasElement,
    heard: Rc<RefCell<Vec<Heard>>>,
}

/// The field's style: there to take the keys and the words, and to place the system's own
/// window beside the cursor, never seen or clicked.
const FIELD_STYLE: &str = "position:fixed;width:2px;height:1em;margin:0;padding:0;border:0;\
    outline:none;resize:none;overflow:hidden;opacity:0;color:transparent;\
    background:transparent;caret-color:transparent;pointer-events:none;font-size:16px;";

impl Dictation {
    fn new(proxy: EventLoopProxy<()>) -> Result<Self, JsValue> {
        let document = web_sys::window()
            .and_then(|w| w.document())
            .ok_or("no document")?;
        let canvas: HtmlCanvasElement = document
            .get_element_by_id("c")
            .ok_or("no canvas")?
            .dyn_into()?;
        let field: web_sys::HtmlTextAreaElement =
            document.create_element("textarea")?.dyn_into()?;
        for (name, value) in [
            ("style", FIELD_STYLE),
            ("tabindex", "-1"),
            ("aria-label", "dictation"),
            ("autocomplete", "off"),
            ("autocorrect", "off"),
            ("autocapitalize", "off"),
            ("spellcheck", "false"),
        ] {
            field.set_attribute(name, value)?;
        }
        document.body().ok_or("no body")?.append_child(&field)?;
        let heard = Rc::new(RefCell::new(Vec::new()));
        let d = Dictation {
            field,
            canvas,
            heard,
        };
        d.listen(proxy)?;
        Ok(d)
    }

    fn listen(&self, proxy: EventLoopProxy<()>) -> Result<(), JsValue> {
        let on = |kind: &str, f: Box<dyn FnMut(web_sys::Event)>| {
            let closure = Closure::wrap(f);
            let done = self
                .field
                .add_event_listener_with_callback(kind, closure.as_ref().unchecked_ref());
            closure.forget();
            done
        };
        let tell = {
            let heard = self.heard.clone();
            move |h: Heard| {
                heard.borrow_mut().push(h);
                let _ = proxy.send_event(());
            }
        };
        let field = self.field.clone();
        let take = move || {
            let text = field.value();
            field.set_value("");
            text
        };
        // While composing, the field holds only the words not yet handed over.
        let t = tell.clone();
        on(
            "compositionupdate",
            Box::new(move |ev| {
                if let Some(ev) = ev.dyn_ref::<web_sys::CompositionEvent>() {
                    t(Heard::Preedit(ev.data().unwrap_or_default()));
                }
            }),
        )?;
        let (t, take_end) = (tell.clone(), take.clone());
        on(
            "compositionend",
            Box::new(move |ev| {
                let data = ev
                    .dyn_ref::<web_sys::CompositionEvent>()
                    .and_then(|ev| ev.data())
                    .unwrap_or_default();
                take_end();
                t(Heard::Preedit(String::new()));
                t(Heard::Commit(data));
            }),
        )?;
        let t = tell.clone();
        let field = self.field.clone();
        on(
            "input",
            Box::new(move |ev| {
                let Some(ev) = ev.dyn_ref::<web_sys::InputEvent>() else {
                    return;
                };
                if ev.is_composing() {
                    t(Heard::Preedit(field.value()));
                    return;
                }
                // Some browsers put the composed words in once more after its end; they
                // were handed over then.
                let kind = ev.input_type();
                let text = take();
                if kind.starts_with("insert") && !kind.ends_with("FromComposition") {
                    t(Heard::Commit(text));
                }
            }),
        )?;
        // Keys that are not text end dictation; all but Esc then go to the terminal, as
        // if the canvas had had them (`keys::dictating`).
        let t = tell.clone();
        let canvas = self.canvas.clone();
        on(
            "keydown",
            Box::new(move |ev| {
                let Some(ev) = ev.dyn_ref::<web_sys::KeyboardEvent>() else {
                    return;
                };
                let what = keys::dictating(
                    &ev.key(),
                    ev.ctrl_key(),
                    ev.alt_key(),
                    ev.meta_key(),
                    ev.is_composing(),
                );
                if what == keys::Dictating::Keep {
                    return;
                }
                ev.prevent_default();
                t(Heard::Stop);
                let _ = canvas.focus();
                if what == keys::Dictating::StopAndPass {
                    let init = web_sys::KeyboardEventInit::new();
                    init.set_key(&ev.key());
                    init.set_code(&ev.code());
                    init.set_location(ev.location());
                    init.set_repeat(ev.repeat());
                    init.set_ctrl_key(ev.ctrl_key());
                    init.set_shift_key(ev.shift_key());
                    init.set_alt_key(ev.alt_key());
                    init.set_meta_key(ev.meta_key());
                    init.set_bubbles(true);
                    init.set_cancelable(true);
                    if let Ok(again) =
                        web_sys::KeyboardEvent::new_with_keyboard_event_init_dict("keydown", &init)
                    {
                        let _ = canvas.dispatch_event(&again);
                    }
                }
            }),
        )?;
        // A click elsewhere, or another tab: dictation ends, and the keys go back.
        on("blur", Box::new(move |_| tell(Heard::Stop)))?;
        Ok(())
    }

    /// Puts the field over a spot of the window (CSS pixels) and gives it the keys.
    fn start(&self, x: f32, y: f32) {
        self.place(x, y);
        self.field.set_value("");
        let _ = self.field.focus();
    }

    fn place(&self, x: f32, y: f32) {
        let style = format!("{FIELD_STYLE}left:{x}px;top:{y}px;");
        let _ = self.field.set_attribute("style", &style);
    }

    /// The keys go back to the canvas, unless the user gave them to something else.
    fn stop(&self) {
        self.field.set_value("");
        let document = web_sys::window().and_then(|w| w.document());
        let active = document.as_ref().and_then(|d| d.active_element());
        let body = document.and_then(|d| d.body());
        let field: &JsValue = self.field.as_ref();
        let ours = |a: &web_sys::Element| {
            let a = JsValue::from(a.clone());
            a == *field || body.as_ref().is_some_and(|b| a == JsValue::from(b.clone()))
        };
        if active.as_ref().is_none_or(ours) {
            let _ = self.canvas.focus();
        }
    }

    fn take(&self) -> Vec<Heard> {
        std::mem::take(&mut self.heard.borrow_mut())
    }
}

/// One session of the host, mirrored here.
struct Mirror {
    id: u32,
    title: String,
    state: State,
    note: Option<String>,
    cost: Option<Option<u64>>,
    busy: Option<u32>,
    outside: Option<u32>,
    making: Option<(String, u64)>,
    place: Option<String>,
    fixed: bool,
    badge: Option<Badge>,
    short_badge: Option<Badge>,
    /// The review thread of its pull request.
    thread: Option<String>,
    /// Its pull request.
    pr_url: Option<String>,
    group: Group,
    parser: vt100::Parser<crate::board::Links>,
}

impl Tile for Mirror {
    fn title(&self) -> String {
        self.title.clone()
    }
    fn state(&self) -> State {
        self.state
    }
    fn note(&self) -> Option<String> {
        self.note.clone()
    }
    fn cost(&self) -> Option<Option<u64>> {
        self.cost
    }
    fn busy(&self) -> Option<u32> {
        self.busy
    }
    fn outside(&self) -> Option<u32> {
        self.outside
    }
    fn making(&self) -> Option<(String, u64)> {
        self.making.clone()
    }
    fn place(&self) -> Option<String> {
        self.place.clone()
    }
    fn group(&self) -> Group {
        self.group.clone()
    }
    fn has_thread(&self) -> bool {
        self.thread.is_some()
    }
    fn badge(&self) -> Option<Badge> {
        self.badge.clone()
    }
    fn short_badge(&self) -> Option<Badge> {
        self.short_badge.clone()
    }
    fn grid(&self) -> (u16, u16) {
        let (rows, cols) = self.parser.screen().size();
        (cols.get(), rows.get())
    }
    fn fixed_size(&self) -> bool {
        self.fixed
    }
    fn screen(&self, f: &mut dyn FnMut(&vt100::Screen)) {
        f(self.parser.screen())
    }
}

/// What the host sent so far.
#[derive(Default)]
struct Board {
    mirrors: Vec<Mirror>,
    /// Something the host wants the user to read.
    message: Option<String>,
    /// The host's news about remora itself, for the header.
    update: Option<String>,
    /// What the team programs say.
    team: crate::board::TeamView,
    /// The host's own load, for the chart in the bottom line.
    meter: Option<crate::board::Meter>,
    /// The worktrees off the board, for find.
    others: Vec<Other>,
    /// The user's launchers, for `l`.
    launchers: Vec<crate::board::Launcher>,
    /// What `default` means, by group key, as the host found it (#145).
    default_models: crate::board::Defaults,
    /// True once the connection to the host is gone.
    closed: bool,
}

impl Board {
    fn text(&mut self, text: &str) {
        let Ok(value) = serde_json::from_str::<Value>(text) else {
            return;
        };
        if let Some(message) = value["message"].as_str() {
            self.message = Some(message.to_string());
        }
        let Some(list) = value["sessions"].as_array() else {
            return;
        };
        self.update = value["update"].as_str().map(str::to_string);
        self.team = crate::board::TeamView::from_json(&value["team"]);
        self.meter = crate::board::Meter::from_json(&value["meter"]);
        self.launchers = crate::board::Launcher::parse_all(&value["launchers"]);
        self.default_models = value["defaults"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(k, v)| {
                let at = |i: usize| v.get(i)?.as_str().map(str::to_string);
                Some((k.clone(), [at(0)?, at(1)?]))
            })
            .collect();
        self.others = value["others"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|o| Other {
                name: o["name"].as_str().unwrap_or("").to_string(),
                branch: o["branch"].as_str().map(str::to_string),
                key: o["key"].as_str().unwrap_or("").to_string(),
            })
            .collect();
        let mut old = std::mem::take(&mut self.mirrors);
        for item in list {
            let Some(id) = item["id"].as_u64().map(|id| id as u32) else {
                continue;
            };
            let text = |key: &str| item[key].as_str().map(str::to_string);
            let parser = match old.iter().position(|m| m.id == id) {
                Some(i) => old.swap_remove(i).parser,
                None => {
                    vt100::Parser::new_with_callbacks(nz(30), nz(100), 5000, Default::default())
                }
            };
            self.mirrors.push(Mirror {
                id,
                title: text("title").unwrap_or_default(),
                state: text("state")
                    .and_then(|s| State::parse(&s))
                    .unwrap_or(State::Idle),
                note: text("note"),
                cost: item
                    .get("cost")
                    .filter(|c| !c.is_null())
                    .map(|c| c.as_u64()),
                busy: item["busy"].as_u64().map(|n| n.min(100_000) as u32),
                outside: item["outside"].as_u64().and_then(|n| u32::try_from(n).ok()),
                making: item["making"]["step"].as_str().map(|step| {
                    let step: String = step.chars().take(60).collect();
                    (step, item["making"]["ms"].as_u64().unwrap_or(0))
                }),
                place: text("place"),
                fixed: item["fixed"].as_bool().unwrap_or(false),
                group: Group {
                    key: item["group"]["key"].as_str().unwrap_or("").to_string(),
                    name: item["group"]["name"].as_str().unwrap_or("").to_string(),
                    branch: item["group"]["branch"].as_str().map(str::to_string),
                    depth: item["group"]["depth"].as_u64().unwrap_or(0) as u8,
                },
                badge: item["badge"]["text"].as_str().map(|text| Badge {
                    text: text.to_string(),
                    tone: Tone::parse(item["badge"]["tone"].as_str().unwrap_or("")),
                }),
                // The short form keeps the tone of the whole badge.
                short_badge: item["short_badge"].as_str().map(|text| Badge {
                    text: text.to_string(),
                    tone: Tone::parse(item["badge"]["tone"].as_str().unwrap_or("")),
                }),
                thread: text("thread"),
                pr_url: text("pr_url"),
                parser,
            });
        }
    }

    fn frame(&mut self, bytes: &[u8]) {
        if bytes.len() < 5 {
            return;
        }
        let id = u32::from_be_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
        let Some(mirror) = self.mirrors.iter_mut().find(|m| m.id == id) else {
            return;
        };
        let payload = &bytes[5..];
        let size = |p: &[u8]| {
            (
                u16::from_be_bytes([p[0], p[1]]),
                u16::from_be_bytes([p[2], p[3]]),
            )
        };
        match bytes[0] {
            FRAME_OUTPUT => mirror.parser.process(payload),
            FRAME_SIZE if payload.len() >= 4 => {
                let (cols, rows) = size(payload);
                mirror.parser.screen_mut().set_size(nz(rows), nz(cols));
            }
            FRAME_SCREEN if payload.len() >= 4 => {
                let (cols, rows) = size(payload);
                mirror.parser =
                    vt100::Parser::new_with_callbacks(nz(rows), nz(cols), 5000, Default::default());
                mirror.parser.process(&payload[4..]);
            }
            _ => {}
        }
    }
}

struct App {
    board: Rc<RefCell<Board>>,
    ui: Ui,
    gpu: Rc<RefCell<Option<WindowGpu>>>,
    ws: WebSocket,
    proxy: EventLoopProxy<()>,
    /// The modifier keys, read from the browser's own key events: those carry them, while
    /// the window layer reports a change only after the key it came with.
    mods: Rc<Cell<ModifiersState>>,
    mouse: (f32, f32),
    start: f64,
    /// The session the cursor is on, so it stays there when the list changes.
    selected: Option<u32>,
    /// A session to zoom into as soon as the host lists it: the one named in the link.
    wanted: Option<u32>,
    /// A worktree just brought onto the board: its tile is selected once it arrives.
    wanted_key: Option<String>,
    /// True after asking the host for a new session: zoom into it when it shows up.
    follow_new: bool,
    /// When this view last told the host the user is busy (ms), and whether it said a
    /// line of its own is open: a restart when idle waits for calm in every view.
    busy_sent: Option<u64>,
    line_sent: bool,
    newest: u32,
    /// The cell where the mouse button went down in the terminal in focus.
    drag_from: Option<(u16, u16)>,
    /// The terminal the cursor was on before the one it is on now.
    before: Option<u32>,
    /// What the tab is called right now.
    title: String,
    /// Text the browser handed over on a paste, until it is sent on.
    pasted: Rc<RefCell<Option<String>>>,
    /// What the host was last told this view is looking at.
    watching: u32,
    /// The hidden field for the system's dictation; none if the page could not make one.
    dictation: Option<Dictation>,
}

impl App {
    fn now(&self) -> u64 {
        (js_sys::Date::now() - self.start) as u64
    }

    /// Scrolls a mirror back by lines or by pages of its own height.
    fn scroll(&self, id: u32, amount: i32, pages: bool) {
        let mut board = self.board.borrow_mut();
        if let Some(mirror) = board.mirrors.iter_mut().find(|m| m.id == id) {
            let (rows, _) = mirror.parser.screen().size();
            let lines = if pages {
                amount.saturating_mul((rows.get() as i32 - 1).max(1))
            } else {
                amount
            };
            let now = mirror.parser.screen().scrollback() as i32;
            mirror
                .parser
                .screen_mut()
                .set_scrollback(now.saturating_add(lines).max(0) as usize);
        }
    }

    /// Sends input to a session and returns its view to the newest line.
    fn input(&mut self, id: u32, bytes: &[u8]) {
        self.ui.selection = None;
        // A message stands until the next key, also in focus.
        self.ui.message = None;
        self.scroll(id, i32::MIN / 2, false);
        let mut message = id.to_be_bytes().to_vec();
        message.extend_from_slice(bytes);
        let _ = self.ws.send_with_u8_array(&message);
    }

    fn bracketed(&self, id: u32) -> bool {
        let board = self.board.borrow();
        let mirror = board.mirrors.iter().find(|m| m.id == id);
        mirror.is_some_and(|m| m.parser.screen().bracketed_paste())
    }

    fn redraw(&self) {
        if let Some(gpu) = self.gpu.borrow().as_ref() {
            gpu.window.request_redraw();
        }
    }

    fn send(&self, text: &str) -> bool {
        self.ws.send_with_str(text).is_ok()
    }

    /// `Ctrl+;`: the hidden field takes the keys, for the system's dictation (#144). Its
    /// words go where a typed key would: a terminal in focus, or an open line.
    fn dictate(&mut self) {
        if self.dictation.is_none() {
            return;
        }
        let open = self.ui.input.is_some();
        if !(open || self.ui.mode == Mode::Focus) || self.ui.asking() {
            let text = "dictation types into a terminal in focus, or into an open line";
            self.ui.message = Some(text.into());
            self.redraw();
            return;
        }
        let (x, y) = self.cursor_spot();
        if let Some(d) = &self.dictation {
            d.start(x, y);
        }
        self.ui.dictating = true;
        self.redraw();
    }

    fn stop_dictating(&mut self) {
        self.ui.dictating = false;
        self.ui.preedit = None;
        if let Some(d) = &self.dictation {
            d.stop();
        }
    }

    /// Where the system's window for dictation should stand, in CSS pixels: at the cursor
    /// of the terminal in focus, or at the bottom, where an open line is.
    fn cursor_spot(&self) -> (f32, f32) {
        let scale = self.ui.scale.max(0.1);
        let cell = self
            .selected
            .filter(|_| self.ui.input.is_none())
            .and_then(|id| {
                let board = self.board.borrow();
                let mirror = board.mirrors.iter().find(|m| m.id == id)?;
                let (row, col) = mirror.parser.screen().cursor_position();
                self.ui.cell_rect(row, col)
            });
        match cell {
            Some((x, y, _, _)) => (x / scale, y / scale),
            None => {
                let h = self.gpu.borrow().as_ref().map_or(0.0, |g| g.size().1);
                (0.0, (h / scale - 24.0).max(0.0))
            }
        }
    }

    /// Takes what the dictation field heard: words still being put together show at the
    /// cursor; words handed over are typed as keys would be, never with an Enter.
    fn heard(&mut self) {
        let Some(heard) = self.dictation.as_ref().map(Dictation::take) else {
            return;
        };
        if heard.is_empty() {
            return;
        }
        for h in heard {
            match h {
                Heard::Preedit(text) if self.ui.dictating => self.ui.ime_preedit(&text),
                Heard::Preedit(_) => {}
                // Words handed over as the field lost the keys still count.
                Heard::Commit(text) => {
                    if let (Typed::Terminal(text), Some(id)) =
                        (self.ui.ime_commit(&text), self.selected)
                    {
                        self.input(id, text.as_bytes());
                    }
                }
                Heard::Stop => self.stop_dictating(),
            }
        }
        if self.ui.dictating {
            let (x, y) = self.cursor_spot();
            if let Some(d) = &self.dictation {
                d.place(x, y);
            }
        }
        self.redraw();
    }

    /// Brings the view in line with the host's list and tells the host what is watched.
    fn reconcile(&mut self) {
        // Dictation only goes where a key would be typed.
        if self.ui.dictating && !(self.ui.mode == Mode::Focus || self.ui.input.is_some()) {
            self.stop_dictating();
        }
        let now = self.now();
        let ids: Vec<u32> = self.board.borrow().mirrors.iter().map(|m| m.id).collect();
        if self.board.borrow().closed {
            let text = "no connection to remora: it has ended, or this link lacks its key";
            self.ui.message = Some(text.into());
            self.ui.go(Mode::Overview, ids.len(), now);
        }
        if let Some(message) = self.board.borrow_mut().message.take() {
            self.ui.message = Some(message);
        }
        // News about remora itself: in the header while it holds, said once when it comes
        // (not while an update runs), as in the window.
        self.ui.others = self.board.borrow().others.clone();
        self.ui.launchers = self.board.borrow().launchers.clone();
        self.ui.default_models = self.board.borrow().default_models.clone();
        self.ui.team = self.board.borrow().team.clone();
        self.ui.meter = self.board.borrow().meter.clone();
        if let Some(key) = self.wanted_key.clone() {
            let board = self.board.borrow();
            if let Some(i) = board.mirrors.iter().position(|m| m.group.key == key) {
                self.ui.cursor = i;
                self.selected = Some(board.mirrors[i].id);
                self.wanted_key = None;
            }
        }
        let update = self.board.borrow().update.clone();
        if update != self.ui.update {
            if let Some(news) = update.as_ref().filter(|n| !n.starts_with("updating")) {
                self.ui.message = Some(news.clone());
            }
            self.ui.update = update;
        }
        let newest = ids.iter().copied().max().unwrap_or(0);
        let arrived = (newest > self.newest).then_some(newest);
        self.newest = self.newest.max(newest);
        let target = match (self.wanted, arrived) {
            (Some(id), _) if ids.contains(&id) => {
                self.wanted = None;
                Some(id)
            }
            (_, Some(id)) if self.follow_new => {
                self.follow_new = false;
                Some(id)
            }
            _ => None,
        };
        if let Some(i) = target.and_then(|id| ids.iter().position(|x| *x == id)) {
            self.ui.cursor = i;
            self.ui.go(Mode::Focus, ids.len(), now);
        } else if let Some(id) = self.selected {
            match ids.iter().position(|x| *x == id) {
                Some(i) => self.ui.cursor = i,
                // What was in focus is gone.
                None => self.ui.go(Mode::Overview, ids.len(), now),
            }
        }
        self.ui.cursor = self.ui.cursor.min(ids.len().saturating_sub(1));
        let now = ids.get(self.ui.cursor).copied();
        if now != self.selected && self.selected.is_some() {
            self.before = self.selected;
        }
        self.selected = ids.get(self.ui.cursor).copied();
        let watching = match (self.ui.mode, self.selected) {
            (Mode::Focus, Some(id)) => id,
            _ => 0,
        };
        if watching != self.watching && self.send(&format!("watch {watching}")) {
            self.watching = watching;
        }
        self.retitle();
    }

    /// Names the tab: who needs you, then the selected session (`board::tab_title`). Set
    /// where the board or the selection changes, and only when the name did.
    fn retitle(&mut self) {
        let title = {
            let board = self.board.borrow();
            let states: Vec<State> = board.mirrors.iter().map(|m| m.state).collect();
            let tiles = items(&board.mirrors);
            let at = self
                .selected
                .and_then(|id| board.mirrors.iter().position(|m| m.id == id));
            let name = at.and_then(|i| tiles.get(i)).map(tab_name);
            tab_title(&states, name)
        };
        if title != self.title {
            if let Some(document) = web_sys::window().and_then(|w| w.document()) {
                document.set_title(&title);
            }
            self.title = title;
        }
    }

    fn apply(&mut self, cmd: Cmd) {
        // At most once a second: the user is busy here.
        let at = self.now();
        if self.busy_sent.is_none_or(|t| at.saturating_sub(t) >= 1000) && self.send("busy") {
            self.busy_sent = Some(at);
        }
        self.apply_cmd(cmd);
        let open = self.ui.input.is_some();
        if open != self.line_sent && self.send(if open { "line open" } else { "line closed" }) {
            self.line_sent = open;
        }
    }

    fn apply_cmd(&mut self, cmd: Cmd) {
        self.reconcile();
        let (tiles, ids): (Vec<Item>, Vec<u32>) = {
            let board = self.board.borrow();
            (
                items(&board.mirrors),
                board.mirrors.iter().map(|m| m.id).collect(),
            )
        };
        let (w, h) = match self.gpu.borrow().as_ref() {
            Some(gpu) => gpu.size(),
            None => return,
        };
        // A picker opens: the host finds out what `default` means now, and its list says.
        if matches!(cmd, Cmd::Agent | Cmd::NewWork | Cmd::Launch) {
            self.send("models");
        }
        let here = ids.get(self.ui.cursor).copied().unwrap_or(0);
        match self.ui.apply(cmd, &tiles, w, h, self.now()) {
            Effect::Back => {
                if let Some(i) = self.before.and_then(|id| ids.iter().position(|x| *x == id)) {
                    self.ui.cursor = i;
                    self.ui.go(Mode::Focus, ids.len(), self.now());
                }
            }
            Effect::NewWork(i) => {
                let text = self.ui.submitted.take().unwrap_or_default();
                let model = self.ui.submitted_model.take().unwrap_or("default");
                let base = std::mem::take(&mut self.ui.submitted_base).name();
                self.follow_new = self.send(&format!("work {} {model} from:{base} {text}", ids[i]));
            }
            // A browser tab never ends remora; the question is only asked in the window.
            // Quitting is for the window or the command line.
            Effect::None | Effect::Quit => {}
            Effect::Start(false) => self.follow_new = self.send(&format!("new {here}")),
            Effect::Start(true) => {
                let text = self.ui.submitted.take().unwrap_or_default();
                let model = self.ui.submitted_model.take().unwrap_or("default");
                self.follow_new = self.send(&format!("agent {here} {model} {text}"));
            }
            // This view keeps its own history, from the moment it connected.
            Effect::Scroll(i, pages) => self.scroll(ids[i], pages, true),
            Effect::Link(i, row, col) => {
                let board = self.board.borrow();
                let p = &board.mirrors[i].parser;
                let url = crate::board::url_at(p.screen(), p.callbacks(), row, col);
                if let Some(url) = url {
                    open_link(&url);
                }
            }
            // The browser view's own choice: not kept, the host's settings are not its.
            Effect::Meter(_) => {}
            Effect::Thread(i) => match self.board.borrow().mirrors[i].thread.clone() {
                Some(url) => open_link(&url),
                None => self.ui.message = Some(crate::board::NO_THREAD.into()),
            },
            Effect::Pr(i) => match self.board.borrow().mirrors[i].pr_url.clone() {
                Some(url) => open_link(&url),
                None => self.ui.message = Some(crate::board::NO_PR.into()),
            },
            Effect::Copy(i, span) => {
                let board = self.board.borrow();
                let text = copy_text(board.mirrors[i].parser.screen(), span);
                if !text.is_empty() {
                    write_clipboard(&text);
                }
            }
            Effect::StartAt(i, false) => {
                self.follow_new = self.send(&format!("start {} shell", ids[i]));
            }
            Effect::StartAt(i, true) => {
                let text = self.ui.submitted.take().unwrap_or_default();
                let model = self.ui.submitted_model.take().unwrap_or("default");
                self.follow_new = self.send(&format!("start {} agent {model} {text}", ids[i]));
            }
            Effect::Close(i) => {
                self.send(&format!("close {}", ids[i]));
            }
            Effect::Move(i, step) => {
                self.send(&format!("move {} {step}", ids[i]));
                // The selection stays on that terminal; its place follows with the
                // host's list.
                self.ui.cursor = i;
            }
            Effect::MoveBand(i, step) => {
                self.send(&format!("band {} {step}", ids[i]));
                self.ui.cursor = i;
            }
            Effect::Parent(i) => {
                let choice = match self.ui.chosen_parent.take() {
                    Some(crate::board::Parent::Automatic) => "automatic".to_string(),
                    Some(crate::board::Parent::None) => "none".to_string(),
                    Some(crate::board::Parent::Group(key)) => format!("group {key}"),
                    None => return,
                };
                self.send(&format!("parent {} {choice}", ids[i]));
            }
            Effect::BringIn(j) => {
                if let Some(other) = self.ui.others.get(j) {
                    let key = other.key.clone();
                    if self.send(&format!("bring {key}")) {
                        self.wanted_key = Some(key);
                    }
                }
            }
        }
        let now = ids.get(self.ui.cursor).copied();
        if now != self.selected && self.selected.is_some() {
            self.before = self.selected;
        }
        self.selected = now;
        self.reconcile();
        self.redraw();
    }
}

impl ApplicationHandler<()> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.borrow().is_some() {
            return;
        }
        let canvas: HtmlCanvasElement = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.get_element_by_id("c"))
            .and_then(|e| e.dyn_into().ok())
            .expect("a canvas with id c");
        let attrs = Window::default_attributes().with_canvas(Some(canvas.clone()));
        let window = Arc::new(event_loop.create_window(attrs).expect("a window"));
        // Keys must work without a click first.
        let _ = canvas.focus();
        self.ui.scale = window.scale_factor() as f32;
        let slot = self.gpu.clone();
        let proxy = self.proxy.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let instance = wgpu::util::new_instance_with_webgpu_detection(
                wgpu::InstanceDescriptor::new_without_display_handle(),
            )
            .await;
            match WindowGpu::new(window, instance).await {
                Ok(gpu) => {
                    *slot.borrow_mut() = Some(gpu);
                    let _ = proxy.send_event(());
                }
                Err(e) => web_sys::console::error_1(&format!("remora: {e}").into()),
            }
        });
    }

    fn user_event(&mut self, _: &ActiveEventLoop, _: ()) {
        self.heard();
        let pasted = self.pasted.borrow_mut().take();
        // An open line takes the paste: a link for `l`, say.
        let pasted = pasted.filter(|text| !self.ui.paste(text));
        if let (Some(text), Mode::Focus, Some(id)) = (pasted, self.ui.mode, self.selected) {
            let bytes = paste_bytes(&text, self.bracketed(id));
            self.input(id, &bytes);
        }
        self.reconcile();
        self.redraw();
    }

    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::Resized(size) => {
                if let Some(gpu) = self.gpu.borrow_mut().as_mut() {
                    gpu.resize(size.width, size.height);
                    gpu.window.request_redraw();
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.ui.scale = scale_factor as f32;
                self.redraw();
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.mouse = (position.x as f32, position.y as f32);
                if let (Some((r1, c1)), Some((r2, c2))) =
                    (self.drag_from, self.ui.cell_at(self.mouse.0, self.mouse.1))
                {
                    if (r1, c1) != (r2, c2) || self.ui.selection.is_some() {
                        self.apply(Cmd::Select(r1, c1, r2, c2));
                    }
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                self.apply(Cmd::Click(self.mouse.0, self.mouse.1));
                self.drag_from = self.ui.cell_at(self.mouse.0, self.mouse.1);
            }
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Left,
                ..
            } => {
                let here = self.ui.cell_at(self.mouse.0, self.mouse.1);
                let mods = self.mods.get();
                let held = mods.control_key() || mods.super_key();
                if let (true, Some(from), true) = (held, self.drag_from, self.drag_from == here) {
                    self.apply(Cmd::Link(from.0, from.1));
                }
                self.drag_from = None;
            }
            WindowEvent::MouseWheel { delta, .. } if self.ui.mode == Mode::Focus => {
                let lines = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y * 3.0,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 20.0,
                };
                let lines = lines.round() as i32;
                let cell = self.ui.cell_at(self.mouse.0, self.mouse.1);
                if let Some(id) = self.selected {
                    self.ui.selection = None;
                    let to_program = self
                        .board
                        .borrow()
                        .mirrors
                        .iter()
                        .find(|m| m.id == id)
                        .and_then(|m| {
                            keys::wheel(m.parser.screen(), lines, cell.unwrap_or((0, 0)))
                        });
                    match to_program {
                        Some(bytes) => self.input(id, &bytes),
                        None => self.scroll(id, lines, false),
                    }
                }
                self.redraw();
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                // What the dictation field heard comes before the key that ended it.
                self.heard();
                if keys::dictation_start(&event, self.mods.get()) {
                    self.dictate();
                    return;
                }
                // An open line takes every key.
                if self.ui.input.is_some() {
                    self.apply(keys::line_cmd(
                        &event.logical_key,
                        self.mods.get().shift_key(),
                    ));
                    return;
                }
                if let Some(cmd) = keys::global_cmd(&event, self.mods.get()) {
                    self.apply(cmd);
                    return;
                }
                if self.ui.mode == Mode::Overview || self.ui.asking() {
                    self.apply(keys::overview_cmd(
                        &event.logical_key,
                        self.mods.get().shift_key(),
                    ));
                    return;
                }
                // Ctrl+Shift+C copies; so does Ctrl+C while something is marked.
                let mods = self.mods.get();
                let is_c =
                    matches!(&event.logical_key, Key::Character(s) if s.eq_ignore_ascii_case("c"));
                if is_c && mods.control_key() && (mods.shift_key() || self.ui.selection.is_some()) {
                    self.apply(Cmd::Copy);
                    return;
                }
                let Some(id) = self.selected else {
                    return;
                };
                let app_cursor = {
                    let board = self.board.borrow();
                    let mirror = board.mirrors.iter().find(|m| m.id == id);
                    mirror.is_some_and(|m| m.parser.screen().application_cursor())
                };
                if let Some(bytes) = keys::encode(&event, mods, app_cursor) {
                    self.input(id, &bytes);
                    self.redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                let now = self.now();
                let board = self.board.borrow();
                let ui = &mut self.ui;
                if let Some(gpu) = self.gpu.borrow_mut().as_mut() {
                    gpu.frame(BACKDROP, |r| ui.draw(r, &board.mirrors, now));
                    if ui.animating(now) {
                        gpu.window.request_redraw();
                    }
                }
            }
            _ => {}
        }
    }
}

#[wasm_bindgen(start)]
pub fn start() -> Result<(), JsValue> {
    console_error_panic_hook::set_once();
    let location = web_sys::window().ok_or("no window")?.location();
    // The link looks like #k=KEY, or #k=KEY&s=SESSION to start on one session.
    let hash = location.hash()?;
    let field = |name: &str| {
        hash.trim_start_matches('#')
            .split('&')
            .find_map(|part| part.strip_prefix(name))
            .unwrap_or("")
            .to_string()
    };
    // An empty key cannot even be sent; any word gets the refusal the user should see.
    let key = Some(field("k="))
        .filter(|k| !k.is_empty())
        .unwrap_or("none".into());
    let url = format!("ws://{}/ws", location.host()?);
    let ws = WebSocket::new_with_str(&url, &key)?;
    ws.set_binary_type(BinaryType::Arraybuffer);

    let event_loop = EventLoop::<()>::with_user_event()
        .build()
        .map_err(|e| e.to_string())?;
    let proxy = event_loop.create_proxy();
    let board = Rc::new(RefCell::new(Board::default()));

    let on_message = {
        let board = board.clone();
        let proxy = proxy.clone();
        Closure::<dyn FnMut(MessageEvent)>::new(move |ev: MessageEvent| {
            let data = ev.data();
            if let Some(text) = data.as_string() {
                board.borrow_mut().text(&text);
            } else if let Ok(buf) = data.dyn_into::<js_sys::ArrayBuffer>() {
                board
                    .borrow_mut()
                    .frame(&js_sys::Uint8Array::new(&buf).to_vec());
            }
            let _ = proxy.send_event(());
        })
    };
    ws.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
    on_message.forget();

    let on_close = {
        let board = board.clone();
        let proxy = proxy.clone();
        Closure::<dyn FnMut()>::new(move || {
            board.borrow_mut().closed = true;
            let _ = proxy.send_event(());
        })
    };
    ws.set_onclose(Some(on_close.as_ref().unchecked_ref()));
    on_close.forget();

    let mut ui = Ui::new(Mode::Overview, 1.0);
    ui.toggle_key = "ctrl+shift+h";
    let mods = Rc::new(Cell::new(ModifiersState::empty()));
    let on_key = {
        let mods = mods.clone();
        Closure::<dyn FnMut(web_sys::KeyboardEvent)>::new(move |ev: web_sys::KeyboardEvent| {
            let mut state = ModifiersState::empty();
            state.set(ModifiersState::CONTROL, ev.ctrl_key());
            state.set(ModifiersState::SHIFT, ev.shift_key());
            state.set(ModifiersState::ALT, ev.alt_key());
            state.set(ModifiersState::SUPER, ev.meta_key());
            mods.set(state);
            // The paste key belongs to the browser: only then does it hand over the text.
            // So the canvas never sees it, and never holds it back.
            if ev.key().eq_ignore_ascii_case("v") && (ev.ctrl_key() || ev.meta_key()) {
                ev.stop_propagation();
            }
        })
    };
    // Capturing, so this runs before the canvas gets the key.
    let target = web_sys::window().ok_or("no window")?;
    for kind in ["keydown", "keyup"] {
        target.add_event_listener_with_callback_and_bool(
            kind,
            on_key.as_ref().unchecked_ref(),
            true,
        )?;
    }
    on_key.forget();
    // A click carries its own modifier keys (Ctrl+click opens a link): take them from it,
    // also when no key event came first.
    let on_mouse = {
        let mods = mods.clone();
        Closure::<dyn FnMut(web_sys::Event)>::new(move |ev: web_sys::Event| {
            let held = |key: &str| {
                js_sys::Reflect::get(&ev, &key.into())
                    .ok()
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
            };
            let mut state = ModifiersState::empty();
            state.set(ModifiersState::CONTROL, held("ctrlKey"));
            state.set(ModifiersState::SHIFT, held("shiftKey"));
            state.set(ModifiersState::ALT, held("altKey"));
            state.set(ModifiersState::SUPER, held("metaKey"));
            mods.set(state);
        })
    };
    for kind in ["pointerdown", "pointerup", "mousedown", "mouseup"] {
        target.add_event_listener_with_callback_and_bool(
            kind,
            on_mouse.as_ref().unchecked_ref(),
            true,
        )?;
    }
    on_mouse.forget();

    // A paste arrives as the browser's own event; no key press carries the text.
    let pasted = Rc::new(RefCell::new(None));
    let on_paste = {
        let pasted = pasted.clone();
        let proxy = proxy.clone();
        Closure::<dyn FnMut(web_sys::Event)>::new(move |ev: web_sys::Event| {
            let data = js_sys::Reflect::get(&ev, &"clipboardData".into()).ok();
            let get = data
                .as_ref()
                .and_then(|d| js_sys::Reflect::get(d, &"getData".into()).ok())
                .and_then(|f| f.dyn_into::<js_sys::Function>().ok());
            let text = get
                .zip(data)
                .and_then(|(f, d)| f.call1(&d, &"text".into()).ok())
                .and_then(|v| v.as_string());
            if let Some(text) = text.filter(|t| !t.is_empty()) {
                ev.prevent_default();
                *pasted.borrow_mut() = Some(text);
                let _ = proxy.send_event(());
            }
        })
    };
    target.add_event_listener_with_callback("paste", on_paste.as_ref().unchecked_ref())?;
    on_paste.forget();

    let dictation = Dictation::new(proxy.clone())
        .map_err(|e| web_sys::console::error_1(&e))
        .ok();
    event_loop.spawn_app(App {
        board,
        ui,
        gpu: Rc::new(RefCell::new(None)),
        ws,
        proxy,
        mods,
        mouse: (0.0, 0.0),
        start: js_sys::Date::now(),
        selected: None,
        wanted: field("s=").parse().ok(),
        wanted_key: None,
        follow_new: false,
        busy_sent: None,
        line_sent: false,
        newest: 0,
        watching: 0,
        drag_from: None,
        before: None,
        title: String::new(),
        pasted,
        dictation,
    });
    Ok(())
}
