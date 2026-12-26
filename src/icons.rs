//! The window's icons, drawn from paths in a 24 by 24 square.

use zeno::{Cap, Join, Mask, Stroke, Transform};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Icon {
    NewTab,
    Down,
    Up,
    Grid,
    Menu,
    Close,
    Minimize,
    Maximize,
    Restore,
    Agent,
    Search,
    Send,
    Stop,
    Plus,
    Warning,
    Tool,
    ChevronDown,
    Check,
    Eye,
}

/// Filled, or drawn with a line this wide.
enum How {
    Fill,
    Line(f32),
}

impl Icon {
    fn path(self) -> (&'static str, How) {
        use How::{Fill, Line};
        match self {
            // A tab standing on a line, with a plus cut out of it.
            Icon::NewTab => ("M3 5 C3 3.6 4.1 2.5 5.5 2.5 H18.5 C19.9 2.5 21 3.6 21 5 V17 H3 Z \
                              M10.9 6.2 V8.9 H8.2 V11.1 H10.9 V13.8 H13.1 V11.1 H15.8 V8.9 H13.1 V6.2 Z \
                              M0.5 17 H23.5 V20.2 H0.5 Z", Fill),
            Icon::Down => ("M4.5 8.5 H19.5 L12 16 Z", Fill),
            Icon::Up => ("M5 15 L12 8 L19 15", Line(2.0)),
            Icon::Grid => ("M2.5 2.5 H11 V11 H2.5 Z M13.5 2.5 H22 V11 H13.5 Z M2.5 13.5 H11 V22 H2.5 Z M13.5 13.5 H22 V22 H13.5 Z", Fill),
            Icon::Menu => ("M12 1.5 A2.6 2.6 0 1 0 12 6.7 A2.6 2.6 0 1 0 12 1.5 Z M12 9.4 A2.6 2.6 0 1 0 12 14.6 A2.6 2.6 0 1 0 12 9.4 Z \
                            M12 17.3 A2.6 2.6 0 1 0 12 22.5 A2.6 2.6 0 1 0 12 17.3 Z", Fill),
            Icon::Close => ("M6 6 L18 18 M18 6 L6 18", Line(3.6)),
            Icon::Minimize => ("M6 12 H18", Line(3.0)),
            Icon::Maximize => ("M7 7 H17 V17 H7 Z", Line(2.6)),
            Icon::Restore => ("M6 10 H14 V18 H6 Z M10 6.5 H17.5 V14", Line(2.4)),
            // A star with four points and a small one beside it.
            Icon::Agent => ("M10 3 C10.8 8.4 12.6 10.2 18 11 V13 C12.6 13.8 10.8 15.6 10 21 H9 C8.2 15.6 6.4 13.8 1 13 V11 C6.4 10.2 8.2 8.4 9 3 Z \
                             M19.2 1.5 C19.6 4 20.5 4.9 23 5.3 V6.2 C20.5 6.6 19.6 7.5 19.2 10 H18.3 C17.9 7.5 17 6.6 14.5 6.2 V5.3 C17 4.9 17.9 4 18.3 1.5 Z", Fill),
            Icon::Search => ("M10.5 4 A6.5 6.5 0 1 0 10.5 17 A6.5 6.5 0 1 0 10.5 4 Z M15.5 15.5 L20.5 20.5", Line(2.2)),
            Icon::Send => ("M12 20 V5 M5.5 11 L12 4.5 L18.5 11", Line(2.4)),
            Icon::Stop => ("M6 6 H18 V18 H6 Z", Fill),
            Icon::Plus => ("M12 5 V19 M5 12 H19", Line(2.2)),
            Icon::Warning => ("M12 3 L22.5 21 H1.5 Z M10.9 9 V15 H13.1 V9 Z M10.9 16.5 V18.7 H13.1 V16.5 Z", Fill),
            Icon::Tool => ("M4 7 H20 M4 12 H20 M4 17 H13", Line(2.0)),
            Icon::ChevronDown => ("M6 9 L12 15 L18 9", Line(2.2)),
            Icon::Check => ("M5 12.5 L10 17.5 L19.5 7", Line(2.4)),
            Icon::Eye => ("M2.5 12 C6.5 5.5 17.5 5.5 21.5 12 C17.5 18.5 6.5 18.5 2.5 12 Z M12 9.6 A2.4 2.4 0 1 0 12 14.4 A2.4 2.4 0 1 0 12 9.6 Z", Line(2.0)),
        }
    }

    /// How much of each pixel is covered, in a square of `size` pixels.
    pub fn mask(self, size: u32) -> Vec<u8> {
        let (path, how) = self.path();
        let mut mask = Mask::new(path);
        let scale = size as f32 / 24.0;
        mask.size(size, size).transform(Some(Transform::scale(scale, scale)));
        let mut out = vec![0; (size * size) as usize];
        match how {
            How::Fill => mask.style(zeno::Fill::EvenOdd).render_into(&mut out, None),
            How::Line(w) => mask.style(Stroke::new(w).cap(Cap::Round).join(Join::Round)).render_into(&mut out, None),
        };
        out
    }
}
