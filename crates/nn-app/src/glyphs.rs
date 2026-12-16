//! Glyph drawing of our own: an atlas, the instances a glyph becomes, and the
//! projection those instances are drawn through.
//!
//! cosmic-text keeps the hard half -- shaping, line breaking, the subpixel
//! positions a run hands out -- and glyphon has been drawing the result. That
//! last part is the one thing the 3D rows cannot borrow: glyphon's shader is not
//! ours, so no amount of our code can make a letter lean. This module is the
//! replacement, one piece at a time, and it starts with the two halves that need
//! no GPU at all: where a rasterised glyph goes in the atlas, and the rectangle
//! it becomes on screen.
//!
//! Nothing draws through it yet; see `planning/animations-plan.md`, "The long
//! road", for the order the rest arrives in.

/// Where a rasterised glyph sits in the atlas: `[left, top, width, height]`.
pub type Cell = [u32; 4];

/// A shelf packer for glyph images.
///
/// Glyphs arrive a few dozen at a time and are mostly small; a shelf packer is
/// what glyphon uses and what the shapes want here: one row is filled left to
/// right until the next glyph does not fit, then a new row starts under the
/// tallest one so far. It wastes the space under a short glyph in a row of tall
/// ones, which is the price of never moving anything once it is drawn.
#[derive(Debug, Clone)]
pub struct Shelf {
    width: u32,
    height: u32,
    /// The left edge of the next glyph on the current shelf.
    x: u32,
    /// The top edge of the current shelf.
    y: u32,
    /// The height of the current shelf: the tallest glyph on it.
    tall: u32,
}

impl Shelf {
    /// An empty atlas of `width` by `height`.
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            x: 0,
            y: 0,
            tall: 0,
        }
    }

    /// The atlas's own size, which grows when it is doubled.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Puts a `w` by `h` glyph in the atlas, or answers nothing when it is full.
    ///
    /// A glyph wider or taller than the whole atlas is refused rather than
    /// wrapped: a 400-pixel emoji in a 256-pixel atlas is not a packing problem,
    /// it is an atlas that is too small, and the caller doubles it.
    pub fn allocate(&mut self, w: u32, h: u32) -> Option<Cell> {
        if w == 0 || h == 0 || w > self.width || h > self.height {
            return None;
        }
        if self.x + w > self.width {
            // A new shelf, under the tallest glyph of the one just finished.
            self.y += self.tall;
            self.x = 0;
            self.tall = 0;
        }
        if self.y + h > self.height {
            return None;
        }
        let cell = [self.x, self.y, w, h];
        self.x += w;
        self.tall = self.tall.max(h);
        Some(cell)
    }

    /// Doubles the atlas, keeping every glyph where it was.
    ///
    /// The packer's own cursor does not move: the shelves already filled stay
    /// filled, and the doubled height is room for the ones that follow. A packer
    /// that reset would draw every glyph again, in a second atlas, at the cost of
    /// a frame's work in the middle of a scroll.
    pub fn grow(&mut self) {
        self.height *= 2;
    }
}

/// A glyph as the vertex shader wants it: a rectangle in the window, the patch of
/// atlas it reads, and its colour.
///
/// One instance per glyph rather than six vertices per glyph: the quad's own
/// corners are the shader's business, and a glyph is a rectangle, so the only
/// thing that changes between two of them is the four numbers here.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlyphInstance {
    pub rect: [f32; 4],
    pub uv: [f32; 4],
    pub colour: [f32; 4],
}

impl GlyphInstance {
    /// The instance a glyph becomes at `(x, y)`, given its cell in the atlas.
    ///
    /// The uv rectangle is the cell divided by the atlas, so the shader needs no
    /// knowledge of the atlas's size: a grown atlas is a new set of numbers, not
    /// a new pipeline.
    pub fn new(rect: [f32; 4], cell: Cell, atlas: (u32, u32), colour: [f32; 4]) -> Self {
        let (width, height) = (atlas.0.max(1) as f32, atlas.1.max(1) as f32);
        let [left, top, w, h] = cell;
        Self {
            rect,
            uv: [
                left as f32 / width,
                top as f32 / height,
                (left + w) as f32 / width,
                (top + h) as f32 / height,
            ],
            colour,
        }
    }
}

