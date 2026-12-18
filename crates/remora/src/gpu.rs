//! A window (or browser canvas) with a wgpu surface and the terminal renderer on it.

use std::sync::Arc;

use winit::window::Window;

use crate::render::Renderer;

pub const BASE_FONT_PX: f32 = 15.0;

pub struct WindowGpu {
    pub window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    pub renderer: Renderer,
}

impl WindowGpu {
    pub async fn new(window: Arc<Window>, instance: wgpu::Instance) -> Result<Self, String> {
        let surface = instance
            .create_surface(window.clone())
            .map_err(|e| format!("no surface: {e}"))?;
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                compatible_surface: Some(&surface),
                ..Default::default()
            })
            .await
            .map_err(|e| format!("no graphics adapter: {e}"))?;
        let limits = if cfg!(target_arch = "wasm32") {
            wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits())
        } else {
            wgpu::Limits::default()
        };
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("remora"),
                required_limits: limits,
                ..Default::default()
            })
            .await
            .map_err(|e| format!("no graphics device: {e}"))?;

        let size = window.inner_size();
        let config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .ok_or("the surface does not work with this adapter")?;
        surface.configure(&device, &config);
        let font_px = BASE_FONT_PX * window.scale_factor() as f32;
        let renderer = Renderer::new(&device, config.format, font_px);
        Ok(WindowGpu {
            window,
            surface,
            device,
            queue,
            config,
            renderer,
        })
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
    }

    /// Columns and rows that fit into the window at the current font size.
    pub fn grid(&self) -> (u16, u16) {
        self.renderer
            .grid_for(self.config.width, self.config.height)
    }

    pub fn draw(&mut self, screen: &vt100::Screen) {
        use wgpu::CurrentSurfaceTexture as T;
        let frame = match self.surface.get_current_texture() {
            T::Success(f) | T::Suboptimal(f) => f,
            T::Outdated | T::Lost => {
                self.surface.configure(&self.device, &self.config);
                self.window.request_redraw();
                return;
            }
            _ => return,
        };
        let view = frame.texture.create_view(&Default::default());
        self.renderer.draw(
            &self.device,
            &self.queue,
            &view,
            (self.config.width, self.config.height),
            screen,
        );
        self.window.pre_present_notify();
        self.queue.present(frame);
    }
}
