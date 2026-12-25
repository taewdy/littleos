//! Draws scenes into a pixel buffer.
use crate::font::{Cache, walk};
use crate::geom::Rect;
use crate::raster::{Mask, ONE, isqrt};
use crate::scene::{Op, Shape};
use crate::theme::Color;

/// 32-bit pixels, 0x00RRGGBB, `stride` pixels from one row to the next.
pub struct Canvas<'a> {
    pub pixels: &'a mut [u32],
    pub stride: usize,
    pub bounds: Rect,
}

fn blend(under: u32, over: u32, alpha: u32) -> u32 {
    // 0..=255 to 0..=256 so that full coverage is exact.
    let a = alpha + (alpha >> 7);
    let mix = |mask: u32| ((under & mask) * (256 - a) + (over & mask) * a) >> 8 & mask;
    mix(0xff00ff) | mix(0x00ff00)
}

impl Canvas<'_> {
    fn row(&mut self, y: i32, x: i32, w: i32) -> &mut [u32] {
        let start = y as usize * self.stride + x as usize;
        self.pixels
            .get_mut(start..start + w as usize)
            .unwrap_or(&mut [])
    }

    pub fn draw(&mut self, op: &Op, within: Rect, cache: &mut Cache) {
        let clip = op.seen().intersect(within).intersect(self.bounds);
        if clip.is_empty() {
            return;
        }
        let Color(color) = op.color;
        match &op.shape {
            Shape::Fill => {
                for y in clip.y..clip.bottom() {
                    self.row(y, clip.x, clip.w).fill(color);
                }
            }
            Shape::Round { radius } => self.round(op.area, *radius, 0, color, clip),
            Shape::Ring { radius, width } => self.round(op.area, *radius, *width, color, clip),
            Shape::Text {
                text,
                face,
                size,
                tabular,
            } => {
                let base = op.area.y + face.ascent(*size);
                walk(*face, *size, text, *tabular, |glyph, x| {
                    let left = op.area.x + x.div_euclid(ONE);
                    // Letters may reach out on both sides of their place.
                    if left - size < clip.right() && left + 2 * size > clip.x {
                        let quarter = (x.rem_euclid(ONE) * 4 / ONE) as u8;
                        let mask = cache.glyph(*face, *size, glyph, quarter);
                        self.mask(mask, left, base, color, clip);
                    }
                });
            }
            Shape::Icon(icon) => {
                let mask = cache.icon(*icon, op.area.w);
                self.mask(mask, op.area.x, op.area.y, color, clip);
            }
        }
    }

    fn mask(&mut self, mask: &Mask, x: i32, y: i32, color: u32, clip: Rect) {
        let place = Rect::new(x + mask.left, y + mask.top, mask.w, mask.h);
        let seen = place.intersect(clip);
        if seen.is_empty() {
            return;
        }
        for py in seen.y..seen.bottom() {
            let start = (py - place.y) * mask.w + seen.x - place.x;
            let alpha = &mask.alpha[start as usize..][..seen.w as usize];
            for (pixel, &a) in self.row(py, seen.x, seen.w).iter_mut().zip(alpha) {
                match a {
                    0 => {}
                    255 => *pixel = color,
                    a => *pixel = blend(*pixel, color, a.into()),
                }
            }
        }
    }

    /// Rounded rectangle, or only its border when `width` is not 0.
    fn round(&mut self, area: Rect, radius: i32, width: i32, color: u32, clip: Rect) {
        let radius = radius.min(area.w / 2).min(area.h / 2).max(0);
        // Coverage of the shape shrunk by `by`, at a pixel's centre.
        let cover = |x: i32, y: i32, by: i32| {
            let r = area.inset(by);
            if !r.contains(x, y) {
                return 0;
            }
            let rad = (radius - by).max(0);
            let dx = (r.x + rad - x - 1).max(x - (r.right() - rad)) * 2 + 1;
            let dy = (r.y + rad - y - 1).max(y - (r.bottom() - rad)) * 2 + 1;
            if dx <= 0 || dy <= 0 {
                return 255;
            }
            // dx and dy are in half pixels.
            let far = i64::from(dx * dx + dy * dy) * i64::from(ONE * ONE / 4);
            (rad * ONE + ONE / 2 - isqrt(far)).clamp(0, 255)
        };
        for y in clip.y..clip.bottom() {
            let edge = radius.max(width);
            let corner = y < area.y + edge || y >= area.bottom() - edge;
            if width == 0 {
                let side = if corner { edge } else { 0 };
                let left = (area.x + side).max(clip.x);
                let right = (area.right() - side).min(clip.right());
                if right > left {
                    self.row(y, left, right - left).fill(color);
                }
                if !corner {
                    continue;
                }
            }
            for x in clip.x..clip.right() {
                let inside = x >= area.x + edge && x < area.right() - edge;
                if inside && (!corner || width == 0) {
                    continue;
                }
                let mut a = 255;
                if corner || !inside {
                    a = cover(x, y, 0);
                    if width > 0 {
                        a -= cover(x, y, width);
                    }
                }
                if a > 0
                    && let Some(pixel) = self.row(y, x, 1).first_mut()
                {
                    *pixel = blend(*pixel, color, a as u32);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn full_coverage_is_exact_and_none_changes_nothing() {
        for (a, b) in [(0, 0xffffff), (0x123456, 0xfedcba), (0xffffff, 0)] {
            assert_eq!(blend(a, b, 255), b);
            assert_eq!(blend(a, b, 0), a);
        }
    }

    /// Redrawing part of a screen draws exactly that part, wherever the edges
    /// of the part cut through letters.
    #[test]
    fn any_part_of_a_text_can_be_drawn_alone() {
        use crate::font::Face;
        let bounds = Rect::new(0, 0, 90, 40);
        let mut cache = Cache::default();
        for face in [Face::Regular, Face::Bold, Face::Mono, Face::MonoBold] {
            let op = Op {
                area: Rect::new(3, 2, 80, 34),
                clip: bounds,
                color: Color(0xffffff),
                shape: Shape::Text {
                    text: "Wj 가".into(),
                    face,
                    size: 28,
                    tabular: false,
                },
            };
            let mut draw = |within| {
                let mut pixels = vec![0u32; 90 * 40];
                let mut canvas = Canvas {
                    pixels: &mut pixels,
                    stride: 90,
                    bounds,
                };
                canvas.draw(&op, within, &mut cache);
                pixels
            };
            let whole = draw(bounds);
            for x in 0..90 {
                for y in [0, 9, 20, 30] {
                    let part = Rect::new(x, y, 7, 10);
                    for (at, p) in draw(part).into_iter().enumerate() {
                        let inside = part.contains(at as i32 % 90, at as i32 / 90);
                        assert_eq!(p, if inside { whole[at] } else { 0 }, "{face:?} {part:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn rounded_shapes_stay_in_bounds_and_fill_the_middle() {
        let mut pixels = vec![0u32; 40 * 30];
        let mut canvas = Canvas {
            pixels: &mut pixels,
            stride: 40,
            bounds: Rect::new(0, 0, 40, 30),
        };
        let mut op = Op {
            area: Rect::new(4, 4, 30, 20),
            clip: Rect::new(0, 0, 40, 30),
            color: Color(0xffffff),
            shape: Shape::Round { radius: 8 },
        };
        canvas.draw(&op, canvas.bounds, &mut Cache::default());
        op.color = Color(0x0000ff);
        op.shape = Shape::Ring {
            radius: 8,
            width: 3,
        };
        canvas.draw(&op, canvas.bounds, &mut Cache::default());
        assert_eq!(pixels[4 * 40 + 4], 0, "corner is cut");
        assert_eq!(pixels[14 * 40 + 19], 0xffffff);
        assert_eq!(pixels[14 * 40 + 5], 0x0000ff);
        assert_eq!(pixels[14 * 40 + 7], 0xffffff);
        for (at, p) in pixels.iter().enumerate() {
            let (x, y) = ((at % 40) as i32, (at / 40) as i32);
            assert!(*p == 0 || op.area.contains(x, y));
        }
    }
}
