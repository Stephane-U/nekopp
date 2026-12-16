// Neko++ -- a GPU-rendered text editor.
// Copyright (C) 2026 Stéphane Urdy
//
// This program is free software: you can redistribute it and/or modify it
// under the terms of the GNU General Public License as published by the Free
// Software Foundation, version 3 of the License.
//
// This program is distributed in the hope that it will be useful, but WITHOUT
// ANY WARRANTY; without even the implied warranty of MERCHANTABILITY or
// FITNESS FOR A PARTICULAR PURPOSE. See the GNU General Public License for
// more details.
//
// You should have received a copy of the GNU General Public License along with
// this program. If not, see <https://www.gnu.org/licenses/>.

//! Instanced rectangle rendering.
//!
//! Everything in the editor that is not a glyph is a rectangle: the caret, the
//! selection, the current-line band, the gutter, and later the fold markers and
//! the minimap. They all go through one instanced draw call, so adding a hundred
//! highlights costs one buffer write and no extra state changes.

use wgpu::util::DeviceExt;

/// One rectangle, in physical pixels, with a linear RGBA colour.
#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct QuadInstance {
    /// `x`, `y`, `width`, `height` in pixels, origin at the top left.
    pub rect: [f32; 4],
    /// Linear RGBA.
    pub color: [f32; 4],
    /// Zero for a rectangle of one flat colour, one for a rectangle whose alpha
    /// is a noise drawn per pixel, scaled by the colour's own alpha.
    ///
    /// A flag rather than a second pipeline and a texture: the grain is the only
    /// rectangle in the editor that is not one colour, and a texture for it would
    /// be a resource to create, bind and sample for one effect. In the shader the
    /// noise is one hash of the pixel's own coordinates.
    pub noise: f32,
}

impl QuadInstance {
    /// A rectangle of one flat colour: what every rectangle but the effects is.
    pub const fn flat(rect: [f32; 4], color: [f32; 4]) -> Self {
        Self {
            rect,
            color,
            noise: 0.0,
        }
    }

    /// A circle of `radius` pixels around `(cx, cy)`: the rectangle that holds
    /// it, with the flag that tells the shader to draw the edge rather than the
    /// whole of it.
    pub const fn ring(cx: f32, cy: f32, radius: f32, color: [f32; 4]) -> Self {
        Self {
            rect: [cx - radius, cy - radius, radius * 2.0, radius * 2.0],
            color,
            noise: 3.0,
        }
    }
}

/// How many rectangles one shadow is made of.
///
/// Six is the point where the steps stop reading as steps at the sizes menus
/// and dialogs are drawn: fewer and the edge is banded, more and the overlap
/// sums to a black rim.
pub const SHADOW_LAYERS: usize = 6;

/// How far a panel's shadow reaches outside it, in pixels.
pub const SHADOW_SPREAD: f32 = 9.0;

/// How dark the darkest ring of that shadow is.
///
/// Low because the rings overlap: six of them at this alpha add up to a rim you
/// can see and cannot quite point at, which is what a shadow under a menu should
/// be.
pub const SHADOW_STRENGTH: f32 = 0.11;

/// The rectangles and colours of a soft shadow under `area`.
///
/// `spread` is how far the shadow reaches outside the panel, `strength` the
/// opacity of the darkest ring. Every ring is black, and each is larger and
/// fainter than the one inside it, so the overlap near the panel edge is the
/// darkest part -- which is what a shadow looks like.
pub fn shadow_instances(area: [f32; 4], spread: f32, strength: f32) -> Vec<QuadInstance> {
    let [x, y, width, height] = area;
    let mut rings = Vec::with_capacity(SHADOW_LAYERS);
    if spread <= 0.0 || strength <= 0.0 || width <= 0.0 || height <= 0.0 {
        return rings;
    }
    for layer in 0..SHADOW_LAYERS {
        // Layer 0 is the outermost ring: the full spread and the faintest ink.
        let out = (SHADOW_LAYERS - layer) as f32 / SHADOW_LAYERS as f32;
        let grow = spread * out;
        let weight = 0.15 + 0.85 * (1.0 - out);
        rings.push(QuadInstance::flat(
            [
                x - grow,
                y - grow,
                width + grow * 2.0,
                height + grow * 2.0,
            ],
            [0.0, 0.0, 0.0, strength * weight],
        ));
    }
    rings
}

