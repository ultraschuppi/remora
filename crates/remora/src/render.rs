//! Draws a terminal screen with wgpu: one instanced quad per background, glyph and cursor.
//! The target is any texture view, so a window, a browser canvas and an offscreen image
//! all go through the same code.

use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use fontdue::{Font, FontSettings};

pub const DEFAULT_FG: [u8; 3] = [0xd8, 0xd8, 0xd8];
pub const DEFAULT_BG: [u8; 3] = [0x16, 0x16, 0x1a];
const CURSOR: [u8; 3] = [0xb4, 0xb4, 0xb4];
const ATLAS: u32 = 1024;

const SHADER: &str = r#"
struct U { screen: vec2<f32>, pad: vec2<f32> };
@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var atlas: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;

struct Inst {
  @location(0) rect: vec4<f32>,
  @location(1) uv: vec4<f32>,
  @location(2) color: vec4<f32>,
};
struct VO {
  @builtin(position) pos: vec4<f32>,
  @location(0) uv: vec2<f32>,
  @location(1) color: vec4<f32>,
};

@vertex
fn vs(@builtin(vertex_index) vi: u32, i: Inst) -> VO {
  let c = vec2<f32>(f32(vi & 1u), f32((vi >> 1u) & 1u));
  let p = i.rect.xy + c * i.rect.zw;
  var o: VO;
  o.pos = vec4<f32>(p.x / u.screen.x * 2.0 - 1.0, 1.0 - p.y / u.screen.y * 2.0, 0.0, 1.0);
  o.uv = mix(i.uv.xy, i.uv.zw, c);
  o.color = i.color;
  return o;
}

@fragment
fn fs(v: VO) -> @location(0) vec4<f32> {
  let a = textureSample(atlas, samp, v.uv).r;
  return vec4<f32>(v.color.rgb, v.color.a * a);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Inst {
    rect: [f32; 4],
    uv: [f32; 4],
    color: [f32; 4],
}

#[derive(Clone, Copy)]
struct Glyph {
    uv: [f32; 4],
    w: f32,
    h: f32,
    xmin: f32,
    ymin: f32,
}

/// Glyph cache: rasterized on the CPU on first use, packed in rows into one R8 texture.
struct Atlas {
    pixels: Vec<u8>,
    glyphs: HashMap<char, Option<Glyph>>,
    x: u32,
    y: u32,
    row_h: u32,
    dirty: bool,
}

impl Atlas {
    fn new() -> Self {
        let mut a = Atlas {
            pixels: vec![0; (ATLAS * ATLAS) as usize],
            glyphs: HashMap::new(),
            x: 0,
            y: 0,
            row_h: 0,
            dirty: true,
        };
        a.reset();
        a
    }

    fn reset(&mut self) {
        self.pixels.fill(0);
        self.glyphs.clear();
        // A 2x2 white block at the origin: solid quads sample its middle.
        for (x, y) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            self.pixels[(y * ATLAS + x) as usize] = 255;
        }
        self.x = 3;
        self.y = 0;
        self.row_h = 2;
        self.dirty = true;
    }

    fn alloc(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        if self.x + w + 1 > ATLAS {
            self.x = 0;
            self.y += self.row_h + 1;
            self.row_h = 0;
        }
        if self.y + h + 1 > ATLAS || w + 1 > ATLAS {
            return None;
        }
        let at = (self.x, self.y);
        self.x += w + 1;
        self.row_h = self.row_h.max(h);
        Some(at)
    }
}

pub struct Renderer {
    pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    uniform: wgpu::Buffer,
    texture: wgpu::Texture,
    instances: wgpu::Buffer,
    instance_cap: usize,
    srgb_target: bool,
    fonts: Vec<Font>,
    atlas: Atlas,
    px: f32,
    cell_w: f32,
    cell_h: f32,
    ascent: f32,
}

