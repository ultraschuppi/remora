//! The native window: one terminal session, drawn on the GPU.

use std::sync::Arc;

use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{Key, ModifiersState};
use winit::window::{Window, WindowId};

use crate::gpu::{WindowGpu, BASE_FONT_PX};
use crate::keys;
use crate::server;
use crate::session::Session;

struct App {
    session: Arc<Session>,
    link: Option<String>,
    gpu: Option<WindowGpu>,
    mods: ModifiersState,
    zoom: f32,
}

impl App {
    fn fit(&mut self) {
        if let Some(gpu) = &self.gpu {
            let (cols, rows) = gpu.grid();
            self.session.resize(cols, rows);
            gpu.window.request_redraw();
        }
    }

    fn set_zoom(&mut self, zoom: f32) {
        self.zoom = zoom.clamp(0.5, 4.0);
        if let Some(gpu) = &mut self.gpu {
            let px = BASE_FONT_PX * gpu.window.scale_factor() as f32 * self.zoom;
            gpu.renderer.set_font_px(px);
        }
        self.fit();
    }

    /// Keys the app keeps for itself. Returns true when the key was used.
    fn shortcut(&mut self, key: &Key) -> bool {
        let ctrl_shift = self.mods.control_key() && self.mods.shift_key();
        let cmd = self.mods.super_key() && cfg!(target_os = "macos");
        let Key::Character(s) = key else {
            return false;
        };
        let c = s.to_lowercase();
        match c.as_str() {
            "v" if ctrl_shift || cmd => {
                if let Ok(text) = arboard::Clipboard::new().and_then(|mut c| c.get_text()) {
                    self.session.paste(&text);
                }
            }
            "o" if ctrl_shift => {
                if let Some(link) = &self.link {
                    server::open_in_browser(link);
                }
            }
            "=" | "+" if self.mods.control_key() || cmd => self.set_zoom(self.zoom * 1.1),
            "-" | "_" if (self.mods.control_key() && !self.mods.alt_key()) || cmd => {
                // Ctrl+- is also a terminal control key; the app takes it for zoom.
                self.set_zoom(self.zoom / 1.1)
            }
            "0" if self.mods.control_key() || cmd => self.set_zoom(1.0),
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
            .with_inner_size(winit::dpi::LogicalSize::new(1100.0, 700.0));
        let window = Arc::new(event_loop.create_window(attrs).expect("a window"));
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
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, _: ()) {
        if self.session.exited() {
            event_loop.exit();
        } else if let Some(gpu) = &self.gpu {
            gpu.window.request_redraw();
        }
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
            WindowEvent::ScaleFactorChanged { .. } => self.set_zoom(self.zoom),
            WindowEvent::ModifiersChanged(m) => self.mods = m.state(),
            WindowEvent::MouseWheel { delta, .. } => {
                let lines = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y * 3.0,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 20.0,
                };
                self.session.scroll(lines.round() as i32);
                if let Some(gpu) = &self.gpu {
                    gpu.window.request_redraw();
                }
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                if self.shortcut(&event.logical_key) {
                    return;
                }
                let app_cursor = self.session.with_screen(|s| s.application_cursor());
                if let Some(bytes) = keys::encode(&event, self.mods, app_cursor) {
                    self.session.scroll(i32::MIN / 2);
                    self.session.write(&bytes);
                }
            }
            WindowEvent::RedrawRequested => {
                if let Some(gpu) = &mut self.gpu {
                    self.session.with_screen(|s| gpu.draw(s));
                }
            }
            _ => {}
        }
    }
}

/// Opens the window and runs until it closes or the program in the terminal ends.
pub fn run(command: &[String], port: Option<u16>) -> Result<(), String> {
    let event_loop = EventLoop::<()>::with_user_event()
        .build()
        .map_err(|e| format!("no event loop: {e}"))?;
    let proxy = event_loop.create_proxy();
    let session = Session::spawn(command, 100, 30, move || {
        let _ = proxy.send_event(());
    })?;
    let link = match port {
        Some(port) => match server::start(session.clone(), port) {
            Ok(link) => {
                println!("web view: {link}   (Ctrl+Shift+O opens it)");
                Some(link)
            }
            Err(e) => {
                eprintln!("remora: no web view: {e}");
                None
            }
        },
        None => None,
    };
    let mut app = App {
        session,
        link,
        gpu: None,
        mods: ModifiersState::empty(),
        zoom: 1.0,
    };
    event_loop
        .run_app(&mut app)
        .map_err(|e| format!("event loop: {e}"))
}
