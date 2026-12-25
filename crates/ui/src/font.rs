//! Reads the outline data written by `font/convert.py`, measures text and
//! caches drawn glyphs. Damaged data gives missing glyphs, never a panic.
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use crate::icon::{self, Icon};
use crate::raster::{Mask, ONE, Path, Point};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Face {
    Regular,
    Bold,
    /// Digits, colon and space only, drawn light for very large sizes.
    Clock,
    /// Letters one cell wide and Hangul exactly two. A cell is half the size.
    Mono,
    /// The same, struck twice a little apart as terminals do.
    MonoBold,
}

const EM: i32 = 1024;
const HEADER: usize = 16;

impl Face {
    fn data(self) -> &'static [u8] {
        match self {
            Face::Regular => include_bytes!("../font/littleos-sans-regular.bin"),
            Face::Bold => include_bytes!("../font/littleos-sans-semibold.bin"),
            Face::Clock => include_bytes!("../font/littleos-sans-clock.bin"),
            Face::Mono | Face::MonoBold => include_bytes!("../font/littleos-mono.bin"),
        }
    }

    fn is_mono(self) -> bool {
        matches!(self, Face::Mono | Face::MonoBold)
    }

    fn u16(self, at: usize) -> Option<u16> {
        let bytes = self.data().get(at..at + 2)?;
        Some(u16::from_le_bytes(bytes.try_into().ok()?))
    }

    fn u32(self, at: usize) -> Option<u32> {
        let bytes = self.data().get(at..at + 4)?;
        Some(u32::from_le_bytes(bytes.try_into().ok()?))
    }

    fn count(self, at: usize) -> usize {
        self.u16(at).unwrap_or(0).into()
    }

    /// Start of the offset table, the kerning table and the glyph stream.
    fn sections(self) -> (usize, usize, usize) {
        let offsets = HEADER + self.count(4) * 8;
        let kerns = offsets + (self.count(6) + 1) * 4;
        (offsets, kerns, kerns + self.count(8) * 6)
    }

    /// Distance from the top of a line to its baseline, in pixels.
    pub fn ascent(self, size: i32) -> i32 {
        (i32::from(self.u16(10).unwrap_or(0) as i16) * size + EM / 2) / EM
    }

    pub fn line_height(self, size: i32) -> i32 {
        let descent = i32::from(self.u16(12).unwrap_or(0) as i16);
        self.ascent(size) + (-descent * size + EM / 2) / EM
    }

    pub fn glyph(self, ch: char) -> Option<u16> {
        let (mut low, mut high) = (0, self.count(4));
        while low < high {
            let mid = (low + high) / 2;
            let at = HEADER + mid * 8;
            let start = self.u32(at)?;
            let count = u32::from(self.u16(at + 4)?);
            if (ch as u32) < start {
                high = mid;
            } else if ch as u32 >= start + count {
                low = mid + 1;
            } else {
                return Some(self.u16(at + 6)? + (ch as u32 - start) as u16);
            }
        }
        None
    }

    fn bits(self, glyph: u16) -> Bits {
        let (offsets, _, stream) = self.sections();
        let start = self.u32(offsets + usize::from(glyph) * 4).unwrap_or(0);
        Bits {
            data: self.data(),
            at: (stream + start as usize) * 8,
        }
    }

    fn kern(self, left: u16, right: u16) -> i32 {
        let (_, table, _) = self.sections();
        let (mut low, mut high) = (0, self.count(8));
        while low < high {
            let mid = (low + high) / 2;
            let at = table + mid * 6;
            let key = (self.count(at) as u16, self.count(at + 2) as u16);
            match key.cmp(&(left, right)) {
                core::cmp::Ordering::Less => low = mid + 1,
                core::cmp::Ordering::Greater => high = mid,
                core::cmp::Ordering::Equal => {
                    return i32::from(self.u16(at + 4).unwrap_or(0) as i16);
                }
            }
        }
        0
    }

    fn advance(self, glyph: Option<u16>) -> i32 {
        let Some(glyph) = glyph else {
            // Mostly emoji, which take two cells.
            return if self.is_mono() { EM } else { EM * 5 / 8 };
        };
        // The first 11 bits, without the bit reader: layout asks very often.
        let at = self.bits(glyph).at / 8;
        let byte = |i| i32::from(self.data().get(i).copied().unwrap_or(0));
        byte(at) << 3 | byte(at + 1) >> 5
    }

    fn outline(self, glyph: u16, size: i32, shift: i32) -> Path {
        let mut bits = self.bits(glyph);
        bits.take(11);
        let mut path = Path::default();
        let mut pen = (0, 0);
        let place = |(x, y): Point| (x * size * ONE / EM + shift, -y * size * ONE / EM);
        for _ in 0..bits.take(5) {
            let count = bits.take(7);
            let mut points: Vec<(bool, Point)> = Vec::with_capacity(count as usize);
            for _ in 0..count {
                let on = bits.take(1) == 1;
                pen.0 += bits.delta();
                pen.1 += bits.delta();
                points.push((on, place(pen)));
            }
            contour(&mut path, &points);
        }
        path
    }
}

