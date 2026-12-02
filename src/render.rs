//! wgpu renderer for the character: GPU skinning (joint palettes in a storage buffer),
//! morph targets applied on the CPU when their weights change, the `MToon` shader with
//! its outline pass, three.js-style draw ordering, the speech bubble / hint quads, the
//! 64×64 hit-test patch read back asynchronously, and screenshots for the self-test.

use crate::character::Character;
use crate::hit::PATCH;
use crate::ui;
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use vrm::material::{AlphaMode, Material, OutlineWidthMode, Sampler, Shading, TextureSlot, Wrap};
use wgpu::util::DeviceExt as _;

const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const PATCH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const SHOT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
/// Joint matrices reserved up front; grows when a model needs more.
const JOINTS_INITIAL: u64 = 4096;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct FrameU {
    view_proj: [[f32; 4]; 4],
    view: [[f32; 4]; 4],
    light_dir: [f32; 4],
    light_color: [f32; 4],
    ambient: [f32; 4],
    viewport: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct MaterialU {
    color: [f32; 4],
    shade: [f32; 4],
    emissive: [f32; 4],
    matcap: [f32; 4],
    rim: [f32; 4],
    rim_params: [f32; 4],
    outline: [f32; 4],
    params: [f32; 4],
    uv_anim: [f32; 4],
    normal_scale: [f32; 4],
    uv_xform: [[f32; 4]; 18],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct DrawU {
    palette: u32,
    outline: u32,
    pad: [u32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct QuadU {
    rect: [f32; 4],
    opacity: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Vertex1 {
    uv: [f32; 2],
    joints: [u16; 4],
    weights: [f32; 4],
}

/// An orthographic view of part of the world.
#[derive(Clone, Copy)]
pub struct Camera {
    pub view_proj: Mat4,
    pub view: Mat4,
    /// Target size in pixels.
    pub viewport: (f32, f32),
}

impl Camera {
    /// Looks down -Z at the world rectangle `[x0, x1] × [y0, y1]` (metres).
    #[must_use]
    pub fn ortho(x0: f32, x1: f32, y0: f32, y1: f32, viewport: (f32, f32)) -> Self {
        let view = Mat4::from_translation(Vec3::new(0.0, 0.0, -10.0));
        let proj = glam::camera::rh::proj::directx::orthographic(x0, x1, y0, y1, -50.0, 50.0);
        Self { view_proj: proj * view, view, viewport }
    }
}

/// A screen-space image (bubble/hint): NDC rectangle and opacity.
pub struct OverlayDraw<'a> {
    pub image: &'a ui::Image,
    /// Stable key: the texture is re-uploaded only when the image changes.
    pub key: u64,
    pub ndc: [f32; 4],
    pub opacity: f32,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct PipeKey {
    kind: u8, // 0 surface, 1 outline, 2 overlay
    patch: bool,
    cull: u8, // 0 none, 1 back, 2 front
    blend: bool,
    depth_write: bool,
    format: wgpu::TextureFormat,
    samples: u32,
}

/// One vertex of a morph target: (vertex, d position, d normal).
type MorphDelta = (u32, [f32; 3], [f32; 3]);

struct Morph {
    base_pos: Vec<[f32; 3]>,
    base_nrm: Vec<[f32; 3]>,
    /// Sparse deltas per target.
    targets: Vec<Vec<MorphDelta>>,
    last: Vec<f32>,
}

struct GpuDraw {
    item: usize,
    vbuf0: wgpu::Buffer,
    vbuf1: wgpu::Buffer,
    ibuf: wgpu::Buffer,
    count: u32,
    morph: Option<Morph>,
    surface_bg: wgpu::BindGroup,
    outline_bg: wgpu::BindGroup,
}

struct Palette {
    skin: Option<usize>,
    node: usize,
    bind: Mat4,
    offset: u32,
}

struct GpuMaterial {
    buf: wgpu::Buffer,
    bg: wgpu::BindGroup,
}

struct GpuModel {
    draws: Vec<GpuDraw>,
    materials: Vec<GpuMaterial>,
    palettes: Vec<Palette>,
    joints: Vec<[[f32; 4]; 4]>,
}

struct Overlay {
    key: u64,
    /// Keeps the bound texture alive.
    tex: wgpu::Texture,
    buf: wgpu::Buffer,
    bg: wgpu::BindGroup,
}

/// The hit-test patch target and its asynchronous readback.
struct Patch {
    view: wgpu::TextureView,
    tex: wgpu::Texture,
    depth: wgpu::TextureView,
    readback: wgpu::Buffer,
    /// 0 idle, 1 mapping, 2 mapped.
    state: Arc<AtomicU8>,
    latest: Vec<u8>,
}

pub struct Renderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    samples: u32,
    msaa: Option<wgpu::TextureView>,
    depth: wgpu::TextureView,
    shader: wgpu::ShaderModule,
    overlay_shader: wgpu::ShaderModule,
    frame_layout: wgpu::BindGroupLayout,
    material_layout: wgpu::BindGroupLayout,
    draw_layout: wgpu::BindGroupLayout,
    overlay_layout: wgpu::BindGroupLayout,
    scene_layout: wgpu::PipelineLayout,
    overlay_pipeline_layout: wgpu::PipelineLayout,
    pipelines: HashMap<PipeKey, wgpu::RenderPipeline>,
    frame_buf: wgpu::Buffer,
    patch_frame_buf: wgpu::Buffer,
    joints_buf: wgpu::Buffer,
    frame_bg: wgpu::BindGroup,
    patch_frame_bg: wgpu::BindGroup,
    white: wgpu::TextureView,
    black: wgpu::TextureView,
    samplers: HashMap<Sampler, wgpu::Sampler>,
    linear_sampler: wgpu::Sampler,
    model: Option<GpuModel>,
    overlays: Vec<Overlay>,
    patch: Patch,
}

fn rgba4(v: Vec3, w: f32) -> [f32; 4] {
    [v.x, v.y, v.z, w]
}

fn texture_entry(binding: u32, vis: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: vis,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn sampler_entry(binding: u32, vis: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: vis,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

fn uniform_entry(binding: u32, vis: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: vis,
        ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
        count: None,
    }
}

fn solid_texture(device: &wgpu::Device, queue: &wgpu::Queue, rgba: [u8; 4]) -> wgpu::TextureView {
    let tex = device.create_texture_with_data(
        queue,
        &wgpu::TextureDescriptor {
            label: Some("solid"),
            size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        },
        wgpu::util::TextureDataOrder::LayerMajor,
        &rgba,
    );
    tex.create_view(&wgpu::TextureViewDescriptor::default())
}

fn depth_view(device: &wgpu::Device, w: u32, h: u32, samples: u32) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("depth"),
            size: wgpu::Extent3d { width: w.max(1), height: h.max(1), depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: samples,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}

fn color_view(
    device: &wgpu::Device,
    w: u32,
    h: u32,
    samples: u32,
    format: wgpu::TextureFormat,
    extra: wgpu::TextureUsages,
) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("color"),
        size: wgpu::Extent3d { width: w.max(1), height: h.max(1), depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: samples,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | extra,
        view_formats: &[],
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

impl Renderer {
    /// Create the device and the surface for `window`.
    #[allow(clippy::too_many_lines)] // device, layouts and buffers, created once
    pub fn new(instance: &wgpu::Instance, surface: wgpu::Surface<'static>, width: u32, height: u32) -> anyhow::Result<Self> {
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        }))?;
        let info = adapter.get_info();
        let adapter_info = format!("{} ({:?}, {:?})", info.name, info.backend, info.device_type);
        let limits = wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits());
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("mikumate"),
            required_features: wgpu::Features::empty(),
            required_limits: limits,
            ..Default::default()
        }))?;
        let caps = surface.get_capabilities(&adapter);
        let format = caps.formats.iter().copied().find(wgpu::TextureFormat::is_srgb).unwrap_or(caps.formats[0]);
        let alpha_mode =
            [wgpu::CompositeAlphaMode::PreMultiplied, wgpu::CompositeAlphaMode::PostMultiplied, wgpu::CompositeAlphaMode::Inherit]
                .into_iter()
                .find(|m| caps.alpha_modes.contains(m))
                .unwrap_or(caps.alpha_modes[0]);
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: width.max(1),
            height: height.max(1),
            present_mode: wgpu::PresentMode::AutoVsync,
            desired_maximum_frame_latency: 2,
            alpha_mode,
            view_formats: vec![],
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        surface.configure(&device, &config);
        let samples = if adapter.get_texture_format_features(format).flags.sample_count_supported(4) { 4 } else { 1 };
        log::info!("renderer: {adapter_info}, surface {format:?} {alpha_mode:?}, MSAA {samples}x");

        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders/mtoon.wgsl"));
        let overlay_shader = device.create_shader_module(wgpu::include_wgsl!("shaders/overlay.wgsl"));
        let vf = wgpu::ShaderStages::VERTEX_FRAGMENT;
        let frame_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("frame"),
            entries: &[
                uniform_entry(0, vf),
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let mut mat_entries = vec![uniform_entry(0, vf)];
        for i in 0..9 {
            mat_entries.push(texture_entry(1 + 2 * i, vf));
            mat_entries.push(sampler_entry(2 + 2 * i, vf));
        }
        let material_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("material"), entries: &mat_entries });
        let draw_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("draw"), entries: &[uniform_entry(0, vf)] });
        let overlay_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("overlay"),
            entries: &[
                uniform_entry(0, vf),
                texture_entry(1, wgpu::ShaderStages::FRAGMENT),
                sampler_entry(2, wgpu::ShaderStages::FRAGMENT),
            ],
        });
        let scene_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("scene"),
            bind_group_layouts: &[Some(&frame_layout), Some(&material_layout), Some(&draw_layout)],
            immediate_size: 0,
        });
        let overlay_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("overlay"),
            bind_group_layouts: &[Some(&overlay_layout)],
            immediate_size: 0,
        });
        let uniform = |label| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: std::mem::size_of::<FrameU>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let frame_buf = uniform("frame");
        let patch_frame_buf = uniform("patch frame");
        let joints_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("joints"),
            size: JOINTS_INITIAL * 64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let frame_bg = Self::frame_group(&device, &frame_layout, &frame_buf, &joints_buf);
        let patch_frame_bg = Self::frame_group(&device, &frame_layout, &patch_frame_buf, &joints_buf);
        let white = solid_texture(&device, &queue, [255, 255, 255, 255]);
        let black = solid_texture(&device, &queue, [0, 0, 0, 255]);
        let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let (tex, view) = color_view(&device, PATCH, PATCH, 1, PATCH_FORMAT, wgpu::TextureUsages::COPY_SRC);
        let patch = Patch {
            view,
            tex,
            depth: depth_view(&device, PATCH, PATCH, 1),
            readback: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("patch readback"),
                size: u64::from(PATCH * PATCH * 4),
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            state: Arc::new(AtomicU8::new(0)),
            latest: Vec::new(),
        };
        let msaa = (samples > 1).then(|| color_view(&device, config.width, config.height, samples, format, wgpu::TextureUsages::empty()).1);
        let depth = depth_view(&device, config.width, config.height, samples);
        Ok(Self {
            surface,
            device,
            queue,
            config,
            samples,
            msaa,
            depth,
            shader,
            overlay_shader,
            frame_layout,
            material_layout,
            draw_layout,
            overlay_layout,
            scene_layout,
            overlay_pipeline_layout,
            pipelines: HashMap::new(),
            frame_buf,
            patch_frame_buf,
            joints_buf,
            frame_bg,
            patch_frame_bg,
            white,
            black,
            samplers: HashMap::new(),
            linear_sampler,
            model: None,
            overlays: Vec::new(),
            patch,
        })
    }

    fn frame_group(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, frame: &wgpu::Buffer, joints: &wgpu::Buffer) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("frame"),
            layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: frame.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: joints.as_entire_binding() },
            ],
        })
    }

    /// Window size changed (physical pixels).
    pub fn resize(&mut self, width: u32, height: u32) {
        let (w, h) = (width.max(1), height.max(1));
        if (w, h) == (self.config.width, self.config.height) {
            return;
        }
        self.config.width = w;
        self.config.height = h;
        self.surface.configure(&self.device, &self.config);
        self.msaa =
            (self.samples > 1).then(|| color_view(&self.device, w, h, self.samples, self.config.format, wgpu::TextureUsages::empty()).1);
        self.depth = depth_view(&self.device, w, h, self.samples);
    }

    #[must_use]
    pub fn size(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    fn sampler(&mut self, s: Sampler) -> wgpu::Sampler {
        let device = &self.device;
        self.samplers
            .entry(s)
            .or_insert_with(|| {
                let wrap = |w: Wrap| match w {
                    Wrap::Repeat => wgpu::AddressMode::Repeat,
                    Wrap::Clamp => wgpu::AddressMode::ClampToEdge,
                    Wrap::Mirror => wgpu::AddressMode::MirrorRepeat,
                };
                let filter = |l: bool| if l { wgpu::FilterMode::Linear } else { wgpu::FilterMode::Nearest };
                device.create_sampler(&wgpu::SamplerDescriptor {
                    address_mode_u: wrap(s.wrap_s),
                    address_mode_v: wrap(s.wrap_t),
                    mag_filter: filter(s.mag_linear),
                    min_filter: filter(s.min_linear),
                    ..Default::default()
                })
            })
            .clone()
    }

    /// Upload a freshly loaded character (textures, geometry, materials).
    #[allow(clippy::too_many_lines)]
    pub fn load_model(&mut self, ch: &Character) {
        let model = &ch.vrm.model;
        let mut textures: HashMap<(usize, bool), wgpu::TextureView> = HashMap::new();
        let mut view_for = |slot: &Option<TextureSlot>, this: &mut Self| -> Option<(wgpu::TextureView, wgpu::Sampler)> {
            let s = (*slot)?;
            let img = model.images.get(s.image)?;
            if img.rgba.is_empty() {
                return None;
            }
            let view = textures
                .entry((s.image, s.srgb))
                .or_insert_with(|| {
                    let format = if s.srgb { wgpu::TextureFormat::Rgba8UnormSrgb } else { wgpu::TextureFormat::Rgba8Unorm };
                    this.device
                        .create_texture_with_data(
                            &this.queue,
                            &wgpu::TextureDescriptor {
                                label: Some("model texture"),
                                size: wgpu::Extent3d { width: img.width, height: img.height, depth_or_array_layers: 1 },
                                mip_level_count: 1,
                                sample_count: 1,
                                dimension: wgpu::TextureDimension::D2,
                                format,
                                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                                view_formats: &[],
                            },
                            wgpu::util::TextureDataOrder::LayerMajor,
                            &img.rgba,
                        )
                        .create_view(&wgpu::TextureViewDescriptor::default())
                })
                .clone();
            Some((view, this.sampler(s.sampler)))
        };

        let mut materials = Vec::with_capacity(model.materials.len());
        for m in &model.materials {
            let slots: [(&Option<TextureSlot>, bool); 9] = [
                (&m.map, true),
                (&m.shade_multiply_texture, true),
                (&m.shading_shift_texture, false),
                (&m.normal_map, true),
                (&m.emissive_map, true),
                (&m.matcap_texture, false),
                (&m.rim_multiply_texture, true),
                (&m.outline_width_multiply_texture, true),
                (&m.uv_animation_mask_texture, true),
            ];
            let mut bound = Vec::with_capacity(9);
            for (slot, white_default) in slots {
                let fallback = if white_default { self.white.clone() } else { self.black.clone() };
                bound.push(view_for(slot, self).unwrap_or_else(|| (fallback, self.linear_sampler.clone())));
            }
            let buf = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("material"),
                contents: bytemuck::bytes_of(&material_uniform(m)),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
            let mut entries = vec![wgpu::BindGroupEntry { binding: 0, resource: buf.as_entire_binding() }];
            for (i, (v, s)) in bound.iter().enumerate() {
                let i = u32::try_from(i).unwrap_or(0);
                entries.push(wgpu::BindGroupEntry { binding: 1 + 2 * i, resource: wgpu::BindingResource::TextureView(v) });
                entries.push(wgpu::BindGroupEntry { binding: 2 + 2 * i, resource: wgpu::BindingResource::Sampler(s) });
            }
            let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("material"),
                layout: &self.material_layout,
                entries: &entries,
            });
            materials.push(GpuMaterial { buf, bg });
        }

        // Joint palettes: one per (skin, bind matrix); unskinned meshes use their node.
        let mut palettes: Vec<Palette> = Vec::new();
        let mut offset = 0u32;
        let mut draws = Vec::new();
        for (i, item) in model.draws.iter().enumerate() {
            let p = &model.meshes[item.mesh].primitives[item.primitive];
            if !p.triangles || p.positions.is_empty() {
                continue;
            }
            let node = &model.scene.nodes[item.node];
            let skin = node.skin.filter(|s| *s < model.skins.len() && p.joints.is_some());
            let bind = item.bind;
            let pi = if let Some(s) = skin {
                palettes.iter().position(|q| q.skin == Some(s) && q.bind == bind)
            } else {
                palettes.iter().position(|q| q.skin.is_none() && q.node == item.node)
            };
            let pi = pi.unwrap_or_else(|| {
                let len = skin.map_or(1, |s| u32::try_from(model.skins[s].joints.len()).unwrap_or(1));
                palettes.push(Palette { skin, node: item.node, bind, offset });
                offset += len;
                palettes.len() - 1
            });
            let n = p.positions.len();
            let v0: Vec<f32> = p.positions.iter().zip(&p.normals).flat_map(|(a, b)| [a[0], a[1], a[2], b[0], b[1], b[2]]).collect();
            let v1: Vec<Vertex1> = (0..n)
                .map(|k| Vertex1 {
                    uv: p.uvs.as_ref().and_then(|u| u.get(k).copied()).unwrap_or([0.0, 0.0]),
                    joints: if skin.is_some() { p.joints.as_ref().and_then(|j| j.get(k).copied()).unwrap_or([0; 4]) } else { [0; 4] },
                    weights: if skin.is_some() {
                        p.weights.as_ref().and_then(|w| w.get(k).copied()).unwrap_or([1.0, 0.0, 0.0, 0.0])
                    } else {
                        [1.0, 0.0, 0.0, 0.0]
                    },
                })
                .collect();
            let indices = p.triangle_indices();
            let morph = (!p.targets.is_empty()).then(|| Morph {
                base_pos: p.positions.clone(),
                base_nrm: p.normals.clone(),
                targets: p
                    .targets
                    .iter()
                    .map(|t| {
                        (0..n)
                            .filter_map(|k| {
                                let dp = t.positions.get(k).copied().unwrap_or([0.0; 3]);
                                let dn = t.normals.as_ref().and_then(|v| v.get(k).copied()).unwrap_or([0.0; 3]);
                                (dp.iter().chain(&dn).any(|v| *v != 0.0)).then(|| (u32::try_from(k).unwrap_or(0), dp, dn))
                            })
                            .collect()
                    })
                    .collect(),
                last: vec![0.0; p.targets.len()],
            });
            let make = |label, contents: &[u8], usage| {
                self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents, usage })
            };
            let draw_bg = |outline: u32| {
                let buf = make(
                    "draw",
                    bytemuck::bytes_of(&DrawU { palette: palettes[pi].offset, outline, pad: [0; 2] }),
                    wgpu::BufferUsages::UNIFORM,
                );
                self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("draw"),
                    layout: &self.draw_layout,
                    entries: &[wgpu::BindGroupEntry { binding: 0, resource: buf.as_entire_binding() }],
                })
            };
            draws.push(GpuDraw {
                item: i,
                vbuf0: make("positions", bytemuck::cast_slice(&v0), wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST),
                vbuf1: make("attributes", bytemuck::cast_slice(&v1), wgpu::BufferUsages::VERTEX),
                ibuf: make("indices", bytemuck::cast_slice(&indices), wgpu::BufferUsages::INDEX),
                count: u32::try_from(indices.len()).unwrap_or(0),
                morph,
                surface_bg: draw_bg(0),
                outline_bg: draw_bg(1),
            });
        }
        let joints = vec![[[0.0; 4]; 4]; offset as usize];
        if u64::from(offset) * 64 > self.joints_buf.size() {
            self.joints_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("joints"),
                size: u64::from(offset).next_power_of_two() * 64,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.frame_bg = Self::frame_group(&self.device, &self.frame_layout, &self.frame_buf, &self.joints_buf);
            self.patch_frame_bg = Self::frame_group(&self.device, &self.frame_layout, &self.patch_frame_buf, &self.joints_buf);
        }
        log::info!("uploaded {} draws, {} materials, {} textures, {} joint matrices", draws.len(), materials.len(), textures.len(), offset);
        self.model = Some(GpuModel { draws, materials, palettes, joints });
    }

    /// Per-frame data from the character: joint palettes, morphs, material uniforms.
    fn update_model(&mut self, ch: &Character) {
        let Some(gm) = self.model.as_mut() else { return };
        let model = &ch.vrm.model;
        for pal in &gm.palettes {
            let o = pal.offset as usize;
            match pal.skin {
                Some(s) => {
                    let skin = &model.skins[s];
                    for (k, (&j, ibm)) in skin.joints.iter().zip(&skin.inverse_bind_matrices).enumerate() {
                        gm.joints[o + k] = (model.scene.nodes[j].world * *ibm * pal.bind).to_cols_array_2d();
                    }
                }
                None => gm.joints[o] = model.scene.nodes[pal.node].world.to_cols_array_2d(),
            }
        }
        self.queue.write_buffer(&self.joints_buf, 0, bytemuck::cast_slice(&gm.joints));
        for d in &mut gm.draws {
            let Some(m) = d.morph.as_mut() else { continue };
            let w = &model.draws[d.item].morph_weights;
            if w.as_slice() == m.last.as_slice() {
                continue;
            }
            m.last.clone_from(w);
            let mut pos = m.base_pos.clone();
            let mut nrm = m.base_nrm.clone();
            for (t, &wt) in m.targets.iter().zip(w.iter()) {
                if wt.abs() < 1e-6 {
                    continue;
                }
                for &(k, dp, dn) in t {
                    let (p, n) = (&mut pos[k as usize], &mut nrm[k as usize]);
                    for a in 0..3 {
                        p[a] += dp[a] * wt;
                        n[a] += dn[a] * wt;
                    }
                }
            }
            let v0: Vec<f32> = pos.iter().zip(&nrm).flat_map(|(a, b)| [a[0], a[1], a[2], b[0], b[1], b[2]]).collect();
            self.queue.write_buffer(&d.vbuf0, 0, bytemuck::cast_slice(&v0));
        }
        for (gm_mat, m) in gm.materials.iter().zip(&model.materials) {
            self.queue.write_buffer(&gm_mat.buf, 0, bytemuck::bytes_of(&material_uniform(m)));
        }
    }

    fn pipeline(&mut self, key: PipeKey) -> &wgpu::RenderPipeline {
        if !self.pipelines.contains_key(&key) {
            let p = self.build_pipeline(key);
            self.pipelines.insert(key, p);
        }
        &self.pipelines[&key]
    }

    fn build_pipeline(&self, key: PipeKey) -> wgpu::RenderPipeline {
        let premultiplied = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
        };
        let target = [Some(wgpu::ColorTargetState {
            format: key.format,
            blend: key.blend.then_some(premultiplied),
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let multisample = wgpu::MultisampleState { count: key.samples, mask: !0, alpha_to_coverage_enabled: false };
        if key.kind == 2 {
            return self.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("overlay"),
                layout: Some(&self.overlay_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &self.overlay_shader,
                    entry_point: Some("vs"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::Always),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample,
                fragment: Some(wgpu::FragmentState {
                    module: &self.overlay_shader,
                    entry_point: Some("fs"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &target,
                }),
                multiview_mask: None,
                cache: None,
            });
        }
        let attrs0 = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3];
        let attrs1 = wgpu::vertex_attr_array![2 => Float32x2, 3 => Uint16x4, 4 => Float32x4];
        let buffers = [
            Some(wgpu::VertexBufferLayout { array_stride: 24, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attrs0 }),
            Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<Vertex1>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &attrs1,
            }),
        ];
        let cull = match key.cull {
            1 => Some(wgpu::Face::Back),
            2 => Some(wgpu::Face::Front),
            _ => None,
        };
        self.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("mtoon"),
            layout: Some(&self.scene_layout),
            vertex: wgpu::VertexState {
                module: &self.shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &buffers,
            },
            primitive: wgpu::PrimitiveState { cull_mode: cull, ..Default::default() },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH,
                depth_write_enabled: Some(key.depth_write),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample,
            fragment: Some(wgpu::FragmentState {
                module: &self.shader,
                entry_point: Some(if key.patch { "fs_alpha" } else { "fs_main" }),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &target,
            }),
            multiview_mask: None,
            cache: None,
        })
    }

    /// Draw order like three.js: opaque/mask by render order, then blended by render
    /// order and back to front. Each entry: (draw, material, outline).
    fn draw_list(ch: &Character, gm: &GpuModel, view_proj: Mat4) -> Vec<(usize, usize, bool)> {
        let model = &ch.vrm.model;
        let mut items: Vec<(bool, i32, f32, usize)> = Vec::new();
        for (i, d) in gm.draws.iter().enumerate() {
            let item = &model.draws[d.item];
            if !item.visible {
                continue;
            }
            let m = &model.materials[item.materials[0]];
            let blend = m.alpha_mode == AlphaMode::Blend;
            let z = (view_proj * model.scene.nodes[item.node].world.w_axis).z;
            items.push((blend, item.render_order, if blend { -z } else { i as f32 }, i));
        }
        items.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.total_cmp(&b.2)));
        let mut out = Vec::new();
        for (_, _, _, i) in items {
            let item = &model.draws[gm.draws[i].item];
            for (k, &mi) in item.materials.iter().enumerate() {
                out.push((i, mi, k > 0));
            }
        }
        out
    }

    fn scene_pass(&mut self, pass_key: (bool, wgpu::TextureFormat, u32), ch: &Character, view_proj: Mat4, pass: &mut wgpu::RenderPass<'_>) {
        let Some(gm) = self.model.take() else { return };
        let (patch, format, samples) = pass_key;
        pass.set_bind_group(0, if patch { &self.patch_frame_bg } else { &self.frame_bg }, &[]);
        for (di, mi, outline) in Self::draw_list(ch, &gm, view_proj) {
            let m = &ch.vrm.model.materials[mi];
            let key = PipeKey {
                kind: u8::from(outline),
                patch,
                cull: if outline { 2 } else { u8::from(!m.double_sided) },
                blend: m.transparent,
                depth_write: m.depth_write,
                format,
                samples,
            };
            let pipeline = self.pipeline(key).clone();
            let d = &gm.draws[di];
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(1, &gm.materials[mi].bg, &[]);
            pass.set_bind_group(2, if outline { &d.outline_bg } else { &d.surface_bg }, &[]);
            pass.set_vertex_buffer(0, d.vbuf0.slice(..));
            pass.set_vertex_buffer(1, d.vbuf1.slice(..));
            pass.set_index_buffer(d.ibuf.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..d.count, 0, 0..1);
        }
        self.model = Some(gm);
    }

    fn overlay_group(&mut self, o: &OverlayDraw<'_>, slot: usize) {
        while self.overlays.len() <= slot {
            self.overlays.push(Overlay {
                key: u64::MAX,
                tex: self.device.create_texture(&wgpu::TextureDescriptor {
                    label: None,
                    size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                }),
                buf: self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("quad"),
                    size: std::mem::size_of::<QuadU>() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }),
                bg: self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: None,
                    layout: &self.overlay_layout,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: self.frame_buf.as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&self.white) },
                        wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.linear_sampler) },
                    ],
                }),
            });
        }
        if self.overlays[slot].key != o.key {
            let img = o.image;
            let tex = self.device.create_texture_with_data(
                &self.queue,
                &wgpu::TextureDescriptor {
                    label: Some("overlay"),
                    size: wgpu::Extent3d { width: img.width, height: img.height, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                },
                wgpu::util::TextureDataOrder::LayerMajor,
                &img.rgba,
            );
            let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
            let ov = &mut self.overlays[slot];
            ov.bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("overlay"),
                layout: &self.overlay_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: ov.buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&view) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.linear_sampler) },
                ],
            });
            ov.tex = tex;
            ov.key = o.key;
        }
        self.queue.write_buffer(
            &self.overlays[slot].buf,
            0,
            bytemuck::bytes_of(&QuadU { rect: o.ndc, opacity: [o.opacity, 0.0, 0.0, 0.0] }),
        );
    }

    fn frame_uniform(cam: &Camera) -> FrameU {
        let light = Vec3::new(0.4, 1.0, 1.2).normalize();
        FrameU {
            view_proj: cam.view_proj.to_cols_array_2d(),
            view: cam.view.to_cols_array_2d(),
            light_dir: rgba4(light, 0.0),
            light_color: [1.0, 1.0, 1.0, 0.0],
            ambient: [0.45, 0.45, 0.45, 0.0],
            viewport: [cam.viewport.0, cam.viewport.1, 0.0, 0.0],
        }
    }

    /// Render one frame to the window. `patch` renders the hit-test patch as well (when
    /// the previous readback has finished).
    pub fn render(&mut self, ch: Option<&Character>, cam: &Camera, patch: Option<&Camera>, overlays: &[OverlayDraw<'_>]) {
        self.collect_patch();
        if let Some(ch) = ch {
            self.update_model(ch);
        }
        self.queue.write_buffer(&self.frame_buf, 0, bytemuck::bytes_of(&Self::frame_uniform(cam)));
        for (i, o) in overlays.iter().enumerate() {
            self.overlay_group(o, i);
        }
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.device, &self.config);
                return;
            }
            _ => return,
        };
        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut enc = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("frame") });
        let (format, samples) = (self.config.format, self.samples);
        let (msaa, depth) = (self.msaa.clone(), self.depth.clone());
        self.encode_main(&mut enc, &view, msaa.as_ref(), &depth, (format, samples), ch, cam, overlays.len());
        let did_patch = match (ch, patch) {
            (Some(ch), Some(pcam)) if self.patch.state.load(Ordering::Acquire) == 0 => {
                self.encode_patch(&mut enc, ch, pcam);
                true
            }
            _ => false,
        };
        self.queue.submit([enc.finish()]);
        if did_patch {
            let state = self.patch.state.clone();
            state.store(1, Ordering::Release);
            self.patch
                .readback
                .slice(..)
                .map_async(wgpu::MapMode::Read, move |r| state.store(if r.is_ok() { 2 } else { 0 }, Ordering::Release));
        }
        self.queue.present(frame);
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_main(
        &mut self,
        enc: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        msaa: Option<&wgpu::TextureView>,
        depth: &wgpu::TextureView,
        (format, samples): (wgpu::TextureFormat, u32),
        ch: Option<&Character>,
        cam: &Camera,
        overlay_count: usize,
    ) {
        let (view, resolve) = match msaa {
            Some(m) => (m, Some(target)),
            None => (target, None),
        };
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("main"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: resolve,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Discard }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        if let Some(ch) = ch {
            self.scene_pass((false, format, samples), ch, cam.view_proj, &mut pass);
        }
        let key = PipeKey { kind: 2, patch: false, cull: 0, blend: true, depth_write: false, format, samples };
        let pipeline = self.pipeline(key).clone();
        for o in &self.overlays[..overlay_count.min(self.overlays.len())] {
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &o.bg, &[]);
            pass.draw(0..4, 0..1);
        }
    }

    fn encode_patch(&mut self, enc: &mut wgpu::CommandEncoder, ch: &Character, cam: &Camera) {
        self.queue.write_buffer(&self.patch_frame_buf, 0, bytemuck::bytes_of(&Self::frame_uniform(cam)));
        let (view, depth) = (self.patch.view.clone(), self.patch.depth.clone());
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("hit patch"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Discard }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            self.scene_pass((true, PATCH_FORMAT, 1), ch, cam.view_proj, &mut pass);
        }
        enc.copy_texture_to_buffer(
            self.patch.tex.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &self.patch.readback,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(PATCH * 4), rows_per_image: Some(PATCH) },
            },
            wgpu::Extent3d { width: PATCH, height: PATCH, depth_or_array_layers: 1 },
        );
    }

    fn collect_patch(&mut self) {
        let _ = self.device.poll(wgpu::PollType::Poll);
        if self.patch.state.load(Ordering::Acquire) == 2 {
            {
                self.patch.latest.clear();
                if let Ok(data) = self.patch.readback.slice(..).get_mapped_range() {
                    self.patch.latest.extend_from_slice(&data);
                }
            }
            self.patch.readback.unmap();
            self.patch.state.store(0, Ordering::Release);
        }
    }

    /// Latest hit-test patch (RGBA rows from the top), possibly a few frames old.
    #[must_use]
    pub fn patch(&self) -> &[u8] {
        &self.patch.latest
    }

    /// Render the current frame offscreen and save it as a PNG (self-test).
    pub fn screenshot(
        &mut self,
        ch: Option<&Character>,
        cam: &Camera,
        overlays: &[OverlayDraw<'_>],
        path: &std::path::Path,
    ) -> anyhow::Result<()> {
        let (w, h) = (self.config.width, self.config.height);
        let (tex, view) = color_view(&self.device, w, h, 1, SHOT_FORMAT, wgpu::TextureUsages::COPY_SRC);
        let msaa = (self.samples > 1).then(|| color_view(&self.device, w, h, self.samples, SHOT_FORMAT, wgpu::TextureUsages::empty()).1);
        let depth = depth_view(&self.device, w, h, self.samples);
        if let Some(ch) = ch {
            self.update_model(ch);
        }
        self.queue.write_buffer(&self.frame_buf, 0, bytemuck::bytes_of(&Self::frame_uniform(cam)));
        for (i, o) in overlays.iter().enumerate() {
            self.overlay_group(o, i);
        }
        let row = (w * 4).next_multiple_of(256);
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("screenshot"),
            size: u64::from(row * h),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut enc = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("screenshot") });
        self.encode_main(&mut enc, &view, msaa.as_ref(), &depth, (SHOT_FORMAT, self.samples), ch, cam, overlays.len());
        enc.copy_texture_to_buffer(
            tex.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buf,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(h) },
            },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        self.queue.submit([enc.finish()]);
        buf.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        self.device.poll(wgpu::PollType::wait_indefinitely())?;
        let data = buf.slice(..).get_mapped_range()?;
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            let start = (y * row) as usize;
            px.extend_from_slice(&data[start..start + (w * 4) as usize]);
        }
        drop(data);
        buf.unmap();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        image::save_buffer(path, &px, w, h, image::ExtendedColorType::Rgba8)?;
        Ok(())
    }
}

