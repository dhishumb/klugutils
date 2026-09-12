// Tiny wgpu pipeline that draws solid-color rectangles in pixel space.
// Used for cell backgrounds and the cursor block.

use wgpu::util::DeviceExt;
use wgpu::*;

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct Vertex {
    pos: [f32; 2],
    color: [f32; 4],
}

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniforms {
    screen: [f32; 2],
    apply_srgb: f32,
    _pad: f32,
}

pub struct QuadPipeline {
    pipeline: RenderPipeline,
    uniform_buf: Buffer,
    uniform_bind: BindGroup,
    vertex_buf: Buffer,
    capacity: u64,
    vert_count: u32,
}

const INITIAL_CAPACITY: u64 = 4096 * std::mem::size_of::<Vertex>() as u64;

impl QuadPipeline {
    pub fn new(device: &Device, format: TextureFormat) -> Self {
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("pyre-quad-shader"),
            source: ShaderSource::Wgsl(include_str!("quad.wgsl").into()),
        });

        let uniform_buf = device.create_buffer(&BufferDescriptor {
            label: Some("pyre-quad-uniforms"),
            size: std::mem::size_of::<Uniforms>() as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let bind_layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("pyre-quad-bgl"),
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
            label: Some("pyre-quad-bg"),
            layout: &bind_layout,
            entries: &[BindGroupEntry {
                binding: 0,
                resource: uniform_buf.as_entire_binding(),
            }],
        });

        let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("pyre-quad-layout"),
            bind_group_layouts: &[&bind_layout],
            push_constant_ranges: &[],
        });

        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("pyre-quad-pipeline"),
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
                            format: VertexFormat::Float32x4,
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
                    // Color: standard alpha blend (src.rgb * src.a + dst.rgb
                    // * (1 - src.a)). Alpha: REPLACE — we want the popup's
                    // final pixel alpha to match the rect's alpha (so a
                    // popup at 0.92 alpha composites with desktop exactly
                    // like the surface clear does), not accumulate with the
                    // already-cleared surface's alpha. Standard ALPHA_BLENDING
                    // gave popup alpha ~0.99, swallowing wallpaper bleed.
                    blend: Some(BlendState {
                        color: BlendComponent {
                            src_factor: BlendFactor::SrcAlpha,
                            dst_factor: BlendFactor::OneMinusSrcAlpha,
                            operation: BlendOperation::Add,
                        },
                        alpha: BlendComponent {
                            src_factor: BlendFactor::One,
                            dst_factor: BlendFactor::Zero,
                            operation: BlendOperation::Add,
                        },
                    }),
                    write_mask: ColorWrites::ALL,
                })],
            }),
            multiview: None,
            cache: None,
        });

        let vertex_buf = device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("pyre-quad-vbo"),
            contents: &vec![0u8; INITIAL_CAPACITY as usize],
            usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
        });

        Self {
            pipeline,
            uniform_buf,
            uniform_bind,
            vertex_buf,
            capacity: INITIAL_CAPACITY,
            vert_count: 0,
        }
    }

    pub fn update(
        &mut self,
        device: &Device,
        queue: &Queue,
        screen_w: f32,
        screen_h: f32,
        rects: &[Rect],
        apply_srgb: bool,
    ) {
        let uniforms = Uniforms {
            screen: [screen_w.max(1.0), screen_h.max(1.0)],
            apply_srgb: if apply_srgb { 1.0 } else { 0.0 },
            _pad: 0.0,
        };
        queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&uniforms));

        let mut verts: Vec<Vertex> = Vec::with_capacity(rects.len() * 6);
        for r in rects {
            let c = [
                r.color[0] as f32 / 255.0,
                r.color[1] as f32 / 255.0,
                r.color[2] as f32 / 255.0,
                r.alpha.clamp(0.0, 1.0),
            ];
            let (x0, y0, x1, y1) = (r.x, r.y, r.x + r.w, r.y + r.h);
            // two triangles
            verts.push(Vertex {
                pos: [x0, y0],
                color: c,
            });
            verts.push(Vertex {
                pos: [x1, y0],
                color: c,
            });
            verts.push(Vertex {
                pos: [x0, y1],
                color: c,
            });
            verts.push(Vertex {
                pos: [x1, y0],
                color: c,
            });
            verts.push(Vertex {
                pos: [x1, y1],
                color: c,
            });
            verts.push(Vertex {
                pos: [x0, y1],
                color: c,
            });
        }

        let bytes: &[u8] = bytemuck::cast_slice(&verts);
        if bytes.len() as u64 > self.capacity {
            // Grow with headroom.
            self.capacity = (bytes.len() as u64).next_power_of_two();
            self.vertex_buf = device.create_buffer(&BufferDescriptor {
                label: Some("pyre-quad-vbo"),
                size: self.capacity,
                usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        if !bytes.is_empty() {
            queue.write_buffer(&self.vertex_buf, 0, bytes);
        }
        self.vert_count = verts.len() as u32;
    }

    pub fn render(&self, pass: &mut RenderPass<'_>) {
        if self.vert_count == 0 {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.uniform_bind, &[]);
        pass.set_vertex_buffer(0, self.vertex_buf.slice(..));
        pass.draw(0..self.vert_count, 0..1);
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub color: [u8; 3],
    /// 0.0 = fully transparent, 1.0 = fully opaque. Defaults to 1.0; popup
    /// scrim/card use `theme.bg_opacity` so overlays show the same
    /// wallpaper bleed as the main canvas instead of feeling like an
    /// opaque pasted-on tile. Existing call sites that don't care about
    /// alpha can use `..Default::default()` to fill it in.
    pub alpha: f32,
}

impl Default for Rect {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
            color: [0, 0, 0],
            alpha: 1.0,
        }
    }
}
