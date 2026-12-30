pub mod text_render;

use std::collections::{hash_map::DefaultHasher, HashMap, HashSet};
use std::hash::{Hash, Hasher};

use bytemuck::{Pod, Zeroable};
use capture_win::video::{PixelFormat, VideoFrame};
use protocol::{OverlayId, OverlayKind, OverlaySpec};
use text_render::TextRasterizer;
use wgpu::util::DeviceExt;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct QuadUniform {
    rect: [f32; 4],
    uv_crop: [f32; 4],
    opacity: f32,
    supersample: f32,
    _pad: [f32; 2],
}

struct GpuOverlay {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
    uniform_buffer: wgpu::Buffer,
    width: u32,
    height: u32,
    text_hash: Option<u64>,
}

pub struct Compositor {
    target_format: wgpu::TextureFormat,
    sampler: wgpu::Sampler,

    nv12_bgl: wgpu::BindGroupLayout,
    nv12_pipeline: wgpu::RenderPipeline,
    nv12_uniform: wgpu::Buffer,
    nv12_y_tex: Option<wgpu::Texture>,
    nv12_uv_tex: Option<wgpu::Texture>,
    nv12_bind_group: Option<wgpu::BindGroup>,

    rgba_bgl: wgpu::BindGroupLayout,
    rgba_pipeline: wgpu::RenderPipeline,
    video_rgba_uniform: wgpu::Buffer,
    video_rgba_tex: Option<wgpu::Texture>,
    video_rgba_bind_group: Option<wgpu::BindGroup>,

    video_width: u32,
    video_height: u32,
    video_format: PixelFormat,
    has_video: bool,

    overlays: HashMap<OverlayId, GpuOverlay>,
    text_rasterizer: TextRasterizer,
}

