//! The browser build: the same renderer on a canvas, fed by the WebSocket of `server.rs`.
//! The grid size is the host's; this view mirrors it and sends key presses back.

use std::cell::RefCell;
use std::num::NonZeroU16;
use std::rc::Rc;
use std::sync::Arc;

use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{BinaryType, HtmlCanvasElement, MessageEvent, WebSocket};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::keyboard::ModifiersState;
use winit::platform::web::{EventLoopExtWebSys, WindowAttributesExtWebSys};
use winit::window::{Window, WindowId};

use crate::gpu::WindowGpu;
use crate::keys;
use crate::render::DEFAULT_BG;

fn nz(v: u16) -> NonZeroU16 {
    NonZeroU16::new(v.max(1)).unwrap()
}

struct App {
    parser: Rc<RefCell<vt100::Parser>>,
    gpu: Rc<RefCell<Option<WindowGpu>>>,
    ws: WebSocket,
    proxy: EventLoopProxy<()>,
    mods: ModifiersState,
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
        let attrs = Window::default_attributes().with_canvas(Some(canvas));
        let window = Arc::new(event_loop.create_window(attrs).expect("a window"));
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
        if let Some(gpu) = self.gpu.borrow().as_ref() {
            gpu.window.request_redraw();
        }
    }

    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::Resized(size) => {
                if let Some(gpu) = self.gpu.borrow_mut().as_mut() {
                    gpu.resize(size.width, size.height);
                    gpu.window.request_redraw();
                }
            }
            WindowEvent::ModifiersChanged(m) => self.mods = m.state(),
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                let app_cursor = self.parser.borrow().screen().application_cursor();
                if let Some(bytes) = keys::encode(&event, self.mods, app_cursor) {
                    let _ = self.ws.send_with_u8_array(&bytes);
                }
            }
            WindowEvent::RedrawRequested => {
                if let Some(gpu) = self.gpu.borrow_mut().as_mut() {
                    let px = (15.0 * gpu.window.scale_factor() as f32).round();
                    let parser = self.parser.borrow();
                    gpu.frame(DEFAULT_BG, |r| {
                        r.terminal(parser.screen(), 0.0, 0.0, px, true)
                    });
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
    // The link looks like #k=KEY&s=SESSION.
    let hash = location.hash()?;
    let field = |name: &str| {
        hash.trim_start_matches('#')
            .split('&')
            .find_map(|part| part.strip_prefix(name))
            .unwrap_or("")
            .to_string()
    };
    let (key, session) = (field("k="), field("s="));
    let url = format!("ws://{}/ws/{session}", location.host()?);
    let ws = WebSocket::new_with_str(&url, &key)?;
    ws.set_binary_type(BinaryType::Arraybuffer);

    let event_loop = EventLoop::<()>::with_user_event()
        .build()
        .map_err(|e| e.to_string())?;
    let proxy = event_loop.create_proxy();
    let parser = Rc::new(RefCell::new(vt100::Parser::new(nz(30), nz(100), 0)));

    let on_message = {
        let parser = parser.clone();
        let proxy = proxy.clone();
        Closure::<dyn FnMut(MessageEvent)>::new(move |ev: MessageEvent| {
            let data = ev.data();
            if let Some(text) = data.as_string() {
                let mut parts = text.split(' ');
                if parts.next() == Some("size") {
                    let cols = parts.next().and_then(|v| v.parse().ok()).unwrap_or(100);
                    let rows = parts.next().and_then(|v| v.parse().ok()).unwrap_or(30);
                    parser
                        .borrow_mut()
                        .screen_mut()
                        .set_size(nz(rows), nz(cols));
                }
            } else if let Ok(buf) = data.dyn_into::<js_sys::ArrayBuffer>() {
                let bytes = js_sys::Uint8Array::new(&buf).to_vec();
                parser.borrow_mut().process(&bytes);
            }
            let _ = proxy.send_event(());
        })
    };
    ws.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
    on_message.forget();

    event_loop.spawn_app(App {
        parser,
        gpu: Rc::new(RefCell::new(None)),
        ws,
        proxy,
        mods: ModifiersState::empty(),
    });
    Ok(())
}
