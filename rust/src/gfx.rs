//! 所有窗口共用一个 wgpu 设备，每个窗口一个 egui 上下文。

use std::sync::Arc;
use std::time::{Duration, Instant};

use winit::event::WindowEvent;
use winit::window::Window;

pub struct Gpu {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    /// 所有窗口共用的画面格式。用非 sRGB 格式，egui 在这种格式下按显示值混合颜色，截图像素原样显示。
    pub format: wgpu::TextureFormat,
    alpha_mode: wgpu::CompositeAlphaMode,
}

impl Gpu {
    /// 需要一个已经建好的窗口来选显卡和画面格式
    pub fn new(display: winit::event_loop::OwnedDisplayHandle, window: Arc<Window>) -> (Gpu, wgpu::Surface<'static>) {
        let mut desc = wgpu::InstanceDescriptor::new_with_display_handle(Box::new(display));
        desc.backends = wgpu::Backends::PRIMARY;
        let instance = wgpu::Instance::new(desc);
        let surface = instance.create_surface(window).expect("创建 surface 失败");
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        }))
        .expect("找不到显卡");
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("创建设备失败");
        let caps = surface.get_capabilities(&adapter);
        let format = [wgpu::TextureFormat::Bgra8Unorm, wgpu::TextureFormat::Rgba8Unorm]
            .into_iter()
            .find(|f| caps.formats.contains(f))
            .unwrap_or(caps.formats[0]);
        let alpha_mode = [wgpu::CompositeAlphaMode::PreMultiplied, wgpu::CompositeAlphaMode::PostMultiplied]
            .into_iter()
            .find(|m| caps.alpha_modes.contains(m))
            .unwrap_or(caps.alpha_modes[0]);
        (Gpu { instance, adapter, device, queue, format, alpha_mode }, surface)
    }

    pub fn create_surface(&self, window: Arc<Window>) -> wgpu::Surface<'static> {
        self.instance.create_surface(window).expect("创建 surface 失败")
    }

    pub fn upload_texture(&self, label: &str, w: u32, h: u32, bgra: bool, bytes: &[u8], stride: u32) -> wgpu::Texture {
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width: w.max(1), height: h.max(1), depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            // 截图像素按显示器自己的色彩空间存，原样当作显示值，不做任何转换
            format: if bgra { wgpu::TextureFormat::Bgra8Unorm } else { wgpu::TextureFormat::Rgba8Unorm },
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        self.queue.write_texture(
            texture.as_image_copy(),
            bytes,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: None },
            texture.size(),
        );
        texture
    }
}

/// 一个窗口的绘制状态
pub struct Host {
    pub window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    pub ctx: egui::Context,
    pub state: egui_winit::State,
    renderer: egui_wgpu::Renderer,
    /// 下一次需要重画的时间
    pub repaint_at: Option<Instant>,
    /// 窗口在等第一帧画好后再显示
    reveal: Option<Reveal>,
    #[cfg(target_os = "macos")]
    color_space: Option<objc2_core_foundation::CFRetained<objc2_core_graphics::CGColorSpace>>,
}

#[derive(Clone, Copy)]
pub struct Reveal {
    pub focus: bool,
    pub click_through: bool,
}

pub enum Painted {
    Done,
    /// 窗口还不可见或画面过期，稍后再试
    Skipped,
}