/// How many bands a backdrop gradient is drawn in.
///
/// Twenty-four bands over a window is a strip every sixty pixels at 1440p: the
/// eye cannot see a step that wide in a difference of a few per cent, and every
/// band is one rectangle in the same draw call the flat background used.
pub const GRADIENT_BANDS: usize = 24;

/// How many bands each edge of the vignette is drawn in.
pub const VIGNETTE_BANDS: usize = 6;

/// The rectangles of a vertical gradient from `top` to `bottom`.
///
/// `top` and `bottom` are linear RGBA with an alpha of one: the bands are opaque
/// and do not overlap, so the sum is exactly the two colours mixed, whatever the
/// window height divides into.
pub fn backdrop_instances(
    area: [f32; 4],
    top: [f32; 4],
    bottom: [f32; 4],
    bands: usize,
) -> Vec<QuadInstance> {
    let [x, y, width, height] = area;
    let mut out = Vec::with_capacity(bands);
    if width <= 0.0 || height <= 0.0 || bands == 0 {
        return out;
    }
    let band = height / bands as f32;
    for index in 0..bands {
        let t = (index as f32 + 0.5) / bands as f32;
        let mut color = [0.0; 4];
        for channel in 0..4 {
            color[channel] = top[channel] + (bottom[channel] - top[channel]) * t;
        }
        // The last band takes the remainder, so the gradient ends exactly on the
        // bottom edge rather than a subpixel short of it.
        let top_y = y + index as f32 * band;
        let this = if index + 1 == bands {
            height - index as f32 * band
        } else {
            band
        };
        out.push(QuadInstance::flat([x, top_y, width, this], color));
    }
    out
}

/// The rectangles of a vignette around the inside of `area`: `bands` steps of
/// `ink` fading out on each of the four edges.
///
/// Four edges rather than a radial falloff: a radial one needs a shader, and at
/// the strength a readable page wants -- a darkening you notice only when it is
/// taken away -- the two are indistinguishable.
pub fn vignette_instances(
    area: [f32; 4],
    ink: [f32; 4],
    reach: f32,
    bands: usize,
) -> Vec<QuadInstance> {
    let [x, y, width, height] = area;
    let mut out = Vec::with_capacity(bands * 4);
    if width <= 0.0 || height <= 0.0 || bands == 0 || reach <= 0.0 {
        return out;
    }
    let step = reach / bands as f32;
    for index in 0..bands {
        // Band 0 is the outermost: the full ink, fading inwards.
        let t = (index as f32 + 0.5) / bands as f32;
        let fade = 1.0 - t;
        let mut color = ink;
        color[3] = ink[3] * fade * fade;
        let inset = index as f32 * step;
        // Top and bottom span the whole width; left and right the height between
        // them, so the corners are the vertical bands' and are never doubled.
        out.push(QuadInstance::flat([x, y + inset, width, step], color));
        out.push(QuadInstance::flat([x, y + height - inset - step, width, step], color));
        out.push(QuadInstance::flat([x + inset, y + reach, step, height - reach * 2.0], color));
        out.push(QuadInstance::flat([x + width - inset - step, y + reach, step, height - reach * 2.0], color));
    }
    out
}

/// The one rectangle a page's grain is drawn as, or nothing to draw.
///
/// It used to be one rectangle per line, a thin band every three pixels: a
/// hundred thousand instances on a 4K page, and on screen a set of even stripes.
/// Grain has no direction, so it is decided per pixel in the fragment shader now
/// and the whole page is one rectangle with `noise` set, whatever its size.
///
/// `ink` is the colour the speckle lifts the page towards, its alpha the most
/// any pixel is lifted: the shader scales it by a hash of the pixel's position,
/// so the average is half of it.
pub fn grain_instance(area: [f32; 4], ink: [f32; 4]) -> Option<QuadInstance> {
    let [x, y, width, height] = area;
    if width <= 0.0 || height <= 0.0 || ink[3] <= 0.0 {
        return None;
    }
    Some(QuadInstance {
        rect: [x, y, width, height],
        color: ink,
        noise: 1.0,
    })
}

