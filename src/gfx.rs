//! Drawing with the GPU, through wgpu: Vulkan, or OpenGL where there is no
//! Vulkan. The window is a list of rectangles (gfx.wgsl) in one draw call.

use std::{
    borrow::Cow,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use bytemuck::{Pod, Zeroable};
use wgpu::*;
use winit::{event_loop::ActiveEventLoop, window::Window};

use crate::{config, theme::Rgba};

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    pub fn inset(&self, x: f32, y: f32) -> Self {
        Self::new(self.x + x, self.y + y, self.w - 2.0 * x, self.h - 2.0 * y)
    }

    pub fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    /// On whole pixels, so that edges are sharp.
    pub fn round(&self) -> Self {
        let (x, y) = (self.x.round(), self.y.round());
        Self::new(x, y, self.right().round() - x, self.bottom().round() - y)
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Quad {
    rect: [f32; 4],
    uv: [f32; 4],
    clip: [f32; 4],
    color: [u8; 4],
    border: [u8; 4],
    shape: [f32; 2],
    kind: u32,
}

const ATTRIBUTES: [VertexAttribute; 7] = vertex_attr_array![
    0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Unorm8x4, 4 => Unorm8x4, 5 => Float32x2, 6 => Uint32
];

/// Where a glyph is in its atlas, and where it goes relative to its origin
/// on the baseline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sprite {
    pub uv: [f32; 4],
    pub left: f32,
    pub top: f32,
    /// In the colour atlas (emoji): drawn as it is, not in the text's colour.
    pub color: bool,
}

/// What to draw, back to front, in pixels.
pub struct Scene {
    quads: Vec<Quad>,
    clips: Vec<Rect>,
    /// For the miniatures of the tabs: scale, then move.
    transform: (f32, f32, f32),
}

const EVERYWHERE: Rect = Rect::new(-1e6, -1e6, 2e6, 2e6);

impl Scene {
    pub fn new() -> Self {
        Self { quads: Vec::new(), clips: Vec::new(), transform: (1.0, 0.0, 0.0) }
    }

    pub fn clear(&mut self) {
        self.quads.clear();
        self.clips.clear();
    }

    pub fn clip(&self) -> Rect {
        self.clips.last().copied().unwrap_or(EVERYWHERE)
    }

    pub fn push_clip(&mut self, r: Rect) {
        let (r, c) = (r.round(), self.clip());
        let (x, y) = (r.x.max(c.x), r.y.max(c.y));
        self.clips.push(Rect::new(x, y, (r.right().min(c.right()) - x).max(0.0), (r.bottom().min(c.bottom()) - y).max(0.0)));
    }

    pub fn pop_clip(&mut self) {
        self.clips.pop();
    }

    /// Draw with everything scaled and moved.
    pub fn transformed(&mut self, scale: f32, x: f32, y: f32, draw: impl FnOnce(&mut Self)) {
        self.transform = (scale, x, y);
        draw(self);
        self.transform = (1.0, 0.0, 0.0);
    }

    fn push(&mut self, r: Rect, uv: [f32; 4], color: Rgba, border: Rgba, shape: [f32; 2], kind: u32) {
        let (s, dx, dy) = self.transform;
        let r = if s == 1.0 { r } else { Rect::new(r.x * s + dx, r.y * s + dy, r.w * s, r.h * s) };
        let c = self.clip();
        if r.w <= 0.0 || r.h <= 0.0 || r.x >= c.right() || r.y >= c.bottom() || r.right() <= c.x || r.bottom() <= c.y {
            return;
        }
        self.quads.push(Quad {
            rect: [r.x, r.y, r.w, r.h],
            uv,
            clip: [c.x, c.y, c.right(), c.bottom()],
            color: color.0,
            border: border.0,
            shape,
            kind,
        });
    }

    pub fn rect(&mut self, r: Rect, color: Rgba) {
        self.push(r, [0.0; 4], color, color, [0.0; 2], 0);
    }

    pub fn rounded(&mut self, r: Rect, radius: f32, color: Rgba) {
        let r = r.round();
        self.push(r, [0.0; 4], color, color, [radius.min(r.w / 2.0).min(r.h / 2.0), 0.0], 0);
    }

    pub fn bordered(&mut self, r: Rect, radius: f32, color: Rgba, border: Rgba, width: f32) {
        self.push(r.round(), [0.0; 4], color, border, [radius, width.max(1.0)], 0);
    }

    pub fn circle(&mut self, x: f32, y: f32, radius: f32, color: Rgba) {
        self.push(Rect::new(x - radius, y - radius, 2.0 * radius, 2.0 * radius), [0.0; 4], color, color, [radius, 0.0], 0);
    }

    pub fn shadow(&mut self, r: Rect, radius: f32, reach: f32) {
        let color = Rgba::new(0x000000).alpha(0.45);
        let down = reach / 4.0;
        self.push(Rect::new(r.x, r.y + down, r.w, r.h).inset(-reach, -reach), [0.0; 4], color, color, [radius, reach], 3);
    }

    pub fn wave(&mut self, r: Rect, thickness: f32, length: f32, color: Rgba) {
        // The phase follows the pixels, so that the wave goes on in the next cell.
        self.push(r, [r.x, 0.0, r.w, 0.0], color, color, [thickness, length], 4);
    }

    /// A glyph with its origin at x, y.
    pub fn sprite(&mut self, s: &Sprite, x: f32, y: f32, color: Rgba) {
        let r = Rect::new(x + s.left, y - s.top, s.uv[2], s.uv[3]);
        self.push(r, s.uv, color, color, [0.0; 2], if s.color { 2 } else { 1 });
    }
}

/// Pixels on their way to an atlas.
pub struct Upload {
    pub color: bool,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub data: Vec<u8>,
}

pub const MASK_ATLAS: u32 = 2048;
pub const COLOR_ATLAS: u32 = 1024;

pub struct Gpu {
    instance: Instance,
    window: Arc<Window>,
    surface: Surface<'static>,
    device: Device,
    queue: Queue,
    config: SurfaceConfiguration,
    pipeline: RenderPipeline,
    corners: RenderPipeline,
    bind_group: BindGroup,
    screen: Buffer,
    quads: Buffer,
    mask: Texture,
    color: Texture,
    /// The card and how it is reached, for the help page.
    pub name: String,
    /// The window can have see-through parts: rounded corners, opacity.
    pub transparent: bool,
    lost: Arc<AtomicBool>,
}

pub enum Drawn {
    Yes,
    /// Nothing was drawn; ask again.
    Again,
    /// The window cannot be seen.
    Hidden,
    /// The card was reset: everything on it must be made anew.
    Lost,
}

impl Gpu {
    pub fn new(events: &ActiveEventLoop, window: Arc<Window>, wanted: &config::Gpu, first: bool) -> Result<Self, String> {
        // Only before there are other threads that may read the environment.
        let asleep = first.then(|| LetNvidiaSleep::if_unused(&wanted.card));
        let found = Self::find(events, &window, wanted);
        drop(asleep);
        let (instance, surface, adapter) = found?;
        let info = adapter.get_info();
        let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor {
            label: None,
            required_features: Features::empty(),
            required_limits: Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits()),
            memory_hints: MemoryHints::MemoryUsage,
            ..Default::default()
        }))
        .map_err(|e| format!("{}: {e}", info.name))?;
        let lost = Arc::new(AtomicBool::new(false));
        device.set_device_lost_callback({
            let (lost, window) = (lost.clone(), window.clone());
            move |reason, _| {
                if reason != DeviceLostReason::Destroyed {
                    lost.store(true, Ordering::Relaxed);
                    window.request_redraw();
                }
            }
        });

        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| matches!(f, TextureFormat::Bgra8Unorm | TextureFormat::Rgba8Unorm))
            .or(caps.formats.first().copied())
            .ok_or("the window has no usable pixel format")?;
        let transparent = caps.alpha_modes.contains(&CompositeAlphaMode::PreMultiplied);
        let size = window.inner_size();
        let config = SurfaceConfiguration {
            // Mailbox: never waits for a window that is covered by another.
            present_mode: if caps.present_modes.contains(&PresentMode::Mailbox) { PresentMode::Mailbox } else { PresentMode::Fifo },
            alpha_mode: if transparent { CompositeAlphaMode::PreMultiplied } else { CompositeAlphaMode::Auto },
            desired_maximum_frame_latency: 1,
            ..surface.get_default_config(&adapter, size.width.max(1), size.height.max(1)).ok_or("the card cannot draw in the window")?
        };
        let config = SurfaceConfiguration { format, ..config };
        surface.configure(&device, &config);

        let atlas = |size: u32, format| {
            device.create_texture(&TextureDescriptor {
                label: Some("atlas"),
                size: Extent3d { width: size, height: size, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format,
                usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
        };
        let mask = atlas(MASK_ATLAS, TextureFormat::R8Unorm);
        let color = atlas(COLOR_ATLAS, TextureFormat::Rgba8Unorm);
        let screen = device.create_buffer(&BufferDescriptor {
            label: Some("screen"),
            size: 16,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let entry = |binding, visibility, ty| BindGroupLayoutEntry { binding, visibility, ty, count: None };
        let texture = BindingType::Texture {
            sample_type: TextureSampleType::Float { filterable: true },
            view_dimension: TextureViewDimension::D2,
            multisampled: false,
        };
        let layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                entry(0, ShaderStages::VERTEX_FRAGMENT, BindingType::Buffer {
                    ty: BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None,
                }),
                entry(1, ShaderStages::FRAGMENT, texture),
                entry(2, ShaderStages::FRAGMENT, texture),
                entry(3, ShaderStages::FRAGMENT, BindingType::Sampler(SamplerBindingType::Filtering)),
            ],
        });
        let sampler = device.create_sampler(&SamplerDescriptor {
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..Default::default()
        });
        let view = |t: &Texture| t.create_view(&TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout: &layout,
            entries: &[
                BindGroupEntry { binding: 0, resource: screen.as_entire_binding() },
                BindGroupEntry { binding: 1, resource: BindingResource::TextureView(&view(&mask)) },
                BindGroupEntry { binding: 2, resource: BindingResource::TextureView(&view(&color)) },
                BindGroupEntry { binding: 3, resource: BindingResource::Sampler(&sampler) },
            ],
        });
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: None,
            source: ShaderSource::Wgsl(Cow::Borrowed(include_str!("gfx.wgsl"))),
        });
        let pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |blend: BlendState| {
            device.create_render_pipeline(&RenderPipelineDescriptor {
                label: None,
                layout: Some(&pipeline_layout),
                vertex: VertexState {
                    module: &shader,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[Some(VertexBufferLayout {
                        array_stride: size_of::<Quad>() as u64,
                        step_mode: VertexStepMode::Instance,
                        attributes: &ATTRIBUTES,
                    })],
                },
                primitive: PrimitiveState { topology: PrimitiveTopology::TriangleStrip, ..Default::default() },
                depth_stencil: None,
                multisample: MultisampleState::default(),
                fragment: Some(FragmentState {
                    module: &shader,
                    entry_point: Some("fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(ColorTargetState { format, blend: Some(blend), write_mask: ColorWrites::ALL })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let keep = BlendComponent { src_factor: BlendFactor::Zero, dst_factor: BlendFactor::SrcAlpha, operation: BlendOperation::Add };
        Ok(Self {
            pipeline: pipeline(BlendState::PREMULTIPLIED_ALPHA_BLENDING),
            corners: pipeline(BlendState { color: keep, alpha: keep }),
            name: format!("{} ({})", info.name, info.backend),
            quads: quad_buffer(&device, 4096),
            instance,
            window,
            surface,
            device,
            queue,
            config,
            bind_group,
            screen,
            mask,
            color,
            transparent,
            lost,
        })
    }

    /// A card that can draw in the window: hardware before software, Vulkan
    /// before OpenGL.
    fn find(events: &ActiveEventLoop, window: &Arc<Window>, wanted: &config::Gpu) -> Result<(Instance, Surface<'static>, Adapter), String> {
        let apis: &[Backends] = match wanted.api.as_str() {
            "vulkan" => &[Backends::VULKAN],
            "gl" => &[Backends::GL],
            _ => &[Backends::VULKAN, Backends::GL],
        };
        let mut software = None;
        let mut problem = "no Vulkan or OpenGL driver".to_string();
        for &backends in apis {
            let instance = Instance::new(InstanceDescriptor {
                backends,
                ..InstanceDescriptor::new_with_display_handle(Box::new(events.owned_display_handle()))
            });
            let surface = match instance.create_surface(window.clone()) {
                Ok(s) => s,
                Err(e) => {
                    problem = e.to_string();
                    continue;
                }
            };
            let named = (wanted.card != "auto").then(|| {
                let name = wanted.card.to_lowercase();
                pollster::block_on(instance.enumerate_adapters(backends))
                    .into_iter()
                    .find(|a| a.get_info().name.to_lowercase().contains(&name) && a.is_surface_supported(&surface))
            });
            let adapter = match named.flatten() {
                Some(a) => a,
                None => match pollster::block_on(instance.request_adapter(&RequestAdapterOptions {
                    power_preference: PowerPreference::LowPower,
                    compatible_surface: Some(&surface),
                    ..Default::default()
                })) {
                    Ok(a) => a,
                    Err(e) => {
                        problem = e.to_string();
                        continue;
                    }
                },
            };
            let found = (instance, surface, adapter);
            if found.2.get_info().device_type != DeviceType::Cpu {
                return Ok(found);
            }
            software.get_or_insert(found);
        }
        software.ok_or(problem)
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let max = self.device.limits().max_texture_dimension_2d;
        let (width, height) = (width.clamp(1, max), height.clamp(1, max));
        if (self.config.width, self.config.height) != (width, height) {
            (self.config.width, self.config.height) = (width, height);
            self.surface.configure(&self.device, &self.config);
        }
    }

    pub fn upload(&self, uploads: impl Iterator<Item = Upload>) {
        for u in uploads {
            let (texture, bytes) = if u.color { (&self.color, 4) } else { (&self.mask, 1) };
            self.queue.write_texture(
                TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: Origin3d { x: u.x, y: u.y, z: 0 },
                    aspect: TextureAspect::All,
                },
                &u.data,
                TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(u.w * bytes), rows_per_image: None },
                Extent3d { width: u.w, height: u.h, depth_or_array_layers: 1 },
            );
        }
    }

    pub fn draw(&mut self, scene: &Scene, corner_radius: f32) -> Drawn {
        if self.lost.load(Ordering::Relaxed) {
            return Drawn::Lost;
        }
        let frame = match self.surface.get_current_texture() {
            CurrentSurfaceTexture::Success(f) | CurrentSurfaceTexture::Suboptimal(f) => f,
            CurrentSurfaceTexture::Occluded => return Drawn::Hidden,
            CurrentSurfaceTexture::Outdated => {
                self.surface.configure(&self.device, &self.config);
                return Drawn::Again;
            }
            CurrentSurfaceTexture::Lost => {
                let Ok(surface) = self.instance.create_surface(self.window.clone()) else { return Drawn::Lost };
                self.surface = surface;
                self.surface.configure(&self.device, &self.config);
                return Drawn::Again;
            }
            CurrentSurfaceTexture::Timeout | CurrentSurfaceTexture::Validation => return Drawn::Again,
        };
        let (w, h) = (self.config.width as f32, self.config.height as f32);
        let srgb = f32::from(u8::from(self.config.format.remove_srgb_suffix() != self.config.format));
        self.queue.write_buffer(&self.screen, 0, bytemuck::cast_slice(&[w, h, srgb, 0.0]));

        let r = if self.transparent { corner_radius.ceil() } else { 0.0 };
        let corner = |x, y| Quad {
            rect: [x, y, r, r],
            clip: [0.0, 0.0, w, h],
            shape: [corner_radius, 0.0],
            kind: 5,
            ..Zeroable::zeroed()
        };
        let corners = [corner(0.0, 0.0), corner(w - r, 0.0), corner(0.0, h - r), corner(w - r, h - r)];
        let count = scene.quads.len() as u32;
        let needed = (scene.quads.len() + corners.len()) as u64;
        if self.quads.size() < needed * size_of::<Quad>() as u64 {
            self.quads = quad_buffer(&self.device, needed.next_power_of_two());
        }
        self.queue.write_buffer(&self.quads, 0, bytemuck::cast_slice(&scene.quads));
        self.queue.write_buffer(&self.quads, u64::from(count) * size_of::<Quad>() as u64, bytemuck::cast_slice(&corners));

        let view = frame.texture.create_view(&TextureViewDescriptor::default());
        let mut encoder = self.device.create_command_encoder(&CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations { load: LoadOp::Clear(Color::TRANSPARENT), store: StoreOp::Store },
                })],
                ..Default::default()
            });
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.set_vertex_buffer(0, self.quads.slice(..));
            pass.set_pipeline(&self.pipeline);
            pass.draw(0..4, 0..count);
            if r > 0.0 {
                pass.set_pipeline(&self.corners);
                pass.draw(0..4, count..count + corners.len() as u32);
            }
        }
        self.queue.submit([encoder.finish()]);
        self.window.pre_present_notify();
        self.queue.present(frame);
        Drawn::Yes
    }
}