fn material_uniform(m: &Material) -> MaterialU {
    let mut uv_xform = [[0.0; 4]; 18];
    let slots = [
        &m.map,
        &m.shade_multiply_texture,
        &m.shading_shift_texture,
        &m.normal_map,
        &m.emissive_map,
        &m.matcap_texture,
        &m.rim_multiply_texture,
        &m.outline_width_multiply_texture,
        &m.uv_animation_mask_texture,
    ];
    for (i, s) in slots.iter().enumerate() {
        let t = s.map_or(glam::Mat3::IDENTITY, |s| s.transform.matrix());
        // Rows of the 3×3 UV matrix.
        uv_xform[i * 2] = [t.x_axis.x, t.y_axis.x, t.z_axis.x, 0.0];
        uv_xform[i * 2 + 1] = [t.x_axis.y, t.y_axis.y, t.z_axis.y, 0.0];
    }
    let shading = match m.shading {
        Shading::MToon => 0.0,
        Shading::Unlit => 1.0,
        Shading::Standard => 2.0,
    };
    let alpha = match m.alpha_mode {
        AlphaMode::Opaque => 0.0,
        AlphaMode::Mask => 1.0,
        AlphaMode::Blend => 2.0,
    };
    let width_mode = match m.outline_width_mode {
        OutlineWidthMode::None => 0.0,
        OutlineWidthMode::WorldCoordinates => 1.0,
        OutlineWidthMode::ScreenCoordinates => 2.0,
    };
    MaterialU {
        color: rgba4(m.color, m.opacity),
        shade: rgba4(m.shade_color_factor, m.shading_shift_factor),
        emissive: rgba4(m.emissive * m.emissive_intensity, m.alpha_test),
        matcap: rgba4(m.matcap_factor, m.shading_toony_factor),
        rim: rgba4(m.parametric_rim_color_factor, m.rim_lighting_mix_factor),
        rim_params: [
            m.parametric_rim_fresnel_power_factor,
            m.parametric_rim_lift_factor,
            m.gi_equalization_factor,
            m.shading_shift_texture_scale,
        ],
        outline: rgba4(m.outline_color_factor, m.outline_lighting_mix_factor),
        params: [m.outline_width_factor, width_mode, shading, alpha],
        uv_anim: [
            m.uv_animation_scroll_x_offset,
            m.uv_animation_scroll_y_offset,
            m.uv_animation_rotation_phase,
            f32::from(u8::from(m.normal_map.is_some())),
        ],
        normal_scale: [m.normal_scale.x, m.normal_scale.y, 0.0, 0.0],
        uv_xform,
    }
}