/// TrueType contour: two off-curve points in a row imply an on-curve one between.
fn contour(path: &mut Path, points: &[(bool, Point)]) {
    let middle = |a: Point, b: Point| ((a.0 + b.0) / 2, (a.1 + b.1) / 2);
    let (Some(&first), Some(&last)) = (points.first(), points.last()) else {
        return;
    };
    let start = match (first.0, last.0) {
        (true, _) => first.1,
        (false, true) => last.1,
        (false, false) => middle(first.1, last.1),
    };
    path.move_to(start);
    let mut control: Option<Point> = None;
    for &(on, p) in points.iter().skip(usize::from(first.0)) {
        match (control, on) {
            (None, true) => path.line_to(p),
            (None, false) => control = Some(p),
            (Some(c), true) => {
                path.quad_to(c, p);
                control = None;
            }
            (Some(c), false) => {
                path.quad_to(c, middle(c, p));
                control = Some(p);
            }
        }
    }
    match control {
        Some(c) => path.quad_to(c, start),
        None => path.close(),
    }
}

struct Bits {
    data: &'static [u8],
    at: usize,
}

impl Bits {
    fn take(&mut self, count: usize) -> u32 {
        let mut value = 0;
        for _ in 0..count {
            let byte = self.data.get(self.at / 8).copied().unwrap_or(0);
            value = value << 1 | u32::from(byte >> (7 - self.at % 8) & 1);
            self.at += 1;
        }
        value
    }

    fn delta(&mut self) -> i32 {
        let width = [0, 4, 7, 11][self.take(2) as usize];
        if width == 0 {
            return 0;
        }
        let negative = self.take(1) == 1;
        let size = self.take(width) as i32;
        if negative { -size } else { size }
    }
}

/// Characters that take no space and leave no mark.
fn invisible(ch: char) -> bool {
    matches!(ch, '\n' | '\r' | '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{feff}' | '\u{fe00}'..='\u{fe0f}')
}

/// Calls `f` with each glyph and its left edge in 1/256 pixel. Returns the width.
/// `None` is a character the font does not have.
pub fn walk(
    face: Face,
    size: i32,
    text: &str,
    tabular: bool,
    mut f: impl FnMut(Option<u16>, i32),
) -> i32 {
    let mut x = 0;
    let mut previous = None;
    let cell = if tabular {
        ('0'..='9')
            .map(|d| face.advance(face.glyph(d)))
            .max()
            .unwrap_or(0)
    } else {
        0
    };
    for ch in text.chars().filter(|c| !invisible(*c)) {
        let glyph = face.glyph(ch);
        let mut advance = face.advance(glyph);
        let mut nudge = 0;
        if tabular && ch.is_ascii_digit() {
            nudge = (cell - advance) / 2;
            advance = cell;
        } else if let (Some(left), Some(right)) = (previous, glyph) {
            // Pairs beyond ASCII are not in the table.
            if ch.is_ascii() {
                x += face.kern(left, right);
            }
        }
        f(glyph, (x + nudge) * size * ONE / EM);
        x += advance;
        previous = glyph;
    }
    x * size * ONE / EM
}

