// Textured-quad pipeline for Kitty graphics protocol images.
//
// One pipeline, many textures: each decoded image gets its own
// `wgpu::Texture` + `BindGroup`, and we issue one draw call per image
// per frame. That's wasteful at scale (texture binds flush GPU state)
// but at < 100 images on screen is well under a millisecond on Apple
// silicon — defer batching/atlasing until it shows up in PYRE_LATENCY
// numbers.

use wgpu::util::DeviceExt;
use wgpu::*;

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct Vertex {
    pos: [f32; 2],
    uv: [f32; 2],
}

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniforms {
    screen: [f32; 2],
    apply_srgb: f32,
    _pad: f32,
}

pub struct ImagePipeline {
    pipeline: RenderPipeline,
    uniform_buf: Buffer,
    uniform_bind: BindGroup,
    texture_bind_layout: BindGroupLayout,
    sampler: Sampler,
    vertex_buf: Buffer,
    capacity: u64,
}

/// Per-image GPU resources. Keyed by `(PaneId, image_id)` on the renderer
/// so a pane can transmit and re-transmit the same id without leaking the
/// previous upload's texture.
pub struct GpuImage {
    // Field is read indirectly: `bind_group` holds a TextureView created
    // from this Texture, so dropping the Texture would invalidate the
    // bind group's underlying GPU resource.
    #[allow(dead_code)]
    pub texture: Texture,
    pub bind_group: BindGroup,
    pub width: u32,
    pub height: u32,
}

/// One image draw request — emit per image per frame. Pixel-space.
pub struct ImageDraw<'a> {
    pub gpu: &'a GpuImage,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

const INITIAL_CAPACITY: u64 = 64 * std::mem::size_of::<Vertex>() as u64;

