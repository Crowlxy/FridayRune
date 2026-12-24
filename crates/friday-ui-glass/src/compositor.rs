//! Rune `Compositor<S>` driving Friday's in-UI translucent Liquid Glass surfaces via
//! `Renderer::draw_with_backdrop` (zero DXGI capture, zero second GPU device, zero idle overhead).

use std::cell::RefCell;
use std::num::NonZeroU64;
use std::rc::{Rc, Weak};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use bytemuck::{Pod, Zeroable};
use rune::compose::{CacheTrim, Compositor, DeviceKey, Frame, GpuHandle};
use rune::render::{EffectPhase, EffectSite};
use rune::wgpu;

/// `El::effect(MARK_GLASS_REGULAR).effect_backdrop(true)` — controls, cards, pills, toolbars
/// (matched to `rust-glass` `Material::REGULAR`).
pub const MARK_GLASS_REGULAR: u32 = 0xF201;
/// `El::effect(MARK_GLASS_THICK).effect_backdrop(true)` — menus, popovers, Quick Look, dialogs
/// (matched to `rust-glass` `Material::THICK`).
pub const MARK_GLASS_THICK: u32 = 0xF202;
/// `El::effect(MARK_GLASS_CLEAR).effect_backdrop(true)` — clear optical glass lenses & badges
/// (matched to `rust-glass` `Material::CLEAR`).
pub const MARK_GLASS_CLEAR: u32 = 0xF203;

const PYRAMID_MIPS: u32 = 4;
const MAX_GLASS_SLOTS: usize = 32;
const UNIFORM_STRIDE: u32 = 256;
const SHADER_WGSL: &str = include_str!("glass.wgsl");
/// Longest the UI thread waits for a pipeline build already running on the worker: for its result
/// when a glass slot needs it, or for it to let go of the device when the last window releases it.
const PIPELINE_WAIT: Duration = Duration::from_secs(2);

/// Computes a tight device-pixel scissor rectangle `[x, y, w, h]` covering a glass element plus
/// its drop-shadow extent, clipped to the active render pass target (`target_size`).
/// Returns `None` when the glass rect lies completely outside the render target.
fn glass_scissor_rect(
    rect: [f32; 4],
    shadow_radius: f32,
    shadow_y: f32,
    origin: [f32; 2],
    target_size: [u32; 2],
) -> Option<[u32; 4]> {
    if target_size[0] == 0 || target_size[1] == 0 {
        return None;
    }
    let margin = shadow_radius * 1.8 + shadow_y.abs() + 4.0;
    let max_x = target_size[0] as f32;
    let max_y = target_size[1] as f32;
    let x0 = (rect[0] - margin - origin[0]).floor().clamp(0.0, max_x) as u32;
    let y0 = (rect[1] - margin - origin[1]).floor().clamp(0.0, max_y) as u32;
    let x1 = (rect[0] + rect[2] + margin - origin[0])
        .ceil()
        .clamp(0.0, max_x) as u32;
    let y1 = (rect[1] + rect[3] + margin - origin[1])
        .ceil()
        .clamp(0.0, max_y) as u32;
    let w = x1.saturating_sub(x0);
    let h = y1.saturating_sub(y0);
    if w == 0 || h == 0 {
        None
    } else {
        Some([x0, y0, w, h])
    }
}

/// Helper to pack per-element glass hints into `El::effect_data([f32; 4])`.
/// - `radius_pt`: logical corner radius in points (`0.0` falls back to element's own `radii[0]`)
/// - `dark`: `true` for dark glass, `false` for light glass
/// - `tint_alpha`: optional subtle neutral/brand tint overlay (`0.0..=0.5`)
/// - `brightness`: subtle hover/press brighten boost (`0.0..=0.2`)
#[inline]
pub const fn pack_glass_data(
    radius_pt: f32,
    dark: bool,
    tint_alpha: f32,
    brightness: f32,
) -> [f32; 4] {
    pack_glass_data_flags(
        radius_pt,
        GlassFlags {
            dark,
            reduce_transparency: false,
            increase_contrast: false,
        },
        tint_alpha,
        brightness,
    )
}

/// Per-slot flags carried in `effect_data[1]` as a small bitfield (exact in `f32`).
///
/// They travel with the `El` (not through [`GlassStateProvider`]) on purpose: the compositor keeps
/// Rune's partial-damage path (`draws_own() == false`), so a preference change only repaints the
/// glass slots if the slot's own `effect_data` changes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GlassFlags {
    /// Dark glass (otherwise light).
    pub dark: bool,
    /// The system asks for reduced transparency: glass becomes a near-opaque frosted slab.
    pub reduce_transparency: bool,
    /// The system asks for more contrast: glass gets a stronger, continuous edge.
    pub increase_contrast: bool,
}

impl GlassFlags {
    const DARK: u32 = 1;
    const REDUCE_TRANSPARENCY: u32 = 2;
    const INCREASE_CONTRAST: u32 = 4;

    /// The bitfield stored in `effect_data[1]`.
    pub const fn bits(self) -> u32 {
        (self.dark as u32 * Self::DARK)
            | (self.reduce_transparency as u32 * Self::REDUCE_TRANSPARENCY)
            | (self.increase_contrast as u32 * Self::INCREASE_CONTRAST)
    }

    /// Decodes `effect_data[1]`. `None` means "no explicit flags": use the provider's default
    /// theme (the original `0.0` encoding). A negative value forces light glass (legacy encoding).
    fn decode(raw: f32) -> Option<Self> {
        if raw < -0.5 {
            return Some(Self::default());
        }
        let bits = raw.round().max(0.0) as u32;
        if bits == 0 {
            return None;
        }
        Some(Self {
            dark: bits & Self::DARK != 0,
            reduce_transparency: bits & Self::REDUCE_TRANSPARENCY != 0,
            increase_contrast: bits & Self::INCREASE_CONTRAST != 0,
        })
    }
}

/// Like [`pack_glass_data`], with the accessibility flags of [`GlassFlags`] in the same slot.
#[inline]
pub const fn pack_glass_data_flags(
    radius_pt: f32,
    flags: GlassFlags,
    tint_alpha: f32,
    brightness: f32,
) -> [f32; 4] {
    [radius_pt, flags.bits() as f32, tint_alpha, brightness]
}

