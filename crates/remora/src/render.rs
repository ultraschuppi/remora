//! Draws frames with wgpu: rectangles, text and terminal screens, all as instanced quads.
//! The target is any texture view, so a window, a browser canvas and an offscreen image
//! all go through the same code.

use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use fontdue::{Font, FontSettings};

use crate::preview::Line;

pub const DEFAULT_FG: [u8; 3] = [0xd8, 0xd8, 0xd8];
pub const DEFAULT_BG: [u8; 3] = [0x16, 0x16, 0x1a];
const CURSOR: [u8; 3] = [0xb4, 0xb4, 0xb4];
const ATLAS: u32 = 2048;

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

/// Cell size and baseline of the terminal font at one pixel size.
#[derive(Clone, Copy, Debug)]
pub struct Metrics {
    pub cw: f32,
    pub ch: f32,
    pub ascent: f32,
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
    // Glyph cache: rasterized on the CPU on first use, per character and pixel size, packed
    // in rows into one R8 texture.
    glyphs: HashMap<(char, u16), Option<Glyph>>,
    pack: (u32, u32, u32),
    uploads: Vec<(u32, u32, u32, u32, Vec<u8>)>,
    atlas_was_reset: bool,
    list: Vec<Inst>,
    size: (u32, u32),
    clear: [u8; 3],
}

