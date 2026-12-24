//! Renders a frame to a PNG without opening a window. This is how an agent (or a test)
//! looks at the UI.

use std::path::Path;

use crate::render::Renderer;

/// `size` picks the image size once the renderer exists (it knows the font metrics);
/// `paint` puts the frame together.
pub fn render_png(
    software: bool,
    out: &Path,
    clear: [u8; 3],
    size: impl FnOnce(&Renderer) -> (u32, u32),
    paint: impl FnOnce(&mut Renderer),
) -> Result<(u32, u32), String> {
    pollster::block_on(render(software, out, clear, size, paint))
}

async fn render(
    software: bool,
    out: &Path,
    clear: [u8; 3],
    size: impl FnOnce(&Renderer) -> (u32, u32),
    paint: impl FnOnce(&mut Renderer),
) -> Result<(u32, u32), String> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let mut adapter = None;
    if !software {
        adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions::default())
            .await
            .ok();
    }
    let adapter = match adapter {
        Some(a) => a,
        None => instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                force_fallback_adapter: true,
                ..Default::default()
            })
            .await
            .map_err(|e| format!("no graphics adapter: {e}"))?,
    };
    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor::default())
        .await
        .map_err(|e| format!("no graphics device: {e}"))?;

    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut renderer = Renderer::new(&device, format);
    let (width, height) = size(&renderer);
    let (width, height) = (width.clamp(1, 8192), height.clamp(1, 8192));

    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("shot"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        texture_binding_view_dimension: None,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    renderer.begin((width, height), clear);
    paint(&mut renderer);
    renderer.end(&device, &queue, &view);

    let stride = (width * 4).div_ceil(256) * 256;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("shot"),
        size: (stride * height) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(stride),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([encoder.finish()]);

    let (tx, rx) = std::sync::mpsc::channel();
    buffer.map_async(wgpu::MapMode::Read, .., move |r| {
        let _ = tx.send(r);
    });
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .map_err(|e| format!("gpu poll: {e}"))?;
    rx.recv()
        .map_err(|e| format!("gpu readback: {e}"))?
        .map_err(|e| format!("gpu readback: {e}"))?;
    let data = buffer
        .get_mapped_range(..)
        .map_err(|e| format!("gpu readback: {e}"))?;
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for row in 0..height {
        let start = (row * stride) as usize;
        pixels.extend_from_slice(&data[start..start + (width * 4) as usize]);
    }

    std::fs::write(out, encode_png(&pixels, width, height)?)
        .map_err(|e| format!("{}: {e}", out.display()))?;
    Ok((width, height))
}

/// RGBA rows from the top as a PNG file.
pub fn encode_png(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    let mut enc = png::Encoder::new(&mut bytes, width, height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().map_err(|e| format!("png: {e}"))?;
    writer
        .write_image_data(rgba)
        .map_err(|e| format!("png: {e}"))?;
    writer.finish().map_err(|e| format!("png: {e}"))?;
    Ok(bytes)
}
