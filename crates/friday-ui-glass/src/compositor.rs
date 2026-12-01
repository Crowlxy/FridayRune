//! Rune `Compositor<S>` driving Friday's in-UI translucent Liquid Glass surfaces via
//! `Renderer::draw_with_backdrop` (zero DXGI capture, zero second GPU device, zero idle overhead).

use std::num::NonZeroU64;
#[cfg(windows)]
use std::sync::mpsc::{Receiver, sync_channel};

use bytemuck::{Pod, Zeroable};
use rune::compose::{Compositor, DeviceKey, Frame};
use rune::render::{EffectPhase, EffectSite};

/// `El::effect(MARK_GLASS_REGULAR).effect_backdrop(true)` — controls, cards, pills, toolbars
/// (matched to `rust-glass` `Material::REGULAR`).
pub const MARK_GLASS_REGULAR: u32 = 0xF201;
/// `El::effect(MARK_GLASS_THICK).effect_backdrop(true)` — menus, popovers, Quick Look, dialogs
/// (matched to `rust-glass` `Material::THICK`).
pub const MARK_GLASS_THICK: u32 = 0xF202;
/// `El::effect(MARK_GLASS_CLEAR).effect_backdrop(true)` — clear optical glass lenses & badges
/// (matched to `rust-glass` `Material::CLEAR`).
pub const MARK_GLASS_CLEAR: u32 = 0xF203;

const PYRAMID_MIPS: u32 = 5;
const MAX_GLASS_SLOTS: usize = 32;
const UNIFORM_STRIDE: u32 = 256;
const SHADER_WGSL: &str = include_str!("glass.wgsl");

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
    [
        radius_pt,
        if dark { 1.0 } else { 0.0 },
        tint_alpha,
        brightness,
    ]
}

/// Minimal state hook so the compositor knows current theme & reduced-transparency/motion flags.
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
    dark_edge: f32,
    light_spill: f32,
    inner_glow: f32,
    inner_shadow: f32,
    shadow: f32,
    shadow_radius: f32,
    shadow_y: f32,
    shadow_tint: f32,
    body_opacity: f32,
}

impl Preset {
    // Refined from MasterKPG/rust-glass `Material::REGULAR` + Apple Liquid Glass HIG:
    // razor-thin optical rim, zero milky white inner fog, deeper obsidian contrast in dark mode.
    const REGULAR: Self = Self {
        refraction: 16.0,
        depth: 12.0,
        outer_refraction: 2.8,
        outer_depth: 3.5,
        dispersion: 0.10,
        blur: 5.5,
        magnify: 1.0,
        light_range: (0.68, 1.0),
        dark_range: (0.045, 0.48),
        saturation: 1.40,
        rim: 0.72,
        rim_width: 0.68,
        rim_base: 0.22,
        dark_edge: 0.20,
        light_spill: 0.16,
        inner_glow: 0.055,
        inner_shadow: 0.04,
        shadow: 0.16,
        shadow_radius: 14.0,
        shadow_y: 5.0,
        shadow_tint: 0.30,
        body_opacity: 0.28,
    };

    // Refined from MasterKPG/rust-glass `Material::THICK` (floating menus, popovers, Quick Look, dialogs):
    // unmistakable curved refraction around bevel + silky frost + grounded elevation shadow.
    const THICK: Self = Self {
        refraction: 30.0,
        depth: 22.0,
        outer_refraction: 3.8,
        outer_depth: 4.5,
        dispersion: 0.10,
        blur: 11.5,
        magnify: 1.0,
        light_range: (0.72, 1.0),
        dark_range: (0.055, 0.40),
        saturation: 1.55,
        rim: 0.74,
        rim_width: 0.72,
        rim_base: 0.22,
        dark_edge: 0.22,
        light_spill: 0.22,
        inner_glow: 0.04,
        inner_shadow: 0.045,
        shadow: 0.32,
        shadow_radius: 30.0,
        shadow_y: 12.0,
        shadow_tint: 0.30,
        body_opacity: 0.68,
    };