impl Compositor {
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("compositor-linear-sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Nearest,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });

        let nv12_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("video-nv12-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/video_nv12.wgsl").into()),
        });

        let nv12_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("nv12-bgl"),
            entries: &[
                uniform_entry(0),
                sampler_entry(1),
                texture_entry(2),
                texture_entry(3),
            ],
        });
        let nv12_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("nv12-pipeline-layout"),
            bind_group_layouts: &[&nv12_bgl],
            push_constant_ranges: &[],
        });
        let nv12_pipeline = create_quad_pipeline(
            device,
            "nv12-pipeline",
            &nv12_layout,
            &nv12_shader,
            target_format,
            None,
        );

        let rgba_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("quad-rgba-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/quad_rgba.wgsl").into()),
        });
        let rgba_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("rgba-bgl"),
            entries: &[uniform_entry(0), sampler_entry(1), texture_entry(2)],
        });
        let rgba_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("rgba-pipeline-layout"),
            bind_group_layouts: &[&rgba_bgl],
            push_constant_ranges: &[],
        });
        let rgba_pipeline = create_quad_pipeline(
            device,
            "rgba-pipeline",
            &rgba_layout,
            &rgba_shader,
            target_format,
            Some(wgpu::BlendState::ALPHA_BLENDING),
        );

        let default_uniform = QuadUniform {
            rect: [0.0, 0.0, 1.0, 1.0],
            uv_crop: [0.0, 0.0, 1.0, 1.0],
            opacity: 1.0,
            supersample: 0.0,
            _pad: [0.0; 2],
        };
        let nv12_uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("nv12-uniform"),
            contents: bytemuck::bytes_of(&default_uniform),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let video_rgba_uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("video-rgba-uniform"),
            contents: bytemuck::bytes_of(&default_uniform),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        Self {
            target_format,
            sampler,
            nv12_bgl,
            nv12_pipeline,
            nv12_uniform,
            nv12_y_tex: None,
            nv12_uv_tex: None,
            nv12_bind_group: None,
            rgba_bgl,
            rgba_pipeline,
            video_rgba_uniform,
            video_rgba_tex: None,
            video_rgba_bind_group: None,
            video_width: 0,
            video_height: 0,
            video_format: PixelFormat::Rgba8,
            has_video: false,
            overlays: HashMap::new(),
            text_rasterizer: TextRasterizer::new(),
        }
    }

    pub fn target_format(&self) -> wgpu::TextureFormat {
        self.target_format
    }

    pub fn upload_video_frame(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &VideoFrame,
    ) {
        if frame.width == 0 || frame.height == 0 {
            return;
        }
        let dims_changed = self.video_width != frame.width
            || self.video_height != frame.height
            || self.video_format != frame.format;

        self.video_width = frame.width;
        self.video_height = frame.height;
        self.video_format = frame.format;
        self.has_video = true;

        match frame.format {
            PixelFormat::Nv12 => {
                let y_len = (frame.width * frame.height) as usize;
                let uv_w = frame.width / 2;
                let uv_h = frame.height / 2;
                let uv_len = (uv_w * uv_h * 2) as usize;
                if frame.data.len() < y_len + uv_len {
                    return;
                }

                if dims_changed || self.nv12_y_tex.is_none() {
                    let y_tex = device.create_texture(&wgpu::TextureDescriptor {
                        label: Some("video-y"),
                        size: wgpu::Extent3d {
                            width: frame.width,
                            height: frame.height,
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: wgpu::TextureFormat::R8Unorm,
                        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                        view_formats: &[],
                    });
                    let uv_tex = device.create_texture(&wgpu::TextureDescriptor {
                        label: Some("video-uv"),
                        size: wgpu::Extent3d {
                            width: uv_w,
                            height: uv_h,
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: wgpu::TextureFormat::Rg8Unorm,
                        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                        view_formats: &[],
                    });
                    let y_view = y_tex.create_view(&wgpu::TextureViewDescriptor::default());
                    let uv_view = uv_tex.create_view(&wgpu::TextureViewDescriptor::default());
                    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("nv12-bg"),
                        layout: &self.nv12_bgl,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: self.nv12_uniform.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::Sampler(&self.sampler),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: wgpu::BindingResource::TextureView(&y_view),
                            },
                            wgpu::BindGroupEntry {
                                binding: 3,
                                resource: wgpu::BindingResource::TextureView(&uv_view),
                            },
                        ],
                    });
                    self.nv12_y_tex = Some(y_tex);
                    self.nv12_uv_tex = Some(uv_tex);
                    self.nv12_bind_group = Some(bg);
                }

                if let (Some(y_tex), Some(uv_tex)) = (&self.nv12_y_tex, &self.nv12_uv_tex) {
                    queue.write_texture(
                        wgpu::TexelCopyTextureInfo {
                            texture: y_tex,
                            mip_level: 0,
                            origin: wgpu::Origin3d::ZERO,
                            aspect: wgpu::TextureAspect::All,
                        },
                        &frame.data[..y_len],
                        wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(frame.width),
                            rows_per_image: Some(frame.height),
                        },
                        wgpu::Extent3d {
                            width: frame.width,
                            height: frame.height,
                            depth_or_array_layers: 1,
                        },
                    );
                    queue.write_texture(
                        wgpu::TexelCopyTextureInfo {
                            texture: uv_tex,
                            mip_level: 0,
                            origin: wgpu::Origin3d::ZERO,
                            aspect: wgpu::TextureAspect::All,
                        },
                        &frame.data[y_len..y_len + uv_len],
                        wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(uv_w * 2),
                            rows_per_image: Some(uv_h),
                        },
                        wgpu::Extent3d {
                            width: uv_w,
                            height: uv_h,
                            depth_or_array_layers: 1,
                        },
                    );
                }
            }
            PixelFormat::Rgba8 => {
                let expected = (frame.width * frame.height * 4) as usize;
                if frame.data.len() < expected {
                    return;
                }
                if dims_changed || self.video_rgba_tex.is_none() {
                    let tex = create_rgba_texture(device, "video-rgba", frame.width, frame.height);
                    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
                    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("video-rgba-bg"),
                        layout: &self.rgba_bgl,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: self.video_rgba_uniform.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::Sampler(&self.sampler),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: wgpu::BindingResource::TextureView(&view),
                            },
                        ],
                    });
                    self.video_rgba_tex = Some(tex);
                    self.video_rgba_bind_group = Some(bg);
                }
                if let Some(tex) = &self.video_rgba_tex {
                    upload_rgba_texture(queue, tex, frame.width, frame.height, &frame.data[..expected]);
                }
            }
        }
    }

    pub fn upload_overlay_rgba(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        id: OverlayId,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) {
        if width == 0 || height == 0 || rgba.len() < (width * height * 4) as usize {
            return;
        }
        let need_create = match self.overlays.get(&id) {
            Some(ov) => ov.width != width || ov.height != height,
            None => true,
        };
        if need_create {
            let texture = create_rgba_texture(device, "overlay-rgba", width, height);
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let default_uniform = QuadUniform {
                rect: [0.0, 0.0, 0.2, 0.2],
                uv_crop: [0.0, 0.0, 1.0, 1.0],
                opacity: 1.0,
                supersample: 0.0,
                _pad: [0.0; 2],
            };
            let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("overlay-uniform"),
                contents: bytemuck::bytes_of(&default_uniform),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("overlay-bg"),
                layout: &self.rgba_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: uniform_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                ],
            });
            self.overlays.insert(
                id,
                GpuOverlay {
                    texture,
                    view,
                    bind_group,
                    uniform_buffer,
                    width,
                    height,
                    text_hash: None,
                },
            );
        }
        if let Some(ov) = self.overlays.get(&id) {
            upload_rgba_texture(
                queue,
                &ov.texture,
                width,
                height,
                &rgba[..(width * height * 4) as usize],
            );
        }
    }

    pub fn sync_overlays(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        specs: &[OverlaySpec],
    ) {
        let active_ids: HashSet<OverlayId> = specs.iter().map(|s| s.id).collect();
        self.overlays.retain(|id, _| active_ids.contains(id));

        for spec in specs {
            if let OverlayKind::Text {
                content,
                font_size,
                text_color,
                bg_color,
                padding,
                align,
            } = &spec.kind
            {
                let t = spec.transform.clone().clamped();
                let box_w = (((t.width * 1920.0).round() as u32) / 4 * 4).clamp(64, 2048);
                let box_h = (((t.height * 1080.0).round() as u32) / 4 * 4).clamp(32, 2048);

                let mut h = DefaultHasher::new();
                content.hash(&mut h);
                font_size.to_bits().hash(&mut h);
                text_color.hash(&mut h);
                bg_color.hash(&mut h);
                padding.to_bits().hash(&mut h);
                std::mem::discriminant(align).hash(&mut h);
                box_w.hash(&mut h);
                box_h.hash(&mut h);
                let hash = h.finish();

                let already_fresh = self
                    .overlays
                    .get(&spec.id)
                    .and_then(|ov| ov.text_hash)
                    == Some(hash);
                if !already_fresh {
                    let (w, h, rgba) = self.text_rasterizer.rasterize(
                        content,
                        *font_size,
                        *text_color,
                        *bg_color,
                        *padding,
                        *align,
                        box_w,
                        box_h,
                    );
                    self.upload_overlay_rgba(device, queue, spec.id, w, h, &rgba);
                    if let Some(ov) = self.overlays.get_mut(&spec.id) {
                        ov.text_hash = Some(hash);
                    }
                }
            }
        }
    }

    pub fn overlay_view(&self, id: &OverlayId) -> Option<&wgpu::TextureView> {
        self.overlays.get(id).map(|o| &o.view)
    }

    pub fn render_to_view(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target_view: &wgpu::TextureView,
        target_size: (u32, u32),
        overlays: &[OverlaySpec],
        include_overlays: bool,
        projector_only_filter: bool,
        view_uv: [f32; 4],
    ) {
        let vw = (view_uv[2] - view_uv[0]).max(0.01);
        let vh = (view_uv[3] - view_uv[1]).max(0.01);
        let project = |r: [f32; 4]| -> [f32; 4] {
            [
                (r[0] - view_uv[0]) / vw,
                (r[1] - view_uv[1]) / vh,
                r[2] / vw,
                r[3] / vh,
            ]
        };

        // Compute aspect-ratio preserving video rect inside target_size
        let video_rect = if self.video_width > 0 && self.video_height > 0 && target_size.0 > 0 && target_size.1 > 0 {
            let src_ar = self.video_width as f32 / self.video_height as f32;
            let dst_ar = target_size.0 as f32 / target_size.1 as f32;
            if dst_ar > src_ar {
                let w = src_ar / dst_ar;
                [(1.0 - w) * 0.5, 0.0, w, 1.0]
            } else {
                let h = dst_ar / src_ar;
                [0.0, (1.0 - h) * 0.5, 1.0, h]
            }
        } else {
            [0.0, 0.0, 1.0, 1.0]
        };
        let proj_video = project(video_rect);

        let video_supersample = if self.video_width as f32
            > (target_size.0 as f32 * proj_video[2]) * 1.05
            || self.video_height as f32 > (target_size.1 as f32 * proj_video[3]) * 1.05
        {
            1.0
        } else {
            0.0
        };

        let video_uniform = QuadUniform {
            rect: proj_video,
            uv_crop: [0.0, 0.0, 1.0, 1.0],
            opacity: 1.0,
            supersample: video_supersample,
            _pad: [0.0; 2],
        };
        if self.has_video {
            match self.video_format {
                PixelFormat::Nv12 => {
                    queue.write_buffer(&self.nv12_uniform, 0, bytemuck::bytes_of(&video_uniform));
                }
                PixelFormat::Rgba8 => {
                    queue.write_buffer(
                        &self.video_rgba_uniform,
                        0,
                        bytemuck::bytes_of(&video_uniform),
                    );
                }
            }
        }

        let mut sorted: Vec<&OverlaySpec> = if include_overlays {
            overlays
                .iter()
                .filter(|o| {
                    o.transform.visible
                        && (!projector_only_filter || o.transform.show_on_projector)
                        && self.overlays.contains_key(&o.id)
                })
                .collect()
        } else {
            Vec::new()
        };
        sorted.sort_by_key(|o| o.transform.z_index);

        for spec in &sorted {
            if let Some(ov) = self.overlays.get(&spec.id) {
                let t = spec.transform.clone().clamped();
                let proj_ov = project([t.x, t.y, t.width, t.height]);
                let ov_supersample = if (ov.width as f32) > (target_size.0 as f32 * proj_ov[2]) * 1.05
                    || (ov.height as f32) > (target_size.1 as f32 * proj_ov[3]) * 1.05
                {
                    1.0
                } else {
                    0.0
                };
                let u = QuadUniform {
                    rect: proj_ov,
                    uv_crop: [t.crop[0], t.crop[1], 1.0 - t.crop[2], 1.0 - t.crop[3]],
                    opacity: t.opacity,
                    supersample: ov_supersample,
                    _pad: [0.0; 2],
                };
                queue.write_buffer(&ov.uniform_buffer, 0, bytemuck::bytes_of(&u));
            }
        }

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("compositor-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: 0.02,
                        g: 0.025,
                        b: 0.035,
                        a: 1.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            occlusion_query_set: None,
            timestamp_writes: None,
        });

        if self.has_video {
            match self.video_format {
                PixelFormat::Nv12 => {
                    if let Some(bg) = &self.nv12_bind_group {
                        pass.set_pipeline(&self.nv12_pipeline);
                        pass.set_bind_group(0, bg, &[]);
                        pass.draw(0..6, 0..1);
                    }
                }
                PixelFormat::Rgba8 => {
                    if let Some(bg) = &self.video_rgba_bind_group {
                        pass.set_pipeline(&self.rgba_pipeline);
                        pass.set_bind_group(0, bg, &[]);
                        pass.draw(0..6, 0..1);
                    }
                }
            }
        }

        if !sorted.is_empty() {
            pass.set_pipeline(&self.rgba_pipeline);
            for spec in sorted {
                if let Some(ov) = self.overlays.get(&spec.id) {
                    pass.set_bind_group(0, &ov.bind_group, &[]);
                    pass.draw(0..6, 0..1);
                }
            }
        }
    }
}

