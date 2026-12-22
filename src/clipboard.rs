//! The clipboard, and the primary selection (marked text, middle click).

use copypasta::{ClipboardProvider, nop_clipboard::NopClipboardContext, wayland_clipboard, x11_clipboard};
use winit::raw_window_handle::{HasDisplayHandle, RawDisplayHandle};

pub struct Clipboard {
    clipboard: Box<dyn ClipboardProvider>,
    primary: Box<dyn ClipboardProvider>,
}

impl Clipboard {
    pub fn new(display: &impl HasDisplayHandle) -> Self {
        match display.display_handle().map(|h| h.as_raw()) {
            Ok(RawDisplayHandle::Wayland(d)) => {
                // SAFETY: the clipboards are dropped with the App, before the
                // event loop that owns the display.
                let (primary, clipboard) =
                    unsafe { wayland_clipboard::create_clipboards_from_external(d.display.as_ptr()) };
                Self { clipboard: Box::new(clipboard), primary: Box::new(primary) }
            }
            Ok(_) => Self {
                clipboard: x11(x11_clipboard::X11ClipboardContext::<x11_clipboard::Clipboard>::new()),
                primary: x11(x11_clipboard::X11ClipboardContext::<x11_clipboard::Primary>::new()),
            },
            Err(_) => Self { clipboard: nothing(), primary: nothing() },
        }
    }

    pub fn copy(&mut self, text: String) {
        if !text.is_empty() {
            let _ = self.clipboard.set_contents(text);
        }
    }

    pub fn paste(&mut self) -> Option<String> {
        self.clipboard.get_contents().ok().filter(|t| !t.is_empty())
    }

    pub fn mark(&mut self, text: String) {
        if !text.is_empty() {
            let _ = self.primary.set_contents(text);
        }
    }

    pub fn marked(&mut self) -> Option<String> {
        self.primary.get_contents().ok().filter(|t| !t.is_empty())
    }
}

fn nothing() -> Box<dyn ClipboardProvider> {
    Box::new(NopClipboardContext)
}

fn x11<C: ClipboardProvider + 'static, E>(c: Result<C, E>) -> Box<dyn ClipboardProvider> {
    match c {
        Ok(c) => Box::new(c),
        Err(_) => nothing(),
    }
}