    // Refined from MasterKPG/rust-glass `Material::CLEAR` (crystal optical pills & active segments):
    // optically clear lens with delicate specular rim & dispersion, zero milky haze.
    const CLEAR: Self = Self {
        refraction: 20.0,
        depth: 14.0,
        outer_refraction: 3.5,
        outer_depth: 3.5,
        dispersion: 0.18,
        blur: 0.9,
        magnify: 1.0,
        light_range: (0.16, 1.0),
        dark_range: (0.03, 0.86),
        saturation: 1.25,
        rim: 0.78,
        rim_width: 0.66,
        rim_base: 0.18,
        dark_edge: 0.22,
        light_spill: 0.14,
        inner_glow: 0.045,
        inner_shadow: 0.05,
        shadow: 0.14,
        shadow_radius: 12.0,
        shadow_y: 4.0,
        shadow_tint: 0.35,
        body_opacity: 0.16,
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

#[allow(dead_code)]
struct PyramidTarget {
    size: (u32, u32),
    pyramid_tex: wgpu::Texture,
    pyramid_full_view: wgpu::TextureView,
    pyramid_mip_views: Vec<wgpu::TextureView>,
    down_bgs: Vec<wgpu::BindGroup>,
    glass_bg: wgpu::BindGroup,
}

#[allow(dead_code)]
struct GpuResources {
    format: wgpu::TextureFormat,
    shader: wgpu::ShaderModule,
    sampler: wgpu::Sampler,
    copy_bgl: wgpu::BindGroupLayout,
    copy_pipe: wgpu::RenderPipeline,
    down_pipe: wgpu::RenderPipeline,
    copy_params_srgb: wgpu::Buffer,
    copy_params_linear: wgpu::Buffer,
    glass_bgl: wgpu::BindGroupLayout,
    glass_pl: wgpu::PipelineLayout,
    glass_pipe: wgpu::RenderPipeline,
    /// Created lazily only when a glass slot actually draws inside an isolated `Rgba16Float` layer.
    glass_pipe_f16: Option<wgpu::RenderPipeline>,
    uniform_buf: wgpu::Buffer,
    /// Size-dependent backdrop blur pyramid; rebuilt on resize without recompiling pipelines and
    /// dropped whenever no glass slot is visible.
    pyramid: Option<PyramidTarget>,
}

impl GpuResources {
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

    fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        #[cfg(feature = "bench")]
        friday_core::bench::record("glass_gpu_init_begin", friday_core::bench::Detail::None);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("friday-ui-glass"),
            source: wgpu::ShaderSource::Wgsl(SHADER_WGSL.into()),
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("friday-ui-glass-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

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

        let make_copy_pipe = |entry: &'static str, label: &'static str| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&copy_pl),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_fullscreen"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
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
        };

        let copy_pipe = make_copy_pipe("fs_copy_srgb", "friday-ui-glass-copy-pipe");
        let down_pipe = make_copy_pipe("fs_downsample", "friday-ui-glass-down-pipe");

        let copy_params_srgb = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("friday-ui-glass-copy-srgb"),
            size: size_of::<CopyParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let copy_params_linear = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("friday-ui-glass-copy-linear"),
            size: size_of::<CopyParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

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
            ],
        });

        let glass_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("friday-ui-glass-pl"),
            bind_group_layouts: &[Some(&glass_bgl)],
            immediate_size: 0,
        });

        let glass_pipe =
            Self::make_glass_pipe(device, &shader, &glass_pl, format, "friday-ui-glass-pipe");

        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("friday-ui-glass-uniform-ring"),
            size: (MAX_GLASS_SLOTS as u64) * u64::from(UNIFORM_STRIDE),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        #[cfg(feature = "bench")]
        friday_core::bench::record("glass_gpu_init_end", friday_core::bench::Detail::None);
        Self {
            format,
            shader,
            sampler,
            copy_bgl,
            copy_pipe,
            down_pipe,
            copy_params_srgb,
            copy_params_linear,
            glass_bgl,
            glass_pl,
            glass_pipe,
            glass_pipe_f16: None,
            uniform_buf,
            pyramid: None,
        }
    }

    fn ensure_pyramid(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, size: (u32, u32)) {
        let w = size.0.max(2);
        let h = size.1.max(2);
        if self.pyramid.as_ref().is_some_and(|p| p.size == (w, h)) {
            return;
        }
        self.pyramid = None;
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

        let max_mips = ((w.max(h) as f32).log2().floor() as u32 + 1).clamp(2, PYRAMID_MIPS);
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
                layout: &self.copy_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&pyramid_mip_views[mip - 1]),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: self.copy_params_linear.as_entire_binding(),
                    },
                ],
            }));
        }

        let glass_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("friday-ui-glass-bg"),
            layout: &self.glass_bgl,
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
                    resource: wgpu::BindingResource::TextureView(&pyramid_full_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });

        self.pyramid = Some(PyramidTarget {
            size: (w, h),
            pyramid_tex,
            pyramid_full_view,
            pyramid_mip_views,
            down_bgs,
            glass_bg,
        });
    }

    fn ensure_f16_pipe(&mut self, device: &wgpu::Device) {
        if self.glass_pipe_f16.is_none() {
            self.glass_pipe_f16 = Some(Self::make_glass_pipe(
                device,
                &self.shader,
                &self.glass_pl,
                wgpu::TextureFormat::Rgba16Float,
                "friday-ui-glass-pipe-f16",
            ));
        }
    }

    fn build_pyramid_from_backdrop(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        backdrop: &wgpu::TextureView,
        srgb_input: bool,
    ) {
        let Some(pyramid) = self.pyramid.as_ref() else {
            return;
        };
        let params_buf = if srgb_input {
            &self.copy_params_srgb
        } else {
            &self.copy_params_linear
        };
        let copy_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("friday-ui-glass-copy-bg"),
            layout: &self.copy_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(backdrop),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: params_buf.as_entire_binding(),
                },
            ],
        });

        // Pass 0: copy backdrop into mip 0 in linear RGB
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("friday-ui-glass-copy-mip0"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &pyramid.pyramid_mip_views[0],
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.copy_pipe);
            pass.set_bind_group(0, &copy_bg, &[]);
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
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.down_pipe);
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
        let dark = if site.data[1] > 0.5 {
            true
        } else if site.data[1] < -0.5 {
            false
        } else {
            default_dark
        };
        let tint_a = site.data[2].clamp(0.0, 0.75);
        let brightness = site.data[3].clamp(0.0, 0.25);

        let (face_lo, face_hi) = if dark {
            preset.dark_range
        } else {
            preset.light_range
        };
        // Match rust-glass `paint.rs`: curved bevel cannot exceed the element's half-size, so small
        // pills (`28pt` tall) scale down bevel depth & bend proportionally instead of washing out.
        let min_half_pt = (site.instance.rect[2].min(site.instance.rect[3]) * 0.5) / ppp;
        let k = ((min_half_pt * 0.92) / preset.depth.max(0.1)).clamp(0.25, 1.0);
        let depth_px = preset.depth * k * ppp;
        let refraction_px = preset.refraction * k.max(0.35) * ppp;
        let outer_depth_px = preset.outer_depth * k * ppp;
        let outer_refraction_px = preset.outer_refraction * k * ppp;
        // Match rust-glass `paint.rs` dark-mode attenuation (and Apple Liquid Glass dark discipline):
        // directional top/corner specular catches cleanly like cut crystal while unlit sides stay quiet
        // and inner glow never creates milky fog.
        let rim_strength = if dark { preset.rim * 0.62 } else { preset.rim };
        let rim_base = if dark {
            preset.rim_base * 0.45
        } else {
            preset.rim_base
        };
        let inner_glow = if dark {
            preset.inner_glow * 0.30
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
                preset.dispersion,
                preset.blur * ppp,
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
                preset.rim_width * ppp,
                rim_base,
                preset.dark_edge,
            ],
            light_cfg: [
                preset.light_spill,
                inner_glow,
                preset.inner_shadow,
                if site.srgb_blend { 1.0 } else { 0.0 },
            ],
            shadow_cfg: [
                preset.shadow * if dark { 1.15 } else { 0.85 },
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
            alpha_cfg: [preset.body_opacity, 0.0, 0.0, 0.0],
        }
    }
}

