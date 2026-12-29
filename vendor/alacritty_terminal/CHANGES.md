# What is different from alacritty_terminal 0.26.0

This is a copy of [alacritty_terminal](https://crates.io/crates/alacritty_terminal) 0.26.0,
which is under the Apache License 2.0 (LICENSE-APACHE), as is this copy.
It was changed for ai-terminal:

- **The history is packed.** A cell takes 24 bytes, and a history of 10,000
  lines in a wide window tens of megabytes, nearly all of it empty.
  `grid/storage.rs` is written anew: only the screen and a few rows above it
  are cells. The others lie packed in `term/packed.rs`, 64 at a time, and are
  unpacked while somebody reads them. `Grid::settle` lets go of those.
  `GridCell` has functions for this. `grid/resize.rs` goes through the rows one
  at a time instead of having them all twice, and blocks where every row fits
  stay packed.
- **`Row::occ` is right after the width has changed.** Before, colours could
  stay where the screen had been cleared.
- **`Term::active_charset`** tells which character set is in use, so that a
  terminal can be saved.
- **Taken out**, as nothing uses it: the PTYs (`tty`), the event loop, `serde`,
  and the tests with recorded output. ai-terminal has its own, and compares
  this copy with random input.

What `Term` does with what a program writes is as it was.