/// Dedicated physical-pixel render target for the Display 1 local program monitor
/// (zero staging readback buffers; displayed 1:1 with Nearest filtering in egui).
pub struct LocalMonitorTarget {
    pub width: u32,
    pub height: u32,
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    pub egui_view: wgpu::TextureView,
}

impl LocalMonitorTarget {
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        srgb_view_supported: bool,
    ) -> Self {
        let w = width.clamp(1, 3840);
        let h = height.clamp(1, 2160);
        let srgb_format = format.add_srgb_suffix();
        let use_srgb_view = srgb_view_supported && srgb_format != format;
        let view_formats = if use_srgb_view {
            vec![srgb_format]
        } else {
            Vec::new()
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("local-monitor-tex"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &view_formats,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let egui_view = if use_srgb_view {
            texture.create_view(&wgpu::TextureViewDescriptor {
                format: Some(srgb_format),
                ..Default::default()
            })
        } else {
            texture.create_view(&wgpu::TextureViewDescriptor::default())
        };
        Self {
            width: w,
            height: h,
            texture,
            view,
            egui_view,
        }
    }
}

/// Offscreen texture + staging buffer pair for non-blocking preview readback to System 3.
pub struct PreviewReadback {
    pub width: u32,
    pub height: u32,
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    is_bgra: bool,
    padded_bytes_per_row: u32,
    buffers: [wgpu::Buffer; 2],
    write_idx: usize,
    pending: [bool; 2],
    map_requested: [bool; 2],
    map_result: [std::sync::Arc<std::sync::atomic::AtomicU8>; 2], // 0=waiting, 1=ok, 2=err
}

impl PreviewReadback {
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> Self {
        let is_bgra = matches!(
            format,
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
        );
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("preview-readback-tex"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        let unpadded = width * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bytes_per_row = (unpadded + align - 1) & !(align - 1);
        let size = (padded_bytes_per_row * height) as u64;

        let make_buf = |label| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            })
        };

        Self {
            width,
            height,
            texture,
            view,
            is_bgra,
            padded_bytes_per_row,
            buffers: [make_buf("preview-stage-0"), make_buf("preview-stage-1")],
            write_idx: 0,
            pending: [false, false],
            map_requested: [false, false],
            map_result: [
                std::sync::Arc::new(std::sync::atomic::AtomicU8::new(0)),
                std::sync::Arc::new(std::sync::atomic::AtomicU8::new(0)),
            ],
        }
    }

    pub fn enqueue_copy(&mut self, encoder: &mut wgpu::CommandEncoder) {
        let idx = self.write_idx;
        if self.pending[idx] {
            return;
        }
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &self.buffers[idx],
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.padded_bytes_per_row),
                    rows_per_image: Some(self.height),
                },
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );
        self.pending[idx] = true;
        self.map_requested[idx] = false;
        self.map_result[idx].store(0, std::sync::atomic::Ordering::Release);
        self.write_idx = 1 - idx;
    }

    /// Maps the alternate staging buffer if ready and returns tightly packed RGB bytes (for fast JPEG encode).
    pub fn try_take_rgb(&mut self, device: &wgpu::Device) -> Option<Vec<u8>> {
        let read_idx = 1 - self.write_idx;
        if !self.pending[read_idx] {
            return None;
        }
        let buf = &self.buffers[read_idx];
        let slice = buf.slice(..);
        if !self.map_requested[read_idx] {
            let flag = std::sync::Arc::clone(&self.map_result[read_idx]);
            flag.store(0, std::sync::atomic::Ordering::Release);
            slice.map_async(wgpu::MapMode::Read, move |res| {
                let code = if res.is_ok() { 1 } else { 2 };
                flag.store(code, std::sync::atomic::Ordering::Release);
            });
            self.map_requested[read_idx] = true;
        }

        device.poll(wgpu::Maintain::Poll);
        let state = self.map_result[read_idx].load(std::sync::atomic::Ordering::Acquire);
        if state == 0 {
            return None;
        }
        if state == 2 {
            self.pending[read_idx] = false;
            self.map_requested[read_idx] = false;
            return None;
        }

        let mapped = slice.get_mapped_range();
        let w = self.width as usize;
        let h = self.height as usize;
        let stride = self.padded_bytes_per_row as usize;
        let mut rgb = vec![0u8; w * h * 3];
        if self.is_bgra {
            for y in 0..h {
                let row = &mapped[y * stride..y * stride + w * 4];
                let dst = &mut rgb[y * w * 3..(y + 1) * w * 3];
                for x in 0..w {
                    dst[x * 3] = row[x * 4 + 2];
                    dst[x * 3 + 1] = row[x * 4 + 1];
                    dst[x * 3 + 2] = row[x * 4];
                }
            }
        } else {
            for y in 0..h {
                let row = &mapped[y * stride..y * stride + w * 4];
                let dst = &mut rgb[y * w * 3..(y + 1) * w * 3];
                for x in 0..w {
                    dst[x * 3] = row[x * 4];
                    dst[x * 3 + 1] = row[x * 4 + 1];
                    dst[x * 3 + 2] = row[x * 4 + 2];
                }
            }
        }
        drop(mapped);
        buf.unmap();
        self.pending[read_idx] = false;
        self.map_requested[read_idx] = false;
        Some(rgb)
    }

    /// Maps the alternate staging buffer if ready and returns tightly packed 4-byte pixel rows
    /// `(width, height, is_bgra, pixels)` for composited full background recording.
    pub fn try_take_pixels(&mut self, device: &wgpu::Device) -> Option<(u32, u32, bool, Vec<u8>)> {
        let read_idx = 1 - self.write_idx;
        if !self.pending[read_idx] {
            return None;
        }
        let buf = &self.buffers[read_idx];
        let slice = buf.slice(..);
        if !self.map_requested[read_idx] {
            let flag = std::sync::Arc::clone(&self.map_result[read_idx]);
            flag.store(0, std::sync::atomic::Ordering::Release);
            slice.map_async(wgpu::MapMode::Read, move |res| {
                let code = if res.is_ok() { 1 } else { 2 };
                flag.store(code, std::sync::atomic::Ordering::Release);
            });
            self.map_requested[read_idx] = true;
        }

        device.poll(wgpu::Maintain::Poll);
        let state = self.map_result[read_idx].load(std::sync::atomic::Ordering::Acquire);
        if state == 0 {
            return None;
        }
        if state == 2 {
            self.pending[read_idx] = false;
            self.map_requested[read_idx] = false;
            return None;
        }

        let mapped = slice.get_mapped_range();
        let w = self.width as usize;
        let h = self.height as usize;
        let stride = self.padded_bytes_per_row as usize;
        let row_bytes = w * 4;
        let mut packed = vec![0u8; row_bytes * h];
        for y in 0..h {
            let src = &mapped[y * stride..y * stride + row_bytes];
            let dst = &mut packed[y * row_bytes..(y + 1) * row_bytes];
            dst.copy_from_slice(src);
        }
        drop(mapped);
        buf.unmap();
        self.pending[read_idx] = false;
        self.map_requested[read_idx] = false;
        Some((self.width, self.height, self.is_bgra, packed))
    }
}

fn uniform_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn create_quad_pipeline(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    format: wgpu::TextureFormat,
    blend: Option<wgpu::BlendState>,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            buffers: &[],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend,
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview: None,
        cache: None,
    })
}

fn create_rgba_texture(
    device: &wgpu::Device,
    label: &str,
    width: u32,
    height: u32,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

fn upload_rgba_texture(
    queue: &wgpu::Queue,
    tex: &wgpu::Texture,
    width: u32,
    height: u32,
    rgba: &[u8],
) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        rgba,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 4),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
}
