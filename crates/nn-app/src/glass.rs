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

//! Frosted glass: the window behind a panel, blurred, used as its page.
//!
//! A panel drawn at less than full opacity lets the document through it, crisp
//! and legible, which reads as a printing accident rather than as a material.
//! Glass is the same idea done properly: the frame on screen is blurred, and the
//! panel is drawn over that, tinted with its own colour, so what shows through is
//! the *shape* of what is behind it and none of its letters.
//!
//! The frame blurred is the one already kept for the cross-fade -- the previous
//! frame, which is the only whole one there is. A panel covers a still document,
//! and a still document's previous frame is this frame; while the text moves the
//! glass lags by one, which nobody can see behind a blur.
//!
//! Two separable passes at a quarter of the window, nine taps each: eighty-one
//! samples per quarter-res pixel, and a bilinear read at the panel.

/// How many times smaller the blur's own textures are than the window.
///
/// Four is where the pair of passes covers ten pixels of the window each way:
/// enough to lose a line of text, not enough to lose the page.
pub const DOWNSCALE: u32 = 4;

/// The taps one pass takes on each side of the middle, which makes nine of them.
pub const TAPS: usize = 4;

/// The weights of the taps, middle first.
///
/// A Gaussian sampled at one-pixel intervals with sigma 1.7, normalised so the
/// middle and both of every pair add to one. Written out rather than computed so
/// the shader is a loop over a constant array and the test can add the same
/// numbers up.
pub const WEIGHTS: [f32; TAPS + 1] = [0.202360, 0.179044, 0.124009, 0.067234, 0.028532];

/// The blur shader: one axis, nine taps.
const BLUR_SHADER: &str = r#"
struct Step {
    // One texel along the axis this pass blurs, in the source's uv.
    delta: vec2<f32>,
    // The target's size, which is what turns a pixel into a uv.
    size: vec2<f32>,
};

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var source_sampler: sampler;
@group(0) @binding(2) var<uniform> step: Step;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    // One triangle over the whole target, which is the whole window.
    var corners = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    return vec4<f32>(corners[vi], 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = position.xy / step.size;
    var weights = array<f32, 5>(
        0.202360, 0.179044, 0.124009, 0.067234, 0.028532,
    );
    var sum = textureSample(source, source_sampler, uv).rgb * weights[0];
    for (var tap = 1u; tap < 5u; tap = tap + 1u) {
        let offset = f32(tap) * step.delta;
        let weight = weights[tap];
        sum = sum + textureSample(source, source_sampler, uv + offset).rgb * weight;
        sum = sum + textureSample(source, source_sampler, uv - offset).rgb * weight;
    }
    return vec4<f32>(sum, 1.0);
}
"#;

/// The shader that puts the blurred window under a panel.
const GLASS_SHADER: &str = r#"
struct Camera {
    projection: mat4x4<f32>,
    resolution: vec4<f32>,
    // The page quad, for the one pass that draws a whole frame.
    rect: vec4<f32>,
    // `x` is the page's opacity.
    extra: vec4<f32>,
    // The part of the frame the quad reads, in uv: the rect divided by the
    // window. Carried rather than worked out in the shader, because the shader
    // sees the *projected* corner and a fold can move it anywhere.
    uv: vec4<f32>,
};

@group(0) @binding(0) var blurred: texture_2d<f32>;
@group(0) @binding(1) var blurred_sampler: sampler;
@group(0) @binding(2) var<uniform> camera: Camera;

struct Instance {
    @location(0) rect: vec4<f32>,
    @location(1) tint: vec4<f32>,
    @location(2) opacity: f32,
};

struct VsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) tint: vec4<f32>,
    @location(2) opacity: f32,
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
    let pixel = instance.rect.xy + corner * instance.rect.zw;
    var out: VsOut;
    out.position = camera.projection * vec4<f32>(pixel, 0.0, 1.0);
    // The blur covers the whole window, so a pixel is its own uv.
    out.uv = pixel / camera.resolution.xy;
    out.tint = instance.tint;
    out.opacity = instance.opacity;
    return out;
}

