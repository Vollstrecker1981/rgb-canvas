//! Zeichnet die Geometrie mit der Grafikkarte in eine Textur, die Slint anzeigt.

use crate::view::{Camera, Geometry, Light, Vertex, MAX_LIGHTS};
use slint::wgpu_30::wgpu;

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const SAMPLES: u32 = 4;
const BACKGROUND: f64 = 0.063;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Globals {
    view_projection: [[f32; 4]; 4],
    count: [u32; 4],
    lights: [Light; MAX_LIGHTS],
}

struct Targets {
    size: (u32, u32),
    color: wgpu::TextureView,
    depth: wgpu::TextureView,
}

pub struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    solid: wgpu::RenderPipeline,
    halo: wgpu::RenderPipeline,
    globals: wgpu::Buffer,
    bind: wgpu::BindGroup,
    vertices: wgpu::Buffer,
    targets: Option<Targets>,
}

fn vertex_buffer(device: &wgpu::Device, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Dreiecke"),
        size,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

impl Renderer {
    pub fn new(device: wgpu::Device, queue: wgpu::Queue) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Raum"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Kamera und Licht"),
            size: std::mem::size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: globals.as_entire_binding(),
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let attributes = wgpu::vertex_attr_array![
            0 => Float32x3, 1 => Float32x3, 2 => Float32x3, 3 => Float32, 4 => Float32x2
        ];
        let pipeline = |fragment: &str, blend: Option<wgpu::BlendState>, write_depth: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: None,
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vertex"),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<Vertex>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &attributes,
                    })],
                },
                primitive: Default::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH,
                    depth_write_enabled: Some(write_depth),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: SAMPLES,
                    ..Default::default()
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fragment),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: FORMAT,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let add = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        let solid = pipeline("surface", None, true);
        let halo = pipeline(
            "halo",
            Some(wgpu::BlendState {
                color: add,
                alpha: add,
            }),
            false,
        );
        let vertices = vertex_buffer(&device, 1 << 20);
        Renderer {
            solid,
            halo,
            globals,
            bind,
            vertices,
            targets: None,
            device,
            queue,
        }
    }

    fn texture(
        &self,
        size: (u32, u32),
        format: wgpu::TextureFormat,
        samples: u32,
        usage: wgpu::TextureUsages,
    ) -> wgpu::Texture {
        self.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: samples,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
    }

    /// Ein Bild in eine neue Textur zeichnen.
    pub fn render(
        &mut self,
        geometry: &Geometry,
        camera: &Camera,
        width: u32,
        height: u32,
    ) -> wgpu::Texture {
        let size = (width.max(1), height.max(1));
        if self.targets.as_ref().map(|t| t.size) != Some(size) {
            let attachment = wgpu::TextureUsages::RENDER_ATTACHMENT;
            let color = self.texture(size, FORMAT, SAMPLES, attachment);
            let depth = self.texture(size, DEPTH, SAMPLES, attachment);
            self.targets = Some(Targets {
                size,
                color: color.create_view(&Default::default()),
                depth: depth.create_view(&Default::default()),
            });
        }
        let image = self.texture(
            size,
            FORMAT,
            1,
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
        );

        let mut globals: Globals = bytemuck::Zeroable::zeroed();
        let aspect = size.0 as f32 / size.1 as f32;
        globals.view_projection = camera.view_projection(aspect).to_cols_array_2d();
        globals.count[0] = geometry.lights.len() as u32;
        globals.lights[..geometry.lights.len()].copy_from_slice(&geometry.lights);
        self.queue
            .write_buffer(&self.globals, 0, bytemuck::bytes_of(&globals));

        let vertices = [geometry.solid.as_slice(), geometry.halo.as_slice()].concat();
        let bytes: &[u8] = bytemuck::cast_slice(&vertices);
        if bytes.len() as u64 > self.vertices.size() {
            self.vertices = vertex_buffer(&self.device, (bytes.len() as u64).next_power_of_two());
        }
        self.queue.write_buffer(&self.vertices, 0, bytes);

        let targets = self.targets.as_ref().expect("gerade angelegt");
        let resolve = image.create_view(&Default::default());
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &targets.color,
                    depth_slice: None,
                    resolve_target: Some(&resolve),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: BACKGROUND,
                            g: BACKGROUND,
                            b: BACKGROUND,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Discard,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &targets.depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &self.bind, &[]);
            pass.set_vertex_buffer(0, self.vertices.slice(..));
            let split = geometry.solid.len() as u32;
            pass.set_pipeline(&self.solid);
            pass.draw(0..split, 0..1);
            pass.set_pipeline(&self.halo);
            pass.draw(split..vertices.len() as u32, 0..1);
        }
        self.queue.submit([encoder.finish()]);
        image
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::{build, Camera};
    use rgb_canvas::backend::{Backend, FakeBackend};
    use rgb_canvas::engine::Scene;

    /// Zeichnet wirklich, sofern es eine Grafikschnittstelle gibt (auch in Software).
    #[test]
    fn renders_a_frame_if_an_adapter_exists() {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
            eprintln!("kein Grafikadapter, Test übersprungen");
            return;
        };
        let (device, queue) =
            pollster::block_on(adapter.request_device(&Default::default())).expect("Gerät");
        let errors = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mut renderer = Renderer::new(device.clone(), queue);
        let scene = Scene::new(FakeBackend.devices());
        let camera = Camera::framing(0, &Default::default());
        let geometry = build(&scene, &camera, Some(crate::editor::Selection::Device(0)));
        let image = renderer.render(&geometry, &camera, 640, 360);
        assert_eq!((image.width(), image.height()), (640, 360));
        let error = pollster::block_on(errors.pop());
        assert!(error.is_none(), "{error:?}");
    }
}