/// Minimal state hook so the compositor knows the current default theme.
pub trait GlassStateProvider {
    fn ui_glass_dark(&self, system_dark: bool) -> bool;
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct GlassUniforms {
    rect: [f32; 4],
    viewport: [f32; 4],
    lens: [f32; 4],
    optics: [f32; 4],
    face: [f32; 4],
    rim_cfg: [f32; 4],
    light_cfg: [f32; 4],
    shadow_cfg: [f32; 4],
    tint: [f32; 4],
    extra: [f32; 4],
    alpha_cfg: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct CopyParams {
    srgb_input: f32,
    dst_w: f32,
    dst_h: f32,
    pad2: f32,
}

#[derive(Clone, Copy)]
struct Preset {
    refraction: f32,
    depth: f32,
    outer_refraction: f32,
    outer_depth: f32,
    dispersion: f32,
    blur: f32,
    magnify: f32,
    light_range: (f32, f32),
    dark_range: (f32, f32),
    saturation: f32,
    rim: f32,
    rim_width: f32,
    rim_base: f32,
    /// Light-mode outline hairline strength (cool slate, 1px). Ignored in dark mode.
    edge_def: f32,
    light_spill: f32,
    inner_glow: f32,
    /// Light-mode shoulder shade on the curved bevel (thickness cue). Ignored in dark mode.
    bevel_shade: f32,
    shadow: f32,
    shadow_radius: f32,
    shadow_y: f32,
    shadow_tint: f32,
    body_opacity: f32,
    /// How far reduced transparency turns this material into a solid slab, `0.0..=1.0`
    /// (`rust-glass` `glass_tint_response`): `0.0` keeps a lens fully clear.
    tint_response: f32,
}

impl Preset {
    // Apple Liquid Glass HIG (`liquid-glass.md`, `materials.md`):
    // Clean backdrop blur, mild saturation boost (1.28-1.36x), smooth curved refraction,
    // crisp luminous hairline rim — ZERO muddy dark inner border, ZERO rainbow smudge.
    const REGULAR: Self = Self {
        refraction: 20.0,
        depth: 14.0,
        outer_refraction: 3.5,
        outer_depth: 4.0,
        dispersion: 0.035,
        blur: 6.5,
        magnify: 1.022,
        light_range: (0.60, 1.0),
        dark_range: (0.07, 0.48),
        saturation: 1.34,
        rim: 0.56,
        rim_width: 0.72,
        rim_base: 0.24,
        edge_def: 0.16,
        light_spill: 0.16,
        inner_glow: 0.06,
        bevel_shade: 0.55,
        shadow: 0.16,
        shadow_radius: 16.0,
        shadow_y: 5.0,
        shadow_tint: 0.24,
        body_opacity: 0.30,
        tint_response: 1.0,
    };

    // Elevated Liquid Glass (`THICK` — menus, popovers, Quick Look, dialogs):
    // Clean, luminous frosted glass with smooth shoulder refraction and crisp hairline edge.
    const THICK: Self = Self {
        refraction: 28.0,
        depth: 20.0,
        outer_refraction: 4.2,
        outer_depth: 4.8,
        dispersion: 0.04,
        blur: 11.5,
        magnify: 1.02,
        light_range: (0.66, 1.0),
        dark_range: (0.065, 0.42),
        saturation: 1.40,
        rim: 0.60,
        rim_width: 0.76,
        rim_base: 0.26,
        edge_def: 0.18,
        light_spill: 0.18,
        inner_glow: 0.065,
        bevel_shade: 0.60,
        shadow: 0.26,
        shadow_radius: 28.0,
        shadow_y: 10.0,
        shadow_tint: 0.24,
        body_opacity: 0.64,
        tint_response: 1.0,
    };

    // Clear optical glass (`CLEAR` — active segments & controls over rich media):
    // Highly translucent with crisp hairline highlight and minimal frost.
    const CLEAR: Self = Self {
        refraction: 22.0,
        depth: 14.0,
        outer_refraction: 3.6,
        outer_depth: 3.8,
        dispersion: 0.055,
        blur: 1.2,
        magnify: 1.03,
        light_range: (0.14, 1.0),
        dark_range: (0.04, 0.86),
        saturation: 1.26,
        rim: 0.60,
        rim_width: 0.70,
        rim_base: 0.22,
        edge_def: 0.14,
        light_spill: 0.14,
        inner_glow: 0.055,
        bevel_shade: 0.50,
        shadow: 0.14,
        shadow_radius: 12.0,
        shadow_y: 4.0,
        shadow_tint: 0.26,
        body_opacity: 0.16,
        // A lens stays recognisably clear, but still frosts part of the way.
        tint_response: 0.5,
    };

    fn for_mark(mark: u32) -> Option<Self> {
        match mark {
            MARK_GLASS_REGULAR => Some(Self::REGULAR),
            MARK_GLASS_THICK => Some(Self::THICK),
            MARK_GLASS_CLEAR => Some(Self::CLEAR),
            _ => None,
        }
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// A preset adjusted for the system's reduced-transparency / increased-contrast preferences
/// (`rust-glass` `paint.rs`: `solid_ui` pulls the face towards a solid slab and thickens the blur;
/// `increase_contrast` strengthens the edge).
#[derive(Clone, Copy, Debug, PartialEq)]
struct A11yTuning {
    /// `0.0` (translucent) .. `~0.9` (solid slab).
    solid: f32,
    /// Face luminance range `(lo, hi)` before the shader's saturation / tint.
    face: (f32, f32),
    /// Backdrop blur in points.
    blur: f32,
    /// Multiplier on chromatic dispersion (a solid slab shows no colour fringe).
    dispersion_scale: f32,
    rim: f32,
    rim_base: f32,
    rim_width: f32,
    edge_def: f32,
    bevel_shade: f32,
    /// Multiplier on the drop-shadow strength.
    shadow_scale: f32,
}

impl A11yTuning {
    fn resolve(p: &Preset, dark: bool, flags: GlassFlags) -> Self {
        let (lo, hi) = if dark { p.dark_range } else { p.light_range };
        let mut t = Self {
            solid: 0.0,
            face: (lo, hi),
            blur: p.blur,
            dispersion_scale: 1.0,
            rim: p.rim,
            rim_base: p.rim_base,
            rim_width: p.rim_width,
            edge_def: p.edge_def,
            bevel_shade: p.bevel_shade,
            shadow_scale: 1.0,
        };
        if flags.reduce_transparency {
            let response = p.tint_response.clamp(0.0, 1.0);
            let solid = response * 0.9;
            // Same targets as `rust-glass`: near-white slab in light, near-black slab in dark.
            let (target_lo, target_hi) = if dark { (0.13, 0.18) } else { (0.97, 1.0) };
            t.solid = solid;
            t.face = (lerp(lo, target_lo, solid), lerp(hi, target_hi, solid));
            t.blur = p.blur + 12.0 * response;
            t.dispersion_scale = 1.0 - solid;
        }
        if flags.increase_contrast && p.rim > 0.0 {
            t.rim = (p.rim + 0.3).min(1.0);
            // A continuous edge on every side instead of only the lit corners.
            t.rim_base = p.rim_base.max(0.55);
            t.rim_width = p.rim_width * 1.5;
            t.edge_def = (p.edge_def + 0.5).min(0.9);
            t.bevel_shade = (p.bevel_shade + 0.2).min(1.0);
            t.shadow_scale = 1.5;
        }
        t
    }
}

struct PyramidTarget {
    size: (u32, u32),
    pyramid_full_view: wgpu::TextureView,
    pyramid_mip_views: Vec<wgpu::TextureView>,
    down_bgs: Vec<wgpu::BindGroup>,
    backdrops: [Option<BackdropBindings>; 2],
}

struct BackdropBindings {
    view: wgpu::TextureView,
    srgb_blend: bool,
    copy_bg: wgpu::BindGroup,
    glass_bg: wgpu::BindGroup,
}

/// What a pipeline build needs the device for, one short borrow at a time, so a build on the worker
/// can stop between two pipelines. `None` once the build must stop (cancelled, or device gone).
trait BuildStages {
    fn run<R>(&self, stage: impl FnOnce(&wgpu::Device) -> R) -> Option<R>;
}

/// Builds in place on the UI thread: never stops early.
struct InPlace<'a>(&'a wgpu::Device);

impl BuildStages for InPlace<'_> {
    fn run<R>(&self, stage: impl FnOnce(&wgpu::Device) -> R) -> Option<R> {
        Some(stage(self.0))
    }
}

/// Builds on the warm-up worker, borrowing Rune's device for each stage only.
struct OnWorker<'a> {
    gpu: GpuHandle,
    cell: &'a BuildCell<SharedPipelines>,
}

impl BuildStages for OnWorker<'_> {
    fn run<R>(&self, stage: impl FnOnce(&wgpu::Device) -> R) -> Option<R> {
        if self.cell.is_cancelled() {
            return None;
        }
        self.gpu.with(|device, _| stage(device))
    }
}

/// Everything immutable a glass draw needs, shared by every window on the same device and surface
/// format. Compiling it takes ~190 ms (WGSL → HLSL → FXC), almost all of the first glass frame.
struct SharedPipelines {
    format: wgpu::TextureFormat,
    shader: wgpu::ShaderModule,
    sampler: wgpu::Sampler,
    copy_bgl: wgpu::BindGroupLayout,
    copy_pipe: wgpu::RenderPipeline,
    down_pipe: wgpu::RenderPipeline,
    glass_bgl: wgpu::BindGroupLayout,
    glass_pl: wgpu::PipelineLayout,
    glass_pipe: wgpu::RenderPipeline,
}

impl SharedPipelines {
    fn build(stages: &impl BuildStages, format: wgpu::TextureFormat) -> Option<Self> {
        #[cfg(feature = "bench")]
        friday_core::bench::record("glass_gpu_init_begin", friday_core::bench::Detail::None);
        let built = Self::build_stages(stages, format);
        #[cfg(feature = "bench")]
        friday_core::bench::record("glass_gpu_init_end", friday_core::bench::Detail::None);
        built
    }