impl Renderer {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, font_px: f32) -> Self {
        let mut fonts = vec![
            Font::from_bytes(epaint_default_fonts::HACK_REGULAR, FontSettings::default())
                .expect("bundled font"),
            Font::from_bytes(
                epaint_default_fonts::NOTO_EMOJI_REGULAR,
                FontSettings::default(),
            )
            .expect("bundled symbol font"),
        ];
        fonts.extend(system_fallback_fonts());

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("term"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("screen"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("atlas"),
            size: wgpu::Extent3d {
                width: ATLAS,
                height: ATLAS,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            texture_binding_view_dimension: None,
            view_formats: &[],
        });
        let atlas_view = texture.create_view(&Default::default());
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("nearest"),
            ..Default::default()
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("term"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("term"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&atlas_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("term"),
            bind_group_layouts: &[Some(&layout)],
            ..Default::default()
        });
        let attrs = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("term"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Inst>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &attrs,
                })],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let instance_cap = 4096;
        let instances = Self::instance_buffer(device, instance_cap);
        let mut r = Renderer {
            pipeline,
            bind_group,
            uniform,
            texture,
            instances,
            instance_cap,
            srgb_target: format.has_srgb_suffix(),
            fonts,
            atlas: Atlas::new(),
            px: 0.0,
            cell_w: 1.0,
            cell_h: 1.0,
            ascent: 0.0,
        };
        r.set_font_px(font_px);
        r
    }

    fn instance_buffer(device: &wgpu::Device, cap: usize) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("instances"),
            size: (cap * std::mem::size_of::<Inst>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    pub fn font_px(&self) -> f32 {
        self.px
    }

    pub fn set_font_px(&mut self, px: f32) {
        let px = px.clamp(6.0, 96.0).round();
        if px == self.px {
            return;
        }
        self.px = px;
        let font = &self.fonts[0];
        let lm = font
            .horizontal_line_metrics(px)
            .expect("font has line metrics");
        self.ascent = lm.ascent.round();
        self.cell_h = (lm.ascent - lm.descent + lm.line_gap).ceil().max(1.0);
        self.cell_w = font.metrics('M', px).advance_width.ceil().max(1.0);
        self.atlas.reset();
    }

    /// Cell size in pixels.
    pub fn cell_size(&self) -> (f32, f32) {
        (self.cell_w, self.cell_h)
    }

    /// How many columns and rows fit into a target of this size.
    pub fn grid_for(&self, width: u32, height: u32) -> (u16, u16) {
        let cols = (width as f32 / self.cell_w).floor().clamp(2.0, 1000.0);
        let rows = (height as f32 / self.cell_h).floor().clamp(1.0, 1000.0);
        (cols as u16, rows as u16)
    }

    fn glyph(&mut self, ch: char) -> Option<Glyph> {
        if let Some(g) = self.atlas.glyphs.get(&ch) {
            return *g;
        }
        let made = self.rasterize(ch);
        self.atlas.glyphs.insert(ch, made);
        made
    }

    fn rasterize(&mut self, ch: char) -> Option<Glyph> {
        // The first font that has the glyph wins. Fallback fonts are drawn a little smaller
        // so their symbols stay inside one or two cells. No font: draw nothing.
        let idx = self.fonts.iter().position(|f| f.has_glyph(ch))?;
        let px = if idx == 0 {
            self.px
        } else {
            (self.px * 0.85).round()
        };
        let (m, bitmap) = self.fonts[idx].rasterize(ch, px);
        if m.width == 0 || m.height == 0 {
            return None;
        }
        let (w, h) = (m.width as u32, m.height as u32);
        let (x, y) = match self.atlas.alloc(w, h) {
            Some(at) => at,
            None => {
                // Full: start over. The frame being built keeps a few stale quads for one
                // frame; the next frame is clean.
                self.atlas.reset();
                self.atlas.alloc(w, h)?
            }
        };
        for row in 0..h {
            let dst = ((y + row) * ATLAS + x) as usize;
            let src = (row * w) as usize;
            self.atlas.pixels[dst..dst + w as usize]
                .copy_from_slice(&bitmap[src..src + w as usize]);
        }
        self.atlas.dirty = true;
        let a = ATLAS as f32;
        Some(Glyph {
            uv: [
                x as f32 / a,
                y as f32 / a,
                (x + w) as f32 / a,
                (y + h) as f32 / a,
            ],
            w: w as f32,
            h: h as f32,
            xmin: m.xmin as f32,
            ymin: m.ymin as f32,
        })
    }

    fn color(&self, rgb: [u8; 3], alpha: f32) -> [f32; 4] {
        let f = |v: u8| {
            let c = v as f32 / 255.0;
            if self.srgb_target {
                if c <= 0.04045 {
                    c / 12.92
                } else {
                    ((c + 0.055) / 1.055).powf(2.4)
                }
            } else {
                c
            }
        };
        [f(rgb[0]), f(rgb[1]), f(rgb[2]), alpha]
    }

    fn solid(&self, x: f32, y: f32, w: f32, h: f32, rgb: [u8; 3]) -> Inst {
        let t = 1.0 / ATLAS as f32;
        Inst {
            rect: [x, y, w, h],
            uv: [t, t, t, t],
            color: self.color(rgb, 1.0),
        }
    }

    /// Draws `screen` into `view`, which is `size` pixels large. The grid sits at the top left.
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        view: &wgpu::TextureView,
        size: (u32, u32),
        screen: &vt100::Screen,
    ) {
        let (rows, cols) = screen.size();
        let (rows, cols) = (rows.get(), cols.get());
        let (cw, ch) = (self.cell_w, self.cell_h);
        let cursor = if screen.hide_cursor() || screen.scrollback() > 0 {
            None
        } else {
            Some(screen.cursor_position())
        };

        let mut backs: Vec<Inst> = Vec::new();
        let mut fronts: Vec<Inst> = Vec::new();
        for row in 0..rows {
            for col in 0..cols {
                let Some(cell) = screen.cell(row, col) else {
                    continue;
                };
                if cell.is_wide_continuation() {
                    continue;
                }
                let mut fg = resolve(cell.fgcolor(), DEFAULT_FG);
                let mut bg = resolve(cell.bgcolor(), DEFAULT_BG);
                if cell.inverse() {
                    std::mem::swap(&mut fg, &mut bg);
                }
                if cell.dim() {
                    fg = mix(fg, bg, 0.45);
                }
                if cursor == Some((row, col)) {
                    bg = CURSOR;
                    fg = DEFAULT_BG;
                }
                let span = if cell.is_wide() { 2.0 } else { 1.0 };
                let (x, y) = (col as f32 * cw, row as f32 * ch);
                if bg != DEFAULT_BG {
                    backs.push(self.solid(x, y, cw * span, ch, bg));
                }
                if cell.underline() {
                    let t = (self.px / 14.0).round().max(1.0);
                    fronts.push(self.solid(x, y + self.ascent + t, cw * span, t, fg));
                }
                let Some(c) = cell.contents().chars().next() else {
                    continue;
                };
                if c == ' ' {
                    continue;
                }
                if let Some(g) = self.glyph(c) {
                    // Centre glyphs that are wider than their cells (symbols from the
                    // fallback font); normal glyphs keep their own bearing.
                    let avail = cw * span;
                    let gx = if g.w + g.xmin > avail {
                        x + ((avail - g.w) / 2.0).round()
                    } else {
                        x + g.xmin
                    };
                    let gy = y + self.ascent - g.ymin - g.h;
                    fronts.push(Inst {
                        rect: [gx, gy, g.w, g.h],
                        uv: g.uv,
                        color: self.color(fg, 1.0),
                    });
                }
            }
        }
        backs.append(&mut fronts);
        let all = backs;

        if self.atlas.dirty {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &self.atlas.pixels,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(ATLAS),
                    rows_per_image: Some(ATLAS),
                },
                wgpu::Extent3d {
                    width: ATLAS,
                    height: ATLAS,
                    depth_or_array_layers: 1,
                },
            );
            self.atlas.dirty = false;
        }
        if all.len() > self.instance_cap {
            self.instance_cap = all.len().next_power_of_two();
            self.instances = Self::instance_buffer(device, self.instance_cap);
        }
        queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(&all));
        queue.write_buffer(
            &self.uniform,
            0,
            bytemuck::cast_slice(&[size.0 as f32, size.1 as f32, 0.0, 0.0]),
        );

        let clear = self.color(DEFAULT_BG, 1.0);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("term"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("term"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: clear[0] as f64,
                            g: clear[1] as f64,
                            b: clear[2] as f64,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.set_vertex_buffer(0, self.instances.slice(..));
            pass.draw(0..4, 0..all.len() as u32);
        }
        queue.submit([encoder.finish()]);
    }
}