impl Renderer {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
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
            label: Some("quads"),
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
            label: Some("quads"),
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
            label: Some("quads"),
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
            label: Some("quads"),
            bind_group_layouts: &[Some(&layout)],
            ..Default::default()
        });
        let attrs = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("quads"),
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

        let instance_cap = 8192;
        let mut r = Renderer {
            pipeline,
            bind_group,
            uniform,
            texture,
            instances: Self::instance_buffer(device, instance_cap),
            instance_cap,
            srgb_target: format.has_srgb_suffix(),
            fonts,
            glyphs: HashMap::new(),
            pack: (0, 0, 0),
            uploads: Vec::new(),
            atlas_was_reset: false,
            list: Vec::new(),
            size: (1, 1),
            clear: DEFAULT_BG,
        };
        r.reset_atlas();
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

    fn reset_atlas(&mut self) {
        self.glyphs.clear();
        // A 2x2 white block at the origin: solid quads sample its middle.
        self.uploads.push((0, 0, 2, 2, vec![255; 4]));
        self.pack = (3, 0, 2);
    }

    fn alloc(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        let (mut x, mut y, mut row_h) = self.pack;
        if x + w + 1 > ATLAS {
            x = 0;
            y += row_h + 1;
            row_h = 0;
        }
        if y + h + 1 > ATLAS || w + 1 > ATLAS {
            return None;
        }
        self.pack = (x + w + 1, y, row_h.max(h));
        Some((x, y))
    }

    /// Cell size of the terminal font at `px`.
    pub fn metrics(&self, px: f32) -> Metrics {
        // Cell sizes stay fractional and each cell is rounded to a pixel when drawn. That
        // keeps small sizes (the tiles of the overview) from wasting a pixel per cell.
        let font = &self.fonts[0];
        let lm = font
            .horizontal_line_metrics(px)
            .expect("font has line metrics");
        Metrics {
            cw: font.metrics('M', px).advance_width.max(0.5),
            ch: (lm.ascent - lm.descent + lm.line_gap).max(0.5),
            ascent: lm.ascent.round(),
        }
    }

    /// How many columns and rows fit into `w` x `h` pixels at `px`.
    pub fn grid_for(&self, px: f32, w: f32, h: f32) -> (u16, u16) {
        let m = self.metrics(px);
        let cols = (w / m.cw).floor().clamp(2.0, 1000.0);
        let rows = (h / m.ch).floor().clamp(1.0, 1000.0);
        (cols as u16, rows as u16)
    }

    /// The largest font size (in quarter pixels, at most `max_px`) at which a grid fits
    /// into `w` x `h`. Under 1 the grid does not fit at any size that can be drawn.
    pub fn fit_px(&self, cols: u16, rows: u16, w: f32, h: f32, max_px: f32) -> f32 {
        fit_px(self.metrics(100.0), cols, rows, w, h, max_px)
    }

    fn glyph(&mut self, ch: char, px: f32) -> Option<Glyph> {
        let key = (ch, (px * 4.0).round() as u16);
        if let Some(g) = self.glyphs.get(&key) {
            return *g;
        }
        let made = self.rasterize(ch, px);
        self.glyphs.insert(key, made);
        made
    }

    fn rasterize(&mut self, ch: char, px: f32) -> Option<Glyph> {
        // The first font that has the glyph wins. Fallback fonts are drawn a little smaller
        // so their symbols stay inside one or two cells. No font: draw nothing.
        let idx = self.fonts.iter().position(|f| f.has_glyph(ch))?;
        let px = if idx == 0 { px } else { px * 0.85 };
        let (m, bitmap) = self.fonts[idx].rasterize(ch, px);
        if m.width == 0 || m.height == 0 {
            return None;
        }
        let (w, h) = (m.width as u32, m.height as u32);
        let (x, y) = match self.alloc(w, h) {
            Some(at) => at,
            None => {
                // Full: start over. Quads already in this frame point at stale places, so
                // `end` asks for one more frame.
                self.reset_atlas();
                self.atlas_was_reset = true;
                self.alloc(w, h)?
            }
        };
        self.uploads.push((x, y, w, h, bitmap));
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

    fn solid(&self, x: f32, y: f32, w: f32, h: f32, rgb: [u8; 3], alpha: f32) -> Inst {
        let t = 1.0 / ATLAS as f32;
        Inst {
            rect: [x, y, w, h],
            uv: [t, t, t, t],
            color: self.color(rgb, alpha),
        }
    }

    /// Starts a frame for a target of `size` pixels. Later calls paint over earlier ones.
    pub fn begin(&mut self, size: (u32, u32), clear: [u8; 3]) {
        self.list.clear();
        self.size = size;
        self.clear = clear;
    }

    pub fn size(&self) -> (f32, f32) {
        (self.size.0 as f32, self.size.1 as f32)
    }

    /// Paints into the strip of the frame from `x` to `x + w`, full height: `paint` sees a
    /// frame `w` wide with its own origin, and nothing it puts down leaves the strip. A
    /// solid that reaches over the edge is cut there; a glyph that does is left out.
    pub fn region(&mut self, x: f32, w: f32, paint: impl FnOnce(&mut Renderer)) {
        let (x, w) = (x.round(), w.round().max(1.0));
        let whole = self.size;
        self.size.0 = w as u32;
        let from = self.list.len();
        paint(self);
        self.size = whole;
        let mut tail = self.list.split_off(from);
        tail.retain_mut(|inst| {
            let [ix, _, iw, _] = inst.rect;
            let solid = inst.uv[0] == inst.uv[2] && inst.uv[1] == inst.uv[3];
            let (left, right) = (ix.max(0.0), (ix + iw).min(w));
            if right <= left || (!solid && (left > ix || right < ix + iw)) {
                return false;
            }
            inst.rect[0] = left + x;
            inst.rect[2] = right - left;
            true
        });
        self.list.append(&mut tail);
    }

    /// Paints with nothing leaving the rectangle `x, y, w, h`: whatever `paint` puts down
    /// over its edge is cut there, a glyph too, so a part of it shows.
    pub fn clip(&mut self, x: f32, y: f32, w: f32, h: f32, paint: impl FnOnce(&mut Renderer)) {
        let from = self.list.len();
        paint(self);
        let mut tail = self.list.split_off(from);
        tail.retain_mut(|inst| cut(inst, [x, y, x + w, y + h]));
        self.list.append(&mut tail);
    }

    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, rgb: [u8; 3], alpha: f32) {
        if w > 0.0 && h > 0.0 {
            let inst = self.solid(x.round(), y.round(), w.round(), h.round(), rgb, alpha);
            self.list.push(inst);
        }
    }

    /// One line of text with its top left at (x, y). Returns the width it took.
    pub fn text(&mut self, x: f32, y: f32, px: f32, rgb: [u8; 3], text: &str) -> f32 {
        let px = px.round().max(1.0);
        let m = self.metrics(px);
        let (x, y) = (x.round(), y.round());
        let mut col = 0.0;
        for c in text.chars() {
            if c != ' ' {
                if let Some(g) = self.glyph(c, px) {
                    let cx = x + (col * m.cw).round();
                    let gx = if g.w + g.xmin > m.cw {
                        cx + ((m.cw - g.w) / 2.0).round()
                    } else {
                        cx + g.xmin
                    };
                    let inst = Inst {
                        rect: [gx, y + m.ascent - g.ymin - g.h, g.w, g.h],
                        uv: g.uv,
                        color: self.color(rgb, 1.0),
                    };
                    self.list.push(inst);
                }
            }
            col += 1.0;
        }
        col * m.cw
    }

    /// Width of `chars` characters at `px`.
    pub fn text_width(&self, px: f32, chars: usize) -> f32 {
        self.metrics(px).cw * chars as f32
    }

    /// A terminal screen with its top left at (x, y), drawn at font size `px`.
    pub fn terminal(&mut self, screen: &vt100::Screen, x: f32, y: f32, px: f32, cursor: bool) {
        let px = ((px * 4.0).round() / 4.0).max(1.0);
        let m = self.metrics(px);
        let (ox, oy) = (x.round(), y.round());
        let (rows, cols) = screen.size();
        let (rows, cols) = (rows.get(), cols.get());
        let (cw, ch) = (m.cw, m.ch);
        let cursor = cursor_of(screen).filter(|_| cursor);

        let mut fronts: Vec<Inst> = Vec::new();
        for row in 0..rows {
            for col in 0..cols {
                let Some(cell) = screen.cell(row, col) else {
                    continue;
                };
                if cell.is_wide_continuation() {
                    continue;
                }
                let (x, y) = (
                    ox + (col as f32 * cw).round(),
                    oy + (row as f32 * ch).round(),
                );
                let span = if cell.is_wide() { 2.0 } else { 1.0 };
                let cell_w = ox + ((col as f32 + span) * cw).round() - x;
                let cell_h = oy + ((row as f32 + 1.0) * ch).round() - y;
                let under = cursor == Some((row, col));
                self.cell(&mut fronts, cell, [x, y, cell_w, cell_h], px, under);
            }
        }
        self.list.append(&mut fronts);
    }

    /// The last lines of a terminal screen (`preview::tail`) with their top left at (x, y).
    pub fn lines(
        &mut self,
        screen: &vt100::Screen,
        lines: &[Line],
        x: f32,
        y: f32,
        px: f32,
        cursor: bool,
    ) {
        let m = self.metrics(px);
        let (ox, oy) = (x.round(), y.round());
        let cursor = cursor_of(screen).filter(|_| cursor);
        let mut fronts: Vec<Inst> = Vec::new();
        for (i, line) in lines.iter().enumerate() {
            let y = oy + (i as f32 * m.ch).round();
            let cell_h = oy + ((i as f32 + 1.0) * m.ch).round() - y;
            let mut col = 0.0;
            for at in line {
                let cell = at.and_then(|(row, col)| screen.cell(row, col));
                let span = match cell {
                    Some(cell) if cell.is_wide() => 2.0,
                    _ => 1.0,
                };
                if let Some(cell) = cell {
                    let x = ox + (col * m.cw).round();
                    let cell_w = ox + ((col + span) * m.cw).round() - x;
                    let under = cursor.is_some() && cursor == *at;
                    self.cell(&mut fronts, cell, [x, y, cell_w, cell_h], px, under);
                }
                col += span;
            }
        }
        self.list.append(&mut fronts);
    }

    /// One cell of a terminal screen in `[x, y, w, h]`: its background now, its text and
    /// underline into `fronts`, which go over all backgrounds.
    fn cell(
        &mut self,
        fronts: &mut Vec<Inst>,
        cell: &vt100::Cell,
        [x, y, w, h]: [f32; 4],
        px: f32,
        cursor: bool,
    ) {
        let m = self.metrics(px);
        let mut fg = resolve(cell.fgcolor(), DEFAULT_FG);
        let mut bg = resolve(cell.bgcolor(), DEFAULT_BG);
        if cell.inverse() {
            std::mem::swap(&mut fg, &mut bg);
        }
        if cell.dim() {
            fg = mix(fg, bg, 0.45);
        }
        if cursor {
            bg = CURSOR;
            fg = DEFAULT_BG;
        }
        if bg != DEFAULT_BG {
            let inst = self.solid(x, y, w, h, bg, 1.0);
            self.list.push(inst);
        }
        if cell.underline() {
            let t = (px / 14.0).round().max(1.0);
            fronts.push(self.solid(x, y + m.ascent + t, w, t, fg, 1.0));
        }
        let Some(c) = cell.contents().chars().next().filter(|c| *c != ' ') else {
            return;
        };
        if let Some(g) = self.glyph(c, px) {
            // Centre glyphs that are wider than their cells (symbols from the
            // fallback fonts); normal glyphs keep their own bearing.
            let avail = m.cw * if cell.is_wide() { 2.0 } else { 1.0 };
            let gx = if g.w + g.xmin > avail {
                x + ((avail - g.w) / 2.0).round()
            } else {
                x + g.xmin
            };
            fronts.push(Inst {
                rect: [gx, y + m.ascent - g.ymin - g.h, g.w, g.h],
                uv: g.uv,
                color: self.color(fg, 1.0),
            });
        }
    }

    /// Sends the frame to `view`. Returns true when the frame should be drawn once more
    /// (the glyph cache was rebuilt while it was being put together).
    pub fn end(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        view: &wgpu::TextureView,
    ) -> bool {
        for (x, y, w, h, pixels) in self.uploads.drain(..) {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x, y, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                &pixels,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(w),
                    rows_per_image: Some(h),
                },
                wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
            );
        }
        if self.list.len() > self.instance_cap {
            self.instance_cap = self.list.len().next_power_of_two();
            self.instances = Self::instance_buffer(device, self.instance_cap);
        }
        queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(&self.list));
        queue.write_buffer(
            &self.uniform,
            0,
            bytemuck::cast_slice(&[self.size.0 as f32, self.size.1 as f32, 0.0, 0.0]),
        );

        let clear = self.color(self.clear, 1.0);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("frame"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("frame"),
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
            pass.draw(0..4, 0..self.list.len() as u32);
        }
        queue.submit([encoder.finish()]);
        std::mem::take(&mut self.atlas_was_reset)
    }
}