/// A 4x4 matrix in column-major order, which is what a uniform buffer wants.
///
/// The window is drawn in pixels with the origin at the top left, and the
/// projection is what turns that into the clip space the GPU expects. With no
/// tilt it is a scale and a flip; with a tilt it is the same, times a perspective
/// that brings the far edge in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Projection(pub [f32; 16]);

impl Projection {
    /// The window as it is today: a pixel space, y downwards, no perspective.
    pub fn ortho(width: f32, height: f32) -> Self {
        let (w, h) = (width.max(1.0), height.max(1.0));
        Self([
            2.0 / w,
            0.0,
            0.0,
            0.0,
            0.0,
            -2.0 / h,
            0.0,
            0.0,
            0.0,
            0.0,
            1.0,
            0.0,
            -1.0,
            1.0,
            0.0,
            1.0,
        ])
    }

    /// The same, with the plane leaned about the x axis by `degrees`.
    ///
    /// Positive leans the bottom of the window towards the reader and pushes the
    /// top away. Written out rather than composed from a rotation and a
    /// perspective: the divide has to be carried in `w`, and a rotation that is
    /// then divided is a different matrix from the one the GPU wants. The eye is
    /// one window height away, at the middle of the window -- nearer and a menu
    /// is a trapezoid rather than a panel, further and nothing is visible.
    ///
    /// Worked out for a pixel `(x, y)`: `r = y - cy` goes away from the reader by
    /// `r sin`, which puts `1 - r sin / eye` in `w`; `r` itself shortens to
    /// `r cos`; `x` reaches the eye divided by that `w`. The window's own
    /// projection is applied to the result.
    pub fn tilt(self, degrees: f32, width: f32, height: f32) -> Self {
        self.tilt_about(degrees, width, height, height / 2.0, height)
    }

    /// A leaf folding up about a line, without the perspective.
    ///
    /// The page turn wants the shape of a fold and none of the drama: a true
    /// perspective about the top of the text swings the leaf's near edge towards
    /// the reader, and at the angles a page turns through that edge is magnified
    /// until the text on it is a wall of letters. So the leaf is *squeezed*
    /// towards the pivot and narrowed a little, which is what a page turning away
    /// looks like once the perspective has stopped shouting.
    ///
    /// `squeeze` is how much of its height the leaf keeps, `narrow` how much of
    /// its width, and the pivot is where the fold is: the top of the text.
    pub fn fold(self, pivot: f32, squeeze: f32, narrow: f32, width: f32, height: f32) -> Self {
        let (w, h) = (width.max(1.0), height.max(1.0));
        let s = squeeze.clamp(0.0, 1.0);
        let n = narrow.clamp(0.0, 1.0);
        let centre = w / 2.0;
        let mut out = self.0;
        // Columns are pairs of (scale, translation) in clip space: the window's
        // own ortho with the leaf's two scales folded in.
        out[0] = 2.0 * n / w;
        out[12] = 2.0 * centre * (1.0 - n) / w - 1.0;
        out[5] = -2.0 * s / h;
        out[13] = 1.0 + 2.0 * pivot * (s - 1.0) / h;
        Self(out)
    }