fn mix(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    [f(a[0], b[0]), f(a[1], b[1]), f(a[2], b[2])]
}

fn resolve(c: vt100::Color, default: [u8; 3]) -> [u8; 3] {
    match c {
        vt100::Color::Default => default,
        vt100::Color::Rgb(r, g, b) => [r, g, b],
        vt100::Color::Idx(i) => indexed(i),
    }
}

/// The xterm 256-colour table.
fn indexed(i: u8) -> [u8; 3] {
    const BASE: [[u8; 3]; 16] = [
        [0x1d, 0x1f, 0x21],
        [0xcc, 0x66, 0x66],
        [0xb5, 0xbd, 0x68],
        [0xf0, 0xc6, 0x74],
        [0x81, 0xa2, 0xbe],
        [0xb2, 0x94, 0xbb],
        [0x8a, 0xbe, 0xb7],
        [0xc5, 0xc8, 0xc6],
        [0x66, 0x66, 0x66],
        [0xd5, 0x4e, 0x53],
        [0xb9, 0xca, 0x4a],
        [0xe7, 0xc5, 0x47],
        [0x7a, 0xa6, 0xda],
        [0xc3, 0x97, 0xd8],
        [0x70, 0xc0, 0xb1],
        [0xea, 0xea, 0xea],
    ];
    match i {
        0..=15 => BASE[i as usize],
        16..=231 => {
            let i = i - 16;
            let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            [level(i / 36), level((i / 6) % 6), level(i % 6)]
        }
        _ => {
            let v = 8 + (i - 232) * 10;
            [v, v, v]
        }
    }
}

/// Symbol fonts of the machine, for glyphs the bundled fonts lack. A stopgap: images differ
/// between machines for those glyphs, and the browser build has none.
fn system_fallback_fonts() -> Vec<Font> {
    #[cfg(target_arch = "wasm32")]
    return Vec::new();
    #[cfg(not(target_arch = "wasm32"))]
    {
        let paths: &[&str] = if cfg!(windows) {
            &[
                "C:/Windows/Fonts/seguisym.ttf",
                "C:/Windows/Fonts/segoeui.ttf",
            ]
        } else if cfg!(target_os = "macos") {
            &[
                "/System/Library/Fonts/Apple Symbols.ttf",
                "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
            ]
        } else {
            &[
                "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
                "/usr/share/fonts/TTF/DejaVuSans.ttf",
            ]
        };
        paths
            .iter()
            .filter_map(|p| std::fs::read(p).ok())
            .filter_map(|bytes| Font::from_bytes(bytes, FontSettings::default()).ok())
            .collect()
    }
}
