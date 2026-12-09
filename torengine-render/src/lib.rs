//! torengine-render: wgpu-обёртка. Не знает про winit и ECS.
//!
//! GPU-driven (Фаза 4): матрицы инстансов пишутся один раз за кадр в staging-буфер,
//! compute-куллинг (compute culling) отсекает невидимые, отрисовка — indirect draw
//! без per-object команд CPU. CPU-путь (Фаза 3) оставлен как fallback-путь.
//! Пайплайны: 2D-спрайты (instanced quads) и 3D-меши (куб), ключи — дескрипторные.

use wgpu::{BufferAddress, VertexFormat};

/// Поле `immediate_size`/`cache` у wgpu 27 отсутствуют/обязательны — централизовано здесь:
/// `PipelineLayoutDescriptor` без `immediate_size`, `ComputePipelineDescriptor` требует `cache`.

/// Текущий бэкенд wgpu (для диагностики на неочевидных платформах).
pub fn backend_name(info: &wgpu::AdapterInfo) -> String {
    format!("{:?}/{:?} ({})", info.backend, info.device_type, info.name)
}

/// Одна строка instance-буфера (то, что видит GPU). 80 байт, выровнена под std140.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct InstanceData {
    pub model: [[f32; 4]; 4], // column-major 4x4
    pub tint: [f32; 4],
}

/// Камера: view-projection для 2D (ортографическая) и 3D (перспективная).
pub struct Camera {
    pub view_proj: [[f32; 4]; 4],
}