/// Width in whole pixels, rounded up.
pub fn width(face: Face, size: i32, text: &str) -> i32 {
    (walk(face, size, text, false, |_, _| {}) + ONE - 1) / ONE
}

/// Byte ranges of the lines `text` takes at `limit` pixels. Breaks after
/// spaces, or anywhere if one word is wider than a line. Never empty.
pub fn wrap(face: Face, size: i32, text: &str, limit: i32) -> Vec<(usize, usize)> {
    let limit = limit * EM / size.max(1);
    let mut lines = Vec::new();
    let (mut start, mut used) = (0, 0);
    // End of the last space seen on this line, and the width up to there.
    let mut space: Option<(usize, i32)> = None;
    for (at, ch) in text.char_indices() {
        if ch == '\n' {
            lines.push((start, at));
            (start, used, space) = (at + 1, 0, None);
            continue;
        }
        if invisible(ch) {
            continue;
        }
        let advance = face.advance(face.glyph(ch));
        if ch != ' ' && used + advance > limit && at > start {
            let (end, before) = space.unwrap_or((at, used));
            lines.push((start, end));
            (start, used, space) = (end, used - before, None);
        }
        used += advance;
        if ch == ' ' {
            space = Some((at + 1, used));
        }
    }
    lines.push((start, text.len()));
    lines
}

/// The text, or as much as fits followed by an ellipsis.
pub fn fit(face: Face, size: i32, text: &str, limit: i32) -> (String, bool) {
    let mut out: String = text
        .chars()
        .map(|c| if c == '\n' { ' ' } else { c })
        .collect();
    if width(face, size, &out) <= limit {
        return (out, false);
    }
    // Drop everything that cannot fit in one pass, then trim to the exact width.
    let mut keep = 0;
    let target = (limit - width(face, size, "…")).max(0) * EM / size.max(1);
    let mut used = 0;
    for (at, ch) in out.char_indices() {
        used += face.advance(face.glyph(ch));
        if used > target {
            break;
        }
        keep = at + ch.len_utf8();
    }
    out.truncate(keep);
    out.truncate(out.trim_end().len());
    out.push('…');
    (out, true)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Glyph(Face, u16, u16, u8),
    Missing(u16),
    Icon(Icon, u16),
}

/// Drawn glyphs and icons, emptied when it outgrows its limit.
#[derive(Default)]
pub struct Cache {
    masks: BTreeMap<Key, Mask>,
    bytes: usize,
}

const CACHE_BYTES: usize = 768 * 1024;

impl Cache {
    fn get(&mut self, key: Key, draw: impl FnOnce() -> Mask) -> &Mask {
        if !self.masks.contains_key(&key) {
            if self.bytes > CACHE_BYTES {
                self.masks.clear();
                self.bytes = 0;
            }
            let mask = draw();
            self.bytes += mask.alpha.len() + 64;
            self.masks.insert(key, mask);
        }
        &self.masks[&key]
    }

    /// `quarter` is the horizontal position within a pixel, in quarters.
    pub fn glyph(&mut self, face: Face, size: i32, glyph: Option<u16>, quarter: u8) -> &Mask {
        let em = size as u16;
        match glyph {
            Some(g) => self.get(Key::Glyph(face, em, g, quarter), || {
                let mask = face.outline(g, size, i32::from(quarter) * ONE / 4).fill();
                if face == Face::MonoBold {
                    mask.struck_twice((size / 20).max(1))
                } else {
                    mask
                }
            }),
            None => self.get(Key::Missing(em), || missing(size)),
        }
    }

    pub fn icon(&mut self, icon: Icon, size: i32) -> &Mask {
        self.get(Key::Icon(icon, size as u16), || icon::draw(icon, size))
    }
}

