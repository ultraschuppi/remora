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
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::keyboard::ModifiersState;
use winit::platform::web::{EventLoopExtWebSys, WindowAttributesExtWebSys};
use winit::window::{Window, WindowId};

use crate::board::{Badge, Cmd, Effect, State, Tile, Tone};
use crate::gpu::WindowGpu;
use crate::keys;
use crate::ui::{Mode, Ui, BACKDROP};

// The kinds of binary message, as in `server.rs`.
const FRAME_OUTPUT: u8 = 0;
const FRAME_SIZE: u8 = 1;
const FRAME_SCREEN: u8 = 2;

fn nz(v: u16) -> NonZeroU16 {
    NonZeroU16::new(v.max(1)).unwrap()
}

/// One session of the host, mirrored here.
struct Mirror {
    id: u32,
    title: String,
    state: State,
    note: Option<String>,
    place: Option<String>,
    fixed: bool,
    badge: Option<Badge>,
    parser: vt100::Parser,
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
    fn place(&self) -> Option<String> {
        self.place.clone()
    }
    fn badge(&self) -> Option<Badge> {
        self.badge.clone()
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
        let mut old = std::mem::take(&mut self.mirrors);
        for item in list {
            let Some(id) = item["id"].as_u64().map(|id| id as u32) else {
                continue;
            };
            let text = |key: &str| item[key].as_str().map(str::to_string);
            let parser = match old.iter().position(|m| m.id == id) {
                Some(i) => old.swap_remove(i).parser,
                None => vt100::Parser::new(nz(30), nz(100), 0),
            };
            self.mirrors.push(Mirror {
                id,
                title: text("title").unwrap_or_default(),
                state: text("state")
                    .and_then(|s| State::parse(&s))
                    .unwrap_or(State::Idle),
                note: text("note"),
                place: text("place"),
                fixed: item["fixed"].as_bool().unwrap_or(false),
                badge: item["badge"]["text"].as_str().map(|text| Badge {
                    text: text.to_string(),
                    tone: Tone::parse(item["badge"]["tone"].as_str().unwrap_or("")),
                }),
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
                mirror.parser = vt100::Parser::new(nz(rows), nz(cols), 0);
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
    /// True after asking the host for a new session: zoom into it when it shows up.
    follow_new: bool,
    newest: u32,
    /// What the host was last told this view is looking at.
    watching: u32,
}

impl App {
    fn now(&self) -> u64 {
        (js_sys::Date::now() - self.start) as u64
    }

    fn redraw(&self) {
        if let Some(gpu) = self.gpu.borrow().as_ref() {
            gpu.window.request_redraw();
        }
    }

    fn send(&self, text: &str) -> bool {
        self.ws.send_with_str(text).is_ok()
    }

    /// Brings the view in line with the host's list and tells the host what is watched.
    fn reconcile(&mut self) {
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
        self.selected = ids.get(self.ui.cursor).copied();
        let watching = match (self.ui.mode, self.selected) {
            (Mode::Focus, Some(id)) => id,
            _ => 0,
        };
        if watching != self.watching && self.send(&format!("watch {watching}")) {
            self.watching = watching;
        }
    }

    fn apply(&mut self, cmd: Cmd) {
        self.reconcile();
        let (states, ids): (Vec<State>, Vec<u32>) = {
            let board = self.board.borrow();
            board.mirrors.iter().map(|m| (m.state, m.id)).unzip()
        };
        let (w, h) = match self.gpu.borrow().as_ref() {
            Some(gpu) => gpu.size(),
            None => return,
        };
        match self.ui.apply(cmd, &states, w, h, self.now()) {
            Effect::None => {}
            Effect::Start(agent) => {
                self.follow_new = self.send(if agent { "agent" } else { "new" });
            }
            // The host keeps the history; this view has none to scroll.
            Effect::Scroll(..) => {}
            // Copying from the browser view is not built yet.
            Effect::Copy(..) => {}
            Effect::StartAt(i, agent) => {
                let kind = if agent { "agent" } else { "shell" };
                self.follow_new = self.send(&format!("start {} {kind}", ids[i]));
            }
            Effect::Close(i) => {
                self.send(&format!("close {}", ids[i]));
            }
        }
        self.selected = ids.get(self.ui.cursor).copied();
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
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => self.apply(Cmd::Click(self.mouse.0, self.mouse.1)),
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                if let Some(cmd) = keys::global_cmd(&event, self.mods.get()) {
                    self.apply(cmd);
                    return;
                }
                if self.ui.mode == Mode::Overview {
                    self.apply(keys::overview_cmd(&event.logical_key));
                    return;
                }
                let Some(id) = self.selected else {
                    return;
                };
                let board = self.board.borrow();
                let Some(mirror) = board.mirrors.iter().find(|m| m.id == id) else {
                    return;
                };
                let app_cursor = mirror.parser.screen().application_cursor();
                if let Some(bytes) = keys::encode(&event, self.mods.get(), app_cursor) {
                    let mut message = id.to_be_bytes().to_vec();
                    message.extend_from_slice(&bytes);
                    let _ = self.ws.send_with_u8_array(&message);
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
        follow_new: false,
        newest: 0,
        watching: 0,
    });
    Ok(())
}
