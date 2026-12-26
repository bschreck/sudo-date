// Implements 5:3:1b, 6:2:1a, 6:2:1b, 6:2:1c, 6:2:1d, 6:2:1e, 12:3:1b

use crate::animation::AvatarAnimState;
use crate::camera::CameraRig;
use crate::mesh::{AvatarMeshData, MAX_JOINTS, MeshVertex};
use crate::splat::GaussianCloud;
use anyhow::{Context, Result, anyhow};
use bytemuck::{Pod, Zeroable};
use dma_domain::{AvatarGesture, CameraMode};
use dma_proto::ShLightProbe;
use glam::{Mat4, Vec3};
use wgpu::util::DeviceExt;

const SHADER_MESH: &str = include_str!("shaders/mesh.wgsl");
const SHADER_SPLAT_RENDER: &str = include_str!("shaders/splat_render.wgsl");
const SHADER_SPLAT_CULL_SORT: &str = include_str!("shaders/splat_cull_sort.wgsl");
const SHADER_COMPOSITE: &str = include_str!("shaders/composite.wgsl");

#[derive(Debug, Clone)]
pub struct RenderSceneAvatar {
    pub position: [f32; 3],
    pub yaw_rad: f32,
    pub gesture: Option<AvatarGesture>,
    pub is_speaking: bool,
    pub viseme_amplitude: f32,
    pub tint_rgb: [f32; 3],
    pub mesh_override: Option<AvatarMeshData>,
}

impl Default for RenderSceneAvatar {
    fn default() -> Self {
        Self {
            position: [0.0, 0.0, 0.0],
            yaw_rad: 0.0,
            gesture: None,
            is_speaking: false,
            viseme_amplitude: 0.0,
            tint_rgb: [1.0, 1.0, 1.0],
            mesh_override: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RenderSceneProp {
    pub id: String,
    pub label: String,
    pub position: [f32; 3],
    pub yaw_rad: f32,
    pub scale: f32,
    pub tint_rgb: [f32; 3],
    pub active: bool,
    pub mesh_override: Option<AvatarMeshData>,
}

impl Default for RenderSceneProp {
    fn default() -> Self {
        Self {
            id: String::new(),
            label: String::new(),
            position: [0.0, 0.0, 0.0],
            yaw_rad: 0.0,
            scale: 1.0,
            tint_rgb: [0.95, 0.85, 0.72],
            active: false,
            mesh_override: None,
        }
    }
}

impl RenderSceneProp {
    /// Curated interactive 3D setting props positioned harmoniously for built-in venues.
    #[must_use]
    pub fn venue_props(slug: &str) -> Vec<Self> {
        match slug {
            "bioluminescent-conservatory" => vec![
                Self {
                    id: "glowing_orchid".to_string(),
                    label: "Glowing Orchid".to_string(),
                    position: [-1.85, 0.0, -1.55],
                    yaw_rad: 0.35,
                    scale: 0.92,
                    tint_rgb: [0.28, 0.95, 0.82],
                    active: true,
                    mesh_override: None,
                },
                Self {
                    id: "fern_path".to_string(),
                    label: "Fern Path".to_string(),
                    position: [1.95, 0.0, -1.55],
                    yaw_rad: -0.35,
                    scale: 0.85,
                    tint_rgb: [0.72, 0.42, 0.96],
                    active: false,
                    mesh_override: None,
                },
            ],
            "midnight-vinyl-jazz-lounge" | "moonlit-jazz-lounge" => vec![Self {
                id: "vinyl_turntable".to_string(),
                label: "Vinyl Turntable".to_string(),
                position: [-2.15, 0.0, -1.75],
                yaw_rad: 0.45,
                scale: 0.95,
                tint_rgb: [0.92, 0.62, 0.34],
                active: true,
                mesh_override: None,
            }],
            "starlit-pier-observatory" | "sunset-observatory" => vec![Self {
                id: "telescope".to_string(),
                label: "Stargazing Deck".to_string(),
                position: [1.85, 0.0, -1.75],
                yaw_rad: -0.4,
                scale: 0.95,
                tint_rgb: [0.76, 0.82, 0.98],
                active: true,
                mesh_override: None,
            }],
            "neon-ramen-alley" => vec![Self {
                id: "ramen_counter".to_string(),
                label: "Yatai Counter".to_string(),
                position: [-2.05, 0.0, -1.85],
                yaw_rad: 0.3,
                scale: 0.90,
                tint_rgb: [0.96, 0.42, 0.62],
                active: true,
                mesh_override: None,
            }],
            "sculpture-garden-courtyard" => vec![Self {
                id: "shared_easel".to_string(),
                label: "Shared Easel".to_string(),
                position: [-1.95, 0.0, -1.45],
                yaw_rad: 0.45,
                scale: 0.95,
                tint_rgb: [0.88, 0.84, 0.76],
                active: true,
                mesh_override: None,
            }],
            "lantern-tea-house" => vec![Self {
                id: "tea_table".to_string(),
                label: "Tea Ceremony".to_string(),
                position: [-1.95, 0.0, -1.55],
                yaw_rad: 0.4,
                scale: 0.90,
                tint_rgb: [0.94, 0.64, 0.36],
                active: true,
                mesh_override: None,
            }],
            _ => vec![Self {
                id: "espresso_bar".to_string(),
                label: "Aperitivo & Espresso".to_string(),
                position: [-2.25, 0.0, -1.85],
                yaw_rad: 0.45,
                scale: 0.88,
                tint_rgb: [0.92, 0.68, 0.44],
                active: false,
                mesh_override: None,
            }],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CullUniformsGpu {
    view: [f32; 16],
    camera_pos: [f32; 4],
    params: [u32; 4],
    sort_step: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct RawSplatGpu {
    pos_opacity: [f32; 4],
    scale_pad: [f32; 4],
    rot: [f32; 4],
    sh_dc_pad: [f32; 4],
    sh_rest: [[f32; 4]; 15],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SceneUniformsGpu {
    view_proj: [f32; 16],
    inv_view_proj: [f32; 16],
    camera_pos: [f32; 4],
    ambient_rgb: [f32; 4],
    key_dir: [f32; 4],
    key_rgb: [f32; 4],
    fill_rgb: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct AvatarUniformsGpu {
    model: [f32; 16],
    tint_and_morph: [f32; 4],
    joints: [[f32; 16]; MAX_JOINTS],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SplatUniformsGpu {
    view: [f32; 16],
    proj: [f32; 16],
    viewport: [f32; 4],
    params: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct SplatInstanceGpu {
    pub pos: [f32; 3],
    pub _pad0: f32,
    pub scale: [f32; 3],
    pub _pad1: f32,
    pub rot: [f32; 4],
    pub color_opacity: [f32; 4],
}

impl SplatInstanceGpu {
    const BUFFER_LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &[
            wgpu::VertexAttribute {
                offset: 0,
                shader_location: 0,
                format: wgpu::VertexFormat::Float32x3,
            },
            wgpu::VertexAttribute {
                offset: 16,
                shader_location: 1,
                format: wgpu::VertexFormat::Float32x3,
            },
            wgpu::VertexAttribute {
                offset: 32,
                shader_location: 2,
                format: wgpu::VertexFormat::Float32x4,
            },
            wgpu::VertexAttribute {
                offset: 48,
                shader_location: 3,
                format: wgpu::VertexFormat::Float32x4,
            },
        ],
    };
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CompositeUniformsGpu {
    is_srgb_target: u32,
    exposure: f32,
    _pad0: u32,
    _pad1: u32,
}

struct GpuMesh {
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    index_count: u32,
    signature: MeshSignature,
}

#[derive(PartialEq)]
struct MeshSignature {
    vertex_len: usize,
    index_len: usize,
    aabb_min: [f32; 3],
    aabb_max: [f32; 3],
}

impl GpuMesh {
    fn from_data(device: &wgpu::Device, data: &AvatarMeshData, label: &str) -> Self {
        let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(&format!("{label}_vb")),
            contents: bytemuck::cast_slice(&data.vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(&format!("{label}_ib")),
            contents: bytemuck::cast_slice(&data.indices),
            usage: wgpu::BufferUsages::INDEX,
        });
        Self {
            vertex_buffer,
            index_buffer,
            index_count: data.indices.len() as u32,
            signature: MeshSignature {
                vertex_len: data.vertices.len(),
                index_len: data.indices.len(),
                aabb_min: data.aabb_min,
                aabb_max: data.aabb_max,
            },
        }
    }
}

struct RenderTargets {
    _hdr_texture: wgpu::Texture,
    hdr_view: wgpu::TextureView,
    _occlusion_depth_texture: wgpu::Texture,
    occlusion_depth_view: wgpu::TextureView,
    _mesh_depth_texture: wgpu::Texture,
    mesh_depth_view: wgpu::TextureView,
    offscreen_texture: wgpu::Texture,
    offscreen_view: wgpu::TextureView,
    readback_buffer: wgpu::Buffer,
    padded_bytes_per_row: u32,
}

struct ComputeSplatResources {
    cull_bgl: wgpu::BindGroupLayout,
    cull_bind_group: Option<wgpu::BindGroup>,
    cull_uniform_buffer: wgpu::Buffer,
    cull_uniform_capacity_slots: usize,
    uniform_stride: usize,
    raw_splats_buffer: wgpu::Buffer,
    raw_splats_capacity: usize,
    sort_entries_buffer: wgpu::Buffer,
    sort_entries_capacity: usize,
    evaluated_splats_buffer: wgpu::Buffer,
    evaluated_splats_capacity: usize,
    cull_uniform_bytes_scratch: Vec<u8>,
    raw_splats_scratch: Vec<RawSplatGpu>,
}

pub struct HybridRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    backend: wgpu::Backend,
    supports_compute: bool,
    hdr_format: wgpu::TextureFormat,
    offscreen_format: wgpu::TextureFormat,

    surface: Option<wgpu::Surface<'static>>,
    surface_config: Option<wgpu::SurfaceConfiguration>,

    width: u32,
    height: u32,
    targets: RenderTargets,

    // Mesh & Sky Pass 1
    scene_uniform_buffer: wgpu::Buffer,
    scene_bind_group: wgpu::BindGroup,
    avatar_bgl: wgpu::BindGroupLayout,
    avatar_uniform_buffers: [wgpu::Buffer; 2],
    avatar_bind_groups: [wgpu::BindGroup; 2],
    sky_pipeline: wgpu::RenderPipeline,
    mesh_pipeline: wgpu::RenderPipeline,
    mesh_depth_only_pipeline: wgpu::RenderPipeline,
    shadow_pipeline: wgpu::RenderPipeline,
    fallback_mesh_data: AvatarMeshData,
    fallback_mesh_gpu: GpuMesh,
    override_meshes_gpu: [Option<GpuMesh>; 2],
    prop_fallback_mesh_data: AvatarMeshData,
    prop_fallback_mesh_gpu: GpuMesh,
    prop_override_meshes_gpu: Vec<Option<GpuMesh>>,
    prop_uniform_pool: Vec<(wgpu::Buffer, wgpu::BindGroup)>,

    // Splat Pass 2
    splat_uniform_buffer: wgpu::Buffer,
    splat_bind_group: wgpu::BindGroup,
    splat_depth_prepass_pipeline: wgpu::RenderPipeline,
    splat_blend_pipeline: wgpu::RenderPipeline,
    splat_instance_buffer: wgpu::Buffer,
    splat_instance_capacity: usize,
    sorted_instances_scratch: Vec<SplatInstanceGpu>,
    bucket_counts: Vec<u32>,
    bucket_offsets: Vec<u32>,
    visible_indices: Vec<(usize, u16, f32)>,
    compute_cull_pipeline: Option<wgpu::ComputePipeline>,
    compute_sort_pipeline: Option<wgpu::ComputePipeline>,
    compute_scatter_pipeline: Option<wgpu::ComputePipeline>,
    compute_resources: Option<ComputeSplatResources>,

    // Composite Pass 3
    composite_uniform_buffer_surface: wgpu::Buffer,
    composite_uniform_buffer_offscreen: wgpu::Buffer,
    composite_bind_group_layout: wgpu::BindGroupLayout,
    composite_bind_group_surface: wgpu::BindGroup,
    composite_bind_group_offscreen: wgpu::BindGroup,
    composite_pipeline_surface: Option<wgpu::RenderPipeline>,
    composite_pipeline_offscreen: wgpu::RenderPipeline,

    // Scene state
    splat_cloud: GaussianCloud,
    scene_props: Vec<RenderSceneProp>,
    light_probe: ShLightProbe,
    camera_rig: CameraRig,
    anim_states: [AvatarAnimState; 2],
    prev_avatar_positions: [Option<[f32; 3]>; 2],
}

impl HybridRenderer {
    pub fn new_headless(width: u32, height: u32) -> Result<Self> {
        pollster::block_on(Self::new_headless_async(width, height))
    }

    pub async fn new_headless_async(width: u32, height: u32) -> Result<Self> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::all(),
            ..Default::default()
        });
        let adapter = match instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: None,
                force_fallback_adapter: false,
            })
            .await
        {
            Some(a) => a,
            None => instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::LowPower,
                    compatible_surface: None,
                    force_fallback_adapter: true,
                })
                .await
                .context("no suitable wgpu adapter found for headless rendering")?,
        };

        Self::from_adapter_and_surface(adapter, None, width, height).await
    }

    pub fn new_with_surface(
        instance: &wgpu::Instance,
        surface: wgpu::Surface<'static>,
        width: u32,
        height: u32,
    ) -> Result<Self> {
        pollster::block_on(Self::new_with_surface_async(instance, surface, width, height))
    }

    pub async fn new_with_surface_async(
        instance: &wgpu::Instance,
        surface: wgpu::Surface<'static>,
        width: u32,
        height: u32,
    ) -> Result<Self> {
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
            })
            .await
            .context("no suitable wgpu adapter compatible with surface")?;

        Self::from_adapter_and_surface(adapter, Some(surface), width, height).await
    }

