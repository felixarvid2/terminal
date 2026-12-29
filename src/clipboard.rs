//! The clipboard, the primary selection (marked text, middle click), and what
//! is dragged here in Wayland, where that comes the same way.

use copypasta::{ClipboardProvider, nop_clipboard::NopClipboardContext, x11_clipboard};
use smithay_clipboard::Drops;
use winit::raw_window_handle::{HasDisplayHandle, RawDisplayHandle};

use crate::drops::{KINDS, What};

/// Something was let go of over the window: where, in logical pixels.
pub type Dropped = Box<dyn Fn(What, (f64, f64)) + Send>;

pub enum Clipboard {
    Wayland(smithay_clipboard::Clipboard),
    X11 { clipboard: Box<dyn ClipboardProvider>, primary: Box<dyn ClipboardProvider> },
}

impl Clipboard {
    pub fn new(display: &impl HasDisplayHandle, dropped: Dropped) -> Self {
        match display.display_handle().map(|h| h.as_raw()) {
            Ok(RawDisplayHandle::Wayland(d)) => {
                let tell = move |kind: &str, content, at| dropped(What::new(kind, content), at);
                let drops = Drops { kinds: KINDS, tell: Box::new(tell) };
                // SAFETY: it is dropped with the App, before the event loop
                // that owns the display.
                Self::Wayland(unsafe { smithay_clipboard::Clipboard::with_drops(d.display.as_ptr(), Some(drops)) })
            }
            Ok(_) => Self::X11 {
                clipboard: x11(x11_clipboard::X11ClipboardContext::<x11_clipboard::Clipboard>::new()),
                primary: x11(x11_clipboard::X11ClipboardContext::<x11_clipboard::Primary>::new()),
            },
            Err(_) => Self::X11 { clipboard: nothing(), primary: nothing() },
        }
    }

    pub fn copy(&mut self, text: String) {
        match self {
            _ if text.is_empty() => {}
            Self::Wayland(c) => c.store(text),
            Self::X11 { clipboard, .. } => drop(clipboard.set_contents(text)),
        }
    }

    pub fn paste(&mut self) -> Option<String> {
        let text = match self {
            Self::Wayland(c) => c.load().ok(),
            Self::X11 { clipboard, .. } => clipboard.get_contents().ok(),
        };
        text.filter(|t| !t.is_empty())
    }

    pub fn mark(&mut self, text: String) {
        match self {
            _ if text.is_empty() => {}
            Self::Wayland(c) => c.store_primary(text),
            Self::X11 { primary, .. } => drop(primary.set_contents(text)),
        }
    }

    pub fn marked(&mut self) -> Option<String> {
        let text = match self {
            Self::Wayland(c) => c.load_primary().ok(),
            Self::X11 { primary, .. } => primary.get_contents().ok(),
        };
        text.filter(|t| !t.is_empty())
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