// The page that is turning: one quad of a whole frame, through the camera.
@vertex
fn vs_page(@builtin(vertex_index) vi: u32) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 1.0),
    );
    let corner = corners[vi];
    let pixel = camera.rect.xy + corner * camera.rect.zw;
    var out: VsOut;
    out.position = camera.projection * vec4<f32>(pixel, 0.0, 1.0);
    out.uv = vec2<f32>(
        mix(camera.uv.x, camera.uv.z, corner.x),
        mix(camera.uv.y, camera.uv.w, corner.y),
    );
    out.tint = vec4<f32>(camera.extra.x, 0.0, 0.0, 0.0);
    out.opacity = camera.extra.x;
    return out;
}

@fragment
fn fs_page(in: VsOut) -> @location(0) vec4<f32> {
    // The frame as it was, sharp: a page turn is the page itself leaving, not a
    // picture of it softened.
    let page = textureSample(blurred, blurred_sampler, in.uv);
    return vec4<f32>(page.rgb, in.tint.x);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let behind = textureSample(blurred, blurred_sampler, in.uv).rgb;
    // A panel of glass is opaque, so the letters the blur took out cannot come
    // back; the window's own backdrop is not, and keeps a little of the page.
    return vec4<f32>(mix(behind, in.tint.rgb, in.tint.a), in.opacity);
}
"#;

/// One panel's worth of glass: where it goes, and what colour it is tinted.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
struct Instance {
    rect: [f32; 4],
    tint: [f32; 4],
    opacity: f32,
    /// Three floats of padding: a vertex buffer's stride is what the shader
    /// reads, but `bytemuck` wants the struct's size to be its stride.
    _pad: [f32; 3],
}

/// The two quarter-res targets of the blur, and what reads them.
struct Targets {
    /// Kept so the views below stay alive, and so a resize can drop both.
    _a: wgpu::Texture,
    _b: wgpu::Texture,
    view_a: wgpu::TextureView,
    view_b: wgpu::TextureView,
    /// `b` read into `a`, and `a` read by the glass pass.
    to_a: wgpu::BindGroup,
    glass: wgpu::BindGroup,
}

/// The blurred window, and the panels drawn over it.
pub struct GlassRenderer {
    blur_pipeline: wgpu::RenderPipeline,
    blur_layout: wgpu::BindGroupLayout,
    /// The two passes' uniforms: one texel across, one texel down.
    flat: wgpu::Buffer,
    steep: wgpu::Buffer,
    glass_pipeline: wgpu::RenderPipeline,
    /// The same layout and the same camera, drawing a whole frame instead.
    page_pipeline: wgpu::RenderPipeline,
    glass_layout: wgpu::BindGroupLayout,
    camera: wgpu::Buffer,
    sampler: wgpu::Sampler,
    instances: wgpu::Buffer,
    capacity: u32,
    queued: Vec<Instance>,
    targets: Option<Targets>,
    size: (u32, u32),
    format: wgpu::TextureFormat,
}

