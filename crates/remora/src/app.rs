//! The native window: turns window events into commands and terminal input, and draws.

use std::sync::Arc;
use std::time::{Duration, Instant};

use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{Window, WindowId};

use crate::control::{Cmd, Control};
use crate::gpu::WindowGpu;
use crate::hub::Hub;
use crate::keys;
use crate::scenario::Scenario;
use crate::server::{self, Web};
use crate::session::{Clock, State};
use crate::ui::{Mode, BACKDROP};

struct App {
    ctl: Control,
    gpu: Option<WindowGpu>,
    web: Option<Web>,
    mods: ModifiersState,
    mouse: (f32, f32),
    /// What to start once the window exists.
    command: Vec<String>,
    scenario: Option<Scenario>,
}

/// The command a key means in the overview.
fn overview_cmd(key: &Key) -> Cmd {
    match key {
        Key::Named(NamedKey::Enter | NamedKey::Space | NamedKey::Escape) => Cmd::Open,
        Key::Named(NamedKey::Tab) => Cmd::Next,
        Key::Named(NamedKey::ArrowLeft) => Cmd::Left,
        Key::Named(NamedKey::ArrowRight) => Cmd::Right,
        Key::Named(NamedKey::ArrowUp) => Cmd::Up,
        Key::Named(NamedKey::ArrowDown) => Cmd::Down,
        Key::Character(s) => match s.to_lowercase().as_str() {
            "h" => Cmd::Left,
            "l" => Cmd::Right,
            "k" => Cmd::Up,
            "j" => Cmd::Down,
            "x" => Cmd::Close,
            "n" => Cmd::New,
            "a" => Cmd::Agent,
            "y" => Cmd::Yes,
            d if d.len() == 1 && (b'1'..=b'9').contains(&d.as_bytes()[0]) => {
                Cmd::Jump((d.as_bytes()[0] - b'0') as usize)
            }
            _ => Cmd::Other,
        },
        _ => Cmd::Other,
    }
}

impl App {
    fn redraw(&self) {
        if let Some(gpu) = &self.gpu {
            gpu.window.request_redraw();
        }
    }

    fn size(&self) -> (f32, f32) {
        self.gpu.as_ref().map(|g| g.size()).unwrap_or((1.0, 1.0))
    }

    /// Gives every pty session the grid that fits the window when in focus.
    fn fit(&mut self) {
        if let Some(gpu) = &self.gpu {
            let (w, h) = gpu.size();
            let (cols, rows) = self.ctl.ui.grid(&gpu.renderer, w, h);
            self.ctl.hub.resize_all(cols, rows);
        }
        self.redraw();
    }

    fn apply(&mut self, cmd: Cmd) {
        let (w, h) = self.size();
        self.ctl.apply(cmd, w, h);
        self.redraw();
    }

    /// For the commands that start a session: they also work while a terminal is in focus.
    fn start(&mut self, agent: bool) {
        self.ctl.new_session(agent);
        self.fit();
    }

    fn set_zoom(&mut self, zoom: f32) {
        self.ctl.ui.zoom = zoom.clamp(0.5, 4.0);
        self.fit();
    }

    /// Keys that work in both modes. Returns true when the key was used.
    fn shortcut(&mut self, key: &Key) -> bool {
        let ctrl = self.mods.control_key();
        let ctrl_shift = ctrl && self.mods.shift_key();
        let cmd = self.mods.super_key() && cfg!(target_os = "macos");
        if ctrl && matches!(key, Key::Named(NamedKey::Tab)) {
            self.apply(Cmd::Toggle);
            return true;
        }
        let Key::Character(s) = key else {
            return false;
        };
        let focus = self.ctl.ui.mode == Mode::Focus;
        match s.to_lowercase().as_str() {
            "n" if ctrl_shift => self.start(false),
            "a" if ctrl_shift => self.start(true),
            "j" if ctrl_shift => self.apply(Cmd::Next),
            "o" if ctrl_shift => {
                if let (Some(web), Some(session)) = (&self.web, self.ctl.selected()) {
                    server::open_in_browser(&web.link(session.id));
                }
            }
            "v" if (ctrl_shift || cmd) && focus => {
                if let (Some(session), Ok(text)) = (
                    self.ctl.selected(),
                    arboard::Clipboard::new().and_then(|mut c| c.get_text()),
                ) {
                    session.paste(&text);
                }
            }
            "=" | "+" if ctrl || cmd => self.set_zoom(self.ctl.ui.zoom * 1.1),
            // Ctrl+- is also a terminal control key; the app takes it for zoom.
            "-" | "_" if (ctrl && !self.mods.alt_key()) || cmd => {
                self.set_zoom(self.ctl.ui.zoom / 1.1)
            }
            "0" if ctrl || cmd => self.set_zoom(1.0),
            _ => return false,
        }
        true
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
        self.ctl.ui.scale = window.scale_factor() as f32;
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
            scenario.play_live(&self.ctl.hub);
        } else if let Err(e) = self.ctl.hub.spawn(&self.command) {
            eprintln!("remora: {e}");
            event_loop.exit();
            return;
        }
        self.ctl.sync();
    }

    fn new_events(&mut self, _: &ActiveEventLoop, cause: StartCause) {
        if matches!(cause, StartCause::ResumeTimeReached { .. }) {
            self.redraw();
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let hub = &self.ctl.hub;
        if self.ctl.ui.animating(hub.clock.now()) {
            self.redraw();
            event_loop.set_control_flow(ControlFlow::Poll);
        } else if hub.list().iter().any(|s| s.state() == State::Working) {
            // "Working" ends by time alone, so look again soon.
            event_loop.set_control_flow(ControlFlow::WaitUntil(
                Instant::now() + Duration::from_millis(300),
            ));
        } else {
            event_loop.set_control_flow(ControlFlow::Wait);
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, _: ()) {
        // A session changed. When the last one ended, so does the app.
        if self.ctl.reap() && self.gpu.is_some() {
            event_loop.exit();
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
                self.ctl.ui.scale = scale_factor as f32;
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
            } => self.apply(Cmd::Click(self.mouse.0, self.mouse.1)),
            WindowEvent::MouseWheel { delta, .. } if self.ctl.ui.mode == Mode::Focus => {
                let lines = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y * 3.0,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 20.0,
                };
                if let Some(session) = self.ctl.selected() {
                    session.scroll(lines.round() as i32);
                }
                self.redraw();
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                if self.shortcut(&event.logical_key) {
                    return;
                }
                if self.ctl.ui.mode == Mode::Overview {
                    self.apply(overview_cmd(&event.logical_key));
                    return;
                }
                let Some(session) = self.ctl.selected() else {
                    return;
                };
                let app_cursor = session.with_screen(|s| s.application_cursor());
                if let Some(bytes) = keys::encode(&event, self.mods, app_cursor) {
                    session.scroll(i32::MIN / 2);
                    session.write(&bytes);
                }
            }
            WindowEvent::RedrawRequested => {
                let list = self.ctl.hub.list();
                let now = self.ctl.hub.clock.now();
                let ui = &mut self.ctl.ui;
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
    let hub = Hub::with_hooks(Clock::real(), move || {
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
        ctl: Control::new(hub, mode),
        gpu: None,
        web,
        mods: ModifiersState::empty(),
        mouse: (0.0, 0.0),
        command: command.to_vec(),
        scenario,
    };
    let hub = app.ctl.hub.clone();
    let result = event_loop
        .run_app(&mut app)
        .map_err(|e| format!("event loop: {e}"));
    hub.cleanup();
    result
}
