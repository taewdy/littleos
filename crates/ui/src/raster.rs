//! Exact-area antialiased fill of polygons, in integers. The target has no
//! hardware floating point enabled for EL0.
use alloc::vec::Vec;

/// One pixel in path coordinates.
pub const ONE: i32 = 256;

pub type Point = (i32, i32);

/// Coverage from 0 to 255, placed relative to the path's origin.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Mask {
    pub left: i32,
    pub top: i32,
    pub w: i32,
    pub h: i32,
    pub alpha: Vec<u8>,
}

impl Mask {
    /// The mask laid over itself `by` pixels to the right, which looks bolder.
    pub fn struck_twice(mut self, by: i32) -> Mask {
        let (old, new) = (self.w as usize, (self.w + by) as usize);
        let mut alpha = alloc::vec![0; new * self.h as usize];
        if old > 0 {
            for (to, from) in alpha
                .chunks_exact_mut(new)
                .zip(self.alpha.chunks_exact(old))
            {
                to[..old].copy_from_slice(from);
                for (to, from) in to[by as usize..].iter_mut().zip(from) {
                    *to = (*to).max(*from);
                }
            }
        }
        (self.w, self.alpha) = (new as i32, alpha);
        self
    }
}

/// Closed contours, y down, in 1/256 pixel. Overlapping contours of the same
/// direction merge.
#[derive(Default)]
pub struct Path {
    lines: Vec<(Point, Point)>,
    start: Point,
    at: Point,
}

pub fn isqrt(value: i64) -> i32 {
    value.max(0).isqrt() as i32
}

impl Path {
    pub fn move_to(&mut self, p: Point) {
        self.close();
        self.start = p;
        self.at = p;
    }

    pub fn line_to(&mut self, p: Point) {
        self.lines.push((self.at, p));
        self.at = p;
    }

    pub fn close(&mut self) {
        if self.at != self.start {
            self.line_to(self.start);
        }
    }

    pub fn quad_to(&mut self, c: Point, p: Point) {
        let a = self.at;
        let bend = (a.0 - 2 * c.0 + p.0).abs() + (a.1 - 2 * c.1 + p.1).abs();
        // Keeps each chord within about 1/16 pixel of the curve.
        let steps = (isqrt(i64::from(bend) / 64) + 1).min(32);
        for i in 1..=steps {
            let (s, t) = (i64::from(steps - i), i64::from(i));
            let n = i64::from(steps) * i64::from(steps);
            let mix = |a: i32, c: i32, p: i32| {
                ((s * s * i64::from(a) + 2 * s * t * i64::from(c) + t * t * i64::from(p)) / n)
                    as i32
            };
            self.line_to((mix(a.0, c.0, p.0), mix(a.1, c.1, p.1)));
        }
    }

    pub fn fill(mut self) -> Mask {
        self.close();
        let points = || self.lines.iter().flat_map(|(a, b)| [a, b]);
        let (Some(x0), Some(x1), Some(y0), Some(y1)) = (
            points().map(|p| p.0).min(),
            points().map(|p| p.0).max(),
            points().map(|p| p.1).min(),
            points().map(|p| p.1).max(),
        ) else {
            return Mask::default();
        };
        let (left, top) = (x0.div_euclid(ONE), y0.div_euclid(ONE));
        let w = x1.div_euclid(ONE) + 1 - left;
        let h = y1.div_euclid(ONE) + 1 - top;
        // Two accumulators per cell: winding height, and the part of it that
        // lies left of the edge within the cell.
        let stride = w as usize + 1;
        let mut cells = alloc::vec![(0i32, 0i32); stride * h as usize];
        for &(a, b) in &self.lines {
            let shift = |p: Point| (p.0 - left * ONE, p.1 - top * ONE);
            edge(&mut cells, stride, shift(a), shift(b));
        }
        let mut alpha = Vec::with_capacity((w * h) as usize);
        for row in cells.chunks_exact(stride) {
            let mut winding = 0;
            for &(cover, area) in &row[..w as usize] {
                winding += cover;
                let value = (winding * 2 * ONE - area).abs() >> 9;
                alpha.push(value.min(255) as u8);
            }
        }
        Mask {
            left,
            top,
            w,
            h,
            alpha,
        }
    }
}

