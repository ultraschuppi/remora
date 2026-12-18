//! The native window: all sessions, as an overview or with one in focus.

use std::sync::Arc;
use std::time::{Duration, Instant};

use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{Window, WindowId};

use crate::gpu::WindowGpu;
use crate::hub::Hub;
use crate::keys;
use crate::scenario::Scenario;
use crate::server::{self, Web};
use crate::session::{Clock, Session, State};
use crate::ui::{Mode, Ui, BACKDROP};

struct App {
    hub: Arc<Hub>,
    ui: Ui,
    gpu: Option<WindowGpu>,
    web: Option<Web>,
    mods: ModifiersState,
    mouse: (f32, f32),
    /// What to start once the window exists.
    command: Vec<String>,
    scenario: Option<Scenario>,
}

impl App {
    fn now(&self) -> u64 {
        self.hub.clock.now()
    }

    fn redraw(&self) {
        if let Some(gpu) = &self.gpu {
            gpu.window.request_redraw();
        }
    }

    fn selected(&self) -> Option<Arc<Session>> {
        self.hub.list().get(self.ui.cursor).cloned()
    }

    /// Gives every pty session the grid that fits the window when in focus.
    fn fit(&mut self) {
        if let Some(gpu) = &self.gpu {
            let (w, h) = gpu.size();
            let (cols, rows) = self.ui.grid(&gpu.renderer, w, h);
            self.hub.resize_all(cols, rows);
        }
        self.redraw();
    }

    /// Call after the mode, the cursor or the session list changed.
    fn sync(&mut self) {
        let list = self.hub.list();
        self.ui.cursor = self.ui.cursor.min(list.len().saturating_sub(1));
        for (i, s) in list.iter().enumerate() {
            s.set_watched(self.ui.mode == Mode::Focus && i == self.ui.cursor);
        }
        self.redraw();
    }

    fn set_mode(&mut self, mode: Mode) {
        let now = self.now();
        self.ui.set_mode(mode, now);
        self.sync();
    }

    fn new_session(&mut self) {
        match self.hub.spawn(&[]) {
            Ok(_) => {
                self.ui.cursor = self.hub.list().len() - 1;
                self.set_mode(Mode::Focus);
            }
            Err(e) => eprintln!("remora: {e}"),
        }
    }

    fn set_zoom(&mut self, zoom: f32) {
        self.ui.zoom = zoom.clamp(0.5, 4.0);
        self.fit();
    }

    /// Keys that work in both modes. Returns true when the key was used.
    fn shortcut(&mut self, key: &Key) -> bool {
        let ctrl = self.mods.control_key();
        let ctrl_shift = ctrl && self.mods.shift_key();
        let cmd = self.mods.super_key() && cfg!(target_os = "macos");
        if ctrl && matches!(key, Key::Named(NamedKey::Tab)) {
            let mode = if self.ui.mode == Mode::Focus {
                Mode::Overview
            } else {
                Mode::Focus
            };
            self.set_mode(mode);
            return true;
        }
        let Key::Character(s) = key else {
            return false;
        };
        match s.to_lowercase().as_str() {
            "n" if ctrl_shift => self.new_session(),
            "o" if ctrl_shift => {
                if let (Some(web), Some(session)) = (&self.web, self.selected()) {
                    server::open_in_browser(&web.link(session.id));
                }
            }
            "v" if (ctrl_shift || cmd) && self.ui.mode == Mode::Focus => {
                if let (Some(session), Ok(text)) = (
                    self.selected(),
                    arboard::Clipboard::new().and_then(|mut c| c.get_text()),
                ) {
                    session.paste(&text);
                }
            }
            "=" | "+" if ctrl || cmd => self.set_zoom(self.ui.zoom * 1.1),
            // Ctrl+- is also a terminal control key; the app takes it for zoom.
            "-" | "_" if (ctrl && !self.mods.alt_key()) || cmd => self.set_zoom(self.ui.zoom / 1.1),
            "0" if ctrl || cmd => self.set_zoom(1.0),
            _ => return false,
        }
        true
    }