    /// The same, leaning about a line of the caller's choosing.
    ///
    /// A dock at the bottom of the window does not tilt about the middle of the
    /// window: it tilts about its own middle, and the eye is a panel away rather
    /// than a window away, or the panel would be a trapezoid drawn by a camera
    /// pointed at something else.
    pub fn tilt_about(
        self,
        degrees: f32,
        width: f32,
        height: f32,
        pivot: f32,
        eye: f32,
    ) -> Self {
        if degrees == 0.0 {
            return self;
        }
        let (sin, cos) = degrees.to_radians().sin_cos();
        let (w, h) = (width.max(1.0), height.max(1.0));
        let cy = pivot;
        let eye = eye.max(1.0);
        Self([
            2.0 / w,
            0.0,
            0.0,
            0.0,
            0.0,
            -2.0 * cos / h,
            0.0,
            -sin / eye,
            0.0,
            0.0,
            1.0,
            0.0,
            -1.0,
            // The pivot is where the lean does not move anything: with
            // `cos == 1` this is the identity's `1.0` whatever the pivot is, and
            // with a lean it is the constant that keeps `cy` where it was.
            1.0 + 2.0 * cy * (cos - 1.0) / h,
            0.0,
            1.0 + cy * sin / eye,
        ])
    }

    /// This matrix applied after `other`.
    pub fn then(self, other: Self) -> Self {
        let mut out = [0.0; 16];
        for column in 0..4 {
            for row in 0..4 {
                let mut sum = 0.0;
                for at in 0..4 {
                    // Column-major: `other.0[at * 4 + row]` is row `row` of
                    // column `at`, and `self.0[column * 4 + at]` the same in this
                    // one.
                    sum += other.0[at * 4 + row] * self.0[column * 4 + at];
                }
                out[column * 4 + row] = sum;
            }
        }
        Self(out)
    }

    /// Where a pixel lands in clip space, divided through by w.
    ///
    /// The tests use it, and so does anything that needs to know whether a tilted
    /// panel is still inside the window.
    pub fn apply(&self, x: f32, y: f32) -> [f32; 2] {
        let m = &self.0;
        let w = m[3] * x + m[7] * y + m[15];
        let x = m[0] * x + m[4] * y + m[12];
        let y = m[1] * x + m[5] * y + m[13];
        [x / w, y / w]
    }
}

/// The shader our glyphs are drawn with.
///
/// One triangle pair per glyph, six vertices, instanced: the rectangle and the
/// patch of atlas arrive per instance, so a line of text is one draw call and a
/// tilted line is the same draw call through a different projection.
const GLYPHS_SHADER: &str = r#"
struct Camera {
    projection: mat4x4<f32>,
};

@group(0) @binding(0) var atlas: texture_2d<f32>;
@group(0) @binding(1) var atlas_sampler: sampler;
@group(0) @binding(2) var<uniform> camera: Camera;

struct Instance {
    @location(0) rect: vec4<f32>,
    @location(1) uv: vec4<f32>,
    @location(2) colour: vec4<f32>,
};

struct VsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) colour: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, instance: Instance) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 1.0),
    );
    let corner = corners[vi];
    let pixel = vec2<f32>(
        instance.rect.x + corner.x * instance.rect.z,
        instance.rect.y + corner.y * instance.rect.w,
    );
    var out: VsOut;
    out.position = camera.projection * vec4<f32>(pixel, 0.0, 1.0);
    out.uv = vec2<f32>(
        mix(instance.uv.x, instance.uv.z, corner.x),
        mix(instance.uv.y, instance.uv.w, corner.y),
    );
    out.colour = instance.colour;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    // The atlas carries coverage in the red channel: the glyph's own colour
    // comes from the instance, which is what lets one atlas serve every palette.
    let coverage = textureSample(atlas, atlas_sampler, in.uv).r;
    return vec4<f32>(in.colour.rgb, in.colour.a * coverage);
}
"#;

/// The atlas as the GPU sees it: one coverage byte per texel.
pub const ATLAS_SIZE: u32 = 512;

/// A glyph instance as the buffer carries it.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
struct Packed {
    rect: [f32; 4],
    uv: [f32; 4],
    colour: [f32; 4],
}

