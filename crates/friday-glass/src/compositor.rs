//! Rune `Compositor<S>` implementation driving Friday's real-time GPU Liquid Glass passes.

use friday_core::settings::LiquidGlassQuality;
use rune::compose::{Compositor, DeviceKey, Frame};
use rune::render::EffectSite;

use crate::backdrop::{
    BackdropStatus, DesktopBackdropManager, ScreenRect, generate_procedural_backdrop,
};
use crate::params::{GlassRenderConfig, GlassUniforms};

/// `El::effect(MARK_DESKTOP_GLASS)` tag for the main window's desktop-aware Liquid Glass surface.
pub const MARK_DESKTOP_GLASS: u32 = 0xF101;
/// `El::effect(MARK_POPOVER_GLASS)` tag for elevated popover/menu/dialog frosted glass surfaces.
pub const MARK_POPOVER_GLASS: u32 = 0xF102;

const PYRAMID_MIPS: u32 = 5;
const MAX_GLASS_SLOTS: usize = 16;
const UNIFORM_STRIDE: u32 = 256;
const SHADER_WGSL: &str = include_str!("glass.wgsl");

/// Trait implemented by app state `S` so `LiquidGlassCompositor` stays decoupled from UI internals.
pub trait GlassStateProvider {
    fn glass_config(
        &self,
        system_dark: bool,
        now: f64,
        pointer_px: Option<[f32; 2]>,
    ) -> GlassRenderConfig;

    /// Optional live window placement `(physical_rect, visible, desktop_capture_enabled)`.
    fn window_backdrop_sync(&self) -> Option<(ScreenRect, bool, bool)> {
        None
    }

    /// Receives live backdrop capture diagnostics for display in Settings / About.
    fn on_backdrop_status(&mut self, _status: BackdropStatus) {}
}

#[allow(dead_code)]
struct GpuResources {
    device_key: DeviceKey,
    format: wgpu::TextureFormat,
    size: (u32, u32),
    sampler: wgpu::Sampler,
    down_bgl: wgpu::BindGroupLayout,
    down_pipe: wgpu::RenderPipeline,
    glass_bgl: wgpu::BindGroupLayout,
    glass_pipe: wgpu::RenderPipeline,
    glass_pipe_f16: wgpu::RenderPipeline,
    uniform_buf: wgpu::Buffer,
    backdrop_tex: wgpu::Texture,
    backdrop_view: wgpu::TextureView,
    pyramid_tex: wgpu::Texture,
    pyramid_full_view: wgpu::TextureView,
    pyramid_mip_views: Vec<wgpu::TextureView>,
    down_bgs: Vec<wgpu::BindGroup>,
    glass_bg: wgpu::BindGroup,
    uploaded_dark: Option<bool>,
    uploaded_revision: Option<u64>,
}

