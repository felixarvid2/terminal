//! Memory that the desktop shows in the window, in X11 and in Wayland.

use std::{
    ffi::c_void,
    fs::File,
    io,
    os::fd::AsFd,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use memmap2::MmapMut;
use rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, ftruncate, memfd_create};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop,
    backend::{Backend, ObjectId},
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_buffer, wl_registry, wl_shm, wl_shm_pool, wl_surface},
};
use winit::{
    event_loop::ActiveEventLoop,
    raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle},
    window::Window,
};
use x11rb::{
    connection::{Connection as _, RequestConnection},
    protocol::{
        Event,
        shm::{self, ConnectionExt as _},
        xproto::{ConnectionExt as _, CreateGCAux, ImageFormat, ImageOrder, VisualClass},
    },
    rust_connection::RustConnection,
};

use super::{Pixel, Rect, spans};
use crate::gfx::Drawn;

/// Pictures of the window. More than one when the desktop is slow to let go
/// of them.
pub struct Screen {
    to: To,
    all: Vec<Buffer>,
    /// The one that was shown last is `all[0]`, if this is true.
    shown: bool,
}

enum To {
    X11(Box<X11>),
    Wayland(Wayland),
}

struct Buffer {
    memory: Memory,
    size: (usize, usize),
    handle: Handle,
    /// Where it is not as the one that was shown last.
    old: Option<Rect>,
}

enum Handle {
    /// None: the display is on another computer.
    X11(Option<shm::Seg>),
    Wayland(wl_buffer::WlBuffer, Arc<AtomicBool>),
}

struct Memory {
    map: MmapMut,
    file: File,
}

impl Memory {
    fn new(bytes: usize) -> io::Result<Self> {
        let file = memfd_create("ai-terminal-window", MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING)?;
        ftruncate(&file, bytes as u64)?;
        // It does not get smaller: then others need not be afraid of it.
        fcntl_add_seals(&file, SealFlags::SHRINK | SealFlags::SEAL)?;
        // SAFETY: only this program writes to it, and it stays this large.
        let map = unsafe { MmapMut::map_mut(&file)? };
        Ok(Self { map, file: file.into() })
    }

    fn pixels(&mut self) -> &mut [Pixel] {
        bytemuck::cast_slice_mut(&mut self.map)
    }
}

impl Screen {
    pub fn new(events: &ActiveEventLoop, window: &Window) -> Result<Self, String> {
        let display = events.display_handle().map_err(|e| e.to_string())?.as_raw();
        let to = match (display, window.window_handle().map_err(|e| e.to_string())?.as_raw()) {
            (RawDisplayHandle::Wayland(d), RawWindowHandle::Wayland(w)) => To::Wayland(Wayland::new(d.display.as_ptr(), w.surface.as_ptr())?),
            (_, RawWindowHandle::Xlib(w)) => To::X11(X11::new(w.window as u32)?.into()),
            (_, RawWindowHandle::Xcb(w)) => To::X11(X11::new(w.window.get())?.into()),
            _ => return Err("the window is of an unknown kind".to_string()),
        };
        Ok(Self { to, all: Vec::new(), shown: false })
    }

    pub fn name(&self) -> &'static str {
        match self.to {
            To::X11(_) => "X11",
            To::Wayland(_) => "Wayland",
        }
    }

    pub fn transparent(&self) -> bool {
        match &self.to {
            To::X11(x) => x.depth == 32,
            To::Wayland(_) => true,
        }
    }

    /// Something to draw on, with what is in the window now. True: there is
    /// nothing in it, or something else.
    pub fn begin(&mut self, size: (usize, usize)) -> Result<(&mut [Pixel], bool), Drawn> {
        match &mut self.to {
            To::X11(x) => x.wait()?,
            To::Wayland(w) => w.listen()?,
        }
        if self.all.first().is_some_and(|b| b.size != size) {
            self.shown = false;
        }
        self.all.retain(|b| b.size == size || b.busy());
        let free = self.all.iter().position(|b| b.size == size && !b.busy());
        let at = match free {
            Some(i) => i,
            None => {
                let made = match &mut self.to {
                    To::X11(x) => x.buffer(size),
                    To::Wayland(w) => w.buffer(size),
                };
                self.all.push(made.map_err(|e| {
                    eprintln!("ai-terminal: no memory for the window: {e}");
                    Drawn::Hidden
                })?);
                self.all.len() - 1
            }
        };
        let fresh = !self.shown;
        if self.shown && at > 0 {
            let window = Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32);
            let (first, rest) = self.all.split_at_mut(at);
            if let Some(old) = rest[0].old.take() {
                let [x, y] = spans(&old, &window);
                let (from, to) = (bytemuck::cast_slice::<u8, Pixel>(&first[0].memory.map), rest[0].memory.pixels());
                for y in y {
                    let row = y * size.0 + x.start..y * size.0 + x.end;
                    to[row.clone()].copy_from_slice(&from[row]);
                }
            }
        }
        // This is the one that will be shown.
        self.all.swap(0, at);
        Ok((self.all[0].memory.pixels(), fresh))
    }

    /// Shows what has been drawn, which is different in this part.
    pub fn present(&mut self, area: &Rect) -> Drawn {
        self.shown = true;
        self.all[0].old = None;
        for b in &mut self.all[1..] {
            b.old = Some(b.old.map_or(*area, |o| o.union(area)));
        }
        let buffer = &self.all[0];
        match &mut self.to {
            To::X11(x) => x.show(buffer, area),
            To::Wayland(w) => w.show(buffer, area),
        }
    }

    /// The same picture, all of it.
    pub fn again(&mut self) {
        if self.shown && let To::X11(x) = &mut self.to && x.wait().is_ok() {
            let size = self.all[0].size;
            x.show(&self.all[0], &Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32));
        }
    }

    pub fn rest(&mut self) {
        if let To::Wayland(w) = &mut self.to {
            let _ = w.listen();
        }
        let mut first = self.shown;
        self.all.retain(|b| std::mem::take(&mut first) || b.busy());
    }
}

