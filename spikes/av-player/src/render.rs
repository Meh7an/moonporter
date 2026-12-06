//! wgpu presentation of the dancer video: four 8-bit planes converted and composited on the GPU.

use anyhow::{Context, Result, anyhow, bail};
use ffmpeg_next::{format::Pixel, frame};
use sdl3::video::Window;

/// The backdrop the dancer is composited over: a plain vertical gradient.
const BACKDROP_TOP: [f32; 4] = [0.10, 0.12, 0.20, 1.0];
const BACKDROP_BOTTOM: [f32; 4] = [0.02, 0.02, 0.05, 1.0];
const UNIFORM_BYTES: usize = 48;

/// Draws one video frame at a time, letterboxed in the window.
pub struct Renderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    uniforms: wgpu::Buffer,
    planes: [wgpu::Texture; 4],
    video_size: (u32, u32),
}

impl Renderer {
    /// Creates the surface, the textures for a video of this size and the pipeline.
    ///
    /// The window must outlive the renderer.
    ///
    /// # Errors
    ///
    /// Fails when no adapter or device is available or the surface cannot be created.
    pub fn new(window: &Window, video_size: (u32, u32)) -> Result<Self> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        // SAFETY: the caller keeps the window alive for as long as the renderer exists.
        let surface = unsafe {
            let target = wgpu::SurfaceTargetUnsafe::from_display_and_window(window, window)?;
            instance.create_surface_unsafe(target)?
        };
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        }))
        .context("no suitable graphics adapter")?;
        println!("gpu: {:?}", adapter.get_info());
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .context("opening the graphics device")?;

        let (width, height) = window.size_in_pixels();
        let capabilities = surface.get_capabilities(&adapter);
        // The video is already gamma-encoded, so it must not go through an sRGB surface format.
        let format = capabilities
            .formats
            .iter()
            .copied()
            .find(|format| format.remove_srgb_suffix() == *format)
            .or_else(|| capabilities.formats.first().copied())
            .context("the surface reports no formats")?;
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: width.max(1),
            height: height.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode: capabilities
                .alpha_modes
                .first()
                .copied()
                .context("the surface reports no alpha modes")?,
            view_formats: Vec::new(),
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        surface.configure(&device, &config);

        let planes = create_planes(&device, video_size);
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("video params"),
            size: UNIFORM_BYTES as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..wgpu::SamplerDescriptor::default()
        });
        let layout = bind_group_layout(&device);
        let views: Vec<wgpu::TextureView> = planes
            .iter()
            .map(|plane| plane.create_view(&wgpu::TextureViewDescriptor::default()))
            .collect();
        let mut entries = vec![
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniforms.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(&sampler),
            },
        ];
        for (offset, view) in views.iter().enumerate() {
            entries.push(wgpu::BindGroupEntry {
                binding: 2 + offset as u32,
                resource: wgpu::BindingResource::TextureView(view),
            });
        }
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("video planes"),
            layout: &layout,
            entries: &entries,
        });
        let pipeline = create_pipeline(&device, &layout, format);

        let renderer = Self {
            surface,
            device,
            queue,
            config,
            pipeline,
            bind_group,
            uniforms,
            planes,
            video_size,
        };
        renderer.write_uniforms();
        Ok(renderer)
    }

    /// Reconfigures the surface after the window's pixel size changed.
    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 || (width, height) == (self.config.width, self.config.height) {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
        self.write_uniforms();
    }

    /// Copies a decoded frame's four planes into the textures.
    ///
    /// # Errors
    ///
    /// Fails when the frame is not planar YUV with alpha at the video's size.
    pub fn upload(&self, frame: &frame::Video) -> Result<()> {
        if frame.format() != Pixel::YUVA420P {
            bail!("expected YUVA420P frames, got {:?}", frame.format());
        }
        if (frame.width(), frame.height()) != self.video_size {
            bail!("frame size changed to {}x{}", frame.width(), frame.height());
        }
        for (index, texture) in self.planes.iter().enumerate() {
            let size = texture.size();
            self.queue.write_texture(
                texture.as_image_copy(),
                frame.data(index),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(u32::try_from(frame.stride(index))?),
                    rows_per_image: None,
                },
                size,
            );
        }
        Ok(())
    }

    /// Draws the current planes and presents the result, waiting for the display's refresh.
    ///
    /// # Errors
    ///
    /// Fails when the surface cannot provide a texture to draw into.
    pub fn draw(&mut self) -> Result<()> {
        let output = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(texture)
            | wgpu::CurrentSurfaceTexture::Suboptimal(texture) => texture,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.device, &self.config);
                return Ok(());
            }
            other => return Err(anyhow!("no surface texture: {other:?}")),
        };
        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("video"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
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
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit(Some(encoder.finish()));
        self.queue.present(output);
        Ok(())
    }

    fn write_uniforms(&self) {
        let rect = fit_rect((self.config.width, self.config.height), self.video_size);
        let mut bytes = [0_u8; UNIFORM_BYTES];
        let values = rect.iter().chain(&BACKDROP_TOP).chain(&BACKDROP_BOTTOM);
        for (chunk, value) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(values) {
            chunk.copy_from_slice(&value.to_ne_bytes());
        }
        self.queue.write_buffer(&self.uniforms, 0, &bytes);
    }
}

/// The video's rectangle in window UV (x, y, width, height), scaled to fit and centred.
pub fn fit_rect(window: (u32, u32), video: (u32, u32)) -> [f32; 4] {
    let window_aspect = window.0 as f32 / window.1.max(1) as f32;
    let video_aspect = video.0 as f32 / video.1.max(1) as f32;
    if window_aspect >= video_aspect {
        let width = video_aspect / window_aspect;
        [(1.0 - width) / 2.0, 0.0, width, 1.0]
    } else {
        let height = window_aspect / video_aspect;
        [0.0, (1.0 - height) / 2.0, 1.0, height]
    }
}

fn create_planes(device: &wgpu::Device, (width, height): (u32, u32)) -> [wgpu::Texture; 4] {
    let make = |label: &'static str, width: u32, height: u32| {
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
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
    };
    let (half_width, half_height) = (width.div_ceil(2), height.div_ceil(2));
    [
        make("plane y", width, height),
        make("plane u", half_width, half_height),
        make("plane v", half_width, half_height),
        make("plane a", width, height),
    ]
}

fn bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let texture = |binding| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("video"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            texture(2),
            texture(3),
            texture(4),
            texture(5),
        ],
    })
}

fn create_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("video"),
        source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("video"),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("video"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(format.into())],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_fit_rect_wide_window_pillarboxes_the_video() {
        let rect = fit_rect((1600, 800), (640, 360));
        assert!((rect[1] - 0.0).abs() < 1e-6 && (rect[3] - 1.0).abs() < 1e-6);
        assert!((rect[2] - (640.0 / 360.0) / 2.0).abs() < 1e-6);
        assert!((rect[0] - (1.0 - rect[2]) / 2.0).abs() < 1e-6);
    }

    #[test]
    fn test_fit_rect_tall_window_letterboxes_the_video() {
        let rect = fit_rect((800, 800), (640, 360));
        assert!((rect[0] - 0.0).abs() < 1e-6 && (rect[2] - 1.0).abs() < 1e-6);
        assert!((rect[3] - 360.0 / 640.0).abs() < 1e-6);
        assert!((rect[1] - (1.0 - rect[3]) / 2.0).abs() < 1e-6);
    }

    #[test]
    fn test_fit_rect_matching_aspect_fills_the_window() {
        assert_eq!(fit_rect((1280, 720), (640, 360)), [0.0, 0.0, 1.0, 1.0]);
    }
}