impl GpuResources {
    fn new(
        device: &wgpu::Device,
        device_key: DeviceKey,
        format: wgpu::TextureFormat,
        size: (u32, u32),
    ) -> Self {
        let w = size.0.max(2);
        let h = size.1.max(2);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("friday-liquid-glass"),
            source: wgpu::ShaderSource::Wgsl(SHADER_WGSL.into()),
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("friday-glass-linear"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let down_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("friday-glass-down-bgl"),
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
            ],
        });

        let down_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("friday-glass-down-pl"),
            bind_group_layouts: &[Some(&down_bgl)],
            immediate_size: 0,
        });

        let down_pipe = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("friday-glass-down-pipe"),
            layout: Some(&down_pl),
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
                entry_point: Some("fs_downsample"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let glass_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("friday-glass-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: std::num::NonZeroU64::new(
                            size_of::<GlassUniforms>() as u64
                        ),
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
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let glass_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("friday-glass-pl"),
            bind_group_layouts: &[Some(&glass_bgl)],
            immediate_size: 0,
        });

        let make_glass_pipe = |target_format: wgpu::TextureFormat, label: &'static str| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&glass_pl),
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
                    entry_point: Some("fs_glass"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: target_format,
                        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let glass_pipe = make_glass_pipe(format, "friday-glass-pipe");
        let glass_pipe_f16 =
            make_glass_pipe(wgpu::TextureFormat::Rgba16Float, "friday-glass-pipe-f16");

        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("friday-glass-uniform-ring"),
            size: (MAX_GLASS_SLOTS as u64) * u64::from(UNIFORM_STRIDE),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let backdrop_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("friday-glass-backdrop"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let backdrop_view = backdrop_tex.create_view(&Default::default());

        let pw = (w / 2).max(1);
        let ph = (h / 2).max(1);
        let max_mips = ((pw.max(ph) as f32).log2().floor() as u32 + 1).clamp(1, PYRAMID_MIPS);
        let pyramid_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("friday-glass-pyramid"),
            size: wgpu::Extent3d {
                width: pw,
                height: ph,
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

        let mut down_bgs = Vec::with_capacity(max_mips as usize);
        for mip in 0..max_mips as usize {
            let src_view = if mip == 0 {
                &backdrop_view
            } else {
                &pyramid_mip_views[mip - 1]
            };
            down_bgs.push(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("friday-glass-down-bg"),
                layout: &down_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(src_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&sampler),
                    },
                ],
            }));
        }

        let glass_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("friday-glass-bg"),
            layout: &glass_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &uniform_buf,
                        offset: 0,
                        size: std::num::NonZeroU64::new(size_of::<GlassUniforms>() as u64),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&backdrop_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&pyramid_full_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });

        Self {
            device_key,
            format,
            size,
            sampler,
            down_bgl,
            down_pipe,
            glass_bgl,
            glass_pipe,
            glass_pipe_f16,
            uniform_buf,
            backdrop_tex,
            backdrop_view,
            pyramid_tex,
            pyramid_full_view,
            pyramid_mip_views,
            down_bgs,
            glass_bg,
            uploaded_dark: None,
            uploaded_revision: None,
        }
    }

    fn upload_rgba(&mut self, queue: &wgpu::Queue, rgba: &[u8]) {
        let w = self.size.0.max(2);
        let h = self.size.1.max(2);
        if rgba.len() != (w * h * 4) as usize {
            return;
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.backdrop_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * 4),
                rows_per_image: Some(h),
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
    }

    fn build_pyramid(&self, encoder: &mut wgpu::CommandEncoder) {
        for (mip, target_view) in self.pyramid_mip_views.iter().enumerate() {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("friday-glass-pyramid-mip"),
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
            pass.set_bind_group(0, &self.down_bgs[mip], &[]);
            pass.draw(0..3, 0..1);
        }
    }

    fn build_uniforms(
        &self,
        cfg: &GlassRenderConfig,
        site: &EffectSite<'_>,
        is_popover: bool,
    ) -> GlassUniforms {
        let scale = site.scale.max(1.0);
        let radius_px = if site.instance.radii[0] > 0.0 {
            site.instance.radii[0]
        } else {
            cfg.corner_radius * scale
        };
        let quality = match cfg.quality {
            LiquidGlassQuality::High => 0.0,
            LiquidGlassQuality::Balanced => 1.0,
            LiquidGlassQuality::Reduced => 2.0,
        };
        let thickness_px = (14.0 + 18.0 * cfg.refraction) * scale;
        let bevel_px = (10.0 + 14.0 * cfg.refraction) * scale;
        let ior = 1.38 + 0.18 * cfg.refraction;
        let dispersion = 0.065 * cfg.dispersion;
        let frost = if is_popover {
            18.0 + 12.0 * cfg.density
        } else {
            10.0 + 16.0 * cfg.density
        };
        GlassUniforms {
            rect: site.instance.rect,
            viewport: [self.size.0 as f32, self.size.1 as f32, scale, radius_px],
            optics: [thickness_px, bevel_px, ior, dispersion],
            material: [
                frost,
                cfg.density,
                if cfg.dark { 1.0 } else { 0.0 },
                if site.srgb_blend { 1.0 } else { 0.0 },
            ],
            tint: [cfg.tint_rgb[0], cfg.tint_rgb[1], cfg.tint_rgb[2], 0.95],
            solid: [
                cfg.solid_rgb[0],
                cfg.solid_rgb[1],
                cfg.solid_rgb[2],
                if cfg.enabled { 1.0 } else { 0.0 },
            ],
            interact: [
                cfg.pointer_px[0],
                cfg.pointer_px[1],
                if cfg.pointer_active { 1.0 } else { 0.0 },
                quality,
            ],
            extra: [
                self.pyramid_mip_views.len() as f32,
                site.opacity,
                cfg.time,
                if is_popover { 1.0 } else { 0.0 },
            ],
            origin: [site.origin[0], site.origin[1], 0.0, 0.0],
        }
    }
}

/// Rune compositor driving Friday's Liquid Glass background and popover passes.
pub struct LiquidGlassCompositor {
    backdrop: DesktopBackdropManager,
    gpu: Option<GpuResources>,
}