impl Buffer {
    /// The desktop is reading it.
    fn busy(&self) -> bool {
        matches!(&self.handle, Handle::Wayland(_, busy) if busy.load(Ordering::Relaxed))
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        if let Handle::Wayland(buffer, _) = &self.handle {
            buffer.destroy();
        }
    }
}

/// A connection of its own, for the pictures only.
struct X11 {
    display: RustConnection,
    window: u32,
    gc: u32,
    depth: u8,
    /// The display can read our memory.
    shared: bool,
    segments: Vec<shm::Seg>,
    /// Pictures that it has not taken yet.
    waiting: usize,
}

impl X11 {
    fn new(window: u32) -> Result<Self, String> {
        let problem = |e: &dyn std::fmt::Display| format!("X11: {e}");
        let (display, _) = x11rb::connect(None).map_err(|e| problem(&e))?;
        let look = display.get_window_attributes(window).map_err(|e| problem(&e))?.reply().map_err(|e| problem(&e))?;
        let depth = display.get_geometry(window).map_err(|e| problem(&e))?.reply().map_err(|e| problem(&e))?.depth;
        let setup = display.setup();
        let visual = setup.roots.iter().flat_map(|r| &r.allowed_depths).flat_map(|d| &d.visuals).find(|v| v.visual_id == look.visual);
        let usual = visual.is_some_and(|v| v.class == VisualClass::TRUE_COLOR && (v.red_mask, v.green_mask, v.blue_mask) == (0xff_0000, 0xff00, 0xff));
        let format = setup.pixmap_formats.iter().any(|f| f.depth == depth && f.bits_per_pixel == 32 && f.scanline_pad == 32);
        if !usual || !format || !matches!(depth, 24 | 32) || setup.image_byte_order != ImageOrder::LSB_FIRST {
            return Err("X11: the screen has other colours".to_string());
        }
        let gc = display.generate_id().map_err(|e| problem(&e))?;
        display.create_gc(gc, window, &CreateGCAux::new().graphics_exposures(0)).map_err(|e| problem(&e))?;
        let shared = display.extension_information(shm::X11_EXTENSION_NAME).ok().flatten().is_some()
            && display.shm_query_version().ok().and_then(|c| c.reply().ok()).is_some_and(|v| (v.major_version, v.minor_version) >= (1, 2));
        Ok(Self { display, window, gc, depth, shared, segments: Vec::new(), waiting: 0 })
    }

    /// Until the display has taken what it was given.
    fn wait(&mut self) -> Result<(), Drawn> {
        while self.waiting > 0 {
            match self.display.wait_for_event() {
                Ok(Event::ShmCompletion(_)) => self.waiting -= 1,
                // The window may be on its way out.
                Ok(Event::Error(_)) => self.waiting = 0,
                Ok(_) => {}
                Err(_) => return Err(Drawn::Hidden),
            }
        }
        Ok(())
    }

    fn buffer(&mut self, size: (usize, usize)) -> Result<Buffer, String> {
        // There is never more than one.
        for segment in self.segments.drain(..) {
            let _ = self.display.shm_detach(segment);
        }
        let memory = Memory::new(size.0 * size.1 * 4).map_err(|e| e.to_string())?;
        let mut segment = None;
        if self.shared {
            let id = self.display.generate_id().map_err(|e| e.to_string())?;
            let file = memory.file.as_fd().try_clone_to_owned().map_err(|e| e.to_string())?;
            let attached = self.display.shm_attach_fd(id, file, true).ok().and_then(|c| c.check().ok());
            // On another computer it is not the same memory.
            self.shared = attached.is_some();
            segment = attached.map(|()| id);
            self.segments.extend(segment);
        }
        Ok(Buffer { memory, size, handle: Handle::X11(segment), old: None })
    }

