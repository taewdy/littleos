use super::*;
use std::collections::{HashMap, HashSet};
use std::string::String;
use std::vec::Vec;

/// The Pixel 3a's.
const PHONE: Screen = Screen {
    address: 0x9c00_0000,
    width: 1080,
    height: 2220,
    stride: 4320,
};

/// Memory of a screen. Every store must be to a visible pixel.
struct Canvas {
    screen: Screen,
    pixels: HashMap<u64, u32>,
}

impl Canvas {
    fn new(screen: Screen) -> Self {
        let mut canvas = Canvas {
            screen,
            pixels: HashMap::new(),
        };
        screen.clear(&mut canvas.put());
        canvas
    }
    fn put(&mut self) -> impl FnMut(u64, u32) + '_ {
        let screen = self.screen;
        move |address, colour| {
            let offset = address.checked_sub(screen.address).expect("before") as usize;
            assert!(offset.is_multiple_of(4));
            assert!(offset % screen.stride < screen.width * 4, "beside");
            assert!(offset / screen.stride < screen.height, "below");
            assert!(screen.bytes().contains(&(address + 3)));
            self.pixels.insert(address, colour);
        }
    }
    fn pixel(&self, x: usize, y: usize) -> u32 {
        self.pixels[&(self.screen.address + (y * self.screen.stride + x * 4) as u64)]
    }
    /// The letter in a cell, by comparing all its pixels with the font.
    fn letter(&self, column: usize, line: usize) -> char {
        let mut dots = [0_u8; 9];
        for y in 0..CELL.1 {
            for x in 0..CELL.0 {
                let ink = self.pixel(column * CELL.0 + x, line * CELL.1 + y) == INK;
                // Half a dot of space on both sides.
                let dot = (x + SCALE / 2) / SCALE;
                let bit = if (1..=5).contains(&dot) {
                    1 << (5 - dot)
                } else {
                    assert!(!ink);
                    0
                };
                let first = (x + SCALE / 2).is_multiple_of(SCALE) && y.is_multiple_of(SCALE);
                if first && ink {
                    dots[y / SCALE] |= bit;
                }
                assert_eq!(dots[y / SCALE] & bit != 0, ink, "uneven dot");
            }
        }
        assert_eq!((dots[0], dots[8]), (0, 0));
        (0x20..0x7f_u8)
            .find(|&letter| font::glyph(letter) == dots[1..8])
            .map_or('?', char::from)
    }
    fn line(&self, line: usize) -> String {
        let text: String = (0..self.screen.grid().0)
            .map(|c| self.letter(c, line))
            .collect();
        text.trim_end().into()
    }
}

#[test]
fn letters_can_be_told_apart() {
    let all: HashSet<_> = (0x20..0x7f_u8).map(font::glyph).collect();
    assert_eq!(all.len(), 95);
    assert!(all.iter().flatten().all(|row| *row < 0x20));
    for other in [0, 0x1f, 0x7f, 0xff] {
        assert_eq!(font::glyph(other), [0x1f; 7]);
        assert!(!all.contains(&font::glyph(other)));
    }
}

#[test]
fn text_is_drawn_where_it_belongs() {
    let mut canvas = Canvas::new(PHONE);
    assert_eq!(canvas.pixels.len(), 1080 * 2220);
    assert_eq!(PHONE.grid(), (45, 61));
    let mut cursor = Cursor::default();
    cursor.write(&PHONE, b"Hello, LittleOS kernel!\n", &mut canvas.put());
    cursor.write(&PHONE, b"esr=0x96000047 ", &mut canvas.put());
    cursor.write(&PHONE, b"[~]\n\nx", &mut canvas.put());
    let lines: Vec<String> = (0..61).map(|line| canvas.line(line)).collect();
    assert_eq!(lines[0], "Hello, LittleOS kernel!");
    assert_eq!(lines[1], "esr=0x96000047 [~]");
    assert_eq!((lines[2].as_str(), lines[3].as_str()), ("", "x"));
    assert!(lines[4..].iter().all(String::is_empty));
}

#[test]
fn a_long_line_continues_and_a_full_one_does_not() {
    let screen = Screen {
        width: 4 * CELL.0 + 5,
        height: 6 * CELL.1 + 7,
        stride: 1000,
        ..PHONE
    };
    let mut canvas = Canvas::new(screen);
    let mut cursor = Cursor::default();
    cursor.write(&screen, b"abcdefg\nhijk\nl", &mut canvas.put());
    let lines: Vec<String> = (0..6).map(|line| canvas.line(line)).collect();
    assert_eq!(lines, ["abcd", "efg", "hijk", "l", "", ""]);
}

#[test]
fn a_full_screen_starts_again_at_the_top_with_a_gap() {
    let screen = Screen {
        width: 3 * CELL.0,
        height: 4 * CELL.1,
        stride: 3 * CELL.0 * 4,
        ..PHONE
    };
    let mut canvas = Canvas::new(screen);
    let mut cursor = Cursor::default();
    let mut shown = Vec::new();
    for number in 0..7_u8 {
        cursor.write(&screen, &[b'0' + number, b'\n'], &mut canvas.put());
        shown.push(
            (0..4)
                .map(|line| canvas.line(line))
                .collect::<Vec<_>>()
                .join("."),
        );
    }
    // The cursor is on an empty line, and so is the one below it.
    let wanted = ["0...", "0.1..", ".1.2.", "..2.3", "4...3", "4.5..", ".5.6."];
    assert_eq!(shown, wanted);
}

#[test]
fn a_screen_too_small_for_text_is_left_alone() {
    for (width, height) in [(CELL.0 - 1, 500), (500, 2 * CELL.1 - 1), (0, 0)] {
        let screen = Screen {
            width,
            height,
            stride: 4320,
            ..PHONE
        };
        let mut canvas = Canvas::new(screen);
        Cursor::default().write(&screen, b"text\n", &mut canvas.put());
        assert!(canvas.pixels.values().all(|colour| *colour == PAPER));
    }
}