    fn build_stages(stages: &impl BuildStages, format: wgpu::TextureFormat) -> Option<Self> {
        let (shader, sampler) = stages.run(|device| {
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("friday-ui-glass"),
                source: wgpu::ShaderSource::Wgsl(SHADER_WGSL.into()),
            });
            (shader, make_sampler(device))
        })?;
        let (copy_bgl, copy_pl) = stages.run(make_copy_layouts)?;
        let (glass_bgl, glass_pl) = stages.run(make_glass_layouts)?;
        let copy_pipe = stages.run(|device| {
            make_copy_pipe(
                device,
                &shader,
                &copy_pl,
                "fs_copy_srgb",
                "friday-ui-glass-copy-pipe",
            )
        })?;
        let down_pipe = stages.run(|device| {
            make_copy_pipe(
                device,
                &shader,
                &copy_pl,
                "fs_downsample",
                "friday-ui-glass-down-pipe",
            )
        })?;
        let glass_pipe = stages.run(|device| {
            make_glass_pipe(device, &shader, &glass_pl, format, "friday-ui-glass-pipe")
        })?;
        Some(Self {
            format,
            shader,
            sampler,
            copy_bgl,
            copy_pipe,
            down_pipe,
            glass_bgl,
            glass_pl,
            glass_pipe,
        })
    }
}

fn make_sampler(device: &wgpu::Device) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("friday-ui-glass-sampler"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        address_mode_w: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        ..Default::default()
    })
}

fn make_copy_layouts(device: &wgpu::Device) -> (wgpu::BindGroupLayout, wgpu::PipelineLayout) {
    let copy_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("friday-ui-glass-copy-bgl"),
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
                    min_binding_size: NonZeroU64::new(size_of::<CopyParams>() as u64),
                },
                count: None,
            },
        ],
    });

    let copy_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("friday-ui-glass-copy-pl"),
        bind_group_layouts: &[Some(&copy_bgl)],
        immediate_size: 0,
    });
    (copy_bgl, copy_pl)
}

fn make_glass_layouts(device: &wgpu::Device) -> (wgpu::BindGroupLayout, wgpu::PipelineLayout) {
    let glass_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("friday-ui-glass-bgl"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: NonZeroU64::new(size_of::<GlassUniforms>() as u64),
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
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
        ],
    });

    let glass_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("friday-ui-glass-pl"),
        bind_group_layouts: &[Some(&glass_bgl)],
        immediate_size: 0,
    });
    (glass_bgl, glass_pl)
}