    async fn from_adapter_and_surface(
        adapter: wgpu::Adapter,
        surface: Option<wgpu::Surface<'static>>,
        width: u32,
        height: u32,
    ) -> Result<Self> {
        let info = adapter.get_info();
        let limits = adapter.limits();
        let supports_compute = info.backend != wgpu::Backend::Gl
            && limits.max_compute_workgroups_per_dimension > 0
            && limits.max_storage_buffers_per_shader_stage >= 4;

        let hdr_features = adapter.get_texture_format_features(wgpu::TextureFormat::Rgba16Float);
        let hdr_format = if hdr_features
            .allowed_usages
            .contains(wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING)
        {
            wgpu::TextureFormat::Rgba16Float
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        };

        let (device, queue) = adapter
            .request_device(
                &wgpu::DeviceDescriptor {
                    label: Some("dma_render_device"),
                    required_features: wgpu::Features::empty(),
                    required_limits: limits,
                    memory_hints: wgpu::MemoryHints::Performance,
                },
                None,
            )
            .await
            .map_err(|e| anyhow!("wgpu request_device failed: {e}"))?;

        let width = width.max(1);
        let height = height.max(1);
        let offscreen_format = wgpu::TextureFormat::Rgba8UnormSrgb;

        let (surface, surface_config) = if let Some(surf) = surface {
            let caps = surf.get_capabilities(&adapter);
            let format = caps
                .formats
                .iter()
                .copied()
                .find(|f| {
                    matches!(
                        f,
                        wgpu::TextureFormat::Bgra8UnormSrgb | wgpu::TextureFormat::Rgba8UnormSrgb
                    )
                })
                .unwrap_or(caps.formats[0]);
            let present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Fifo) {
                wgpu::PresentMode::Fifo
            } else {
                caps.present_modes[0]
            };
            let config = wgpu::SurfaceConfiguration {
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                format,
                width,
                height,
                present_mode,
                desired_maximum_frame_latency: 2,
                alpha_mode: caps.alpha_modes[0],
                view_formats: vec![],
            };
            surf.configure(&device, &config);
            (Some(surf), Some(config))
        } else {
            (None, None)
        };