impl ImagePipeline {
    pub fn new(device: &Device, format: TextureFormat) -> Self {
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("pyre-image-shader"),
            source: ShaderSource::Wgsl(include_str!("image_pipeline.wgsl").into()),
        });

        let uniform_buf = device.create_buffer(&BufferDescriptor {
            label: Some("pyre-image-uniforms"),
            size: std::mem::size_of::<Uniforms>() as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let uniform_bgl = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("pyre-image-uniform-bgl"),
            entries: &[BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::VERTEX | ShaderStages::FRAGMENT,
                ty: BindingType::Buffer {
                    ty: BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let uniform_bind = device.create_bind_group(&BindGroupDescriptor {
            label: Some("pyre-image-uniform-bg"),
            layout: &uniform_bgl,
            entries: &[BindGroupEntry {
                binding: 0,
                resource: uniform_buf.as_entire_binding(),
            }],
        });

        let texture_bind_layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("pyre-image-tex-bgl"),
            entries: &[
                BindGroupLayoutEntry {
                    binding: 0,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Texture {
                        sample_type: TextureSampleType::Float { filterable: true },
                        view_dimension: TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 1,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Sampler(SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let sampler = device.create_sampler(&SamplerDescriptor {
            label: Some("pyre-image-sampler"),
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            mipmap_filter: FilterMode::Nearest,
            address_mode_u: AddressMode::ClampToEdge,
            address_mode_v: AddressMode::ClampToEdge,
            address_mode_w: AddressMode::ClampToEdge,
            ..Default::default()
        });

        let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("pyre-image-layout"),
            bind_group_layouts: &[&uniform_bgl, &texture_bind_layout],
            push_constant_ranges: &[],
        });

        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("pyre-image-pipeline"),
            layout: Some(&layout),
            vertex: VertexState {
                module: &shader,
                entry_point: "vs_main",
                compilation_options: PipelineCompilationOptions::default(),
                buffers: &[VertexBufferLayout {
                    array_stride: std::mem::size_of::<Vertex>() as u64,
                    step_mode: VertexStepMode::Vertex,
                    attributes: &[
                        VertexAttribute {
                            format: VertexFormat::Float32x2,
                            offset: 0,
                            shader_location: 0,
                        },
                        VertexAttribute {
                            format: VertexFormat::Float32x2,
                            offset: 8,
                            shader_location: 1,
                        },
                    ],
                }],
            },
            primitive: PrimitiveState {
                topology: PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: MultisampleState::default(),
            fragment: Some(FragmentState {
                module: &shader,
                entry_point: "fs_main",
                compilation_options: PipelineCompilationOptions::default(),
                targets: &[Some(ColorTargetState {
                    format,
                    blend: Some(BlendState::ALPHA_BLENDING),
                    write_mask: ColorWrites::ALL,
                })],
            }),
            multiview: None,
            cache: None,
        });

        let vertex_buf = device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("pyre-image-vbo"),
            contents: &vec![0u8; INITIAL_CAPACITY as usize],
            usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
        });

        Self {
            pipeline,
            uniform_buf,
            uniform_bind,
            texture_bind_layout,
            sampler,
            vertex_buf,
            capacity: INITIAL_CAPACITY,
        }
    }

    /// Upload a freshly-decoded image to the GPU. The caller stores the
    /// returned `GpuImage` and keeps it alive as long as the image is on
    /// screen.
    pub fn upload(
        &self,
        device: &Device,
        queue: &Queue,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> GpuImage {
        let size = Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&TextureDescriptor {
            label: Some("pyre-image-tex"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rgba8UnormSrgb,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            ImageCopyTexture {
                texture: &texture,
                mip_level: 0,
                origin: Origin3d::ZERO,
                aspect: TextureAspect::All,
            },
            rgba,
            ImageDataLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            size,
        );
        let view = texture.create_view(&TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&BindGroupDescriptor {
            label: Some("pyre-image-tex-bg"),
            layout: &self.texture_bind_layout,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: BindingResource::TextureView(&view),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        GpuImage {
            texture,
            bind_group,
            width,
            height,
        }
    }

    /// Push uniforms + vertex data for this frame's draw list. The pipeline
    /// re-uploads the vertex buffer wholesale each frame (cheap at the
    /// volumes we expect — < a few KB).
    pub fn prepare(
        &mut self,
        device: &Device,
        queue: &Queue,
        screen_w: f32,
        screen_h: f32,
        apply_srgb: bool,
        draws: &[ImageDraw<'_>],
    ) {
        let uniforms = Uniforms {
            screen: [screen_w.max(1.0), screen_h.max(1.0)],
            apply_srgb: if apply_srgb { 1.0 } else { 0.0 },
            _pad: 0.0,
        };
        queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&uniforms));

        let mut verts: Vec<Vertex> = Vec::with_capacity(draws.len() * 6);
        for d in draws {
            let (x0, y0, x1, y1) = (d.x, d.y, d.x + d.w, d.y + d.h);
            verts.push(Vertex {
                pos: [x0, y0],
                uv: [0.0, 0.0],
            });
            verts.push(Vertex {
                pos: [x1, y0],
                uv: [1.0, 0.0],
            });
            verts.push(Vertex {
                pos: [x0, y1],
                uv: [0.0, 1.0],
            });
            verts.push(Vertex {
                pos: [x1, y0],
                uv: [1.0, 0.0],
            });
            verts.push(Vertex {
                pos: [x1, y1],
                uv: [1.0, 1.0],
            });
            verts.push(Vertex {
                pos: [x0, y1],
                uv: [0.0, 1.0],
            });
        }
        let bytes: &[u8] = bytemuck::cast_slice(&verts);
        if bytes.len() as u64 > self.capacity {
            self.capacity = (bytes.len() as u64).next_power_of_two();
            self.vertex_buf = device.create_buffer(&BufferDescriptor {
                label: Some("pyre-image-vbo"),
                size: self.capacity,
                usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        if !bytes.is_empty() {
            queue.write_buffer(&self.vertex_buf, 0, bytes);
        }
    }

    /// Issue one draw call per image (each binds its own texture). Vertex
    /// data is laid out 6-verts-per-image in the order `draws` was passed
    /// to `prepare`.
    pub fn render(&self, pass: &mut RenderPass<'_>, draws: &[ImageDraw<'_>]) {
        if draws.is_empty() {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.uniform_bind, &[]);
        pass.set_vertex_buffer(0, self.vertex_buf.slice(..));
        for (i, d) in draws.iter().enumerate() {
            pass.set_bind_group(1, &d.gpu.bind_group, &[]);
            let v = (i * 6) as u32;
            pass.draw(v..v + 6, 0..1);
        }
    }
}