/// An open box, so that lost text can be seen to be lost.
fn missing(size: i32) -> Mask {
    let unit = size * ONE / 32;
    let mut path = Path::default();
    let (l, r, t, b) = (2 * unit, 18 * unit, -23 * unit, 0);
    let line = (2 * unit).max(ONE);
    path.move_to((l, t));
    path.line_to((r, t));
    path.line_to((r, b));
    path.line_to((l, b));
    path.move_to((l + line, t + line));
    path.line_to((l + line, b - line));
    path.line_to((r - line, b - line));
    path.line_to((r - line, t + line));
    path.fill()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_modern_syllable_and_latin_letter_has_ink() {
        for face in [Face::Regular, Face::Bold, Face::Mono] {
            let letters = ('!'..='~').chain('¡'..='ſ').chain('ㄱ'..='ㅣ');
            // The font has no soft hyphen and no deprecated U+0149.
            for ch in letters
                .chain('가'..='힣')
                .filter(|c| !matches!(c, '\u{ad}' | 'ŉ'))
            {
                let glyph = face.glyph(ch).unwrap_or_else(|| panic!("{ch}"));
                let mask = face.outline(glyph, 20, 0).fill();
                assert!(mask.alpha.iter().any(|a| *a > 100), "{ch}");
                assert!(mask.w < 40 && mask.h < 40, "{ch}");
            }
        }
        for ch in "0123456789:".chars() {
            assert!(Face::Clock.glyph(ch).is_some());
        }
    }

    #[test]
    fn mono_text_keeps_to_its_cells() {
        for size in [20, 24, 32, 44] {
            let cell = size / 2;
            for ch in (' '..='~')
                .chain('¡'..='ſ')
                .chain('가'..='힣')
                .chain('ㄱ'..='ㅣ')
            {
                let cells = 1 + i32::from(ch >= 'ㄱ');
                if Face::Mono.glyph(ch).is_some() {
                    let text = String::from(ch);
                    assert_eq!(width(Face::Mono, size, &text), cells * cell, "{ch}");
                }
            }
            assert_eq!(width(Face::MonoBold, size, "ab 가각…"), 8 * cell);
        }
    }

    #[test]
    fn missing_characters_draw_a_box() {
        assert_eq!(Face::Regular.glyph('😀'), None);
        let mut cache = Cache::default();
        let mask = cache.glyph(Face::Regular, 28, None, 0);
        assert!(mask.alpha.iter().filter(|a| **a == 255).count() > 40);
        assert!(width(Face::Regular, 28, "😀") > 10);
    }

    #[test]
    fn wrapping_keeps_words_and_loses_nothing() {
        let text = "안녕하세요 여러분 supercalifragilistic word\nnext";
        for limit in [40, 90, 200, 1000] {
            let lines = wrap(Face::Regular, 24, text, limit);
            let joined: String = lines.iter().map(|&(a, b)| &text[a..b]).collect();
            assert_eq!(joined, text.replace('\n', ""));
            for &(a, b) in &lines {
                let line = text[a..b].trim_end();
                assert!(
                    width(Face::Regular, 24, line) <= limit + 2 || line.chars().count() == 1,
                    "{line} at {limit}"
                );
            }
        }
        assert_eq!(wrap(Face::Regular, 24, "", 100), [(0, 0)]);
    }

    #[test]
    fn fitting_never_exceeds_the_limit() {
        for text in ["김민준", "A much longer name than fits", "\n\n"] {
            for limit in 30..300 {
                let (out, cut) = fit(Face::Bold, 30, text, limit);
                assert!(width(Face::Bold, 30, &out) <= limit + 1 || out == "…");
                assert_eq!(cut, out.ends_with('…'));
            }
        }
    }

    #[test]
    fn kerning_is_present() {
        let pair = width(Face::Regular, 100, "AV");
        let apart = width(Face::Regular, 100, "A") + width(Face::Regular, 100, "V");
        assert!(pair < apart - 2);
    }
}