/// The largest font size (in quarter pixels, at most `max_px`) at which a grid of `cols` x
/// `rows` fits into `w` x `h`, given the cell size `unit` at 100 px. Never below 0.
pub fn fit_px(unit: Metrics, cols: u16, rows: u16, w: f32, h: f32, max_px: f32) -> f32 {
    let by_w = w / cols.max(1) as f32 / unit.cw * 100.0;
    let by_h = h / rows.max(1) as f32 / unit.ch * 100.0;
    ((by_w.min(by_h) * 4.0).floor() / 4.0).clamp(0.0, max_px)
}

/// Cuts a quad to `[left, top, right, bottom]`, its texture with it. False when nothing of
/// it is left.
fn cut(inst: &mut Inst, [x0, y0, x1, y1]: [f32; 4]) -> bool {
    let [x, y, w, h] = inst.rect;
    let (left, top) = (x.max(x0), y.max(y0));
    let (right, bottom) = ((x + w).min(x1), (y + h).min(y1));
    if right <= left || bottom <= top {
        return false;
    }
    let [u0, v0, u1, v1] = inst.uv;
    let u = |at: f32| u0 + (u1 - u0) * (at - x) / w;
    let v = |at: f32| v0 + (v1 - v0) * (at - y) / h;
    inst.uv = [u(left), v(top), u(right), v(bottom)];
    inst.rect = [left, top, right - left, bottom - top];
    true
}