fn edge(cells: &mut [(i32, i32)], stride: usize, a: Point, b: Point) {
    if a.1 == b.1 {
        return;
    }
    let (sign, a, b) = if a.1 < b.1 { (1, a, b) } else { (-1, b, a) };
    let at = |v: i32, from: Point, to: Point| {
        from.0
            + (i64::from(v - from.1) * i64::from(to.0 - from.0) / i64::from(to.1 - from.1)) as i32
    };
    for row in a.1 / ONE..=(b.1 - 1) / ONE {
        let (y0, y1) = (a.1.max(row * ONE), b.1.min((row + 1) * ONE));
        let (p, q) = ((at(y0, a, b), y0), (at(y1, a, b), y1));
        let line = &mut cells[row as usize * stride..][..stride];
        let (l, r) = if p.0 <= q.0 { (p.0, q.0) } else { (q.0, p.0) };
        let mut add = |cell: i32, height: i32, sides: i32| {
            line[cell as usize].0 += sign * height;
            line[cell as usize].1 += sign * height * sides;
        };
        let (first, last) = (l / ONE, r / ONE);
        if first == last {
            add(first, y1 - y0, l + r - 2 * first * ONE);
            continue;
        }
        // Heights are cumulative so that rounding cannot lose any of them.
        let total = y1 - y0;
        let mut done = 0;
        for cell in first..=last {
            let (from, to) = (l.max(cell * ONE), r.min((cell + 1) * ONE));
            let reach = (i64::from(to - l) * i64::from(total) / i64::from(r - l)) as i32;
            add(cell, reach - done, from + to - 2 * cell * ONE);
            done = reach;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn polygon(points: &[Point]) -> Mask {
        let mut path = Path::default();
        path.move_to(points[0]);
        for &p in &points[1..] {
            path.line_to(p);
        }
        path.fill()
    }

    #[test]
    fn square_covers_whole_and_part_pixels() {
        // x from 0.5 to 3, y from 0 to 1.25.
        let mask = polygon(&[(128, 0), (768, 0), (768, 320), (128, 320)]);
        assert_eq!((mask.left, mask.top, mask.h), (0, 0, 2));
        let row = |y: usize| mask.alpha[y * mask.w as usize..][..3].to_vec();
        assert_eq!(row(0), [128, 255, 255]);
        assert_eq!(row(1), [32, 64, 64]);
    }

    #[test]
    fn total_coverage_matches_polygon_area() {
        for (points, area) in [
            (alloc::vec![(0, 0), (2560, 0), (0, 2560)], 50),
            (
                alloc::vec![(-1280, 0), (0, -1280), (1280, 0), (0, 1280)],
                50,
            ),
            (alloc::vec![(0, 0), (5120, 256), (5120, 512), (0, 256)], 20),
        ] {
            let sum: i64 = polygon(&points).alpha.iter().map(|a| i64::from(*a)).sum();
            assert!((sum - area * 256).abs() < area * 4, "{sum} for {area}");
        }
    }

    #[test]
    fn a_second_strike_only_adds_ink_to_the_right() {
        let once = polygon(&[(0, 0), (512, 0), (512, 256), (0, 256)]);
        let twice = once.clone().struck_twice(2);
        assert_eq!((twice.left, twice.h, twice.w), (0, once.h, once.w + 2));
        assert_eq!(twice.alpha[..5], [255, 255, 255, 255, 0]);
        assert_eq!(Mask::default().struck_twice(1).alpha, []);
    }

    #[test]
    fn overlapping_contours_do_not_cancel() {
        let mut path = Path::default();
        for _ in 0..2 {
            path.move_to((0, 0));
            path.line_to((512, 0));
            path.line_to((512, 512));
            path.line_to((0, 512));
        }
        let mask = path.fill();
        assert_eq!(mask.alpha[0], 255);
    }
}