/// The rectangles of a glow around `area`: `layers` rings, each larger and
/// fainter than the one inside it, in the same colour as the thing they surround.
///
/// The caret's own light, and the same trick as the panel shadow: the rings
/// overlap where the eye reads a falloff, and nothing is blurred.
pub fn glow_instances(
    area: [f32; 4],
    ink: [f32; 4],
    spread: f32,
    layers: usize,
) -> Vec<QuadInstance> {
    let [x, y, width, height] = area;
    let mut out = Vec::with_capacity(layers);
    if width <= 0.0 || height <= 0.0 || spread <= 0.0 || layers == 0 || ink[3] <= 0.0 {
        return out;
    }
    for layer in 0..layers {
        // Layer 0 is the ring furthest out: the whole spread and the faintest ink.
        let out_ratio = (layers - layer) as f32 / layers as f32;
        let grow = spread * out_ratio;
        let weight = 0.10 + 0.90 * (1.0 - out_ratio);
        let mut color = ink;
        color[3] = ink[3] * weight;
        out.push(QuadInstance::flat(
            [x - grow, y - grow, width + grow * 2.0, height + grow * 2.0],
            color,
        ));
    }
    out
}

const SHADER: &str = r#"
struct Camera {
    projection: mat4x4<f32>,
};

@group(0) @binding(0) var<uniform> camera: Camera;

struct Instance {
    @location(0) rect: vec4<f32>,
    @location(1) color: vec4<f32>,
    @location(2) noise: f32,
};

struct VsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) noise: f32,
    // Where the fragment sits inside its own rectangle, nought to one on each
    // axis. The ring is drawn from it, which is what lets a circle be one
    // rectangle instead of a polygon of dots.
    @location(2) uv: vec2<f32>,
};

// A hash of the pixel's own coordinates, in nought to one.
//
// The grain is this and nothing else: no texture to create, sample and keep,
// no pattern to tile, and no relation between one pixel and its neighbour --
// which is the difference between grain and the stripes this used to draw.
fn grain(p: vec2<f32>) -> f32 {
    var q = fract(vec3<f32>(p.x, p.y, p.x) * 0.1031);
    q = q + dot(q, vec3<f32>(q.y, q.z, q.x) + 33.33);
    return fract((q.x + q.y) * q.z);
}

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, inst: Instance) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 1.0),
    );
    let corner = corners[vi];
    let pixel = inst.rect.xy + corner * inst.rect.zw;
    var out: VsOut;
    // The window's own projection unless the caller asked for something else:
    // a dock that leans is the same rectangles through a different matrix.
    out.position = camera.projection * vec4<f32>(pixel, 0.0, 1.0);
    out.color = inst.color;
    out.noise = inst.noise;
    out.uv = corner;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    var alpha = in.color.a;
    // Three ways of not being a flat colour, and the flag that says which. The
    // ring's number is the highest, so it is tested first: a chain of `>` has an
    // order and this one is it.
    if in.noise > 2.5 {
        // A ring: the ink holds near the edge of the rectangle and nowhere else,
        // so one rectangle draws a circle. Sixteen dots were a stop sign at this
        // size and a hundred were a polygon with corners; a distance is a circle.
        let d = distance(in.uv, vec2<f32>(0.5, 0.5)) * 2.0;
        alpha = alpha * (1.0 - smoothstep(0.05, 0.15, abs(d - 0.82)));
    } else if in.noise > 1.5 {
        // A tube: the lit half of every two rows of pixels takes the ink and the
        // gap between them does not. Which way that reads is the caller's ink --
        // white lines on a dark page, dark ones on a light page -- and both are
        // the same two lines of arithmetic.
        alpha = alpha * smoothstep(0.25, 0.75, fract(in.position.y * 0.25));
    } else if in.noise > 0.5 {
        // Two pixels to a speckle. One pixel is static on a screen; film grain
        // is a cluster you can almost point at, and at 1x the difference is the
        // difference between a scanned page and a broken one.
        alpha = alpha * grain(floor(in.position.xy * 0.5));
    }
    return vec4<f32>(in.color.rgb, alpha);
}

"#;