/// Lightweight Rune compositor rendering `rust-glass`-grade in-UI translucent glass slots
/// directly over Rune's own in-window backdrop (coexisting cleanly with Windows 11 Acrylic).
#[derive(Default)]
pub struct UiGlassCompositor {
    gpu: Option<(DeviceKey, GpuResources)>,
    #[cfg(windows)]
    warmed: Option<Receiver<WarmedGlass>>,
}

impl UiGlassCompositor {
    pub fn new() -> Self {
        Self::default()
    }

    /// Compile the standard Windows surface pipelines on Rune's GPU warm-up thread.
    #[cfg(windows)]
    pub fn prewarm<S: 'static>(&mut self, app: &rune::AppHandle<S>) {
        let (send, receive) = sync_channel(1);
        self.warmed = Some(receive);
        app.warm_gpu_with(wgpu::Features::empty(), move |device| {
            let gpu = GpuResources::new(device, wgpu::TextureFormat::Bgra8Unorm);
            let _ = send.send(WarmedGlass {
                device: device.clone(),
                gpu,
            });
        });
    }

    fn take_warmed(
        &mut self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
    ) -> Option<GpuResources> {
        #[cfg(windows)]
        {
            let warm = self.warmed.take()?.try_recv().ok()?;
            if &warm.device == device && warm.gpu.format == format {
                #[cfg(feature = "bench")]
                friday_core::bench::record("glass_gpu_warm_used", friday_core::bench::Detail::None);
                return Some(warm.gpu);
            }
        }
        #[cfg(not(windows))]
        let _ = (device, format);
        None
    }
}