fn quad_buffer(device: &Device, count: u64) -> Buffer {
    device.create_buffer(&BufferDescriptor {
        label: Some("quads"),
        size: count * size_of::<Quad>() as u64,
        usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// In a laptop with two cards, NVIDIA's driver wakes its card as soon as
/// somebody lists the cards, and it is slow to fall asleep again. When the
/// screen is on the other card, the drivers are told to leave it alone. The
/// variables are gone again before any program is started in the terminal.
struct LetNvidiaSleep(Vec<&'static str>);

const MESA_EGL: &str = "/usr/share/glvnd/egl_vendor.d/50_mesa.json";

impl LetNvidiaSleep {
    fn if_unused(card: &str) -> Self {
        let mut set = Vec::new();
        if card == "auto" && nvidia_is_unused(Path::new("/sys/class/drm")) {
            let mesa = Path::new(MESA_EGL).exists().then_some(("__EGL_VENDOR_LIBRARY_FILENAMES", MESA_EGL));
            for (k, v) in [("VK_LOADER_DRIVERS_DISABLE", "*nvidia*")].into_iter().chain(mesa) {
                if std::env::var_os(k).is_none() {
                    // SAFETY: the program has started no other threads yet.
                    unsafe { std::env::set_var(k, v) };
                    set.push(k);
                }
            }
        }
        Self(set)
    }
}

impl Drop for LetNvidiaSleep {
    fn drop(&mut self) {
        for k in &self.0 {
            // SAFETY: as above; the graphics driver's own threads read none
            // of these after the instance is made.
            unsafe { std::env::remove_var(k) };
        }
    }
}

/// Whether there is an NVIDIA card with no screen, and another card with one.
fn nvidia_is_unused(drm: &Path) -> bool {
    let read = |p: std::path::PathBuf| std::fs::read_to_string(p).unwrap_or_default().trim().to_string();
    let Ok(dir) = std::fs::read_dir(drm) else { return false };
    let names: Vec<String> = dir.flatten().filter_map(|e| e.file_name().into_string().ok()).collect();
    let (mut nvidia, mut nvidia_screen, mut other_screen) = (false, false, false);
    for card in names.iter().filter(|n| n.starts_with("card") && !n.contains('-')) {
        let is_nvidia = read(drm.join(card).join("device/vendor")) == "0x10de";
        let screen = names
            .iter()
            .filter(|n| n.strip_prefix(card.as_str()).is_some_and(|r| r.starts_with('-')))
            .any(|n| read(drm.join(n).join("status")) == "connected");
        nvidia |= is_nvidia;
        nvidia_screen |= is_nvidia && screen;
        other_screen |= !is_nvidia && screen;
    }
    nvidia && other_screen && !nvidia_screen
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn nvidia_sleeps_when_the_screen_is_elsewhere() {
        let dir = std::env::temp_dir().join(format!("ait-drm-{}", std::process::id()));
        let card = |name: &str, vendor: &str, connectors: &[(&str, &str)]| {
            fs::create_dir_all(dir.join(name).join("device")).unwrap();
            fs::write(dir.join(name).join("device/vendor"), format!("{vendor}\n")).unwrap();
            for (c, status) in connectors {
                fs::create_dir_all(dir.join(format!("{name}-{c}"))).unwrap();
                fs::write(dir.join(format!("{name}-{c}/status")), format!("{status}\n")).unwrap();
            }
        };
        card("card0", "0x10de", &[("HDMI-A-1", "disconnected")]);
        assert!(!nvidia_is_unused(&dir));
        card("card1", "0x1002", &[("eDP-1", "connected")]);
        assert!(nvidia_is_unused(&dir));
        // An external screen on the NVIDIA card: it is awake anyway.
        card("card0", "0x10de", &[("HDMI-A-1", "connected")]);
        assert!(!nvidia_is_unused(&dir));
        fs::remove_dir_all(&dir).unwrap();
        assert!(!nvidia_is_unused(&dir));
    }

    #[test]
    fn clips_shrink_and_hide() {
        let mut s = Scene::new();
        s.push_clip(Rect::new(0.0, 0.0, 100.0, 100.0));
        s.push_clip(Rect::new(50.0, 50.0, 100.0, 100.0));
        s.rect(Rect::new(0.0, 0.0, 40.0, 40.0), Rgba::new(0));
        assert!(s.quads.is_empty());
        s.rect(Rect::new(0.0, 0.0, 60.0, 60.0), Rgba::new(0));
        assert_eq!(s.quads[0].clip, [50.0, 50.0, 100.0, 100.0]);
        s.pop_clip();
        s.rect(Rect::new(0.0, 0.0, 40.0, 40.0), Rgba::new(0));
        assert_eq!(s.quads.len(), 2);
    }

    #[test]
    fn the_shader_is_valid() {
        let instance = Instance::new(InstanceDescriptor::new_without_display_handle());
        let options = RequestAdapterOptions::default();
        // Machines without any driver (CI) skip this.
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&options)) else { return };
        let (device, _queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor::default())).unwrap();
        let scope = device.push_error_scope(ErrorFilter::Validation);
        let _ = device.create_shader_module(ShaderModuleDescriptor { label: None, source: ShaderSource::Wgsl(include_str!("gfx.wgsl").into()) });
        assert!(pollster::block_on(scope.pop()).is_none());
    }
}