fn make_copy_pipe(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    copy_pl: &wgpu::PipelineLayout,
    entry: &'static str,
    label: &'static str,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(copy_pl),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_fullscreen"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Rgba8Unorm,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn make_glass_pipe(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    glass_pl: &wgpu::PipelineLayout,
    target_format: wgpu::TextureFormat,
    label: &'static str,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(glass_pl),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_fullscreen"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_glass"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: target_format,
                // Shader composites drop shadow & translucent glass directly against the
                // captured backdrop so translucent glass over Windows 11 Acrylic never
                // bleeds unblurred rows back through.
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// One window's glass resources: the shared pipelines plus everything it writes to or sizes.
struct GpuResources {
    shared: Arc<SharedPipelines>,
    copy_params_srgb: wgpu::Buffer,
    copy_params_linear: wgpu::Buffer,
    /// Created lazily only when a glass slot actually draws inside an isolated `Rgba16Float` layer.
    glass_pipe_f16: Option<wgpu::RenderPipeline>,
    uniform_buf: wgpu::Buffer,
    /// Size-dependent backdrop blur pyramid; rebuilt on resize without recompiling pipelines and
    /// dropped whenever no glass slot is visible.
    pyramid: Option<PyramidTarget>,
}

impl GpuResources {
    fn new(device: &wgpu::Device, shared: Arc<SharedPipelines>) -> Self {
        let uniform = |label: &'static str, size: u64| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        Self {
            shared,
            copy_params_srgb: uniform("friday-ui-glass-copy-srgb", size_of::<CopyParams>() as u64),
            copy_params_linear: uniform(
                "friday-ui-glass-copy-linear",
                size_of::<CopyParams>() as u64,
            ),
            glass_pipe_f16: None,
            uniform_buf: uniform(
                "friday-ui-glass-uniform-ring",
                (MAX_GLASS_SLOTS as u64) * u64::from(UNIFORM_STRIDE),
            ),
            pyramid: None,
        }
    }

    fn ensure_pyramid(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, size: (u32, u32)) {
        if self.pyramid.as_ref().is_some_and(|p| p.size == size) {
            return;
        }
        self.pyramid = None;
        let w = (size.0 / 2).max(2);
        let h = (size.1 / 2).max(2);
        queue.write_buffer(
            &self.copy_params_srgb,
            0,
            bytemuck::bytes_of(&CopyParams {
                srgb_input: 1.0,
                dst_w: w as f32,
                dst_h: h as f32,
                pad2: 0.0,
            }),
        );
        queue.write_buffer(
            &self.copy_params_linear,
            0,
            bytemuck::bytes_of(&CopyParams {
                srgb_input: 0.0,
                dst_w: w as f32,
                dst_h: h as f32,
                pad2: 0.0,
            }),
        );

        let max_mips = (w.max(h).ilog2() + 1).min(PYRAMID_MIPS);
        let pyramid_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("friday-ui-glass-pyramid"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: max_mips,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let pyramid_full_view = pyramid_tex.create_view(&Default::default());
        let pyramid_mip_views: Vec<wgpu::TextureView> = (0..max_mips)
            .map(|mip| {
                pyramid_tex.create_view(&wgpu::TextureViewDescriptor {
                    base_mip_level: mip,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();

        // Bind groups for downsampling mip (i-1) -> mip i
        let mut down_bgs = Vec::with_capacity((max_mips - 1) as usize);
        for mip in 1..max_mips as usize {
            down_bgs.push(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("friday-ui-glass-down-bg"),
                layout: &self.shared.copy_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&pyramid_mip_views[mip - 1]),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.shared.sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: self.copy_params_linear.as_entire_binding(),
                    },
                ],
            }));
        }

        self.pyramid = Some(PyramidTarget {
            size,
            pyramid_full_view,
            pyramid_mip_views,
            down_bgs,
            backdrops: [None, None],
        });
    }

    fn drop_backdrops(&mut self) -> bool {
        let Some(pyramid) = self.pyramid.as_mut() else {
            return false;
        };
        let mut dropped = false;
        for slot in &mut pyramid.backdrops {
            dropped |= slot.take().is_some();
        }
        dropped
    }

    fn drop_pyramid_and_optional(&mut self) -> bool {
        let dropped_pyramid = self.pyramid.take().is_some();
        let dropped_f16 = self.glass_pipe_f16.take().is_some();
        dropped_pyramid || dropped_f16
    }

    fn ensure_f16_pipe(&mut self, device: &wgpu::Device) {
        if self.glass_pipe_f16.is_some() {
            return;
        }
        #[cfg(feature = "bench")]
        friday_core::bench::record("glass_f16_init_begin", friday_core::bench::Detail::None);
        self.glass_pipe_f16 = Some(make_glass_pipe(
            device,
            &self.shared.shader,
            &self.shared.glass_pl,
            wgpu::TextureFormat::Rgba16Float,
            "friday-ui-glass-pipe-f16",
        ));
        #[cfg(feature = "bench")]
        friday_core::bench::record("glass_f16_init_end", friday_core::bench::Detail::None);
    }

    fn bind_backdrop(
        &mut self,
        device: &wgpu::Device,
        backdrop: &wgpu::TextureView,
        index: usize,
        srgb_blend: bool,
    ) {
        let pyramid = self.pyramid.as_mut().expect("pyramid initialized");
        if pyramid.backdrops[index]
            .as_ref()
            .is_some_and(|cached| &cached.view == backdrop && cached.srgb_blend == srgb_blend)
        {
            return;
        }
        let params_buf = if srgb_blend {
            &self.copy_params_srgb
        } else {
            &self.copy_params_linear
        };
        let copy_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("friday-ui-glass-copy-bg"),
            layout: &self.shared.copy_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(backdrop),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.shared.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: params_buf.as_entire_binding(),
                },
            ],
        });

        let glass_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("friday-ui-glass-bg"),
            layout: &self.shared.glass_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.uniform_buf,
                        offset: 0,
                        size: NonZeroU64::new(size_of::<GlassUniforms>() as u64),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&pyramid.pyramid_full_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.shared.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(backdrop),
                },
            ],
        });

        pyramid.backdrops[index] = Some(BackdropBindings {
            view: backdrop.clone(),
            srgb_blend,
            copy_bg,
            glass_bg,
        });
    }

    #[allow(unsafe_code)]
    fn build_pyramid_from_backdrop(&self, encoder: &mut wgpu::CommandEncoder, index: usize) {
        let pyramid = self.pyramid.as_ref().expect("pyramid initialized");
        let bindings = pyramid.backdrops[index].as_ref().expect("backdrop bound");
        // SAFETY: Each fullscreen triangle writes every mip texel, with no blending or discard.
        let load = wgpu::LoadOp::DontCare(unsafe { wgpu::LoadOpDontCare::enabled() });

        // Downsample into mip 0 in perceptual sRGB.
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("friday-ui-glass-copy-mip0"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &pyramid.pyramid_mip_views[0],
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.shared.copy_pipe);
            pass.set_bind_group(0, &bindings.copy_bg, &[]);
            pass.draw(0..3, 0..1);
        }

        // Passes 1..N: tent-filter downsample pyramid (identical to rust-glass blur.wgsl)
        for (idx, target_view) in pyramid.pyramid_mip_views.iter().skip(1).enumerate() {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("friday-ui-glass-downsample"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.shared.down_pipe);
            pass.set_bind_group(0, &pyramid.down_bgs[idx], &[]);
            pass.draw(0..3, 0..1);
        }
    }

    fn build_uniforms(
        &self,
        site: &EffectSite<'_>,
        preset: Preset,
        default_dark: bool,
    ) -> GlassUniforms {
        let pyramid = self.pyramid.as_ref().expect("pyramid initialized");
        let ppp = site.scale.max(1.0);
        let radius_px = if site.data[0] > 0.0 {
            site.data[0] * ppp
        } else if site.instance.radii[0] > 0.0 {
            site.instance.radii[0]
        } else {
            14.0 * ppp
        };
        let flags = GlassFlags::decode(site.data[1]);
        let dark = flags.map_or(default_dark, |f| f.dark);
        let tune = A11yTuning::resolve(&preset, dark, flags.unwrap_or_default());
        let tint_a = site.data[2].clamp(0.0, 0.75);
        let brightness = site.data[3].clamp(0.0, 0.25);

        let (face_lo, face_hi) = tune.face;
        // Match rust-glass `paint.rs`: curved bevel cannot exceed the element's half-size, so small
        // pills (`28pt` tall) scale down bevel depth & bend proportionally instead of washing out.
        let min_half_pt = (site.instance.rect[2].min(site.instance.rect[3]) * 0.5) / ppp;
        let k = ((min_half_pt * 0.92) / preset.depth.max(0.1)).clamp(0.25, 1.0);
        let thickness = if dark { 1.12 } else { 1.0 };
        let depth_px = preset.depth * k * thickness * ppp;
        let refraction_px = preset.refraction * k.max(0.35) * thickness * ppp;
        let outer_depth_px = preset.outer_depth * k * thickness * ppp;
        let outer_refraction_px = preset.outer_refraction * k * thickness * ppp;
        // Match rust-glass `paint.rs` dark-mode attenuation (and Apple Liquid Glass dark discipline):
        // directional top/corner specular catches cleanly like cut crystal while unlit sides stay quiet
        // and inner glow never creates milky fog.
        let rim_strength = if dark { tune.rim * 0.76 } else { tune.rim };
        let rim_base = if dark {
            tune.rim_base * 0.55
        } else {
            tune.rim_base
        };
        let inner_glow = if dark {
            preset.inner_glow * 0.55
        } else {
            preset.inner_glow
        };

        // Subtle neutral glass tint in sRGB when tint_a > 0 (crisp obsidian dark / studio frost light)
        let tint_rgb = if dark {
            [0.055, 0.060, 0.075]
        } else {
            [0.97, 0.975, 0.99]
        };

        GlassUniforms {
            rect: site.instance.rect,
            // Rune's `EffectSite::backdrop` is always full-window sized and populated at `origin`
            viewport: [pyramid.size.0 as f32, pyramid.size.1 as f32, ppp, radius_px],
            lens: [refraction_px, depth_px, outer_refraction_px, outer_depth_px],
            optics: [
                // Light glass shows less content to bend, so its chromatic fringe is stronger.
                preset.dispersion * if dark { 1.0 } else { 1.7 } * tune.dispersion_scale,
                tune.blur * ppp,
                preset.magnify,
                site.opacity,
            ],
            face: [
                face_lo,
                face_hi,
                preset.saturation,
                if dark { 1.0 } else { 0.0 },
            ],
            rim_cfg: [
                rim_strength,
                tune.rim_width * ppp,
                rim_base,
                if dark { 0.0 } else { tune.edge_def },
            ],
            light_cfg: [
                preset.light_spill,
                inner_glow,
                if dark { 0.0 } else { tune.bevel_shade },
                if site.srgb_blend { 1.0 } else { 0.0 },
            ],
            shadow_cfg: [
                preset.shadow * if dark { 1.15 } else { 1.0 } * tune.shadow_scale,
                preset.shadow_radius * k.max(0.55) * ppp,
                preset.shadow_y * k.max(0.55) * ppp,
                preset.shadow_tint,
            ],
            tint: [tint_rgb[0], tint_rgb[1], tint_rgb[2], tint_a],
            extra: [
                site.origin[0],
                site.origin[1],
                (pyramid.pyramid_mip_views.len().saturating_sub(1)) as f32,
                brightness,
            ],
            // Light glass keeps less body so the lens reads translucent, not matte white.
            // Reduced transparency raises the body towards fully opaque.
            alpha_cfg: [
                lerp(
                    preset.body_opacity * if dark { thickness } else { 0.82 },
                    1.0,
                    (tune.solid / 0.9).clamp(0.0, 1.0),
                ),
                0.0,
                0.0,
                0.0,
            ],
        }
    }
}

/// Where one pipeline build stands.
enum BuildState<T> {
    /// A worker is on it. `cancelled`: nobody wants the result any more.
    Building {
        cancelled: bool,
    },
    Ready(Arc<T>),
    /// It panicked, was cancelled, lost its device, or its result was released.
    Failed,
}

/// The hand-over point between the build worker and the UI thread. Leaving `Building` also means
/// the worker holds nothing made on the device any more, except through `Ready`.
struct BuildCell<T> {
    state: Mutex<BuildState<T>>,
    settled: Condvar,
}

impl<T> BuildCell<T> {
    fn new(state: BuildState<T>) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(state),
            settled: Condvar::new(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, BuildState<T>> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn is_cancelled(&self) -> bool {
        matches!(*self.lock(), BuildState::Building { cancelled: true })
    }

    /// Whether the cell holds, or will hold, a result.
    fn is_usable(&self) -> bool {
        matches!(
            *self.lock(),
            BuildState::Building { cancelled: false } | BuildState::Ready(_)
        )
    }

    /// Ends `Building` with the worker's result; does nothing after that. A result nobody wants is
    /// dropped here, before anyone waiting for the worker to let go of the device is told it did.
    fn settle(&self, built: Option<T>) {
        let mut state = self.lock();
        let BuildState::Building { cancelled } = *state else {
            return;
        };
        *state = match built {
            Some(built) if !cancelled => BuildState::Ready(Arc::new(built)),
            unwanted => {
                drop(unwanted);
                BuildState::Failed
            }
        };
        self.settled.notify_all();
    }

    fn wait_settled(&self, timeout: Duration) -> MutexGuard<'_, BuildState<T>> {
        self.settled
            .wait_timeout_while(self.lock(), timeout, |state| {
                matches!(state, BuildState::Building { .. })
            })
            .unwrap_or_else(|e| e.into_inner())
            .0
    }