impl GlassRenderer {
    /// Builds the blur and the glass pipelines for a target of `format`.
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("glass"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let blur_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("blur step"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let flat = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("blur across"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let steep = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("blur down"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let blur_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("blur"),
            source: wgpu::ShaderSource::Wgsl(BLUR_SHADER.into()),
        });
        let blur_geometry = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("blur"),
            bind_group_layouts: &[Some(&blur_layout)],
            immediate_size: 0,
        });
        let blur_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("blur pipeline"),
            layout: Some(&blur_geometry),
            vertex: wgpu::VertexState {
                module: &blur_shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &blur_shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    // Written, not blended: a blur is a whole target.
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let glass_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("glass"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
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
        let camera = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("glass camera"),
            size: 128,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let glass_geometry = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("glass"),
            bind_group_layouts: &[Some(&glass_layout)],
            immediate_size: 0,
        });
        let glass_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("glass"),
            source: wgpu::ShaderSource::Wgsl(GLASS_SHADER.into()),
        });
        let glass_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("glass pipeline"),
            layout: Some(&glass_geometry),
            vertex: wgpu::VertexState {
                module: &glass_shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Instance>() as u64,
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
                module: &glass_shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    // The window's backdrop keeps a little of the page under
                    // it; a panel of glass is queued opaque and covers its own.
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
        let page_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("page turn pipeline"),
            layout: Some(&glass_geometry),
            vertex: wgpu::VertexState {
                module: &glass_shader,
                entry_point: Some("vs_page"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &glass_shader,
                entry_point: Some("fs_page"),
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
        let capacity = 32;
        let instances = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("glass instances"),
            size: u64::from(capacity) * std::mem::size_of::<Instance>() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            blur_pipeline,
            blur_layout,
            flat,
            steep,
            glass_pipeline,
            page_pipeline,
            glass_layout,
            camera,
            sampler,
            instances,
            capacity,
            queued: Vec::new(),
            targets: None,
            size: (0, 0),
            format,
        }
    }

    /// The format the pipelines were built for.
    pub fn format(&self) -> wgpu::TextureFormat {
        self.format
    }

    /// Drops the previous frame's panels.
    pub fn begin(&mut self) {
        self.queued.clear();
    }

    /// Queues a panel of glass over `rect`, tinted with `tint`.
    ///
    /// `tint`'s alpha is how much of it the panel is: one is a panel of its own
    /// colour with the blur lost under it, zero is the window's blur with
    /// nothing of the panel in it.
    pub fn push(&mut self, rect: [f32; 4], tint: [f32; 4], opacity: f32) {
        if rect[2] <= 0.0 || rect[3] <= 0.0 {
            return;
        }
        self.queued.push(Instance {
            rect,
            tint,
            opacity: opacity.clamp(0.0, 1.0),
            _pad: [0.0; 3],
        });
    }

    /// How many panels are queued, for the frame and the tests.
    pub fn queued(&self) -> usize {
        self.queued.len()
    }

    /// Blurs `source` -- the kept frame -- into the quarter-res target.
    ///
    /// Two passes in one encoder: across into `b`, then down into `a`. The
    /// targets are rebuilt when the window changes size, which is also when the
    /// kept frame is.
    pub fn blur(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::TextureView,
        size: (u32, u32),
    ) {
        let small = ((size.0 / DOWNSCALE).max(1), (size.1 / DOWNSCALE).max(1));
        if self.size != small || self.targets.is_none() {
            self.size = small;
            self.targets = Some(self.build(device, small));
        }
        let Some(targets) = &self.targets else {
            return;
        };
        // The first pass reads the window and writes a quarter of it, so its
        // uv step is one window texel across; the second reads and writes the
        // quarter texture, so its step is one of its own texels down.
        queue.write_buffer(
            &self.flat,
            0,
            bytemuck::cast_slice(&[
                1.0 / size.0.max(1) as f32,
                0.0,
                small.0 as f32,
                small.1 as f32,
            ]),
        );
        queue.write_buffer(
            &self.steep,
            0,
            bytemuck::cast_slice(&[
                0.0,
                1.0 / small.1 as f32,
                small.0 as f32,
                small.1 as f32,
            ]),
        );
        let across = self.bind(device, source, &self.flat);
        for (view, bind) in [
            (&targets.view_b, &across),
            (&targets.view_a, &targets.to_a),
        ] {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("blur pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.blur_pipeline);
            pass.set_bind_group(0, Some(bind), &[]);
            pass.draw(0..3, 0..1);
        }
    }

    /// One bind group for a source and the step it is read with.
    fn bind(
        &self,
        device: &wgpu::Device,
        source: &wgpu::TextureView,
        uniform: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("blur step"),
            layout: &self.blur_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(source),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: uniform.as_entire_binding(),
                },
            ],
        })
    }

    /// The two quarter-res textures and the bind groups that read them.
    fn build(&self, device: &wgpu::Device, small: (u32, u32)) -> Targets {
        let make = |label: &str| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: small.0,
                    height: small.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        };
        let a = make("blur a");
        let b = make("blur b");
        let view_a = a.create_view(&wgpu::TextureViewDescriptor::default());
        let view_b = b.create_view(&wgpu::TextureViewDescriptor::default());
        let to_a = self.bind(device, &view_b, &self.steep);
        let glass = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("glass"),
            layout: &self.glass_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view_a),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.camera.as_entire_binding(),
                },
            ],
        });
        Targets {
            _a: a,
            _b: b,
            view_a,
            view_b,
            to_a,
            glass,
        }
    }

    /// Draws a whole frame -- the page that was there -- as one quad.
    ///
    /// `rect` is the part of the window the frame is cut to, `projection` what
    /// folds it, and `alpha` how much of it is left: the leaf fades as it goes
    /// edge-on.
    pub fn draw_page(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'_>,
        frame: &wgpu::TextureView,
        rect: [f32; 4],
        projection: crate::glyphs::Projection,
        alpha: f32,
        size: (f32, f32),
    ) {
        if alpha <= 0.0 || rect[2] <= 0.0 || rect[3] <= 0.0 {
            return;
        }
        self.set_camera(queue, projection, size, rect, alpha);
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("page turn"),
            layout: &self.glass_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(frame),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.camera.as_entire_binding(),
                },
            ],
        });
        pass.set_pipeline(&self.page_pipeline);
        pass.set_bind_group(0, &bind, &[]);
        pass.draw(0..6, 0..1);
    }

    /// Writes the camera: the projection, the window, and the page quad.
    fn set_camera(
        &self,
        queue: &wgpu::Queue,
        projection: crate::glyphs::Projection,
        size: (f32, f32),
        rect: [f32; 4],
        alpha: f32,
    ) {
        let mut camera = [0.0f32; 32];
        camera[..16].copy_from_slice(&projection.0);
        camera[16] = size.0;
        camera[17] = size.1;
        camera[20..24].copy_from_slice(&rect);
        camera[24] = alpha;
        // The pane's own part of the frame, so the quad reads the page and not
        // whatever the fold has done to its corners.
        camera[28] = rect[0] / size.0.max(1.0);
        camera[29] = rect[1] / size.1.max(1.0);
        camera[30] = (rect[0] + rect[2]) / size.0.max(1.0);
        camera[31] = (rect[1] + rect[3]) / size.1.max(1.0);
        queue.write_buffer(&self.camera, 0, bytemuck::cast_slice(&camera));
    }

    /// Sends this frame's panels and the camera to the GPU.
    pub fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, size: (f32, f32)) {
        if self.queued.len() as u32 > self.capacity {
            self.capacity = (self.queued.len() as u32).next_power_of_two();
            self.instances = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("glass instances"),
                size: u64::from(self.capacity) * std::mem::size_of::<Instance>() as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        if self.queued.is_empty() {
            return;
        }
        queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(&self.queued));
        let projection = crate::glyphs::Projection::ortho(size.0, size.1);
        self.set_camera(queue, projection, size, [0.0; 4], 1.0);
    }

    /// Draws the panels queued between `from` and `to`.
    ///
    /// A range rather than all of them because the frame has two layers of glass
    /// -- the docks before the text, the floating panels after it -- and both are
    /// queued in the order they are drawn.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>, from: usize, to: usize) {
        let (from, to) = (from.min(self.queued.len()), to.min(self.queued.len()));
        if from >= to {
            return;
        }
        let Some(targets) = &self.targets else { return };
        let stride = std::mem::size_of::<Instance>() as u64;
        pass.set_pipeline(&self.glass_pipeline);
        pass.set_bind_group(0, &targets.glass, &[]);
        pass.set_vertex_buffer(0, self.instances.slice(from as u64 * stride..to as u64 * stride));
        pass.draw(0..6, 0..(to - from) as u32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_taps_of_a_pass_add_up_to_one() {
        // The middle once and every pair twice: a pass that reads both sides is
        // what keeps it from moving an edge sideways.
        let total = WEIGHTS[0] + 2.0 * WEIGHTS[1..].iter().sum::<f32>();
        assert!((total - 1.0).abs() < 0.001, "{total}");
        // And a Gaussian falls away from its middle.
        for pair in WEIGHTS.windows(2) {
            assert!(pair[0] > pair[1], "{pair:?}");
        }
    }

    #[test]
    fn the_blur_is_a_quarter_of_the_window() {
        // The radius is small enough to keep a panel's own colour and large
        // enough to lose a line of text: nine taps at a quarter of the window
        // covers ten pixels of it each way, and a line of text is twenty.
        assert_eq!(DOWNSCALE, 4);
        assert_eq!(TAPS, 4);
    }
}