    fn show(&mut self, buffer: &Buffer, area: &Rect) -> Drawn {
        let (w, h) = buffer.size;
        let [x, y] = spans(area, &Rect::new(0.0, 0.0, w as f32, h as f32));
        let sent = match buffer.handle {
            Handle::X11(Some(segment)) => {
                self.waiting += 1;
                self.display.shm_put_image(
                    self.window, self.gc, w as u16, h as u16, x.start as u16, y.start as u16, x.len() as u16, y.len() as u16, x.start as i16, y.start as i16,
                    self.depth, ImageFormat::Z_PIXMAP.into(), true, segment, 0,
                ).map(drop)
            }
            _ => {
                // As many rows at a time as there is room for.
                let rows = ((self.display.maximum_request_bytes() - 64) / (4 * x.len().max(1))).max(1);
                y.clone().step_by(rows).try_for_each(|from| {
                    let to = (from + rows).min(y.end);
                    let bytes: Vec<u8> = (from..to).flat_map(|y| &buffer.memory.map[4 * (y * w + x.start)..4 * (y * w + x.end)]).copied().collect();
                    self.display.put_image(ImageFormat::Z_PIXMAP, self.window, self.gc, x.len() as u16, (to - from) as u16, x.start as i16, from as i16, 0, self.depth, &bytes).map(drop)
                })
            }
        };
        if sent.and_then(|()| self.display.flush()).is_err() { Drawn::Hidden } else { Drawn::Yes }
    }
}

/// On the window system's own connection, with a queue of our own.
struct Wayland {
    surface: wl_surface::WlSurface,
    shm: wl_shm::WlShm,
    queue: EventQueue<Heard>,
}

struct Heard;

impl Wayland {
    fn new(display: *mut c_void, surface: *mut c_void) -> Result<Self, String> {
        let problem = |e: &dyn std::fmt::Display| format!("Wayland: {e}");
        // SAFETY: both are winit's, which has them for as long as there is a
        // window, and that is longer than this.
        let (backend, surface) = unsafe {
            (Backend::from_foreign_display(display.cast()), ObjectId::from_ptr(wl_surface::WlSurface::interface(), surface.cast()))
        };
        let connection = Connection::from_backend(backend);
        let surface = wl_surface::WlSurface::from_id(&connection, surface.map_err(|e| problem(&e))?).map_err(|e| problem(&e))?;
        let (globals, queue) = registry_queue_init::<Heard>(&connection).map_err(|e| problem(&e))?;
        let shm = globals.bind(&queue.handle(), 1..=1, ()).map_err(|e| problem(&e))?;
        Ok(Self { surface, shm, queue })
    }

    /// Which pictures the desktop has let go of.
    fn listen(&mut self) -> Result<(), Drawn> {
        self.queue.dispatch_pending(&mut Heard).map(drop).map_err(|_| Drawn::Hidden)
    }

    fn buffer(&mut self, size: (usize, usize)) -> Result<Buffer, String> {
        let bytes = size.0 * size.1 * 4;
        let memory = Memory::new(bytes).map_err(|e| e.to_string())?;
        let (w, h) = (size.0 as i32, size.1 as i32);
        let queue = self.queue.handle();
        let pool = self.shm.create_pool(memory.file.as_fd(), bytes as i32, &queue, ());
        let busy = Arc::new(AtomicBool::new(false));
        let buffer = pool.create_buffer(0, w, h, 4 * w, wl_shm::Format::Argb8888, &queue, busy.clone());
        // It stays for as long as its buffer.
        pool.destroy();
        Ok(Buffer { memory, size, handle: Handle::Wayland(buffer, busy), old: None })
    }

    fn show(&mut self, buffer: &Buffer, area: &Rect) -> Drawn {
        let Handle::Wayland(handle, busy) = &buffer.handle else { return Drawn::Hidden };
        busy.store(true, Ordering::Relaxed);
        self.surface.attach(Some(handle), 0, 0);
        if self.surface.version() < 4 {
            self.surface.damage(0, 0, i32::MAX, i32::MAX);
        } else {
            self.surface.damage_buffer(area.x as i32, area.y as i32, area.w as i32, area.h as i32);
        }
        self.surface.commit();
        if self.queue.flush().is_err() { Drawn::Hidden } else { Drawn::Yes }
    }
}

delegate_noop!(Heard: wl_shm_pool::WlShmPool);
delegate_noop!(Heard: ignore wl_shm::WlShm);

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Heard {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<wl_buffer::WlBuffer, Arc<AtomicBool>> for Heard {
    fn event(_: &mut Self, _: &wl_buffer::WlBuffer, event: wl_buffer::Event, busy: &Arc<AtomicBool>, _: &Connection, _: &QueueHandle<Self>) {
        if let wl_buffer::Event::Release = event {
            busy.store(false, Ordering::Relaxed);
        }
    }
}