    /// The result, waiting for a build in flight. `None` when there will be none, or when it did
    /// not come in time: the build is then cancelled, as the caller makes its own.
    fn wait(&self, timeout: Duration) -> Option<Arc<T>> {
        if !self.is_usable() {
            return None;
        }
        #[cfg(feature = "bench")]
        let building = matches!(*self.lock(), BuildState::Building { .. });
        #[cfg(feature = "bench")]
        if building {
            friday_core::bench::record("glass_gpu_wait_begin", friday_core::bench::Detail::None);
        }
        let ready = match &mut *self.wait_settled(timeout) {
            BuildState::Ready(built) => Some(Arc::clone(built)),
            BuildState::Building { cancelled } => {
                *cancelled = true;
                None
            }
            BuildState::Failed => None,
        };
        #[cfg(feature = "bench")]
        if building {
            friday_core::bench::record("glass_gpu_wait_end", friday_core::bench::Detail::None);
        }
        ready
    }

    /// Nobody uses the cell any more: gives its result back, or stops the build in flight and
    /// waits (bounded) for the worker to drop what it made. A removed D3D12 device blocks its own
    /// replacement for as long as anything made on it lives. A build already given up on in
    /// [`Self::wait`] had its time and is not waited for again.
    fn retire(&self, timeout: Duration) {
        let mut state = self.lock();
        match &mut *state {
            BuildState::Building { cancelled: true } | BuildState::Failed => {}
            BuildState::Building { cancelled } => {
                *cancelled = true;
                drop(state);
                drop(self.wait_settled(timeout));
            }
            BuildState::Ready(_) => {
                let released = std::mem::replace(&mut *state, BuildState::Failed);
                drop(state);
                drop(released);
            }
        }
    }
}

/// The worker's end of a cell. A panic, or a thread that never started, unwinds through here as a
/// failed build, after the build's own locals (and the device resources among them) are gone.
struct WorkerEnd<T>(Arc<BuildCell<T>>);

impl<T> Drop for WorkerEnd<T> {
    fn drop(&mut self) {
        self.0.settle(None);
    }
}

type PipelineKey = (DeviceKey, wgpu::TextureFormat);

/// A compositor's claim on a build. Compositors live on the UI thread, so the last `Rc` going away
/// is exactly "no window wants this any more", whatever the worker still holds.
struct BuildHold<T> {
    key: PipelineKey,
    cell: Arc<BuildCell<T>>,
}

impl<T> Drop for BuildHold<T> {
    fn drop(&mut self) {
        self.cell.retire(PIPELINE_WAIT);
    }
}

/// Builds the windows of one thread can share, finished or in flight. It only points at them:
/// they go with the last compositor holding one, so it never keeps a device alive.
struct BuildRegistry<T>(RefCell<Vec<Weak<BuildHold<T>>>>);

impl<T> BuildRegistry<T> {
    const fn new() -> Self {
        Self(RefCell::new(Vec::new()))
    }

    fn find(&self, key: PipelineKey) -> Option<Rc<BuildHold<T>>> {
        self.0
            .borrow()
            .iter()
            .filter_map(Weak::upgrade)
            .find(|hold| hold.key == key && hold.cell.is_usable())
    }

    fn add(&self, key: PipelineKey, cell: Arc<BuildCell<T>>) -> Rc<BuildHold<T>> {
        let hold = Rc::new(BuildHold { key, cell });
        let mut holds = self.0.borrow_mut();
        holds.retain(|hold| hold.strong_count() > 0);
        holds.push(Rc::downgrade(&hold));
        hold
    }

    /// Joins the build for `key`, or starts one on a worker thread.
    fn warm(
        &self,
        key: PipelineKey,
        build: impl FnOnce(&BuildCell<T>) -> Option<T> + Send + 'static,
    ) -> Rc<BuildHold<T>>
    where
        T: Send + Sync + 'static,
    {
        if let Some(hold) = self.find(key) {
            return hold;
        }
        let cell = BuildCell::new(BuildState::Building { cancelled: false });
        let worker = WorkerEnd(Arc::clone(&cell));
        // Normal priority: PSO creation holds a process-wide lock in Rune, so a slowed-down worker
        // could keep the UI thread waiting for it. A failed spawn drops `worker`: `Failed`.
        let _ = std::thread::Builder::new()
            .name("friday-glass-warm".into())
            .spawn(move || worker.0.settle(build(&worker.0)));
        self.add(key, cell)
    }

    /// The result for `key`: the one `held` or another window has, the one being built (waiting up
    /// to `timeout`), or else one built here. `held` keeps it for next time.
    fn acquire(
        &self,
        held: &mut Option<Rc<BuildHold<T>>>,
        key: PipelineKey,
        timeout: Duration,
        build: impl FnOnce() -> T,
    ) -> Arc<T> {
        if held
            .as_ref()
            .is_none_or(|hold| hold.key != key || !hold.cell.is_usable())
        {
            *held = None;
            *held = self.find(key);
        }
        if let Some(ready) = held.as_ref().and_then(|hold| hold.cell.wait(timeout)) {
            return ready;
        }
        *held = None;
        let built = Arc::new(build());
        let cell = BuildCell::new(BuildState::Ready(Arc::clone(&built)));
        *held = Some(self.add(key, cell));
        built
    }
}

thread_local! {
    #[allow(
        clippy::missing_const_for_thread_local,
        reason = "false positive on rust-1.99: the initializer is already `const`"
    )]
    static PIPELINES: BuildRegistry<SharedPipelines> = const { BuildRegistry::new() };
}

/// Lightweight Rune compositor rendering `rust-glass`-grade in-UI translucent glass slots
/// directly over Rune's own in-window backdrop (coexisting cleanly with Windows 11 Acrylic).
#[derive(Default)]
pub struct UiGlassCompositor {
    gpu: Rc<RefCell<Option<(DeviceKey, GpuResources)>>>,
    /// Keeps the shared pipelines (or their build in flight) for this window.
    pipelines: Option<Rc<BuildHold<SharedPipelines>>>,
    /// The device this window already warmed up or built on: once each, so pipelines given back on
    /// a memory warning come back only when a glass slot needs them.
    warmed_for: Option<DeviceKey>,
}

impl UiGlassCompositor {
    pub fn new() -> Self {
        Self::default()
    }

    /// Releases the backdrop pyramid and optional f16 pipeline on hide while keeping base pipelines ready for reopen.
    pub fn transient_release(&self) -> Box<dyn Fn()> {
        let gpu = Rc::downgrade(&self.gpu);
        Box::new(move || {
            if let Some(gpu) = gpu.upgrade()
                && let Some((_, resources)) = gpu.borrow_mut().as_mut()
            {
                let _ = resources.drop_pyramid_and_optional();
            }
        })
    }

    /// Compiles the pipelines on a worker once this window has a device but no glass on screen yet,
    /// so the first menu or card does not stall its frame. Nothing runs before the first frame:
    /// a tray-only process still makes no GPU device.
    fn warm_pipelines<S: 'static>(&mut self, f: &Frame<'_, S>) {
        let device_key = f.device_key();
        if self.warmed_for == Some(device_key) {
            return;
        }
        let Some(gpu) = f.gpu_handle() else {
            return;
        };
        self.warmed_for = Some(device_key);
        let format = f.format;
        // Anything still held is from an earlier device: let it go first.
        self.pipelines = None;
        self.pipelines = Some(PIPELINES.with(|pipelines| {
            pipelines.warm((device_key, format), move |cell| {
                SharedPipelines::build(&OnWorker { gpu, cell }, format)
            })
        }));
    }

    /// Makes this window's glass resources match the frame's device and format.
    fn ensure_resources(
        &mut self,
        resources: &mut Option<(DeviceKey, GpuResources)>,
        device: &wgpu::Device,
        key: PipelineKey,
    ) {
        if resources
            .as_ref()
            .is_some_and(|(device_key, gpu)| (*device_key, gpu.shared.format) == key)
        {
            return;
        }
        *resources = None;
        self.warmed_for = Some(key.0);
        let shared = PIPELINES.with(|pipelines| {
            pipelines.acquire(&mut self.pipelines, key, PIPELINE_WAIT, || {
                SharedPipelines::build(&InPlace(device), key.1)
                    .expect("an in-place build never stops early")
            })
        });
        *resources = Some((key.0, GpuResources::new(device, shared)));
    }
}