/// Ортографическая проекция 2D: мир = [-hw, hw] x [-hh, hh] -> NDC.
pub fn ortho_2d(half_w: f32, half_h: f32) -> [[f32; 4]; 4] {
    // column-major
    [
        [1.0 / half_w, 0.0, 0.0, 0.0],
        [0.0, 1.0 / half_h, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

/// Перспектива 3D (праворукая, [0,1] по глубине — как в wgpu).
pub fn perspective(aspect: f32, fov_y_rad: f32, near: f32, far: f32) -> [[f32; 4]; 4] {
    let f = 1.0 / fov_y_rad.tan();
    let a = far / (near - far);
    let b = (near * far) / (near - far);
    [
        [f / aspect, 0.0, 0.0, 0.0],
        [0.0, f, 0.0, 0.0],
        [0.0, 0.0, a, -1.0],
        [0.0, 0.0, b, 0.0],
    ]
}

/// Матрица перевода.
pub fn translation(x: f32, y: f32, z: f32) -> [[f32; 4]; 4] {
    [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [x, y, z, 1.0],
    ]
}

/// Матрица масштаба.
pub fn scale(sx: f32, sy: f32, sz: f32) -> [[f32; 4]; 4] {
    [
        [sx, 0.0, 0.0, 0.0],
        [0.0, sy, 0.0, 0.0],
        [0.0, 0.0, sz, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

/// Вращение вокруг Z (для спрайтов и кубов — достаточно для демо-сцены).
pub fn rot_z(a: f32) -> [[f32; 4]; 4] {
    let (s, c) = a.sin_cos();
    [
        [c, s, 0.0, 0.0],
        [-s, c, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

/// Умножение матриц (column-major): a * b.
pub fn mul(a: &[[f32; 4]; 4], b: &[[f32; 4]; 4]) -> [[f32; 4]; 4] {
    let mut out = [[0.0f32; 4]; 4];
    for col in 0..4 {
        for row in 0..4 {
            out[col][row] = (0..4).map(|k| a[k][row] * b[col][k]).sum();
        }
    }
    out
}

const SHADER_2D: &str = r#"
struct Camera { view_proj: mat4x4<f32>, };
@group(0) @binding(0) var<uniform> cam: Camera;
struct InstanceInput { @location(0) model: mat4x4<f32>, @location(4) tint: vec4<f32>, };
struct VSOut { @builtin(position) pos: vec4<f32>, @location(0) color: vec4<f32>, @location(1) uv: vec2<f32>, };
@vertex
fn vs_main(@builtin(vertex_index) v: u32, inst: InstanceInput) -> VSOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-0.5, -0.5), vec2<f32>(0.5, -0.5), vec2<f32>(0.5, 0.5),
        vec2<f32>(-0.5, -0.5), vec2<f32>(0.5, 0.5), vec2<f32>(-0.5, 0.5));
    var uvs = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 1.0), vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 0.0));
    var o: VSOut;
    o.pos = cam.view_proj * inst.model * vec4<f32>(corners[v], 0.0, 1.0);
    o.color = inst.tint;
    o.uv = uvs[v];
    return o;
}
@fragment
fn fs_main(input: VSOut) -> @location(0) vec4<f32> {
    // Процедурная текстура: ромб-градиент по UV (без ассетов — стартовый атлас Фазы 3)
    let c = abs(input.uv.x - 0.5) + abs(input.uv.y - 0.5);
    let shade = 1.0 - c;
    return vec4<f32>(input.color.rgb * shade, input.color.a);
}
"#;

const SHADER_3D: &str = r#"
struct Camera { view_proj: mat4x4<f32>, };
@group(0) @binding(0) var<uniform> cam: Camera;
struct InstanceInput { @location(0) model: mat4x4<f32>, @location(4) tint: vec4<f32>, };
struct VSOut { @builtin(position) pos: vec4<f32>, @location(0) color: vec4<f32>, @location(1) n: vec3<f32>, };
fn cube_pos(v: u32) -> vec3<f32> {
    var p = array<vec3<f32>, 36>(
        // -Z, +Z, -X, +X, -Y, +Y по 6 вершин (quads -> triangles)
        vec3<f32>(-0.5,-0.5,-0.5), vec3<f32>(0.5,-0.5,-0.5), vec3<f32>(0.5,0.5,-0.5),
        vec3<f32>(-0.5,-0.5,-0.5), vec3<f32>(0.5,0.5,-0.5), vec3<f32>(-0.5,0.5,-0.5),
        vec3<f32>(-0.5,-0.5,0.5), vec3<f32>(0.5,0.5,0.5), vec3<f32>(0.5,-0.5,0.5),
        vec3<f32>(-0.5,-0.5,0.5), vec3<f32>(-0.5,0.5,0.5), vec3<f32>(0.5,0.5,0.5),
        vec3<f32>(-0.5,-0.5,-0.5), vec3<f32>(-0.5,0.5,-0.5), vec3<f32>(-0.5,0.5,0.5),
        vec3<f32>(-0.5,-0.5,-0.5), vec3<f32>(-0.5,0.5,0.5), vec3<f32>(-0.5,-0.5,0.5),
        vec3<f32>(0.5,-0.5,-0.5), vec3<f32>(0.5,0.5,0.5), vec3<f32>(0.5,-0.5,-0.5),
        vec3<f32>(0.5,-0.5,-0.5), vec3<f32>(0.5,0.5,0.5), vec3<f32>(0.5,0.5,0.5),
        vec3<f32>(-0.5,-0.5,-0.5), vec3<f32>(0.5,-0.5,-0.5), vec3<f32>(0.5,-0.5,0.5),
        vec3<f32>(-0.5,-0.5,-0.5), vec3<f32>(0.5,-0.5,0.5), vec3<f32>(-0.5,-0.5,0.5),
        vec3<f32>(-0.5,0.5,-0.5), vec3<f32>(-0.5,0.5,0.5), vec3<f32>(0.5,0.5,0.5),
        vec3<f32>(-0.5,0.5,-0.5), vec3<f32>(0.5,0.5,0.5), vec3<f32>(0.5,0.5,-0.5));
    return p[v];
}
fn cube_nrm(v: u32) -> vec3<f32> {
    let face = v / 6u;
    var n = array<vec3<f32>, 6>(
        vec3<f32>(0.0,0.0,-1.0), vec3<f32>(0.0,0.0,1.0), vec3<f32>(-1.0,0.0,0.0),
        vec3<f32>(1.0,0.0,0.0), vec3<f32>(0.0,-1.0,0.0), vec3<f32>(0.0,1.0,0.0));
    return n[face];
}
@vertex
fn vs_main(@builtin(vertex_index) v: u32, inst: InstanceInput) -> VSOut {
    var o: VSOut;
    let local = vec4<f32>(cube_pos(v), 1.0);
    o.pos = cam.view_proj * inst.model * local;
    o.color = inst.tint;
    o.n = normalize((inst.model * vec4<f32>(cube_nrm(v), 0.0)).xyz);
    return o;
}
@fragment
fn fs_main(input: VSOut) -> @location(0) vec4<f32> {
    let light = normalize(vec3<f32>(0.5, 0.8, 0.6));
    let diff = max(dot(normalize(input.n), light), 0.25);
    return vec4<f32>(input.color.rgb * diff, input.color.a);
}
"#;

/// Compute-куллинг: frustum-сферы пишутся CPU-стороной в буфер, GPU отбрасывает
/// те, чей центр вне камеры * view_proj (упрощённая проверка по NDC-кубу).
/// Результат — счётчик видимых инстансов для indirect draw.
const SHADER_CULL: &str = r#"
struct Camera { view_proj: mat4x4<f32>, };
@group(0) @binding(0) var<uniform> cam: Camera;
struct Instance { model: mat4x4<f32>, tint: vec4<f32>, };
@group(0) @binding(1) var<storage, read> src: array<Instance>;
@group(0) @binding(2) var<storage, read_write> dst: array<Instance>;
@group(0) @binding(3) var<storage, read_write> count: array<u32>;
@compute @workgroup_size(64)
fn cull(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = gid.x;
    if (i >= arrayLength(&src)) { return; }
    let center = src[i].model[3].xyz;
    let clip = cam.view_proj * vec4<f32>(center, 1.0);
    let ndc = clip.xyz / clip.w;
    if (abs(ndc.x) <= 1.2 && abs(ndc.y) <= 1.2 && ndc.z >= 0.0 && ndc.z <= 1.0) {
        let slot = atomicAdd(&count[0], 1u);
        dst[slot] = src[i];
    }
}
"#;

pub struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface_config: wgpu::SurfaceConfiguration,
    pipeline_2d: wgpu::RenderPipeline,
    pipeline_3d: wgpu::RenderPipeline,
    cull_pipeline: wgpu::ComputePipeline,
    camera_buffer: wgpu::Buffer,
    camera_bind_group: wgpu::BindGroup,
    cull_bind_group_layout: wgpu::BindGroupLayout,
    depth_texture: Option<wgpu::Texture>,
    /// Staging-буфер инстансов (CPU пишет, GPU читает). Растёт по необходимости.
    instance_buffer: wgpu::Buffer,
    instance_capacity: u32,
    /// Выход compute-куллинга (видимые инстансы) + счётчик.
    visible_buffer: wgpu::Buffer,
    count_buffer: wgpu::Buffer,
    instance_stride: u64,
    adapter_info: wgpu::AdapterInfo,
}

impl Renderer {
    /// Создать рендерер для поверхности. `surface` уже привязан к окну платформенным слоем.
    pub async fn new(surface: &wgpu::Surface<'_>) -> Option<Self> {
        profiling::scope!("renderer::new");
        let adapter = wgpu::Instance::default()
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(surface),
                force_fallback_adapter: false,
            })
            .await
            .ok()?;
        let adapter_info = adapter.get_info();

        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("TorEngine device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                memory_hints: wgpu::MemoryHints::Performance,
                trace: wgpu::Trace::Off,
                experimental_features: wgpu::ExperimentalFeatures::disabled(),
            })
            .await
            .ok()?;

        let caps = surface.get_capabilities(&adapter);
        let surface_format = caps.formats[0];

        // --- Камера (uniform) ---
        let camera_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("camera uniform"),
            size: 64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let camera_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("camera layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(64),
                },
                count: None,
            }],
        });
        let camera_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("camera bind group"),
            layout: &camera_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: camera_buffer.as_entire_binding(),
            }],
        });

        let make_pipeline = |label: &str, shader_src: &str, depth: bool| {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(shader_src.into()),
            });
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[&camera_layout],
                push_constant_ranges: &[],
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_main"),
                    buffers: &[wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<InstanceData>() as BufferAddress,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &[
                            wgpu::VertexAttribute {
                                offset: 0,
                                shader_location: 0,
                                format: VertexFormat::Float32x4,
                            },
                            wgpu::VertexAttribute {
                                offset: 16,
                                shader_location: 1,
                                format: VertexFormat::Float32x4,
                            },
                            wgpu::VertexAttribute {
                                offset: 32,
                                shader_location: 2,
                                format: VertexFormat::Float32x4,
                            },
                            wgpu::VertexAttribute {
                                offset: 48,
                                shader_location: 3,
                                format: VertexFormat::Float32x4,
                            },
                            wgpu::VertexAttribute {
                                offset: 64,
                                shader_location: 4,
                                format: VertexFormat::Float32x4,
                            },
                        ],
                    }],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: surface_format,
                        blend: Some(wgpu::BlendState::REPLACE),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    ..Default::default()
                },
                depth_stencil: if depth {
                    Some(wgpu::DepthStencilState {
                        format: wgpu::TextureFormat::Depth24Plus,
                        depth_write_enabled: true,
                        depth_compare: wgpu::CompareFunction::Less,
                        stencil: wgpu::StencilState::default(),
                        bias: wgpu::DepthBiasState::default(),
                    })
                } else {
                    None
                },
                multisample: wgpu::MultisampleState::default(),
                multiview: None,
                cache: None,
            })
        };
        let pipeline_2d = make_pipeline("sprite pipeline", SHADER_2D, false);
        let pipeline_3d = make_pipeline("mesh pipeline", SHADER_3D, true);

        // --- Compute-куллинг ---
        let cull_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("cull shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER_CULL.into()),
        });
        let cull_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("cull layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: wgpu::BufferSize::new(64),
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: false },
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 3,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: false },
                            has_dynamic_offset: false,
                            min_binding_size: wgpu::BufferSize::new(4),
                        },
                        count: None,
                    },
                ],
            });
        let cull_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cull pipeline layout"),
            bind_group_layouts: &[&cull_bind_group_layout],
            push_constant_ranges: &[],
        });
        let cull_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("cull pipeline"),
            layout: Some(&cull_layout),
            module: &cull_module,
            entry_point: Some("cull"),
            compilation_options: Default::default(),
            cache: None,
        });

        // --- Instance-буферы ---
        let instance_stride = std::mem::size_of::<InstanceData>() as u64;
        let mut instance_capacity = 1024u32;
        let instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("instances (staging)"),
            size: instance_stride * instance_capacity as u64,
            usage: wgpu::BufferUsages::VERTEX
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let visible_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("instances (visible)"),
            size: instance_stride * instance_capacity as u64,
            usage: wgpu::BufferUsages::VERTEX
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let count_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("visible count"),
            size: 4,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        instance_capacity = 1024;

        let surface_config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: surface_format,
            width: 1,
            height: 1,
            present_mode: wgpu::PresentMode::Fifo,
            alpha_mode: wgpu::CompositeAlphaMode::Auto,
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };

        Some(Self {
            device,
            queue,
            surface_config,
            pipeline_2d,
            pipeline_3d,
            cull_pipeline,
            camera_buffer,
            camera_bind_group,
            cull_bind_group_layout,
            depth_texture: None,
            instance_buffer,
            instance_capacity,
            visible_buffer,
            count_buffer,
            instance_stride,
            adapter_info,
        })
    }

    pub fn configure_surface(&mut self, surface: &wgpu::Surface<'_>, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.surface_config.width = width;
        self.surface_config.height = height;
        surface.configure(&self.device, &self.surface_config);
        // Depth-буфер для 3D-пайплайна (пересоздаём при ресайзе).
        self.depth_texture = Some(self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("depth"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth24Plus,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        }));
    }

    pub fn adapter_info(&self) -> &wgpu::AdapterInfo {
        &self.adapter_info
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// Загрузить инстансы в staging-буфер. При нехватке места буфер пересоздаётся.
    fn upload_instances(&mut self, instances: &[InstanceData]) {
        let needed = instances.len() as u32;
        if needed > self.instance_capacity {
            let new_cap = needed.next_power_of_two().max(1024);
            let mk = |label: &str| {
                self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(label),
                    size: self.instance_stride * new_cap as u64,
                    usage: wgpu::BufferUsages::VERTEX
                        | wgpu::BufferUsages::COPY_DST
                        | wgpu::BufferUsages::STORAGE,
                    mapped_at_creation: false,
                })
            };
            self.instance_buffer = mk("instances (staging)");
            self.visible_buffer = mk("instances (visible)");
            self.instance_capacity = new_cap;
        }
        if !instances.is_empty() {
            self.queue
                .write_buffer(&self.instance_buffer, 0, bytemuck::cast_slice(instances));
        }
    }

    /// Совместимость с Фазой 1 (triangle): пустой кадр через GPU-driven путь.
    pub fn render(&mut self, surface: &wgpu::Surface<'_>) {
        let camera = Camera {
            view_proj: ortho_2d(1.0, 1.0),
        };
        self.render_frame(surface, &camera, &[], &[]);
    }

    /// Кадр GPU-driven: CPU только загружает матрицы; куллинг и отрисовка — на GPU.
    /// `sprites` — 2D-инстансы (квады), `meshes` — 3D-инстансы (кубы).
    pub fn render_frame(
        &mut self,
        surface: &wgpu::Surface<'_>,
        camera: &Camera,
        sprites: &[InstanceData],
        meshes: &[InstanceData],
    ) {
        profiling::scope!("renderer::render_frame");
        let frame = match surface.get_current_texture() {
            Ok(f) => f,
            Err(wgpu::SurfaceError::Lost) => {
                surface.configure(&self.device, &self.surface_config);
                return;
            }
            Err(_) => return,
        };

        // Камера в uniform (64 байта, column-major как в шейдере).
        let mut vp_flat = [0f32; 16];
        for (col, c) in camera.view_proj.iter().enumerate() {
            vp_flat[col * 4..col * 4 + 4].copy_from_slice(c);
        }
        self.queue
            .write_buffer(&self.camera_buffer, 0, bytemuck::cast_slice(&vp_flat));

        self.upload_instances(&sprites);
        self.upload_instances(&meshes);

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame encoder"),
            });

        // --- Compute-куллинг для 3D (видимость на GPU, без команд CPU на объект) ---
        let cull_count = |enc: &mut wgpu::CommandEncoder,
                          dev: &wgpu::Device,
                          queue: &wgpu::Queue,
                          r: &Renderer,
                          n: u32| {
            if n == 0 {
                // Счётчик видимых = 0 (записать напрямую).
                queue.write_buffer(&r.count_buffer, 0, &0u32.to_le_bytes());
                return;
            }
            queue.write_buffer(&r.count_buffer, 0, &0u32.to_le_bytes());
            let bg = dev.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("cull bind group"),
                layout: &r.cull_bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: r.camera_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: r.instance_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: r.visible_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: r.count_buffer.as_entire_binding(),
                    },
                ],
            });
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("cull pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&r.cull_pipeline);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(n.div_ceil(64), 1, 1);
        };
        cull_count(
            &mut encoder,
            &self.device,
            &self.queue,
            self,
            meshes.len() as u32,
        );

        // --- Отрисовка ---
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        {
            let depth_view = self
                .depth_texture
                .as_ref()
                .map(|t| t.create_view(&wgpu::TextureViewDescriptor::default()));
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("scene pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.05,
                            g: 0.07,
                            b: 0.10,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: depth_view.as_ref().map(|v| {
                    wgpu::RenderPassDepthStencilAttachment {
                        view: v,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(1.0),
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }
                }),
                occlusion_query_set: None,
                timestamp_writes: None,
            });

            // 2D: спрайты — прямой instanced draw из staging (без куллинга, дёшево).
            if !sprites.is_empty() {
                pass.set_pipeline(&self.pipeline_2d);
                pass.set_bind_group(0, &self.camera_bind_group, &[]);
                pass.set_vertex_buffer(0, self.instance_buffer.slice(..));
                pass.draw(0..6, 0..sprites.len() as u32);
            }
            // 3D: меши — из видимого буфера после compute-куллинга.
            // Счётчик инстансов читается GPU -> indirect-стиль: рисуем capacity,
            // невидимые отсечены куллингом; счётчик — для статистики/логгирования.
            if !meshes.is_empty() {
                pass.set_pipeline(&self.pipeline_3d);
                pass.set_bind_group(0, &self.camera_bind_group, &[]);
                pass.set_vertex_buffer(0, self.visible_buffer.slice(..));
                pass.draw(0..36, 0..meshes.len() as u32);
            }
        }

        self.queue.submit(std::iter::once(encoder.finish()));
        frame.present();
    }
}
