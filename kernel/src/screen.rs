//! Text on a picture that a bootloader left on the screen: a grid of letters,
//! filled from the top, and again from the top once it is full. Nothing is ever
//! read back, because that is slow.

use core::ops::Range;

pub mod font;

/// One dot of a letter is a square of this many pixels.
const SCALE: usize = 4;
/// A letter with the space around it, in pixels.
pub const CELL: (usize, usize) = ((font::WIDTH + 1) * SCALE, (font::HEIGHT + 2) * SCALE);
pub const INK: u32 = 0xffff_ffff;
pub const PAPER: u32 = 0xff00_0000;

/// A picture with one 32-bit word for each pixel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Screen {
    /// Physical address of the first pixel, in whole frames.
    pub address: u64,
    pub width: usize,
    pub height: usize,
    /// Bytes from one row to the next.
    pub stride: usize,
}

impl Screen {
    /// The memory of the visible rows.
    pub const fn bytes(&self) -> Range<u64> {
        self.address..self.address + (self.stride * self.height) as u64
    }
    /// Letters in a line, and lines.
    pub const fn grid(&self) -> (usize, usize) {
        (self.width / CELL.0, self.height / CELL.1)
    }
    /// Give `put` the address and colour of every pixel from `x` and `y` on.
    fn fill(
        &self,
        (x, y): (usize, usize),
        (width, height): (usize, usize),
        colour: u32,
        put: &mut impl FnMut(u64, u32),
    ) {
        for row in y..(y + height).min(self.height) {
            for column in x..(x + width).min(self.width) {
                put(
                    self.address + (row * self.stride + column * 4) as u64,
                    colour,
                );
            }
        }
    }
    /// Everything in one colour, with the space that no letter reaches.
    pub fn clear(&self, put: &mut impl FnMut(u64, u32)) {
        self.fill((0, 0), (self.width, self.height), PAPER, put);
    }
    fn clear_line(&self, line: usize, put: &mut impl FnMut(u64, u32)) {
        self.fill((0, line * CELL.1), (self.width, CELL.1), PAPER, put);
    }
    fn letter(&self, column: usize, line: usize, letter: u8, put: &mut impl FnMut(u64, u32)) {
        let (left, top) = (column * CELL.0, line * CELL.1);
        for (row, dots) in font::glyph(letter).into_iter().enumerate() {
            for dot in (0..font::WIDTH).filter(|dot| dots >> (font::WIDTH - 1 - dot) & 1 != 0) {
                // Half a dot of space at the left, one above.
                let place = (left + dot * SCALE + SCALE / 2, top + (row + 1) * SCALE);
                self.fill(place, (SCALE, SCALE), INK, put);
            }
        }
    }
}

/// Where the next letter goes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cursor {
    pub column: usize,
    pub line: usize,
}

impl Cursor {
    /// Draw this text and move on. A line that is too long continues in the next
    /// one. The line below the text is always empty, so its end can be seen once
    /// it has started again at the top.
    pub fn write(&mut self, screen: &Screen, text: &[u8], put: &mut impl FnMut(u64, u32)) {
        let (columns, lines) = screen.grid();
        if columns == 0 || lines < 2 {
            return;
        }
        for &letter in text {
            if letter == b'\n' {
                self.next_line(screen, lines, put);
                continue;
            }
            if self.column == columns {
                self.next_line(screen, lines, put);
            }
            screen.letter(self.column, self.line, letter, put);
            self.column += 1;
        }
    }
    fn next_line(&mut self, screen: &Screen, lines: usize, put: &mut impl FnMut(u64, u32)) {
        self.column = 0;
        self.line = (self.line + 1) % lines;
        // This line was cleared when the one above it began, unless it is new.
        screen.clear_line((self.line + 1) % lines, put);
    }
}

#[cfg(test)]
mod tests;
