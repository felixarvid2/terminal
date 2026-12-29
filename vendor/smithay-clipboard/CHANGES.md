# What is different from smithay-clipboard 0.7.3

This is a copy of [smithay-clipboard](https://crates.io/crates/smithay-clipboard) 0.7.3,
which is under the MIT license (LICENSE), as is this copy.
It was changed for ai-terminal:

- **It tells of what is dragged to the window** and let go of there:
  `Clipboard::with_drops`, and `drops.rs`. In Wayland that comes the same way as
  the clipboard, and a program should not listen in two places. KWin tells only
  the first one of what is dragged. Weston lets only the last one paste.
- **Taken out**: the example.

The clipboard itself is as it was.