        let targets = create_render_targets(&device, width, height, hdr_format, offscreen_format);

        // --- Pass 1: Mesh & Shadow pipelines ---
        let mesh_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mesh_wgsl"),
            source: wgpu::ShaderSource::Wgsl(SHADER_MESH.into()),
        });

        let scene_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("scene_bgl"),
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

        let avatar_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("avatar_bgl"),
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

        let sky_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sky_pipeline_layout"),
            bind_group_layouts: &[&scene_bgl],
            push_constant_ranges: &[],
        });

        let sky_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sky_pipeline"),
            layout: Some(&sky_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &mesh_shader,
                entry_point: Some("vs_sky"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &mesh_shader,
                entry_point: Some("fs_sky"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: hdr_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: false,
                depth_compare: wgpu::CompareFunction::Always,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let mesh_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mesh_pipeline_layout"),
            bind_group_layouts: &[&scene_bgl, &avatar_bgl],
            push_constant_ranges: &[],
        });

        let mesh_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("mesh_pipeline"),
            layout: Some(&mesh_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &mesh_shader,
                entry_point: Some("vs_main"),
                buffers: &[MeshVertex::BUFFER_LAYOUT],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &mesh_shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: hdr_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: Some(wgpu::Face::Back),
                front_face: wgpu::FrontFace::Ccw,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::Less,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let mesh_depth_only_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("mesh_depth_only_pipeline"),
                layout: Some(&mesh_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &mesh_shader,
                    entry_point: Some("vs_main"),
                    buffers: &[MeshVertex::BUFFER_LAYOUT],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: None,
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: Some(wgpu::Face::Back),
                    front_face: wgpu::FrontFace::Ccw,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: true,
                    depth_compare: wgpu::CompareFunction::Less,
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview: None,
                cache: None,
            });

        let shadow_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("shadow_pipeline"),
            layout: Some(&mesh_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &mesh_shader,
                entry_point: Some("vs_shadow"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &mesh_shader,
                entry_point: Some("fs_shadow"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: hdr_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: false,
                depth_compare: wgpu::CompareFunction::LessEqual,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let scene_uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("scene_uniform_buffer"),
            contents: bytemuck::bytes_of(&SceneUniformsGpu::zeroed()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let scene_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("scene_bind_group"),
            layout: &scene_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: scene_uniform_buffer.as_entire_binding(),
            }],
        });

        let avatar_uniform_buffers = [
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("avatar_uniform_0"),
                contents: bytemuck::bytes_of(&AvatarUniformsGpu::zeroed()),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            }),
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("avatar_uniform_1"),
                contents: bytemuck::bytes_of(&AvatarUniformsGpu::zeroed()),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            }),
        ];
        let avatar_bind_groups = [
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("avatar_bg_0"),
                layout: &avatar_bgl,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: avatar_uniform_buffers[0].as_entire_binding(),
                }],
            }),
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("avatar_bg_1"),
                layout: &avatar_bgl,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: avatar_uniform_buffers[1].as_entire_binding(),
                }],
            }),
        ];

        let fallback_mesh_data = AvatarMeshData::procedural_humanoid([1.0, 1.0, 1.0]);
        let fallback_mesh_gpu = GpuMesh::from_data(&device, &fallback_mesh_data, "fallback_avatar");
        let prop_fallback_mesh_data = AvatarMeshData::procedural_prop([1.0, 1.0, 1.0]);
        let prop_fallback_mesh_gpu =
            GpuMesh::from_data(&device, &prop_fallback_mesh_data, "fallback_prop");

        // --- Pass 2: Gaussian Splat pipelines ---
        let splat_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("splat_render_wgsl"),
            source: wgpu::ShaderSource::Wgsl(SHADER_SPLAT_RENDER.into()),
        });

        let splat_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("splat_bgl"),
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

        let splat_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("splat_pipeline_layout"),
            bind_group_layouts: &[&splat_bgl],
            push_constant_ranges: &[],
        });

        let splat_depth_prepass_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("splat_depth_prepass_pipeline"),
                layout: Some(&splat_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &splat_shader,
                    entry_point: Some("vs_main"),
                    buffers: &[SplatInstanceGpu::BUFFER_LAYOUT],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &splat_shader,
                    entry_point: Some("fs_depth_prepass"),
                    targets: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: true,
                    depth_compare: wgpu::CompareFunction::Less,
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview: None,
                cache: None,
            });

        let splat_blend_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("splat_blend_pipeline"),
            layout: Some(&splat_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &splat_shader,
                entry_point: Some("vs_main"),
                buffers: &[SplatInstanceGpu::BUFFER_LAYOUT],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &splat_shader,
                entry_point: Some("fs_blend"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: hdr_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: false,
                depth_compare: wgpu::CompareFunction::LessEqual,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let splat_uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("splat_uniform_buffer"),
            contents: bytemuck::bytes_of(&SplatUniformsGpu::zeroed()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let splat_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("splat_bind_group"),
            layout: &splat_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: splat_uniform_buffer.as_entire_binding(),
            }],
        });

        let initial_splat_cap = 2048usize;
        let splat_instance_usage = if supports_compute {
            wgpu::BufferUsages::VERTEX
                | wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_DST
        } else {
            wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST
        };
        let splat_instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("splat_instance_buffer"),
            size: (initial_splat_cap * std::mem::size_of::<SplatInstanceGpu>()) as u64,
            usage: splat_instance_usage,
            mapped_at_creation: false,
        });

        let (
            compute_cull_pipeline,
            compute_sort_pipeline,
            compute_scatter_pipeline,
            compute_resources,
        ) = if supports_compute {
            let compute_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("splat_cull_sort_wgsl"),
                source: wgpu::ShaderSource::Wgsl(SHADER_SPLAT_CULL_SORT.into()),
            });
            let cull_uniform_min_size =
                std::num::NonZeroU64::new(std::mem::size_of::<CullUniformsGpu>() as u64);
            let cull_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("splat_cull_bgl"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: true,
                            min_binding_size: cull_uniform_min_size,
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
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 4,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: false },
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                ],
            });
            let cull_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("splat_cull_layout"),
                bind_group_layouts: &[&cull_bgl],
                push_constant_ranges: &[],
            });
            let p_prep = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("cs_prepare"),
                layout: Some(&cull_layout),
                module: &compute_shader,
                entry_point: Some("cs_prepare"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: None,
            });
            let p_sort = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("cs_bitonic_step"),
                layout: Some(&cull_layout),
                module: &compute_shader,
                entry_point: Some("cs_bitonic_step"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: None,
            });
            let p_scatter = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("cs_scatter"),
                layout: Some(&cull_layout),
                module: &compute_shader,
                entry_point: Some("cs_scatter"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: None,
            });

            let min_align = device
                .limits()
                .min_uniform_buffer_offset_alignment
                .max(16) as usize;
            let uniform_stride =
                std::mem::size_of::<CullUniformsGpu>().div_ceil(min_align) * min_align;
            let initial_slots = 128usize;
            let cull_uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("splat_cull_uniform_buffer"),
                size: (initial_slots * uniform_stride) as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let raw_splats_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("raw_splats_buffer"),
                size: (initial_splat_cap * std::mem::size_of::<RawSplatGpu>()) as u64,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let sort_entries_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("sort_entries_buffer"),
                size: (initial_splat_cap * std::mem::size_of::<[u32; 2]>()) as u64,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            });
            let evaluated_splats_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("evaluated_splats_buffer"),
                size: (initial_splat_cap * std::mem::size_of::<SplatInstanceGpu>()) as u64,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            });
            let cull_bind_group = make_cull_bind_group(
                &device,
                &cull_bgl,
                &cull_uniform_buffer,
                &raw_splats_buffer,
                &sort_entries_buffer,
                &evaluated_splats_buffer,
                &splat_instance_buffer,
            );

            (
                Some(p_prep),
                Some(p_sort),
                Some(p_scatter),
                Some(ComputeSplatResources {
                    cull_bgl,
                    cull_bind_group: Some(cull_bind_group),
                    cull_uniform_buffer,
                    cull_uniform_capacity_slots: initial_slots,
                    uniform_stride,
                    raw_splats_buffer,
                    raw_splats_capacity: initial_splat_cap,
                    sort_entries_buffer,
                    sort_entries_capacity: initial_splat_cap,
                    evaluated_splats_buffer,
                    evaluated_splats_capacity: initial_splat_cap,
                    cull_uniform_bytes_scratch: Vec::new(),
                    raw_splats_scratch: Vec::new(),
                }),
            )
        } else {
            (None, None, None, None)
        };

        // --- Pass 3: Composite ACES Tone Mapping ---
        let composite_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("composite_wgsl"),
            source: wgpu::ShaderSource::Wgsl(SHADER_COMPOSITE.into()),
        });

        let composite_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("composite_bgl"),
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
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                ],
            });

        let composite_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("composite_pipeline_layout"),
                bind_group_layouts: &[&composite_bind_group_layout],
                push_constant_ranges: &[],
            });

        let make_composite_pipeline = |target_format: wgpu::TextureFormat| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("composite_pipeline"),
                layout: Some(&composite_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &composite_shader,
                    entry_point: Some("vs_main"),
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &composite_shader,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: target_format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview: None,
                cache: None,
            })
        };

        let composite_pipeline_offscreen = make_composite_pipeline(offscreen_format);
        let composite_pipeline_surface = surface_config
            .as_ref()
            .map(|cfg| make_composite_pipeline(cfg.format));

        let surf_is_srgb = surface_config
            .as_ref()
            .map(|cfg| cfg.format.is_srgb())
            .unwrap_or(true);
        let composite_uniform_buffer_surface =
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("comp_uniform_surface"),
                contents: bytemuck::bytes_of(&CompositeUniformsGpu {
                    is_srgb_target: u32::from(surf_is_srgb),
                    exposure: 1.0,
                    _pad0: 0,
                    _pad1: 0,
                }),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
        let composite_uniform_buffer_offscreen =
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("comp_uniform_offscreen"),
                contents: bytemuck::bytes_of(&CompositeUniformsGpu {
                    is_srgb_target: 1,
                    exposure: 1.0,
                    _pad0: 0,
                    _pad1: 0,
                }),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });

        let composite_bind_group_surface = make_composite_bind_group(
            &device,
            &composite_bind_group_layout,
            &targets.hdr_view,
            &composite_uniform_buffer_surface,
        );
        let composite_bind_group_offscreen = make_composite_bind_group(
            &device,
            &composite_bind_group_layout,
            &targets.hdr_view,
            &composite_uniform_buffer_offscreen,
        );

        let default_cloud = GaussianCloud::synthetic_venue_fixture("sunset-rooftop-bistro");
        let mut camera_rig = CameraRig::default();
        camera_rig.set_bounds(default_cloud.aabb_min, default_cloud.aabb_max);

        let mut renderer = Self {
            device,
            queue,
            backend: info.backend,
            supports_compute,
            hdr_format,
            offscreen_format,
            surface,
            surface_config,
            width,
            height,
            targets,
            scene_uniform_buffer,
            scene_bind_group,
            avatar_bgl,
            avatar_uniform_buffers,
            avatar_bind_groups,
            sky_pipeline,
            mesh_pipeline,
            mesh_depth_only_pipeline,
            shadow_pipeline,
            fallback_mesh_data,
            fallback_mesh_gpu,
            override_meshes_gpu: [None, None],
            prop_fallback_mesh_data,
            prop_fallback_mesh_gpu,
            prop_override_meshes_gpu: Vec::new(),
            prop_uniform_pool: Vec::new(),
            splat_uniform_buffer,
            splat_bind_group,
            splat_depth_prepass_pipeline,
            splat_blend_pipeline,
            splat_instance_buffer,
            splat_instance_capacity: initial_splat_cap,
            sorted_instances_scratch: Vec::new(),
            bucket_counts: vec![0u32; 65_536],
            bucket_offsets: vec![0u32; 65_536],
            visible_indices: Vec::new(),
            compute_cull_pipeline,
            compute_sort_pipeline,
            compute_scatter_pipeline,
            compute_resources,
            composite_uniform_buffer_surface,
            composite_uniform_buffer_offscreen,
            composite_bind_group_layout,
            composite_bind_group_surface,
            composite_bind_group_offscreen,
            composite_pipeline_surface,
            composite_pipeline_offscreen,
            splat_cloud: default_cloud,
            scene_props: Vec::new(),
            light_probe: ShLightProbe::default(),
            camera_rig,
            anim_states: [AvatarAnimState::default(), AvatarAnimState::default()],
            prev_avatar_positions: [None, None],
        };
        if renderer.supports_compute {
            renderer.sync_compute_splat_buffers();
        }
        Ok(renderer)
    }

    pub fn set_splat_cloud(&mut self, cloud: GaussianCloud) {
        self.camera_rig.set_bounds(cloud.aabb_min, cloud.aabb_max);
        self.splat_cloud = cloud;
        if self.supports_compute {
            self.sync_compute_splat_buffers();
        }
    }

    pub fn set_scene_props(&mut self, props: Vec<RenderSceneProp>) {
        self.scene_props = props;
        self.prop_override_meshes_gpu.resize_with(self.scene_props.len(), || None);
        self.prop_override_meshes_gpu.truncate(self.scene_props.len());

        for (idx, prop) in self.scene_props.iter().enumerate() {
            if let Some(ref mesh) = prop.mesh_override {
                let sig = MeshSignature {
                    vertex_len: mesh.vertices.len(),
                    index_len: mesh.indices.len(),
                    aabb_min: mesh.aabb_min,
                    aabb_max: mesh.aabb_max,
                };
                let needs_upload = match &self.prop_override_meshes_gpu[idx] {
                    Some(cached) => cached.signature != sig,
                    None => true,
                };
                if needs_upload {
                    self.prop_override_meshes_gpu[idx] = Some(GpuMesh::from_data(
                        &self.device,
                        mesh,
                        &format!("prop_override_{idx}"),
                    ));
                }
            } else {
                self.prop_override_meshes_gpu[idx] = None;
            }
        }

        while self.prop_uniform_pool.len() < self.scene_props.len() {
            let idx = self.prop_uniform_pool.len();
            let buf = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(&format!("prop_uniform_{idx}")),
                contents: bytemuck::bytes_of(&AvatarUniformsGpu::zeroed()),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
            let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(&format!("prop_bg_{idx}")),
                layout: &self.avatar_bgl,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buf.as_entire_binding(),
                }],
            });
            self.prop_uniform_pool.push((buf, bg));
        }
    }

    #[must_use]
    pub fn project_prop_anchors(&self) -> Vec<(String, String, [f32; 2])> {
        let mut out = Vec::new();
        for prop in &self.scene_props {
            let top_local_y = prop
                .mesh_override
                .as_ref()
                .map(|m| m.aabb_max[1])
                .unwrap_or(self.prop_fallback_mesh_data.aabb_max[1]);
            let scale = if prop.scale.is_finite() && prop.scale > 0.0 {
                prop.scale
            } else {
                1.0
            };
            let anchor_world = [
                prop.position[0],
                prop.position[1] + top_local_y * scale + 0.20,
                prop.position[2],
            ];
            if let Some(uv) = self.project_anchor_to_screen(anchor_world) {
                if (0.0..=1.0).contains(&uv[0]) && (0.0..=1.0).contains(&uv[1]) {
                    out.push((prop.id.clone(), prop.label.clone(), uv));
                }
            }
        }
        out
    }

    pub fn set_light_probe(&mut self, probe: ShLightProbe) {
        self.light_probe = probe;
    }

    pub fn set_camera_mode(&mut self, mode: CameraMode) {
        self.camera_rig.set_mode(mode);
    }

    pub fn camera_rig_mut(&mut self) -> &mut CameraRig {
        &mut self.camera_rig
    }

    #[must_use]
    pub fn camera_rig(&self) -> &CameraRig {
        &self.camera_rig
    }

    #[must_use]
    pub fn supports_compute(&self) -> bool {
        self.supports_compute
    }

    #[must_use]
    pub fn backend_info(&self) -> wgpu::Backend {
        self.backend
    }

    pub fn configure_surface(&mut self, width: u32, height: u32) {
        self.resize(width, height);
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        if w == self.width && h == self.height {
            return;
        }
        self.width = w;
        self.height = h;
        if let (Some(surface), Some(config)) = (&self.surface, &mut self.surface_config) {
            config.width = w;
            config.height = h;
            surface.configure(&self.device, config);
        }
        self.targets = create_render_targets(
            &self.device,
            w,
            h,
            self.hdr_format,
            self.offscreen_format,
        );
        self.composite_bind_group_surface = make_composite_bind_group(
            &self.device,
            &self.composite_bind_group_layout,
            &self.targets.hdr_view,
            &self.composite_uniform_buffer_surface,
        );
        self.composite_bind_group_offscreen = make_composite_bind_group(
            &self.device,
            &self.composite_bind_group_layout,
            &self.targets.hdr_view,
            &self.composite_uniform_buffer_offscreen,
        );
    }

    #[must_use]
    pub fn project_anchor_to_screen(&self, world_pos: [f32; 3]) -> Option<[f32; 2]> {
        let aspect = self.width as f32 / self.height.max(1) as f32;
        self.camera_rig.project_to_screen(world_pos, aspect)
    }

    pub fn render_surface(
        &mut self,
        avatars: &[RenderSceneAvatar; 2],
        dt_secs: f32,
        time_secs: f32,
    ) -> Result<Vec<[f32; 2]>> {
        let Some(surface) = self.surface.take() else {
            return self.render_offscreen_anchors_only(avatars, dt_secs, time_secs);
        };
        let res = self.render_frame_to_surface(&surface, avatars, dt_secs, time_secs);
        self.surface = Some(surface);
        res
    }

    pub fn render_frame(
        &mut self,
        avatars: &[RenderSceneAvatar; 2],
        dt_secs: f32,
        time_secs: f32,
    ) -> Result<Vec<[f32; 2]>> {
        if self.surface.is_some() {
            self.render_surface(avatars, dt_secs, time_secs)
        } else {
            self.render_offscreen_anchors_only(avatars, dt_secs, time_secs)
        }
    }

    pub fn render_frame_to_surface(
        &mut self,
        surface: &wgpu::Surface<'_>,
        avatars: &[RenderSceneAvatar; 2],
        dt_secs: f32,
        time_secs: f32,
    ) -> Result<Vec<[f32; 2]>> {
        let frame = match surface.get_current_texture() {
            Ok(f) => f,
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                if let Some(cfg) = &self.surface_config {
                    surface.configure(&self.device, cfg);
                }
                surface
                    .get_current_texture()
                    .context("failed to acquire surface texture after reconfigure")?
            }
            Err(e) => return Err(anyhow!("surface acquisition error: {e}")),
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let anchors = self.encode_and_submit(avatars, dt_secs, time_secs, &view, false)?;
        frame.present();
        Ok(anchors)
    }

    pub fn render_offscreen_rgba(
        &mut self,
        avatars: &[RenderSceneAvatar; 2],
        dt_secs: f32,
        time_secs: f32,
    ) -> Result<Vec<u8>> {
        let offscreen_view = self.targets.offscreen_view.clone();
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("offscreen_encoder"),
            });
        self.encode_passes(&mut encoder, avatars, dt_secs, time_secs, &offscreen_view, true);

        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.targets.offscreen_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &self.targets.readback_buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.targets.padded_bytes_per_row),
                    rows_per_image: Some(self.height),
                },
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );

        self.queue.submit(Some(encoder.finish()));

        let slice = self.targets.readback_buffer.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        self.device.poll(wgpu::Maintain::Wait);
        rx.recv()
            .context("readback channel closed")?
            .context("failed to map offscreen readback buffer")?;

        let data = slice.get_mapped_range();
        let row_bytes = (self.width * 4) as usize;
        let padded = self.targets.padded_bytes_per_row as usize;
        let mut rgba = Vec::with_capacity(row_bytes * self.height as usize);
        for y in 0..self.height as usize {
            let start = y * padded;
            rgba.extend_from_slice(&data[start..start + row_bytes]);
        }
        drop(data);
        self.targets.readback_buffer.unmap();
        Ok(rgba)
    }

    fn render_offscreen_anchors_only(
        &mut self,
        avatars: &[RenderSceneAvatar; 2],
        dt_secs: f32,
        time_secs: f32,
    ) -> Result<Vec<[f32; 2]>> {
        let view = self.targets.offscreen_view.clone();
        self.encode_and_submit(avatars, dt_secs, time_secs, &view, true)
    }

    fn encode_and_submit(
        &mut self,
        avatars: &[RenderSceneAvatar; 2],
        dt_secs: f32,
        time_secs: f32,
        target_view: &wgpu::TextureView,
        use_offscreen_pipeline: bool,
    ) -> Result<Vec<[f32; 2]>> {
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame_encoder"),
            });
        let anchors = self.encode_passes(
            &mut encoder,
            avatars,
            dt_secs,
            time_secs,
            target_view,
            use_offscreen_pipeline,
        );
        self.queue.submit(Some(encoder.finish()));
        Ok(anchors)
    }

    fn encode_passes(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        avatars: &[RenderSceneAvatar; 2],
        dt_secs: f32,
        time_secs: f32,
        target_view: &wgpu::TextureView,
        use_offscreen_pipeline: bool,
    ) -> Vec<[f32; 2]> {
        // 1. Update avatar animation states
        let dt = dt_secs.clamp(0.0, 0.25);
        for idx in 0..2 {
            let av = &avatars[idx];
            let partner_pos = avatars[1 - idx].position;
            let speed = if let Some(prev) = self.prev_avatar_positions[idx] {
                if dt > 1e-4 {
                    (Vec3::from_array(av.position) - Vec3::from_array(prev)).length() / dt
                } else {
                    0.0
                }
            } else {
                0.0
            };
            self.prev_avatar_positions[idx] = Some(av.position);

            self.anim_states[idx].update(
                dt,
                speed,
                false,
                false,
                av.gesture,
                av.is_speaking,
                av.viseme_amplitude,
                av.position,
                av.yaw_rad,
                Some([partner_pos[0], partner_pos[1] + 1.55, partner_pos[2]]),
            );

            // Sync override mesh cache if needed
            if let Some(ref mesh) = av.mesh_override {
                let sig = MeshSignature {
                    vertex_len: mesh.vertices.len(),
                    index_len: mesh.indices.len(),
                    aabb_min: mesh.aabb_min,
                    aabb_max: mesh.aabb_max,
                };
                let needs_upload = match &self.override_meshes_gpu[idx] {
                    Some(cached) => cached.signature != sig,
                    None => true,
                };
                if needs_upload {
                    self.override_meshes_gpu[idx] =
                        Some(GpuMesh::from_data(&self.device, mesh, &format!("override_{idx}")));
                }
            } else {
                self.override_meshes_gpu[idx] = None;
            }
        }

        // 2. Update camera rig
        let speaker_index = if avatars[0].is_speaking {
            Some(0)
        } else if avatars[1].is_speaking {
            Some(1)
        } else {
            None
        };
        self.camera_rig.update(
            dt,
            avatars[0].position,
            avatars[1].position,
            speaker_index,
        );

        let aspect = self.width as f32 / self.height.max(1) as f32;
        let view = self.camera_rig.view_matrix();
        let proj = self.camera_rig.proj_matrix(aspect);
        let view_proj = proj * view;
        let inv_view_proj = view_proj.inverse();

        // 3. Upload scene & avatar uniforms
        let scene_uni = SceneUniformsGpu {
            view_proj: view_proj.to_cols_array(),
            inv_view_proj: inv_view_proj.to_cols_array(),
            camera_pos: [self.camera_rig.eye.x, self.camera_rig.eye.y, self.camera_rig.eye.z, 1.0],
            ambient_rgb: [
                self.light_probe.ambient_rgb[0],
                self.light_probe.ambient_rgb[1],
                self.light_probe.ambient_rgb[2],
                1.0,
            ],
            key_dir: [
                self.light_probe.key_dir[0],
                self.light_probe.key_dir[1],
                self.light_probe.key_dir[2],
                0.0,
            ],
            key_rgb: [
                self.light_probe.key_rgb[0],
                self.light_probe.key_rgb[1],
                self.light_probe.key_rgb[2],
                1.0,
            ],
            fill_rgb: [
                self.light_probe.fill_rgb[0],
                self.light_probe.fill_rgb[1],
                self.light_probe.fill_rgb[2],
                1.0,
            ],
        };
        self.queue
            .write_buffer(&self.scene_uniform_buffer, 0, bytemuck::bytes_of(&scene_uni));

        for idx in 0..2 {
            let av = &avatars[idx];
            let rig = match &av.mesh_override {
                Some(m) => &m.rig,
                None => &self.fallback_mesh_data.rig,
            };
            let model = Mat4::from_translation(Vec3::from_array(av.position))
                * Mat4::from_rotation_y(av.yaw_rad);
            let joints = self.anim_states[idx].compute_skin_matrices(rig);
            let av_uni = AvatarUniformsGpu {
                model: model.to_cols_array(),
                tint_and_morph: [
                    av.tint_rgb[0],
                    av.tint_rgb[1],
                    av.tint_rgb[2],
                    self.anim_states[idx].morph_weight(),
                ],
                joints,
            };
            self.queue.write_buffer(
                &self.avatar_uniform_buffers[idx],
                0,
                bytemuck::bytes_of(&av_uni),
            );
        }

        for (idx, prop) in self.scene_props.iter().enumerate() {
            let scale = if prop.scale.is_finite() && prop.scale > 0.0 {
                prop.scale
            } else {
                1.0
            };
            let model = Mat4::from_translation(Vec3::from_array(prop.position))
                * Mat4::from_rotation_y(prop.yaw_rad)
                * Mat4::from_scale(Vec3::splat(scale));
            let tint = if prop.active {
                let pulse = 0.5 + 0.5 * (time_secs * 3.2).sin();
                let glow = 1.25 + 0.45 * pulse;
                [
                    (prop.tint_rgb[0] * 1.15 + 0.35) * glow,
                    (prop.tint_rgb[1] * 1.05 + 0.22) * glow,
                    (prop.tint_rgb[2] * 0.85 + 0.08) * glow,
                ]
            } else {
                prop.tint_rgb
            };
            let prop_uni = AvatarUniformsGpu {
                model: model.to_cols_array(),
                tint_and_morph: [tint[0], tint[1], tint[2], 0.0],
                joints: [Mat4::IDENTITY.to_cols_array(); MAX_JOINTS],
            };
            self.queue.write_buffer(
                &self.prop_uniform_pool[idx].0,
                0,
                bytemuck::bytes_of(&prop_uni),
            );
        }

        // 4. Cull, evaluate SH, and sort splats back-to-front (GPU compute when available, CPU 16-bit bucket fallback on WebGL2)
        let visible_splats = if self.supports_compute
            && self.compute_cull_pipeline.is_some()
            && self.compute_sort_pipeline.is_some()
            && self.compute_scatter_pipeline.is_some()
        {
            self.dispatch_compute_splat_sort(encoder, &view)
        } else {
            let count = self.prepare_sorted_splats(&view);
            if count > 0 {
                if count > self.splat_instance_capacity {
                    let new_cap = count.next_power_of_two();
                    self.splat_instance_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("splat_instance_buffer"),
                        size: (new_cap * std::mem::size_of::<SplatInstanceGpu>()) as u64,
                        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    });
                    self.splat_instance_capacity = new_cap;
                }
                self.queue.write_buffer(
                    &self.splat_instance_buffer,
                    0,
                    bytemuck::cast_slice(&self.sorted_instances_scratch[..count]),
                );
            }
            count
        };

        if visible_splats > 0 {
            let tan_half_y = (0.5 * self.camera_rig.fov_y_rad).tan();
            let tan_half_x = tan_half_y * aspect;
            let splat_uni = SplatUniformsGpu {
                view: view.to_cols_array(),
                proj: proj.to_cols_array(),
                viewport: [self.width as f32, self.height as f32, tan_half_x, tan_half_y],
                params: [0.85, crate::splat::SH_C0, 0.0, 0.0],
            };
            self.queue
                .write_buffer(&self.splat_uniform_buffer, 0, bytemuck::bytes_of(&splat_uni));
        }

        // 5a. Pass 0: Splat core depth prepass (alpha >= 0.85) into occlusion_depth_view so dense splat walls occlude meshes behind them
        {
            let mut prepass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("pass0_splat_core_depth"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.targets.occlusion_depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            if visible_splats > 0 {
                prepass.set_pipeline(&self.splat_depth_prepass_pipeline);
                prepass.set_bind_group(0, &self.splat_bind_group, &[]);
                prepass.set_vertex_buffer(0, self.splat_instance_buffer.slice(..));
                prepass.draw(0..6, 0..visible_splats as u32);
            }
        }

        // 5b. Pass 1a: Twilight sky backdrop + opaque rigged avatars & props into HDR (tested against occlusion_depth_view)
        {
            let mut pass1 = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("pass1a_sky_and_opaque_meshes"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.targets.hdr_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.02,
                            g: 0.02,
                            b: 0.035,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.targets.occlusion_depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });

            // Procedural twilight sky & stars
            pass1.set_pipeline(&self.sky_pipeline);
            pass1.set_bind_group(0, &self.scene_bind_group, &[]);
            pass1.draw(0..3, 0..1);

            // Stylized avatars & interactive props
            pass1.set_pipeline(&self.mesh_pipeline);
            pass1.set_bind_group(0, &self.scene_bind_group, &[]);
            for idx in 0..2 {
                let mesh = self.override_meshes_gpu[idx]
                    .as_ref()
                    .unwrap_or(&self.fallback_mesh_gpu);
                pass1.set_bind_group(1, &self.avatar_bind_groups[idx], &[]);
                pass1.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
                pass1.set_index_buffer(mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                pass1.draw_indexed(0..mesh.index_count, 0, 0..1);
            }

            for idx in 0..self.scene_props.len() {
                let mesh = self.prop_override_meshes_gpu[idx]
                    .as_ref()
                    .unwrap_or(&self.prop_fallback_mesh_gpu);
                pass1.set_bind_group(1, &self.prop_uniform_pool[idx].1, &[]);
                pass1.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
                pass1.set_index_buffer(mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                pass1.draw_indexed(0..mesh.index_count, 0, 0..1);
            }
        }

        // 5c. Pass 1b: Mesh-only depth buffer so Gaussian splats depth-test strictly against opaque meshes and NEVER punch holes in other splats
        {
            let mut mesh_dpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("pass1b_mesh_only_depth"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.targets.mesh_depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });

            mesh_dpass.set_pipeline(&self.mesh_depth_only_pipeline);
            mesh_dpass.set_bind_group(0, &self.scene_bind_group, &[]);
            for idx in 0..2 {
                let mesh = self.override_meshes_gpu[idx]
                    .as_ref()
                    .unwrap_or(&self.fallback_mesh_gpu);
                mesh_dpass.set_bind_group(1, &self.avatar_bind_groups[idx], &[]);
                mesh_dpass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
                mesh_dpass.set_index_buffer(mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                mesh_dpass.draw_indexed(0..mesh.index_count, 0, 0..1);
            }
            for idx in 0..self.scene_props.len() {
                let mesh = self.prop_override_meshes_gpu[idx]
                    .as_ref()
                    .unwrap_or(&self.prop_fallback_mesh_gpu);
                mesh_dpass.set_bind_group(1, &self.prop_uniform_pool[idx].1, &[]);
                mesh_dpass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
                mesh_dpass.set_index_buffer(mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                mesh_dpass.draw_indexed(0..mesh.index_count, 0, 0..1);
            }
        }

        // 6a. Pass 2a: Back-to-Front Gaussian Splat Alpha Blend tested ONLY against mesh_depth_view (zero splat self-occlusion!)
        if visible_splats > 0 {
            let mut blend_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("pass2a_splat_blend"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.targets.hdr_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.targets.mesh_depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            blend_pass.set_pipeline(&self.splat_blend_pipeline);
            blend_pass.set_bind_group(0, &self.splat_bind_group, &[]);
            blend_pass.set_vertex_buffer(0, self.splat_instance_buffer.slice(..));
            blend_pass.draw(0..6, 0..visible_splats as u32);
        }

        // 6b. Pass 2b: Soft grounded contact shadows blended onto floor splats (tested against occlusion_depth_view)
        {
            let mut shadow_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("pass2b_contact_shadows"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.targets.hdr_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.targets.occlusion_depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            shadow_pass.set_pipeline(&self.shadow_pipeline);
            shadow_pass.set_bind_group(0, &self.scene_bind_group, &[]);
            for idx in 0..2 {
                shadow_pass.set_bind_group(1, &self.avatar_bind_groups[idx], &[]);
                shadow_pass.draw(0..6, 0..1);
            }
        }

        // 7. Pass 3: ACES Filmic Tone Mapping Composite
        {
            let (pipeline, bg) = if use_offscreen_pipeline {
                (
                    &self.composite_pipeline_offscreen,
                    &self.composite_bind_group_offscreen,
                )
            } else {
                (
                    self.composite_pipeline_surface
                        .as_ref()
                        .unwrap_or(&self.composite_pipeline_offscreen),
                    &self.composite_bind_group_surface,
                )
            };
            let mut comp_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("pass3_composite"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            comp_pass.set_pipeline(pipeline);
            comp_pass.set_bind_group(0, bg, &[]);
            comp_pass.draw(0..3, 0..1);
        }

        // 8. Project avatar head anchors for HTML/CSS overlays
        let mut anchors = Vec::with_capacity(2);
        for av in avatars {
            let head_world = [av.position[0], av.position[1] + 1.82, av.position[2]];
            anchors.push(
                self.camera_rig
                    .project_to_screen(head_world, aspect)
                    .unwrap_or([-1.0, -1.0]),
            );
        }
        anchors
    }

    /// 16-bit counting/bucket depth sort producing back-to-front splat instances (WebGPU & WebGL2 safe).
    fn prepare_sorted_splats(&mut self, view: &Mat4) -> usize {
        self.visible_indices.clear();
        if self.splat_cloud.splats.is_empty() {
            return 0;
        }

        let mut min_depth = f32::INFINITY;
        let mut max_depth = 0.0f32;

        for (i, s) in self.splat_cloud.splats.iter().enumerate() {
            if s.opacity <= 0.002 {
                continue;
            }
            let vp = *view * Vec3::from_array(s.position).extend(1.0);
            let depth = -vp.z;
            if depth > 0.06 {
                min_depth = min_depth.min(depth);
                max_depth = max_depth.max(depth);
                self.visible_indices.push((i, 0, depth));
            }
        }

        let count = self.visible_indices.len();
        if count == 0 {
            return 0;
        }

        let span = (max_depth - min_depth).max(1e-4);
        self.bucket_counts.fill(0);

        for entry in &mut self.visible_indices {
            // Map farthest depth -> bucket 0, nearest depth -> bucket 65535 (back-to-front)
            let norm = ((max_depth - entry.2) / span).clamp(0.0, 1.0);
            let bucket = (norm * 65_535.0) as u16;
            entry.1 = bucket;
            self.bucket_counts[bucket as usize] += 1;
        }

        let mut running = 0u32;
        for b in 0..65_536 {
            self.bucket_offsets[b] = running;
            running += self.bucket_counts[b];
        }

        self.sorted_instances_scratch.resize(
            count,
            SplatInstanceGpu {
                pos: [0.0; 3],
                _pad0: 0.0,
                scale: [0.0; 3],
                _pad1: 0.0,
                rot: [0.0, 0.0, 0.0, 1.0],
                color_opacity: [0.0; 4],
            },
        );

        let cam_pos = self.camera_rig.eye;
        for &(splat_idx, bucket, _) in &self.visible_indices {
            let out_pos = self.bucket_offsets[bucket as usize] as usize;
            self.bucket_offsets[bucket as usize] += 1;

            let s = &self.splat_cloud.splats[splat_idx];
            let rgb = if self.splat_cloud.sh_degree > 0 {
                self.splat_cloud.evaluate_sh_rgb(s, cam_pos)
            } else {
                s.base_rgb()
            };
            self.sorted_instances_scratch[out_pos] = SplatInstanceGpu {
                pos: s.position,
                _pad0: 0.0,
                scale: s.scale,
                _pad1: 0.0,
                rot: s.rotation,
                color_opacity: [rgb[0], rgb[1], rgb[2], s.opacity],
            };
        }

        count
    }

    fn sync_compute_splat_buffers(&mut self) {
        let splat_count = self.splat_cloud.splats.len();
        if splat_count == 0 {
            return;
        }
        let Some(res) = self.compute_resources.as_mut() else {
            return;
        };

        let padded_n = splat_count.next_power_of_two();
        let log_n = padded_n.trailing_zeros() as usize;
        let num_steps = log_n * (log_n + 1) / 2;
        let needed_slots = 1 + num_steps;
        let mut rebuild_bg = res.cull_bind_group.is_none();

        if needed_slots > res.cull_uniform_capacity_slots {
            let new_slots = needed_slots.next_power_of_two();
            res.cull_uniform_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("splat_cull_uniform_buffer"),
                size: (new_slots * res.uniform_stride) as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            res.cull_uniform_capacity_slots = new_slots;
            rebuild_bg = true;
        }

        if splat_count > res.raw_splats_capacity {
            let new_cap = splat_count.next_power_of_two();
            res.raw_splats_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("raw_splats_buffer"),
                size: (new_cap * std::mem::size_of::<RawSplatGpu>()) as u64,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            res.raw_splats_capacity = new_cap;
            rebuild_bg = true;
        }

        if padded_n > res.sort_entries_capacity {
            let new_cap = padded_n.next_power_of_two();
            res.sort_entries_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("sort_entries_buffer"),
                size: (new_cap * std::mem::size_of::<[u32; 2]>()) as u64,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            });
            res.sort_entries_capacity = new_cap;
            rebuild_bg = true;
        }

        if splat_count > res.evaluated_splats_capacity {
            let new_cap = splat_count.next_power_of_two();
            res.evaluated_splats_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("evaluated_splats_buffer"),
                size: (new_cap * std::mem::size_of::<SplatInstanceGpu>()) as u64,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            });
            res.evaluated_splats_capacity = new_cap;
            rebuild_bg = true;
        }

        if splat_count > self.splat_instance_capacity {
            let new_cap = splat_count.next_power_of_two();
            self.splat_instance_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("splat_instance_buffer"),
                size: (new_cap * std::mem::size_of::<SplatInstanceGpu>()) as u64,
                usage: wgpu::BufferUsages::VERTEX
                    | wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.splat_instance_capacity = new_cap;
            rebuild_bg = true;
        }

        if rebuild_bg {
            res.cull_bind_group = Some(make_cull_bind_group(
                &self.device,
                &res.cull_bgl,
                &res.cull_uniform_buffer,
                &res.raw_splats_buffer,
                &res.sort_entries_buffer,
                &res.evaluated_splats_buffer,
                &self.splat_instance_buffer,
            ));
        }

        res.raw_splats_scratch.clear();
        res.raw_splats_scratch.reserve(splat_count);
        for s in &self.splat_cloud.splats {
            let mut sh_rest = [[0.0f32; 4]; 15];
            for (dst, src) in sh_rest.iter_mut().zip(s.sh_rest.iter()) {
                *dst = [src[0], src[1], src[2], 0.0];
            }
            res.raw_splats_scratch.push(RawSplatGpu {
                pos_opacity: [s.position[0], s.position[1], s.position[2], s.opacity],
                scale_pad: [s.scale[0], s.scale[1], s.scale[2], 0.0],
                rot: s.rotation,
                sh_dc_pad: [s.sh_dc[0], s.sh_dc[1], s.sh_dc[2], 0.0],
                sh_rest,
            });
        }
        self.queue.write_buffer(
            &res.raw_splats_buffer,
            0,
            bytemuck::cast_slice(&res.raw_splats_scratch),
        );
    }

    fn dispatch_compute_splat_sort(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &Mat4,
    ) -> usize {
        let splat_count = self.splat_cloud.splats.len();
        if splat_count == 0 {
            return 0;
        }
        let (Some(p_prep), Some(p_sort), Some(p_scatter), Some(res)) = (
            self.compute_cull_pipeline.as_ref(),
            self.compute_sort_pipeline.as_ref(),
            self.compute_scatter_pipeline.as_ref(),
            self.compute_resources.as_mut(),
        ) else {
            return 0;
        };

        let padded_n = splat_count.next_power_of_two();
        let mut steps = Vec::new();
        let mut k = 2usize;
        while k <= padded_n {
            let mut j = k >> 1;
            while j > 0 {
                steps.push((j as u32, k as u32));
                j >>= 1;
            }
            k <<= 1;
        }

        let needed_slots = 1 + steps.len();
        if needed_slots > res.cull_uniform_capacity_slots {
            let new_slots = needed_slots.next_power_of_two();
            res.cull_uniform_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("splat_cull_uniform_buffer"),
                size: (new_slots * res.uniform_stride) as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            res.cull_uniform_capacity_slots = new_slots;
            res.cull_bind_group = Some(make_cull_bind_group(
                &self.device,
                &res.cull_bgl,
                &res.cull_uniform_buffer,
                &res.raw_splats_buffer,
                &res.sort_entries_buffer,
                &res.evaluated_splats_buffer,
                &self.splat_instance_buffer,
            ));
        }

        let Some(cull_bg) = res.cull_bind_group.as_ref() else {
            return 0;
        };

        res.cull_uniform_bytes_scratch.clear();
        res.cull_uniform_bytes_scratch
            .resize(needed_slots * res.uniform_stride, 0);

        let base_uni = CullUniformsGpu {
            view: view.to_cols_array(),
            camera_pos: [
                self.camera_rig.eye.x,
                self.camera_rig.eye.y,
                self.camera_rig.eye.z,
                1.0,
            ],
            params: [
                splat_count as u32,
                padded_n as u32,
                self.splat_cloud.sh_degree as u32,
                0,
            ],
            sort_step: [0, 0, 0, 0],
        };
        let uni_size = std::mem::size_of::<CullUniformsGpu>();
        res.cull_uniform_bytes_scratch[..uni_size]
            .copy_from_slice(bytemuck::bytes_of(&base_uni));

        for (idx, &(j, k_val)) in steps.iter().enumerate() {
            let step_uni = CullUniformsGpu {
                sort_step: [j, k_val, 0, 0],
                ..base_uni
            };
            let off = (1 + idx) * res.uniform_stride;
            res.cull_uniform_bytes_scratch[off..off + uni_size]
                .copy_from_slice(bytemuck::bytes_of(&step_uni));
        }

        self.queue.write_buffer(
            &res.cull_uniform_buffer,
            0,
            &res.cull_uniform_bytes_scratch,
        );

        {
            let mut cpass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("pass2_compute_cull_sort"),
                timestamp_writes: None,
            });
            let padded_wg = (padded_n as u32).div_ceil(64);
            let count_wg = (splat_count as u32).div_ceil(64);

            cpass.set_pipeline(p_prep);
            cpass.set_bind_group(0, cull_bg, &[0]);
            cpass.dispatch_workgroups(padded_wg, 1, 1);

            if !steps.is_empty() {
                cpass.set_pipeline(p_sort);
                for (idx, _) in steps.iter().enumerate() {
                    let dyn_off = ((1 + idx) * res.uniform_stride) as u32;
                    cpass.set_bind_group(0, cull_bg, &[dyn_off]);
                    cpass.dispatch_workgroups(padded_wg, 1, 1);
                }
            }

            cpass.set_pipeline(p_scatter);
            cpass.set_bind_group(0, cull_bg, &[0]);
            cpass.dispatch_workgroups(count_wg, 1, 1);
        }

        splat_count
    }
}