impl LiquidGlassCompositor {
    pub fn new(backdrop: DesktopBackdropManager) -> Self {
        Self {
            backdrop,
            gpu: None,
        }
    }
}

impl<S: GlassStateProvider + 'static> Compositor<S> for LiquidGlassCompositor {
    fn release_gpu(&mut self) {
        self.gpu = None;
    }

    fn render(&mut self, f: &mut Frame<'_, S>) {
        let device_key = f.device_key();
        let needs_rebuild = self
            .gpu
            .as_ref()
            .is_none_or(|g| g.device_key != device_key || g.format != f.format || g.size != f.size);
        if needs_rebuild {
            self.gpu = None;
            self.gpu = Some(GpuResources::new(f.device, device_key, f.format, f.size));
        }

        let scale = f.rt.env.scale;
        let pointer_px = f.rt.pointer().map(|(x, y)| [x * scale, y * scale]);
        if let Some((rect, visible, desktop_enabled)) = f.rt.state.window_backdrop_sync() {
            self.backdrop.sync_window(rect, visible, desktop_enabled);
        }
        let cfg =
            f.rt.state
                .glass_config(f.rt.env.system_dark, f.rt.t, pointer_px);

        let gpu = self.gpu.as_mut().expect("gpu initialized");
        let w = gpu.size.0.max(2);
        let h = gpu.size.1.max(2);

        // 1. Update backdrop texture (live Windows desktop or procedural studio fallback)
        let mut backdrop_dirty = false;
        if cfg.enabled && cfg.desktop_refraction {
            if let Some(frame) = self.backdrop.poll_frame()
                && frame.width == w
                && frame.height == h
            {
                if gpu.uploaded_revision != Some(frame.revision) {
                    gpu.upload_rgba(f.queue, &frame.rgba);
                    gpu.uploaded_revision = Some(frame.revision);
                    gpu.uploaded_dark = None;
                    backdrop_dirty = true;
                }
            } else if gpu.uploaded_revision.is_none() && gpu.uploaded_dark != Some(cfg.dark) {
                let proc_rgba = generate_procedural_backdrop(w, h, cfg.dark);
                gpu.upload_rgba(f.queue, &proc_rgba);
                gpu.uploaded_dark = Some(cfg.dark);
                gpu.uploaded_revision = None;
                backdrop_dirty = true;
            }
        } else if gpu.uploaded_dark != Some(cfg.dark) {
            let proc_rgba = generate_procedural_backdrop(w, h, cfg.dark);
            gpu.upload_rgba(f.queue, &proc_rgba);
            gpu.uploaded_dark = Some(cfg.dark);
            gpu.uploaded_revision = None;
            backdrop_dirty = true;
        }
        f.rt.state.on_backdrop_status(self.backdrop.status());

        // 2. Rebuild 13-tap Jimenez blur pyramid when backdrop changed
        if backdrop_dirty && cfg.enabled {
            gpu.build_pyramid(f.encoder);
        }

        // 3. Encode Rune UI + Liquid Glass effect slots in exact painter order.
        //    Each glass slot receives its own 256-byte-aligned uniform slice (handling main pass
        //    AND isolated `Rgba16Float` popover/modal layers with exact `site.origin` & `site.format`).
        let clear = f.rt.clear_color();
        f.ui.set_fade_stops(f.rt.fade_stops());
        f.ui.prepare(
            f.device,
            f.queue,
            &mut f.rt.text.atlas,
            &f.rt.instances,
            f.size,
        );
        let gpu_ref: &GpuResources = gpu;
        let queue = f.queue;
        let mut next_slot = 0usize;
        f.ui.draw_with(f.encoder, f.target, clear, &mut |pass, site| {
            let is_popover = match site.mark {
                MARK_DESKTOP_GLASS => false,
                MARK_POPOVER_GLASS => true,
                _ => return,
            };
            if next_slot >= MAX_GLASS_SLOTS {
                return;
            }
            let offset = (next_slot as u32) * UNIFORM_STRIDE;
            next_slot += 1;
            let u = gpu_ref.build_uniforms(&cfg, site, is_popover);
            queue.write_buffer(
                &gpu_ref.uniform_buf,
                u64::from(offset),
                bytemuck::bytes_of(&u),
            );
            let pipe = if site.format == wgpu::TextureFormat::Rgba16Float {
                &gpu_ref.glass_pipe_f16
            } else {
                &gpu_ref.glass_pipe
            };
            pass.set_pipeline(pipe);
            pass.set_bind_group(0, &gpu_ref.glass_bg, &[offset]);
            pass.draw(0..3, 0..1);
        });
    }
}