impl Host {
    pub fn new(gpu: &Gpu, window: Arc<Window>, surface: Option<wgpu::Surface<'static>>) -> Host {
        let surface = surface.unwrap_or_else(|| gpu.create_surface(window.clone()));
        let size = window.inner_size();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            format: gpu.format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 1,
            alpha_mode: gpu.alpha_mode,
            view_formats: vec![],
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        surface.configure(&gpu.device, &config);
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::fonts::definitions());
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let state = egui_winit::State::new(
            ctx.clone(),
            egui::ViewportId::ROOT,
            &*window,
            Some(window.scale_factor() as f32),
            None,
            Some(gpu.device.limits().max_texture_dimension_2d as usize),
        );
        let renderer = egui_wgpu::Renderer::new(
            &gpu.device,
            gpu.format,
            egui_wgpu::RendererOptions {
                msaa_samples: 1,
                depth_stencil_format: None,
                // 抖动会改变截图像素，关掉
                dithering: false,
                predictable_texture_filtering: true,
            },
        );
        Host {
            window,
            surface,
            config,
            ctx,
            state,
            renderer,
            repaint_at: None,
            reveal: None,
            #[cfg(target_os = "macos")]
            color_space: None,
        }
    }

    pub fn id(&self) -> winit::window::WindowId {
        self.window.id()
    }

    /// 处理窗口事件。返回 egui 是否用掉了这个事件。
    pub fn on_event(&mut self, gpu: &Gpu, event: &WindowEvent) -> bool {
        match event {
            WindowEvent::Resized(size) if size.width > 0 && size.height > 0 => {
                if size.width != self.config.width || size.height != self.config.height {
                    self.config.width = size.width;
                    self.config.height = size.height;
                    self.reconfigure(gpu);
                }
            }
            WindowEvent::ScaleFactorChanged { .. } => self.window.request_redraw(),
            _ => {}
        }
        let r = self.state.on_window_event(&self.window, event);
        if r.repaint {
            self.window.request_redraw();
        }
        r.consumed
    }

    fn reconfigure(&mut self, gpu: &Gpu) {
        self.surface.configure(&gpu.device, &self.config);
        // configure 会把图层色彩空间重置成 sRGB
        #[cfg(target_os = "macos")]
        if let Some(cs) = &self.color_space {
            crate::platform::set_color_space(&self.window, cs);
        }
    }

    /// 图层按这个色彩空间解释像素。截图用显示器自己的色彩空间时设成一样的，显示时不做转换。
    #[cfg(target_os = "macos")]
    pub fn set_color_space(&mut self, cs: Option<objc2_core_foundation::CFRetained<objc2_core_graphics::CGColorSpace>>) {
        let srgb = objc2_core_graphics::CGColorSpace::with_name(Some(unsafe { objc2_core_graphics::kCGColorSpaceSRGB }));
        let target = cs.or(srgb);
        if let Some(cs) = &target {
            crate::platform::set_color_space(&self.window, cs);
        }
        self.color_space = target;
    }

    /// 窗口先以全透明放到屏幕上，第一帧画好后再显示，避免闪出空白画面
    pub fn reveal_after_paint(&mut self, focus: bool, click_through: bool) {
        crate::platform::park(&self.window);
        self.reveal = Some(Reveal { focus, click_through });
        self.window.request_redraw();
    }

    pub fn is_revealing(&self) -> bool {
        self.reveal.is_some()
    }

    pub fn register_texture(&mut self, gpu: &Gpu, texture: &wgpu::Texture, nearest: bool) -> egui::TextureId {
        let view = texture.create_view(&Default::default());
        let filter = if nearest { wgpu::FilterMode::Nearest } else { wgpu::FilterMode::Linear };
        self.renderer.register_native_texture(&gpu.device, &view, filter)
    }

    pub fn free_texture(&mut self, id: egui::TextureId) {
        self.renderer.free_texture(&id);
    }

    /// 画一帧。`clear` 为 true 时只画一帧全透明。
    pub fn paint(&mut self, gpu: &Gpu, clear: bool, mut ui: impl FnMut(&egui::Context)) -> Painted {
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f) | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.reconfigure(gpu);
                self.window.request_redraw();
                return Painted::Skipped;
            }
            _ => {
                // 窗口刚放到屏幕上，系统还没更新可见状态
                self.repaint_at = Some(Instant::now() + Duration::from_millis(8));
                return Painted::Skipped;
            }
        };
        let input = self.state.take_egui_input(&self.window);
        let out = self.ctx.run_pass(input, |ctx| {
            if !clear {
                ui(ctx)
            }
        });
        self.state.handle_platform_output(&self.window, out.platform_output);
        let delay = out.viewport_output.get(&egui::ViewportId::ROOT).map(|v| v.repaint_delay).unwrap_or(Duration::MAX);
        self.repaint_at = if delay.is_zero() {
            self.window.request_redraw();
            None
        } else if delay < Duration::from_secs(3600) {
            Some(Instant::now() + delay)
        } else {
            None
        };

        let ppp = out.pixels_per_point;
        let jobs = self.ctx.tessellate(out.shapes, ppp);
        let screen = egui_wgpu::ScreenDescriptor { size_in_pixels: [self.config.width, self.config.height], pixels_per_point: ppp };
        for (id, deltas) in &out.textures_delta.set {
            for delta in deltas {
                self.renderer.update_texture(&gpu.device, &gpu.queue, *id, delta);
            }
        }
        let view = frame.texture.create_view(&Default::default());
        let mut enc = gpu.device.create_command_encoder(&Default::default());
        let cmds = self.renderer.update_buffers(&gpu.device, &gpu.queue, &mut enc, &jobs, &screen);
        {
            let pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let mut pass = pass.forget_lifetime();
            if !clear {
                self.renderer.render(&mut pass, &jobs, &screen);
            }
        }
        gpu.queue.submit(cmds.into_iter().chain([enc.finish()]));
        self.window.pre_present_notify();
        gpu.queue.present(frame);
        for id in &out.textures_delta.free {
            self.renderer.free_texture(id);
        }
        if let Some(r) = self.reveal.take() {
            crate::platform::show(&self.window, r.focus, r.click_through);
        }
        Painted::Done
    }

    /// 把一组图形离屏画成图片，返回紧密排列的 RGBA 像素。用和屏幕上完全相同的绘制方式，导出结果与所见一致。
    /// `origin` 是图片左上角在窗口里的位置（点），`size` 是物理像素尺寸。
    pub fn render_image(
        &mut self,
        gpu: &Gpu,
        shapes: Vec<egui::epaint::ClippedShape>,
        origin: egui::Pos2,
        size: [u32; 2],
        ppp: f32,
    ) -> Vec<u8> {
        let shapes: Vec<_> = shapes
            .into_iter()
            .map(|mut s| {
                let t = egui::emath::TSTransform::from_translation(-origin.to_vec2());
                s.shape.transform(t);
                s.clip_rect = t.mul_rect(s.clip_rect);
                s
            })
            .collect();
        let jobs = self.ctx.tessellate(shapes, ppp);
        let screen = egui_wgpu::ScreenDescriptor { size_in_pixels: size, pixels_per_point: ppp };
        let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("export"),
            size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: gpu.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = target.create_view(&Default::default());
        let mut enc = gpu.device.create_command_encoder(&Default::default());
        let cmds = self.renderer.update_buffers(&gpu.device, &gpu.queue, &mut enc, &jobs, &screen);
        {
            let pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let mut pass = pass.forget_lifetime();
            self.renderer.render(&mut pass, &jobs, &screen);
        }
        let row = size[0] * 4;
        let padded = row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let buf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: (padded * size[1]) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        enc.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buf,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded), rows_per_image: None },
            },
            target.size(),
        );
        gpu.queue.submit(cmds.into_iter().chain([enc.finish()]));
        let slice = buf.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
        let data = slice.get_mapped_range().expect("读取导出图片失败");
        let bgra = matches!(gpu.format, wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb);
        let mut out = Vec::with_capacity((row * size[1]) as usize);
        for y in 0..size[1] as usize {
            let line = &data[y * padded as usize..y * padded as usize + row as usize];
            if bgra {
                for px in line.chunks_exact(4) {
                    out.extend_from_slice(&[px[2], px[1], px[0], 255]);
                }
            } else {
                for px in line.chunks_exact(4) {
                    out.extend_from_slice(&[px[0], px[1], px[2], 255]);
                }
            }
        }
        drop(data);
        buf.unmap();
        out
    }
}