fn make_cull_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    cull_uniform_buffer: &wgpu::Buffer,
    raw_splats_buffer: &wgpu::Buffer,
    sort_entries_buffer: &wgpu::Buffer,
    evaluated_splats_buffer: &wgpu::Buffer,
    sorted_instances_buffer: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("splat_cull_bind_group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: cull_uniform_buffer,
                    offset: 0,
                    size: std::num::NonZeroU64::new(
                        std::mem::size_of::<CullUniformsGpu>() as u64,
                    ),
                }),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: raw_splats_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: sort_entries_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: evaluated_splats_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: sorted_instances_buffer.as_entire_binding(),
            },
        ],
    })
}

fn create_render_targets(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    hdr_format: wgpu::TextureFormat,
    offscreen_format: wgpu::TextureFormat,
) -> RenderTargets {
    let size = wgpu::Extent3d {
        width: width.max(1),
        height: height.max(1),
        depth_or_array_layers: 1,
    };

    let hdr_texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("hdr_target"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: hdr_format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let hdr_view = hdr_texture.create_view(&wgpu::TextureViewDescriptor::default());

    let occlusion_depth_texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("occlusion_depth_target"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let occlusion_depth_view =
        occlusion_depth_texture.create_view(&wgpu::TextureViewDescriptor::default());

    let mesh_depth_texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("mesh_depth_target"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let mesh_depth_view = mesh_depth_texture.create_view(&wgpu::TextureViewDescriptor::default());

    let offscreen_texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("offscreen_rgba_target"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: offscreen_format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let offscreen_view = offscreen_texture.create_view(&wgpu::TextureViewDescriptor::default());

    let unpadded = width.max(1) * 4;
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let padded_bytes_per_row = unpadded.div_ceil(align) * align;
    let readback_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("offscreen_readback_buffer"),
        size: (padded_bytes_per_row * height.max(1)) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });

    RenderTargets {
        _hdr_texture: hdr_texture,
        hdr_view,
        _occlusion_depth_texture: occlusion_depth_texture,
        occlusion_depth_view,
        _mesh_depth_texture: mesh_depth_texture,
        mesh_depth_view,
        offscreen_texture,
        offscreen_view,
        readback_buffer,
        padded_bytes_per_row,
    }
}

fn make_composite_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    hdr_view: &wgpu::TextureView,
    uniform_buffer: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("composite_bind_group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(hdr_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: uniform_buffer.as_entire_binding(),
            },
        ],
    })
}