#[cfg(windows)]
struct WarmedGlass {
    device: wgpu::Device,
    gpu: GpuResources,
}

impl<S: GlassStateProvider + 'static> Compositor<S> for UiGlassCompositor {
    fn release_gpu(&mut self) {
        self.gpu = None;
        #[cfg(windows)]
        {
            self.warmed = None;
        }
    }

    fn draws_own(&self) -> bool {
        // Every glass draw is triggered purely through `El::effect` slots and scoped to
        // `Frame::size`, so Rune can keep its idle quiet-frame gate and partial-damage fast path.
        false
    }

    fn render(&mut self, f: &mut Frame<'_, S>) {
        let has_glass =
            f.rt.effect_slots()
                .any(|slot| Preset::for_mark(slot.mark).is_some());

        // Fast path: zero extra GPU passes or pyramid VRAM when no in-UI glass slot is visible
        if !has_glass {
            if let Some((_, gpu)) = self.gpu.as_mut() {
                gpu.pyramid = None;
            }
            f.draw_ui();
            return;
        }

        let device_key = f.device_key();
        let needs_rebuild = self
            .gpu
            .as_ref()
            .is_none_or(|(key, gpu)| *key != device_key || gpu.format != f.format);
        if needs_rebuild {
            self.gpu = None;
            let gpu = self
                .take_warmed(f.device, f.format)
                .unwrap_or_else(|| GpuResources::new(f.device, f.format));
            self.gpu = Some((device_key, gpu));
        }

        let (_, gpu) = self.gpu.as_mut().expect("ui glass gpu initialized");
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

        f.ui.draw_with_backdrop(f.encoder, f.target, clear, &mut |phase, site| {
            let Some(preset) = Preset::for_mark(site.mark) else {
                return;
            };
            if next_slot >= MAX_GLASS_SLOTS {
                return;
            }
            match phase {
                EffectPhase::Backdrop(encoder) => {
                    if let Some(backdrop) = site.backdrop {
                        gpu.build_pyramid_from_backdrop(device, encoder, backdrop, site.srgb_blend);
                    }
                }
                EffectPhase::Draw(pass) => {
                    let offset = (next_slot as u32) * UNIFORM_STRIDE;
                    next_slot += 1;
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
                    queue.write_buffer(&gpu.uniform_buf, u64::from(offset), bytemuck::bytes_of(&u));
                    let isolated = site.format == wgpu::TextureFormat::Rgba16Float
                        && site.format != gpu.format;
                    if isolated {
                        gpu.ensure_f16_pipe(device);
                    }
                    let pipe = if isolated {
                        gpu.glass_pipe_f16
                            .as_ref()
                            .expect("f16 glass pipe initialized")
                    } else {
                        &gpu.glass_pipe
                    };
                    let glass_bg = &gpu.pyramid.as_ref().expect("pyramid initialized").glass_bg;
                    pass.set_scissor_rect(sx, sy, sw, sh);
                    pass.set_pipeline(pipe);
                    pass.set_bind_group(0, glass_bg, &[offset]);
                    pass.draw(0..3, 0..1);
                    // Restore full-target scissor so subsequent Rune UI batches clip normally.
                    pass.set_scissor_rect(0, 0, site.size[0], site.size[1]);
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