    fn overview_key(&mut self, key: &Key) {
        let list = self.hub.list();
        let n = list.len();
        if self.ui.confirm_close {
            self.ui.confirm_close = false;
            if matches!(key, Key::Character(s) if s.eq_ignore_ascii_case("y")) {
                if let Some(session) = self.selected() {
                    session.kill();
                    self.hub.wake();
                }
            }
            self.redraw();
            return;
        }
        let cols = match &self.gpu {
            Some(gpu) => {
                let (w, h) = gpu.size();
                self.ui.columns(n, w, h)
            }
            None => 1,
        };
        let cursor = self.ui.cursor;
        let step = |by: isize| (cursor as isize + by).clamp(0, n as isize - 1) as usize;
        match key {
            Key::Named(NamedKey::Enter | NamedKey::Space | NamedKey::Escape) if n > 0 => {
                self.set_mode(Mode::Focus);
                return;
            }
            Key::Named(NamedKey::ArrowLeft) if n > 0 => self.ui.cursor = step(-1),
            Key::Named(NamedKey::ArrowRight) if n > 0 => self.ui.cursor = step(1),
            Key::Named(NamedKey::ArrowUp) if cursor >= cols => self.ui.cursor = cursor - cols,
            Key::Named(NamedKey::ArrowDown) if cursor + cols < n => self.ui.cursor = cursor + cols,
            Key::Character(s) => match s.to_lowercase().as_str() {
                "h" if n > 0 => self.ui.cursor = step(-1),
                "l" if n > 0 => self.ui.cursor = step(1),
                "k" if cursor >= cols => self.ui.cursor = cursor - cols,
                "j" if cursor + cols < n => self.ui.cursor = cursor + cols,
                "n" => {
                    self.new_session();
                    return;
                }
                "x" if n > 0 => self.ui.confirm_close = true,
                d if d.len() == 1 && d.as_bytes()[0].is_ascii_digit() => {
                    let i = (d.as_bytes()[0] - b'0') as usize;
                    if (1..=n).contains(&i) {
                        self.ui.cursor = i - 1;
                        self.set_mode(Mode::Focus);
                        return;
                    }
                }
                _ => {}
            },
            _ => {}
        }
        self.sync();
    }
}