/// Draws glyphs without glyphon: our atlas, our shader, our projection.
///
/// Nothing is wired into it yet. Its first caller will be the comparison the
/// plan asks for -- the document's first line through this and through glyphon,
/// in the same window, close enough that the difference is antialiasing.
///
/// The atlas is emptied and refilled every frame. That is the honest first
/// version: a cache that survives frames needs the glyph key (font, size, subpixel
/// position) and an eviction rule, and both are worth writing only once the
/// drawing is known to match.
pub struct GlyphRenderer {
    pipeline: wgpu::RenderPipeline,
    bind: wgpu::BindGroup,
    camera: wgpu::Buffer,
    atlas: wgpu::Texture,
    instances: wgpu::Buffer,
    capacity: u32,
    /// Where this frame's instances are collected.
    packed: Vec<Packed>,
    /// The packer and the coverage it has handed out this frame.
    shelf: Shelf,
    pixels: Vec<u8>,
    format: wgpu::TextureFormat,
}

impl GlyphRenderer {
    /// Builds the atlas, the shader and the camera for a surface of `format`.
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("glyphs"),
            source: wgpu::ShaderSource::Wgsl(GLYPHS_SHADER.into()),
        });
        let atlas = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("glyph atlas"),
            size: wgpu::Extent3d {
                width: ATLAS_SIZE,
                height: ATLAS_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = atlas.create_view(&wgpu::TextureViewDescriptor::default());
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("glyph atlas"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let camera = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("glyph camera"),
            size: 64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("glyphs"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("glyphs"),
            layout: &bind_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: camera.as_entire_binding(),
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("glyphs"),
            bind_group_layouts: &[Some(&bind_layout)],
            immediate_size: 0,
        });
        let attributes = [
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 16,
                shader_location: 1,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 32,
                shader_location: 2,
            },
        ];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("glyphs"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: 48,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &attributes,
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
        let instances = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("glyph instances"),
            size: u64::from(capacity) * 48,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            pipeline,
            bind,
            camera,
            atlas,
            instances,
            capacity,
            packed: Vec::new(),
            shelf: Shelf::new(ATLAS_SIZE, ATLAS_SIZE),
            pixels: vec![0; (ATLAS_SIZE * ATLAS_SIZE) as usize],
            format,
        }
    }

    /// The camera a frame is drawn through.
    pub fn set_projection(&self, queue: &wgpu::Queue, projection: Projection) {
        queue.write_buffer(&self.camera, 0, bytemuck::cast_slice(&projection.0));
    }

    /// Empties the atlas and the instance list for a new frame.
    pub fn begin(&mut self) {
        self.shelf = Shelf::new(ATLAS_SIZE, ATLAS_SIZE);
        self.pixels.iter_mut().for_each(|byte| *byte = 0);
        self.packed.clear();
    }

    /// Puts one glyph's coverage in the atlas and queues the instance that reads
    /// it, or answers nothing when the atlas has no room left.
    ///
    /// `coverage` is one byte per texel, `width` by `height`, in the order a
    /// swash image hands them out: row by row from the top.
    pub fn place(
        &mut self,
        coverage: &[u8],
        width: u32,
        height: u32,
        rect: [f32; 4],
        colour: [f32; 4],
    ) -> Option<Cell> {
        let cell = self.shelf.allocate(width, height)?;
        if coverage.len() < (width * height) as usize {
            return None;
        }
        let [left, top, _, _] = cell;
        for row in 0..height {
            let to = ((top + row) * ATLAS_SIZE + left) as usize;
            let from = (row * width) as usize;
            self.pixels[to..to + width as usize]
                .copy_from_slice(&coverage[from..from + width as usize]);
        }
        let instance = GlyphInstance::new(rect, cell, self.shelf.size(), colour);
        self.packed.push(Packed {
            rect: instance.rect,
            uv: instance.uv,
            colour: instance.colour,
        });
        Some(cell)
    }

    /// Sends the frame's atlas and instances to the GPU.
    pub fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.atlas,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &self.pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(ATLAS_SIZE),
                rows_per_image: Some(ATLAS_SIZE),
            },
            wgpu::Extent3d {
                width: ATLAS_SIZE,
                height: ATLAS_SIZE,
                depth_or_array_layers: 1,
            },
        );
        if self.packed.len() as u32 > self.capacity {
            self.capacity = (self.packed.len() as u32).next_power_of_two();
            self.instances = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("glyph instances"),
                size: u64::from(self.capacity) * 48,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        if !self.packed.is_empty() {
            queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(&self.packed));
        }
    }

    /// Draws what `upload` prepared, into the pass in front.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        if self.packed.is_empty() {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind, &[]);
        pass.set_vertex_buffer(0, self.instances.slice(..));
        pass.draw(0..6, 0..self.packed.len() as u32);
    }

    /// How many glyphs the frame has queued, for the tests and the demo.
    pub fn queued(&self) -> usize {
        self.packed.len()
    }

    /// The format the pipeline was built for.
    pub fn format(&self) -> wgpu::TextureFormat {
        self.format
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shelves_fill_left_to_right_and_open_under_the_tallest_glyph() {
        let mut shelf = Shelf::new(64, 64);
        assert_eq!(shelf.allocate(10, 12), Some([0, 0, 10, 12]));
        assert_eq!(shelf.allocate(10, 8), Some([10, 0, 10, 8]));
        // The next one does not fit on the shelf, so it goes under the tallest
        // glyph of the one just filled -- twelve, not eight.
        assert_eq!(shelf.allocate(50, 6), Some([0, 12, 50, 6]));
    }

    #[test]
    fn a_glyph_past_the_atlas_is_refused_rather_than_wrapped() {
        let mut shelf = Shelf::new(32, 32);
        assert!(shelf.allocate(32, 10).is_some());
        // The shelf is full and the next one starts at ten, which leaves 22.
        assert!(shelf.allocate(32, 30).is_none());
        // Twice the atlas's height is not a packing problem.
        assert!(shelf.allocate(8, 33).is_none());
        // And nothing is zero-sized.
        assert!(shelf.allocate(0, 4).is_none());
    }

    #[test]
    fn growing_the_atlas_keeps_every_glyph_where_it_was() {
        let mut shelf = Shelf::new(16, 16);
        assert_eq!(shelf.allocate(16, 16), Some([0, 0, 16, 16]));
        assert!(shelf.allocate(16, 16).is_none());
        shelf.grow();
        assert_eq!(shelf.size(), (16, 32));
        // The cursor is where it was -- at the start of a new shelf under the
        // first -- so the next glyph lands under the one already drawn.
        assert_eq!(shelf.allocate(16, 16), Some([0, 16, 16, 16]));
    }

    #[test]
    fn an_instance_carries_the_cell_into_atlas_coordinates() {
        let instance = GlyphInstance::new([10.0, 20.0, 8.0, 9.0], [16, 32, 8, 9], (64, 128), [1.0, 0.5, 0.25, 1.0]);
        assert_eq!(instance.rect, [10.0, 20.0, 8.0, 9.0]);
        assert_eq!(instance.uv, [0.25, 0.25, 0.375, 0.3203125]);
        assert_eq!(instance.colour, [1.0, 0.5, 0.25, 1.0]);
    }

    #[test]
    fn the_ortho_projection_is_the_window_and_nothing_else() {
        let projection = Projection::ortho(100.0, 50.0);
        // Top left is the top left of clip space, bottom right the bottom right.
        assert_eq!(projection.apply(0.0, 0.0), [-1.0, 1.0]);
        assert_eq!(projection.apply(100.0, 50.0), [1.0, -1.0]);
        // The middle is the middle.
        assert_eq!(projection.apply(50.0, 25.0), [0.0, 0.0]);
    }

    #[test]
    fn a_tilt_brings_one_edge_in_and_pushes_the_other_out() {
        let height = 400.0;
        let flat = Projection::ortho(600.0, height);
        let tilted = flat.tilt(12.0, 600.0, height);
        // The top of the window is further away, so it shrinks towards the
        // middle; the bottom comes towards the reader and grows.
        let top = tilted.apply(0.0, 0.0)[0].abs();
        let bottom = tilted.apply(0.0, height)[0].abs();
        assert!(top < 1.0, "the top edge should be inside the window: {top}");
        assert!(bottom > 1.0, "the bottom edge should overhang: {bottom}");
        // A zero tilt is the identity, not a near miss.
        assert_eq!(flat.tilt(0.0, 600.0, height), flat);
    }

    #[test]
    fn a_fold_squeezes_the_leaf_towards_its_pivot_and_leaves_the_pivot_alone() {
        let flat = Projection::ortho(600.0, 400.0);
        let folded = flat.fold(100.0, 0.5, 0.9, 600.0, 400.0);
        // The pivot does not move: it is the line the leaf turns about.
        let before = flat.apply(300.0, 100.0);
        let after = folded.apply(300.0, 100.0);
        assert!((before[1] - after[1]).abs() < 0.002, "{before:?} {after:?}");
        // Half the height, all of it towards the pivot: the bottom edge comes up
        // to the middle of the way it had to travel.
        let bottom = folded.apply(300.0, 400.0);
        assert!(bottom[1] > flat.apply(300.0, 400.0)[1], "{bottom:?}");
        assert!(bottom[1] < after[1], "the leaf must not turn inside out");
        // Nine tenths of the width, about the middle.
        let left = folded.apply(0.0, 300.0)[0];
        assert!(left > -1.0, "the leaf narrows: {left}");
        // A leaf that keeps everything is the window's own projection.
        let same = flat.fold(100.0, 1.0, 1.0, 600.0, 400.0);
        for (x, y) in [(0.0, 0.0), (600.0, 400.0), (300.0, 100.0)] {
            let a = flat.apply(x, y);
            let b = same.apply(x, y);
            assert!((a[0] - b[0]).abs() < 0.001 && (a[1] - b[1]).abs() < 0.001);
        }
    }

    #[test]
    fn a_tilt_about_a_panel_keeps_the_panels_middle_where_it_was() {
        // A dock at the bottom of a 400-pixel window, three hundred pixels tall
        // of it, leaning about its own middle at 300 rather than the window's at
        // 200: the pivot does not move, and the edge above it goes in.
        let flat = Projection::ortho(600.0, 400.0);
        let tilted = flat.tilt_about(8.0, 600.0, 400.0, 300.0, 300.0);
        // The pivot itself does not move: that is what makes it the pivot, and a
        // court of the projection that composed it wrongly moves it.
        for (x, y) in [(0.0, 300.0), (300.0, 300.0), (600.0, 300.0)] {
            let before = flat.apply(x, y);
            let after = tilted.apply(x, y);
            assert!((before[0] - after[0]).abs() < 0.002, "{before:?} {after:?}");
            assert!((before[1] - after[1]).abs() < 0.002, "{before:?} {after:?}");
        }
        let above = tilted.apply(0.0, 100.0)[0].abs();
        let below = tilted.apply(0.0, 400.0)[0].abs();
        assert!(above < below, "the far edge should be the narrow one");
        // A panel leaning by nothing is the window's own projection.
        assert_eq!(
            Projection::ortho(600.0, 400.0).tilt_about(0.0, 600.0, 400.0, 300.0, 300.0),
            Projection::ortho(600.0, 400.0)
        );
    }

    #[test]
    fn a_tilt_keeps_the_middle_of_the_window_where_it_was() {
        let height = 400.0;
        let tilted = Projection::ortho(600.0, height).tilt(9.0, 600.0, height);
        let middle = tilted.apply(300.0, height / 2.0);
        assert!(middle[0].abs() < 0.001, "{middle:?}");
        assert!(middle[1].abs() < 0.001, "{middle:?}");
    }
}