/// Draws batches of coloured rectangles.
pub struct QuadRenderer {
    pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    /// The projection every rectangle of this batch is drawn through.
    camera: wgpu::Buffer,
    instances: wgpu::Buffer,
    data: Vec<QuadInstance>,
    capacity: usize,
    /// What every colour pushed from now on is multiplied by, 1 for a batch that
    /// is not the chrome's.
    alpha: f32,
}

impl QuadRenderer {
    /// Builds the pipeline for a surface of `format`.
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("quad shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });

        let resolution = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("quad camera"),
            size: 64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("quad bind group layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("quad bind group"),
            layout: &bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: resolution.as_entire_binding(),
            }],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("quad pipeline layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("quad pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<QuadInstance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &[
                        wgpu::VertexAttribute {
                            offset: 0,
                            shader_location: 0,
                            format: wgpu::VertexFormat::Float32x4,
                        },
                        wgpu::VertexAttribute {
                            offset: 16,
                            shader_location: 1,
                            format: wgpu::VertexFormat::Float32x4,
                        },
                        wgpu::VertexAttribute {
                            offset: 32,
                            shader_location: 2,
                            format: wgpu::VertexFormat::Float32,
                        },
                    ],
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let capacity = 1024;
        let instances = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("quad instances"),
            contents: bytemuck::cast_slice(&vec![QuadInstance::flat(
                [0.0; 4],
                [0.0; 4],
            ); capacity]),
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        });

        Self {
            pipeline,
            bind_group,
            camera: resolution,
            instances,
            data: Vec::with_capacity(capacity),
            capacity,
            alpha: 1.0,
        }
    }

    /// Discards the previous frame's rectangles.
    pub fn begin(&mut self) {
        self.data.clear();
    }

    /// Queues a ring of `radius` pixels around `(cx, cy)`, in `ink`.
    ///
    /// One rectangle, and the fragment shader draws the edge of a circle in it.
    /// The band is a sixth of the radius: wider reads as a disc with a hole,
    /// narrower is a hairline that disappears at a keystroke's alpha.
    pub fn push_ring(&mut self, cx: f32, cy: f32, radius: f32, color: [f32; 4]) {
        if radius <= 0.0 {
            return;
        }
        self.data.push(QuadInstance {
            rect: [cx - radius, cy - radius, radius * 2.0, radius * 2.0],
            color: self.veiled(color),
            noise: 3.0,
        });
    }

    /// Queues the scanlines of a tube over `area`, in `ink`.
    ///
    /// One rectangle for the whole page and one line of arithmetic per pixel,
    /// like the grain: the alternative is a rectangle per line, which is what
    /// the grain used to be and what made it read as stripes.
    pub fn push_scanlines(&mut self, x: f32, y: f32, width: f32, height: f32, color: [f32; 4]) {
        if width <= 0.0 || height <= 0.0 {
            return;
        }
        self.data.push(QuadInstance {
            rect: [x, y, width, height],
            color: self.veiled(color),
            noise: 2.0,
        });
    }

    /// Queues a rectangle. Zero-area rectangles are dropped.
    pub fn push(&mut self, x: f32, y: f32, width: f32, height: f32, color: [f32; 4]) {
        if width <= 0.0 || height <= 0.0 {
            return;
        }
        self.data.push(QuadInstance::flat(
            [x, y, width, height],
            self.veiled(color),
        ));
    }

    /// Says how opaque everything pushed from now on is.
    ///
    /// One multiplier in the batch rather than one in every widget: the chrome
    /// is drawn by six of them, and a row that changes how see-through it is
    /// should not have to be threaded through all six.
    pub fn set_alpha(&mut self, alpha: f32) {
        self.alpha = alpha.clamp(0.0, 1.0);
    }

    /// The colour as the current alpha allows it.
    fn veiled(&self, color: [f32; 4]) -> [f32; 4] {
        [color[0], color[1], color[2], color[3] * self.alpha]
    }

    /// Queues one rectangle that was worked out elsewhere.
    ///
    /// `push` is for a rectangle described at the call site; this is for the
    /// ones that come in a run -- a gradient's bands, a vignette's steps -- and
    /// are computed by a function a test can call on its own.
    pub fn push_instance(&mut self, quad: QuadInstance) {
        if quad.rect[2] > 0.0 && quad.rect[3] > 0.0 {
            let color = self.veiled(quad.color);
            self.data.push(QuadInstance { color, ..quad });
        }
    }

    /// Pushes a soft shadow under `area`, in physical pixels.
    ///
    /// A shadow here is a stack of rectangles rather than a blurred texture:
    /// each ring is larger than the one inside it and fainter, so the edge reads
    /// as a falloff without a second target, a blur pass or a cache to
    /// invalidate. The panel is drawn over the middle of it, so only the margin
    /// shows, which is the part that is supposed to.
    pub fn push_shadow(&mut self, area: [f32; 4], spread: f32, strength: f32) {
        for ring in shadow_instances(area, spread, strength) {
            self.data.push(ring);
        }
    }

    /// Uploads the queued rectangles and the target resolution.
    pub fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, width: f32, height: f32) {
        self.upload_through(device, queue, crate::glyphs::Projection::ortho(width, height));
    }

    /// The same, through a projection of the caller's choosing.
    pub fn upload_through(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        projection: crate::glyphs::Projection,
    ) {
        if self.data.len() > self.capacity {
            self.capacity = self.data.len().next_power_of_two();
            self.instances = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("quad instances"),
                size: (self.capacity * std::mem::size_of::<QuadInstance>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        if !self.data.is_empty() {
            queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(&self.data));
        }
        queue.write_buffer(&self.camera, 0, bytemuck::cast_slice(&projection.0));
    }

    /// How many rectangles the batch holds, for the tests and the harness.
    pub fn queued(&self) -> usize {
        self.data.len()
    }

    /// Draws every queued rectangle.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        if self.data.is_empty() {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_vertex_buffer(0, self.instances.slice(..));
        pass.draw(0..6, 0..self.data.len() as u32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_grain_is_one_rectangle_however_big_the_page() {
        let ink = [0.0, 0.0, 0.0, 0.05];
        let grain = grain_instance([0.0, 0.0, 400.0, 100.0], ink).expect("a page has a grain");
        // The whole page, and marked as noise rather than as one flat colour: the
        // flag is what the fragment shader reads to decide per pixel.
        assert_eq!(grain.rect, [0.0, 0.0, 400.0, 100.0]);
        assert_eq!(grain.color, ink);
        assert_eq!(grain.noise, 1.0);
        // Ten times the page is still one rectangle, and the same ink.
        let big = grain_instance([0.0, 0.0, 3840.0, 2160.0], ink).expect("a big page too");
        assert_eq!(big.rect, [0.0, 0.0, 3840.0, 2160.0]);
        // Nothing to draw: no page, or no ink.
        assert!(grain_instance([0.0, 0.0, 0.0, 100.0], ink).is_none());
        assert!(grain_instance([0.0, 0.0, 400.0, 100.0], [0.0, 0.0, 0.0, 0.0]).is_none());
        // Every other rectangle in the editor is flat, and says so.
        let flat = QuadInstance::flat([1.0, 2.0, 3.0, 4.0], ink);
        assert_eq!(flat.noise, 0.0);
    }

    #[test]
    fn a_glow_is_a_stack_around_the_caret_that_fades_outwards() {
        let ink = [1.0, 0.5, 0.0, 0.5];
        let rings = glow_instances([100.0, 100.0, 2.0, 20.0], ink, 6.0, 4);
        assert_eq!(rings.len(), 4);
        // The widest ring touches the spread and is the faintest; the caret is
        // the brightest thing in the middle of it.
        assert!((rings[0].rect[0] - (100.0 - 6.0)).abs() < 0.001);
        assert!(rings[0].color[3] < rings[1].color[3]);
        assert!(rings[3].color[3] < 0.5);
        assert_eq!(&rings[3].color[..3], &ink[..3]);
        assert!(rings[3].rect[0] > rings[0].rect[0]);
        // Nothing to glow around is nothing pushed.
        assert!(glow_instances([0.0, 0.0, 0.0, 10.0], ink, 6.0, 4).is_empty());
        assert!(glow_instances([0.0, 0.0, 2.0, 10.0], ink, 0.0, 4).is_empty());
    }

    #[test]
    fn the_backdrop_is_a_gradient_that_tiles_the_page() {
        let top = [1.0, 1.0, 1.0, 1.0];
        let bottom = [0.0, 0.0, 0.0, 1.0];
        let bands = backdrop_instances([0.0, 10.0, 400.0, 240.0], top, bottom, 24);
        assert_eq!(bands.len(), 24);
        // No gap and no overlap: each band starts where the one before it ended,
        // and the last one ends on the bottom edge of the page.
        let mut cursor = 10.0;
        for band in &bands {
            assert!((band.rect[1] - cursor).abs() < 0.001, "{:?}", band.rect);
            assert_eq!(band.rect[2], 400.0);
            assert_eq!(band.color[3], 1.0);
            cursor += band.rect[3];
        }
        assert!((cursor - 250.0).abs() < 0.001);
        // Darker downwards, and never outside the two ends.
        assert!(bands[0].color[0] > bands[12].color[0]);
        assert!(bands[12].color[0] > bands[23].color[0]);
        assert!(bands[0].color[0] < 1.0 && bands[23].color[0] > 0.0);
        // A page with no area has no bands.
        assert!(backdrop_instances([0.0, 0.0, 0.0, 10.0], top, bottom, 24).is_empty());
    }

    #[test]
    fn the_vignette_darkens_the_edges_and_leaves_the_middle_alone() {
        let ink = [0.0, 0.0, 0.0, 0.5];
        let steps = vignette_instances([0.0, 0.0, 400.0, 300.0], ink, 60.0, 6);
        assert_eq!(steps.len(), 24);
        // The first four are the outermost ring: the top and bottom edges of the
        // page, then the two sides between them.
        let top = steps[0];
        assert_eq!(top.rect, [0.0, 0.0, 400.0, 10.0]);
        assert!((top.color[3] - 0.5 * (1.0f32 - 0.5 / 6.0).powi(2)).abs() < 0.001);
        assert_eq!(steps[1].rect[1], 290.0);
        assert_eq!(steps[2].rect[0], 0.0);
        assert_eq!(steps[2].rect[1], 60.0);
        assert_eq!(steps[3].rect[0], 390.0);
        // The sides stop where the horizontal bands begin, so no corner is
        // darkened twice.
        assert_eq!(steps[2].rect[1] + steps[2].rect[3], 240.0);
        // Every ring is fainter than the one before it and reaches further in.
        assert!(steps[4].color[3] < steps[0].color[3]);
        assert!(steps[4].rect[1] > steps[0].rect[1]);
        assert!(steps[20].color[3] < steps[0].color[3]);
        // No reach, no vignette.
        assert!(vignette_instances([0.0, 0.0, 400.0, 300.0], ink, 0.0, 6).is_empty());
    }

    #[test]
    fn a_shadow_is_a_stack_that_grows_inwards_and_darkens() {
        // Six rings, each inside the one before it and darker than it, all black
        // and drawn around the panel rather than over it.
        let rings = shadow_instances([100.0, 50.0, 300.0, 200.0], 9.0, 0.30);
        assert_eq!(rings.len(), SHADOW_LAYERS);
        for pair in rings.windows(2) {
            let (outer, inner) = (&pair[0], &pair[1]);
            assert!(inner.rect[0] > outer.rect[0], "{:?}", pair);
            assert!(inner.rect[1] > outer.rect[1]);
            assert!(inner.rect[2] < outer.rect[2]);
            assert!(inner.rect[3] < outer.rect[3]);
            assert!(inner.color[3] > outer.color[3]);
            assert!(inner.color[3] <= 0.30);
            assert_eq!(&inner.color[..3], &[0.0, 0.0, 0.0][..]);
        }
        // The outermost ring reaches exactly the spread; the innermost still sits
        // outside the panel, so the middle of the shadow is never drawn.
        let outer = rings.first().expect("a ring");
        assert!((100.0 - outer.rect[0] - 9.0).abs() < 0.01);
        let inner = rings.last().expect("a ring");
        assert!(inner.rect[0] > 100.0 - 9.0 + 0.5);
        // Nothing to draw is nothing pushed.
        assert!(shadow_instances([0.0, 0.0, 10.0, 10.0], 0.0, 0.3).is_empty());
        assert!(shadow_instances([0.0, 0.0, 0.0, 10.0], 9.0, 0.3).is_empty());
    }
}