/// Where the cursor shows: not while the program hides it, nor when scrolled back.
pub fn cursor_of(screen: &vt100::Screen) -> Option<(u16, u16)> {
    (!screen.hide_cursor() && screen.scrollback() == 0).then(|| screen.cursor_position())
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

#[cfg(test)]
mod tests {
    use super::*;

    fn quad(rect: [f32; 4], uv: [f32; 4]) -> Inst {
        Inst {
            rect,
            uv,
            color: [1.0; 4],
        }
    }

    #[test]
    fn a_quad_over_the_edge_is_cut_there_with_its_texture() {
        let clip = [10.0, 10.0, 50.0, 30.0];
        // A glyph half over the right edge keeps its left half, texture and all.
        let mut glyph = quad([40.0, 12.0, 20.0, 10.0], [0.0, 0.0, 0.2, 0.1]);
        assert!(cut(&mut glyph, clip));
        assert_eq!(glyph.rect, [40.0, 12.0, 10.0, 10.0]);
        assert_eq!(glyph.uv, [0.0, 0.0, 0.1, 0.1]);
        // A background over the top left corner keeps what lies inside.
        let mut solid = quad([0.0, 0.0, 20.0, 20.0], [0.5; 4]);
        assert!(cut(&mut solid, clip));
        assert_eq!(solid.rect, [10.0, 10.0, 10.0, 10.0]);
        assert_eq!(solid.uv, [0.5; 4]);
        // Inside stays as it was; outside goes.
        let mut inside = quad([20.0, 15.0, 5.0, 5.0], [0.0, 0.0, 1.0, 1.0]);
        assert!(cut(&mut inside, clip));
        assert_eq!(inside.rect, [20.0, 15.0, 5.0, 5.0]);
        assert_eq!(inside.uv, [0.0, 0.0, 1.0, 1.0]);
        assert!(!cut(&mut quad([50.0, 10.0, 5.0, 5.0], [0.0; 4]), clip));
        assert!(!cut(&mut quad([20.0, 31.0, 5.0, 5.0], [0.0; 4]), clip));
    }

    #[test]
    fn a_grid_that_does_not_fit_at_one_pixel_gets_less_than_one() {
        let unit = Metrics {
            cw: 60.0,
            ch: 120.0,
            ascent: 80.0,
        };
        // 80 columns at 0.6 px a column per pixel of font: 1 px needs 48 px across.
        assert_eq!(fit_px(unit, 80, 24, 48.0, 100.0, 15.0), 1.0);
        assert!(fit_px(unit, 80, 24, 47.0, 100.0, 15.0) < 1.0);
        assert!(fit_px(unit, 280, 85, 80.0, 100.0, 15.0) < 1.0);
        assert_eq!(fit_px(unit, 80, 24, 4800.0, 2880.0, 15.0), 15.0);
    }
}