impl ApplicationHandler<()> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("remora")
            .with_inner_size(winit::dpi::LogicalSize::new(1200.0, 760.0));
        let window = Arc::new(event_loop.create_window(attrs).expect("a window"));
        self.ui.scale = window.scale_factor() as f32;
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle(
            Box::new(event_loop.owned_display_handle()),
        ));
        match pollster::block_on(WindowGpu::new(window, instance)) {
            Ok(gpu) => self.gpu = Some(gpu),
            Err(e) => {
                eprintln!("remora: {e}");
                event_loop.exit();
                return;
            }
        }
        self.fit();
        if let Some(scenario) = self.scenario.take() {
            scenario.play_live(&self.hub);
        } else if let Err(e) = self.hub.spawn(&self.command) {
            eprintln!("remora: {e}");
            event_loop.exit();
            return;
        }
        self.sync();
    }

    fn new_events(&mut self, _: &ActiveEventLoop, cause: StartCause) {
        if matches!(cause, StartCause::ResumeTimeReached { .. }) {
            self.redraw();
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.ui.animating(self.now()) {
            self.redraw();
            event_loop.set_control_flow(ControlFlow::Poll);
        } else if self.hub.list().iter().any(|s| s.state() == State::Working) {
            // "Working" ends by time alone, so look again soon.
            event_loop.set_control_flow(ControlFlow::WaitUntil(
                Instant::now() + Duration::from_millis(300),
            ));
        } else {
            event_loop.set_control_flow(ControlFlow::Wait);
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, _: ()) {
        let focused = (self.ui.mode == Mode::Focus)
            .then(|| self.selected().map(|s| s.id))
            .flatten();
        if self.hub.reap() > 0 {
            let list = self.hub.list();
            if list.is_empty() {
                event_loop.exit();
                return;
            }
            // The session in focus ended: back to the overview. Another one ended: stay.
            match focused.and_then(|id| list.iter().position(|s| s.id == id)) {
                Some(i) => self.ui.cursor = i,
                None if focused.is_some() => {
                    let now = self.now();
                    self.ui.set_mode(Mode::Overview, now);
                }
                None => {}
            }
            self.sync();
        }
        self.redraw();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let Some(gpu) = &mut self.gpu {
                    gpu.resize(size.width, size.height);
                }
                self.fit();
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.ui.scale = scale_factor as f32;
                self.fit();
            }
            WindowEvent::ModifiersChanged(m) => self.mods = m.state(),
            WindowEvent::CursorMoved { position, .. } => {
                self.mouse = (position.x as f32, position.y as f32);
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } if self.ui.mode == Mode::Overview => {
                if let Some(gpu) = &self.gpu {
                    let (w, h) = gpu.size();
                    let n = self.hub.list().len();
                    if let Some(i) = self.ui.tile_at(n, w, h, self.mouse.0, self.mouse.1) {
                        self.ui.cursor = i;
                        self.set_mode(Mode::Focus);
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } if self.ui.mode == Mode::Focus => {
                let lines = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y * 3.0,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 20.0,
                };
                if let Some(session) = self.selected() {
                    session.scroll(lines.round() as i32);
                }
                self.redraw();
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                if self.shortcut(&event.logical_key) {
                    return;
                }
                if self.ui.mode == Mode::Overview {
                    self.overview_key(&event.logical_key);
                    return;
                }
                let Some(session) = self.selected() else {
                    return;
                };
                let app_cursor = session.with_screen(|s| s.application_cursor());
                if let Some(bytes) = keys::encode(&event, self.mods, app_cursor) {
                    session.scroll(i32::MIN / 2);
                    session.write(&bytes);
                }
            }
            WindowEvent::RedrawRequested => {
                let list = self.hub.list();
                let now = self.now();
                let ui = &mut self.ui;
                if let Some(gpu) = &mut self.gpu {
                    gpu.frame(BACKDROP, |r| ui.draw(r, &list, now));
                }
            }
            _ => {}
        }
    }
}

/// Opens the window and runs until it closes or the last session ends. With a scenario the
/// sessions are scripted and the window starts in the overview.
pub fn run(
    command: &[String],
    port: Option<u16>,
    scenario: Option<Scenario>,
) -> Result<(), String> {
    let event_loop = EventLoop::<()>::with_user_event()
        .build()
        .map_err(|e| format!("no event loop: {e}"))?;
    let proxy = event_loop.create_proxy();
    let hub = Hub::new(Clock::real(), move || {
        let _ = proxy.send_event(());
    });
    let web = match port {
        Some(port) => match server::start(hub.clone(), port) {
            Ok(web) => {
                println!(
                    "web view on 127.0.0.1:{}   (Ctrl+Shift+O opens the selected terminal)",
                    web.port
                );
                Some(web)
            }
            Err(e) => {
                eprintln!("remora: no web view: {e}");
                None
            }
        },
        None => None,
    };
    let mode = if scenario.is_some() {
        Mode::Overview
    } else {
        Mode::Focus
    };
    let mut app = App {
        hub,
        ui: Ui::new(mode, 1.0),
        gpu: None,
        web,
        mods: ModifiersState::empty(),
        mouse: (0.0, 0.0),
        command: command.to_vec(),
        scenario,
    };
    event_loop
        .run_app(&mut app)
        .map_err(|e| format!("event loop: {e}"))
}