impl<S: GlassStateProvider + 'static> Compositor<S> for UiGlassCompositor {
    fn release_gpu(&mut self) {
        *self.gpu.borrow_mut() = None;
        self.pipelines = None;
        self.warmed_for = None;
    }

    fn trim_caches(&mut self, trim: CacheTrim) -> bool {
        let mut resources = self.gpu.borrow_mut();
        match trim {
            CacheTrim::Active => false,
            CacheTrim::Rest { all: false } => resources
                .as_mut()
                .is_some_and(|(_, gpu)| gpu.drop_backdrops()),
            CacheTrim::Rest { all: true } | CacheTrim::MemoryWarning { all: false } => resources
                .as_mut()
                .is_some_and(|(_, gpu)| gpu.drop_pyramid_and_optional()),
            CacheTrim::MemoryWarning { all: true } => {
                let dropped = resources.take().is_some();
                self.pipelines.take().is_some() || dropped
            }
            _ => false,
        }
    }

    fn draws_own(&self) -> bool {
        // Every glass draw is triggered purely through `El::effect` slots and scoped to
        // `Frame::size`, so Rune can keep its idle quiet-frame gate and partial-damage fast path.
        false
    }

    fn render(&mut self, f: &mut Frame<'_, S>) {
        let shared_gpu = Rc::clone(&self.gpu);
        let mut resources = shared_gpu.borrow_mut();
        let has_glass =
            f.rt.effect_slots()
                .any(|slot| Preset::for_mark(slot.mark).is_some());

        // Fast path: zero extra GPU passes or pyramid VRAM when no in-UI glass slot is visible
        if !has_glass {
            if let Some((_, gpu)) = resources.as_mut() {
                gpu.pyramid = None;
            }
            drop(resources);
            f.draw_ui();
            self.warm_pipelines(f);
            return;
        }

        let key = (f.device_key(), f.format);
        self.ensure_resources(&mut resources, f.device, key);

        let (_, gpu) = resources.as_mut().expect("ui glass gpu initialized");
        gpu.ensure_pyramid(f.device, f.queue, f.size);

        let default_dark = f.rt.state.ui_glass_dark(f.rt.env.system_dark);
        let clear = f.rt.clear_color();
        f.ui.set_fade_stops(f.rt.fade_stops());
        f.ui.prepare(
            f.device,
            f.queue,
            &mut f.rt.text.atlas,
            &f.rt.instances,
            f.size,
        );

        let device = f.device;
        let queue = f.queue;
        let mut next_slot = 0usize;
        let mut used_backdrops = [false; 2];

        f.ui.draw_with_backdrop(f.encoder, f.target, clear, &mut |phase, site| {
            let Some(preset) = Preset::for_mark(site.mark) else {
                return;
            };
            let Some(backdrop) = site.backdrop else {
                return;
            };
            if next_slot >= MAX_GLASS_SLOTS {
                return;
            }
            let index = usize::from(site.in_layer);
            let u = gpu.build_uniforms(site, preset, default_dark);
            let Some([sx, sy, sw, sh]) = glass_scissor_rect(
                u.rect,
                u.shadow_cfg[1],
                u.shadow_cfg[2],
                site.origin,
                site.size,
            ) else {
                return;
            };
            match phase {
                EffectPhase::Backdrop(encoder) => {
                    used_backdrops[index] = true;
                    gpu.bind_backdrop(device, backdrop, index, site.srgb_blend);
                    // The view is pooled, but Rune copies new painter-order pixels into it. Every
                    // slot sees its own painter-order snapshot (content drawn after the previous
                    // glass slot is part of it) and `EffectSite` carries no "unchanged since the
                    // last slot" signal, so the pyramid is rebuilt per slot: reusing it would blur
                    // stale pixels behind later slots.
                    gpu.build_pyramid_from_backdrop(encoder, index);
                }
                EffectPhase::Draw(pass) => {
                    let offset = (next_slot as u32) * UNIFORM_STRIDE;
                    next_slot += 1;
                    queue.write_buffer(&gpu.uniform_buf, u64::from(offset), bytemuck::bytes_of(&u));
                    let isolated = site.format == wgpu::TextureFormat::Rgba16Float
                        && site.format != gpu.shared.format;
                    if isolated {
                        gpu.ensure_f16_pipe(device);
                    }
                    let pipe = if isolated {
                        gpu.glass_pipe_f16
                            .as_ref()
                            .expect("f16 glass pipe initialized")
                    } else {
                        &gpu.shared.glass_pipe
                    };
                    let glass_bg = &gpu.pyramid.as_ref().expect("pyramid initialized").backdrops
                        [index]
                        .as_ref()
                        .expect("backdrop bound")
                        .glass_bg;
                    pass.set_scissor_rect(sx, sy, sw, sh);
                    pass.set_pipeline(pipe);
                    pass.set_bind_group(0, glass_bg, &[offset]);
                    pass.draw(0..3, 0..1);
                    // Restore full-target scissor so subsequent Rune UI batches clip normally.
                    pass.set_scissor_rect(0, 0, site.size[0], site.size[1]);
                }
            }
        });
        let pyramid = gpu.pyramid.as_mut().expect("pyramid initialized");
        for (cached, used) in pyramid.backdrops.iter_mut().zip(used_backdrops) {
            if !used {
                *cached = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::channel;

    const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;
    /// Long enough that only a hang reaches it.
    const LONG: Duration = Duration::from_secs(30);

    #[test]
    fn uniform_fits_inside_256_byte_dynamic_stride() {
        assert!(size_of::<GlassUniforms>() <= UNIFORM_STRIDE as usize);
        assert_eq!(size_of::<GlassUniforms>() % 16, 0);
    }

    #[test]
    fn presets_resolve_for_all_three_marks() {
        assert!(Preset::for_mark(MARK_GLASS_REGULAR).is_some());
        assert!(Preset::for_mark(MARK_GLASS_THICK).is_some());
        assert!(Preset::for_mark(MARK_GLASS_CLEAR).is_some());
        assert!(Preset::for_mark(0).is_none());
    }

    #[test]
    fn glass_flags_round_trip_and_stay_backward_compatible() {
        // Legacy encodings: 0.0 = provider default, 1.0 = dark, negative = forced light.
        assert_eq!(GlassFlags::decode(0.0), None);
        assert_eq!(
            GlassFlags::decode(1.0),
            Some(GlassFlags {
                dark: true,
                ..Default::default()
            })
        );
        assert_eq!(GlassFlags::decode(-1.0), Some(GlassFlags::default()));
        assert_eq!(pack_glass_data(10.0, true, 0.1, 0.0)[1], 1.0);
        assert_eq!(pack_glass_data(10.0, false, 0.1, 0.0)[1], 0.0);

        for bits in 0..8u32 {
            let flags = GlassFlags {
                dark: bits & 1 != 0,
                reduce_transparency: bits & 2 != 0,
                increase_contrast: bits & 4 != 0,
            };
            assert_eq!(flags.bits(), bits);
            let packed = pack_glass_data_flags(12.0, flags, 0.2, 0.0)[1];
            match GlassFlags::decode(packed) {
                // All-clear flags decode to "provider default" (light unless the theme says dark).
                None => assert_eq!(bits, 0),
                Some(decoded) => assert_eq!(decoded, flags),
            }
        }
    }

    #[test]
    fn reduced_transparency_makes_glass_a_solid_slab_but_clear_stays_lighter() {
        let reduce = GlassFlags {
            reduce_transparency: true,
            ..Default::default()
        };
        let off = A11yTuning::resolve(&Preset::THICK, false, GlassFlags::default());
        let on = A11yTuning::resolve(&Preset::THICK, false, reduce);
        assert_eq!(off.solid, 0.0);
        assert!(on.face.0 > 0.9 && on.face.1 >= off.face.1, "{:?}", on.face);
        assert!(on.blur > off.blur);
        assert!(on.dispersion_scale < 0.2);

        let dark_on = A11yTuning::resolve(
            &Preset::THICK,
            true,
            GlassFlags {
                dark: true,
                ..reduce
            },
        );
        assert!(dark_on.face.1 < 0.25, "{:?}", dark_on.face);

        let clear = A11yTuning::resolve(&Preset::CLEAR, false, reduce);
        assert!(clear.solid > 0.0 && clear.solid < on.solid);
    }

    #[test]
    fn increased_contrast_strengthens_the_edge_in_both_themes() {
        let contrast = GlassFlags {
            increase_contrast: true,
            ..Default::default()
        };
        for dark in [false, true] {
            let base = A11yTuning::resolve(&Preset::REGULAR, dark, GlassFlags::default());
            let hc = A11yTuning::resolve(&Preset::REGULAR, dark, contrast);
            assert!(hc.rim > base.rim);
            assert!(hc.rim_base > base.rim_base);
            assert!(hc.rim_width > base.rim_width);
            assert!(hc.edge_def > base.edge_def);
            assert_eq!(hc.face, base.face, "contrast must not change the face");
        }
    }

    /// Minimal single-future executor: the wgpu adapter and device requests resolve without a
    /// reactor, so parking the thread until woken is enough.
    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        use std::sync::Arc;
        use std::task::{Context, Poll, Wake, Waker};
        struct Unpark(std::thread::Thread);
        impl Wake for Unpark {
            fn wake(self: Arc<Self>) {
                self.0.unpark();
            }
        }
        let mut future = std::pin::pin!(future);
        let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
        let mut cx = Context::from_waker(&waker);
        loop {
            if let Poll::Ready(out) = future.as_mut().poll(&mut cx) {
                return out;
            }
            std::thread::park();
        }
    }

    /// Whatever adapter the machine offers; `None` (test skipped) when there is none.
    fn test_gpu() -> Option<(wgpu::Device, wgpu::Queue)> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let gpu = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            force_fallback_adapter: false,
            ..Default::default()
        }))
        .ok()
        .and_then(|adapter| {
            block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()
        });
        if gpu.is_none() {
            eprintln!("no wgpu device available; skipping GPU test");
        }
        gpu
    }

    fn test_resources(device: &wgpu::Device) -> GpuResources {
        let shared = SharedPipelines::build(&InPlace(device), FORMAT).unwrap();
        GpuResources::new(device, Arc::new(shared))
    }

    /// Compiles `glass.wgsl` and builds every pipeline on whatever adapter the machine offers
    /// (skipped when there is none): a WGSL or layout error panics here rather than at runtime.
    #[test]
    fn glass_shader_builds_pipelines_and_submits_the_half_resolution_pyramid() {
        let Some((device, queue)) = test_gpu() else {
            return;
        };
        let mut gpu = test_resources(&device);
        gpu.ensure_f16_pipe(&device);
        gpu.ensure_pyramid(&device, &queue, (33, 35));
        let pyramid = gpu.pyramid.as_ref().unwrap();
        assert_eq!(pyramid.pyramid_mip_views.len(), 4);
        let tex = pyramid.pyramid_full_view.texture();
        assert_eq!((tex.width(), tex.height()), (16, 17));

        let backdrop = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("glass test backdrop"),
            size: wgpu::Extent3d {
                width: 33,
                height: 35,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Bgra8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = backdrop.create_view(&Default::default());
        gpu.bind_backdrop(&device, &view, 0, true);
        let cached = gpu.pyramid.as_ref().unwrap().backdrops[0]
            .as_ref()
            .unwrap()
            .copy_bg
            .clone();
        gpu.bind_backdrop(&device, &view, 0, true);
        assert_eq!(
            gpu.pyramid.as_ref().unwrap().backdrops[0]
                .as_ref()
                .unwrap()
                .copy_bg,
            cached
        );

        let mut commands = device.create_command_encoder(&Default::default());
        gpu.build_pyramid_from_backdrop(&mut commands, 0);
        queue.submit([commands.finish()]);
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    }

    #[test]
    fn light_glass_is_more_translucent_and_dark_ignores_light_terms() {
        // Light faces now bottom out well below the old matte-white floors, so the backdrop
        // shows through; the edge and bevel cues are light-only (dark passes 0 to the shader).
        for preset in [Preset::REGULAR, Preset::THICK] {
            assert!(preset.light_range.0 <= 0.66, "{:?}", preset.light_range);
            assert!(preset.edge_def > 0.0 && preset.bevel_shade > 0.0);
        }
        assert_eq!(Preset::REGULAR.dark_range, (0.07, 0.48));
        assert_eq!(Preset::THICK.dark_range, (0.065, 0.42));
        assert_eq!(Preset::CLEAR.dark_range, (0.04, 0.86));
    }

    #[test]
    fn scissor_rect_clamps_to_target_and_culls_offscreen_slots() {
        // Small 100x30 pill at (600, 16) inside 750x475 target -> tightly bounded scissor
        let r = glass_scissor_rect(
            [600.0, 16.0, 100.0, 30.0],
            14.0,
            5.0,
            [0.0, 0.0],
            [750, 475],
        )
        .unwrap();
        assert!(r[2] < 200 && r[3] < 120);
        assert!(r[0] + r[2] <= 750 && r[1] + r[3] <= 475);

        // Completely offscreen slot is culled
        assert!(
            glass_scissor_rect(
                [900.0, 16.0, 100.0, 30.0],
                10.0,
                0.0,
                [0.0, 0.0],
                [750, 475]
            )
            .is_none()
        );
    }

    struct DummyState;
    impl GlassStateProvider for DummyState {
        fn ui_glass_dark(&self, system_dark: bool) -> bool {
            system_dark
        }
    }

    #[test]
    fn trim_caches_on_empty_compositor_is_noop() {
        let mut comp = UiGlassCompositor::new();
        for trim in [
            CacheTrim::Active,
            CacheTrim::Rest { all: false },
            CacheTrim::Rest { all: true },
            CacheTrim::MemoryWarning { all: false },
            CacheTrim::MemoryWarning { all: true },
        ] {
            assert!(!<UiGlassCompositor as Compositor<DummyState>>::trim_caches(
                &mut comp, trim
            ));
        }
    }

    #[test]
    fn trim_caches_releases_tiered_gpu_resources() {
        let Some((device, queue)) = test_gpu() else {
            return;
        };

        let make_backdrop = || {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("glass trim test backdrop"),
                    size: wgpu::Extent3d {
                        width: 32,
                        height: 32,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Bgra8Unorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };

        let mut comp = UiGlassCompositor::new();
        let mut gpu = test_resources(&device);
        gpu.ensure_f16_pipe(&device);
        gpu.ensure_pyramid(&device, &queue, (32, 32));
        gpu.bind_backdrop(&device, &make_backdrop(), 0, true);
        *comp.gpu.borrow_mut() = Some((DeviceKey::next(), gpu));

        // Active keeps both pyramid and backdrop bindings warm.
        assert!(!<UiGlassCompositor as Compositor<DummyState>>::trim_caches(
            &mut comp,
            CacheTrim::Active
        ));
        assert!(
            comp.gpu.borrow().as_ref().unwrap().1.pyramid.as_ref().unwrap().backdrops[0].is_some()
        );

        // Rest { all: false } drops backdrop bindings only; pyramid and f16 pipe stay warm.
        assert!(<UiGlassCompositor as Compositor<DummyState>>::trim_caches(
            &mut comp,
            CacheTrim::Rest { all: false }
        ));
        {
            let guard = comp.gpu.borrow();
            let res = &guard.as_ref().unwrap().1;
            let pyramid = res.pyramid.as_ref().unwrap();
            assert!(pyramid.backdrops.iter().all(Option::is_none));
            assert!(res.glass_pipe_f16.is_some());
        }
        // Second soft rest is a no-op.
        assert!(!<UiGlassCompositor as Compositor<DummyState>>::trim_caches(
            &mut comp,
            CacheTrim::Rest { all: false }
        ));

        // Rest { all: true } drops pyramid and optional f16 pipe, keeping base pipelines warm.
        assert!(<UiGlassCompositor as Compositor<DummyState>>::trim_caches(
            &mut comp,
            CacheTrim::Rest { all: true }
        ));
        {
            let guard = comp.gpu.borrow();
            let res = &guard.as_ref().unwrap().1;
            assert!(res.pyramid.is_none());
            assert!(res.glass_pipe_f16.is_none());
        }
        assert!(!<UiGlassCompositor as Compositor<DummyState>>::trim_caches(
            &mut comp,
            CacheTrim::Rest { all: true }
        ));

        // MemoryWarning { all: false } drops pyramid + f16 pipe while keeping base pipelines.
        {
            let mut guard = comp.gpu.borrow_mut();
            let res = &mut guard.as_mut().unwrap().1;
            res.ensure_pyramid(&device, &queue, (32, 32));
            res.ensure_f16_pipe(&device);
        }
        assert!(<UiGlassCompositor as Compositor<DummyState>>::trim_caches(
            &mut comp,
            CacheTrim::MemoryWarning { all: false }
        ));
        assert!(comp.gpu.borrow().as_ref().unwrap().1.pyramid.is_none());
        assert!(comp.gpu.borrow().as_ref().unwrap().1.glass_pipe_f16.is_none());
        assert!(comp.gpu.borrow().is_some());

        // MemoryWarning { all: true } drops all cached GPU resources.
        assert!(<UiGlassCompositor as Compositor<DummyState>>::trim_caches(
            &mut comp,
            CacheTrim::MemoryWarning { all: true }
        ));
        assert!(comp.gpu.borrow().is_none());
        assert!(!<UiGlassCompositor as Compositor<DummyState>>::trim_caches(
            &mut comp,
            CacheTrim::MemoryWarning { all: true }
        ));
    }

    /// A build that runs until it is cancelled, then notes that it stopped.
    fn until_cancelled<T>(
        stopped: &Arc<AtomicBool>,
    ) -> impl FnOnce(&BuildCell<T>) -> Option<T> + Send + 'static {
        let stopped = Arc::clone(stopped);
        move |cell| {
            while !cell.is_cancelled() {
                std::thread::yield_now();
            }
            stopped.store(true, Ordering::SeqCst);
            None
        }
    }

    #[test]
    fn windows_join_the_build_in_flight_and_wait_for_it() {
        let registry = BuildRegistry::new();
        let key = (DeviceKey::next(), FORMAT);
        let (go, gate) = channel();
        let first = registry.warm(key, move |_| gate.recv().ok());
        let second = registry.warm(key, |_| unreachable!("a second build started"));
        assert!(Rc::ptr_eq(&first, &second));

        let sender = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            go.send(7).unwrap();
        });
        let never = || unreachable!("built in place despite the build in flight");
        let a = registry.acquire(&mut Some(first), key, LONG, never);
        // A window that never warmed up finds it as well.
        let mut third = None;
        let b = registry.acquire(&mut third, key, LONG, never);
        sender.join().unwrap();
        assert_eq!(*a, 7);
        assert!(Arc::ptr_eq(&a, &b));
        assert!(Rc::ptr_eq(&second, third.as_ref().unwrap()));
    }

    #[test]
    fn a_failed_or_panicking_worker_falls_back_to_one_build_in_place() {
        type Build = fn(&BuildCell<i32>) -> Option<i32>;
        let builds: [Build; 2] = [|_| None, |_| panic!("expected by this test")];
        for build in builds {
            let registry = BuildRegistry::new();
            let key = (DeviceKey::next(), FORMAT);
            let mut held = Some(registry.warm(key, build));
            let built = registry.acquire(&mut held, key, LONG, || 1);
            assert_eq!(*built, 1);
            // Published: the next window shares it.
            let shared = registry.acquire(&mut None, key, LONG, || 2);
            assert!(Arc::ptr_eq(&built, &shared));
        }
    }

    #[test]
    fn a_build_that_takes_too_long_is_replaced_and_its_late_result_dropped() {
        let registry = BuildRegistry::new();
        let key = (DeviceKey::next(), FORMAT);
        let (go, gate) = channel::<Arc<()>>();
        let hold = registry.warm(key, move |_| gate.recv().ok());
        let late_cell = Arc::clone(&hold.cell);
        let mut held = Some(hold);
        let built = registry.acquire(&mut held, key, Duration::from_millis(5), || Arc::new(()));
        assert!(late_cell.is_cancelled());

        let late = Arc::new(());
        go.send(Arc::clone(&late)).unwrap();
        assert!(matches!(*late_cell.wait_settled(LONG), BuildState::Failed));
        assert_eq!(Arc::strong_count(&late), 1, "the late result is gone");
        let again = registry.acquire(&mut held, key, LONG, || unreachable!());
        assert!(Arc::ptr_eq(&built, &again));
    }

    #[test]
    fn only_the_last_window_stops_the_build_and_it_waits_for_the_worker() {
        let registry = BuildRegistry::<()>::new();
        let key = (DeviceKey::next(), FORMAT);
        let stopped = Arc::new(AtomicBool::new(false));
        let first = registry.warm(key, until_cancelled(&stopped));
        let second = registry.warm(key, |_| unreachable!("a second build started"));
        drop(first);
        assert!(!second.cell.is_cancelled());
        assert!(!stopped.load(Ordering::SeqCst));
        drop(second);
        assert!(stopped.load(Ordering::SeqCst));
        assert!(registry.find(key).is_none());
    }

    #[test]
    fn builds_are_shared_by_device_and_format_and_go_with_their_last_window() {
        let registry = BuildRegistry::new();
        let key = (DeviceKey::next(), FORMAT);
        let mut held = None;
        let built = Arc::downgrade(&registry.acquire(&mut held, key, LONG, || 1));
        assert!(registry.find(key).is_some());
        assert!(registry.find((DeviceKey::next(), FORMAT)).is_none());
        let other_format = (key.0, wgpu::TextureFormat::Rgba8Unorm);
        assert!(registry.find(other_format).is_none());

        // The window moves to another format: the old result goes with it.
        assert_eq!(*registry.acquire(&mut held, other_format, LONG, || 2), 2);
        assert!(
            built.upgrade().is_none(),
            "the registry kept a result alive"
        );
        assert!(registry.find(key).is_none());
        assert_eq!(registry.0.borrow().len(), 1, "dead entries are pruned");
    }

    #[test]
    fn releasing_the_gpu_or_a_full_memory_warning_stops_the_warm_up() {
        for release in [true, false] {
            let device_key = DeviceKey::next();
            let stopped = Arc::new(AtomicBool::new(false));
            let mut comp = UiGlassCompositor {
                pipelines: Some(PIPELINES.with(|pipelines| {
                    pipelines.warm((device_key, FORMAT), until_cancelled(&stopped))
                })),
                warmed_for: Some(device_key),
                ..Default::default()
            };
            if release {
                <UiGlassCompositor as Compositor<DummyState>>::release_gpu(&mut comp);
            } else {
                assert!(<UiGlassCompositor as Compositor<DummyState>>::trim_caches(
                    &mut comp,
                    CacheTrim::MemoryWarning { all: true }
                ));
            }
            assert!(stopped.load(Ordering::SeqCst));
            assert!(comp.pipelines.is_none());
            // Under memory pressure the same device is not warmed up again.
            assert_eq!(comp.warmed_for.is_none(), release);
        }
    }

    #[test]
    fn two_windows_draw_with_the_pipelines_one_worker_built() {
        let Some((device, _queue)) = test_gpu() else {
            return;
        };
        let key = (DeviceKey::next(), FORMAT);
        let on_worker = device.clone();
        let mut first = UiGlassCompositor {
            pipelines: Some(PIPELINES.with(|pipelines| {
                pipelines.warm(key, move |_| {
                    SharedPipelines::build(&InPlace(&on_worker), FORMAT)
                })
            })),
            ..Default::default()
        };
        let mut second = UiGlassCompositor::new();
        let (mut a, mut b) = (None, None);
        first.ensure_resources(&mut a, &device, key);
        second.ensure_resources(&mut b, &device, key);
        let (a, b) = (a.unwrap().1, b.unwrap().1);
        assert!(Arc::ptr_eq(&a.shared, &b.shared));
        assert_ne!(a.uniform_buf, b.uniform_buf, "each window writes its own");

        let built = Arc::downgrade(&a.shared);
        drop((a, first));
        assert!(built.upgrade().is_some());
        drop((b, second));
        assert!(built.upgrade().is_none(), "nothing keeps the device alive");
    }
}
