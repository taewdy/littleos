//! Icons drawn on a 24 by 24 grid with one round pen, so they match each other
//! and stay sharp at any size.
use alloc::vec::Vec;

use crate::raster::{Mask, ONE, Path, Point, isqrt};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Icon {
    Phone,
    EndCall,
    Message,
    Person,
    Settings,
    Pin,
    Incoming,
    Outgoing,
    Missed,
    Chevron,
    Plus,
    Erase,
    Check,
    Send,
    Failed,
    Lock,
    Keypad,
    Clock,
    Moon,
    Text,
    Globe,
    Pencil,
    Bin,
    BoxEmpty,
    BoxTicked,
}

/// Pen strokes in tenths of a grid unit: M move, L line, C cubic, O circle
/// (centre, radius), D dot. Coordinates are listed plainly after each.
enum Step {
    M(i32, i32),
    L(i32, i32),
    C(i32, i32, i32, i32, i32, i32),
    O(i32, i32, i32),
    D(i32, i32, i32),
}
use Step::{C, D, L, M, O};

fn steps(icon: Icon) -> &'static [Step] {
    match icon {
        Icon::Phone => &[
            M(50, 35),
            L(82, 35),
            L(98, 78),
            L(76, 94),
            C(90, 124, 114, 149, 146, 164),
            L(162, 142),
            L(205, 158),
            L(205, 190),
            C(205, 200, 196, 207, 186, 206),
            C(104, 200, 40, 136, 34, 54),
            C(33, 44, 40, 35, 50, 35),
        ],
        Icon::EndCall => &[
            M(25, 130),
            C(75, 78, 165, 78, 215, 130),
            C(221, 137, 221, 146, 215, 152),
            L(196, 169),
            L(156, 148),
            L(156, 122),
            C(134, 115, 106, 115, 84, 122),
            L(84, 148),
            L(44, 169),
            L(25, 152),
            C(19, 146, 19, 137, 25, 130),
        ],
        Icon::Message => &[
            M(60, 45),
            L(180, 45),
            C(197, 45, 207, 55, 207, 72),
            L(207, 138),
            C(207, 155, 197, 165, 180, 165),
            L(112, 165),
            L(70, 202),
            L(70, 165),
            L(60, 165),
            C(43, 165, 33, 155, 33, 138),
            L(33, 72),
            C(33, 55, 43, 45, 60, 45),
        ],
        Icon::Person => &[
            O(120, 80, 42),
            M(38, 203),
            C(42, 162, 74, 143, 120, 143),
            C(166, 143, 198, 162, 202, 203),
        ],
        Icon::Settings => &[
            M(35, 70),
            L(118, 70),
            M(182, 70),
            L(205, 70),
            O(150, 70, 30),
            M(35, 170),
            L(58, 170),
            M(122, 170),
            L(205, 170),
            O(90, 170, 30),
        ],
        Icon::Pin => &[
            M(120, 218),
            C(80, 172, 48, 138, 48, 98),
            C(48, 56, 80, 26, 120, 26),
            C(160, 26, 192, 56, 192, 98),
            C(192, 138, 160, 172, 120, 218),
            O(120, 98, 27),
        ],
        Icon::Incoming => &[M(190, 50), L(60, 180), M(60, 88), L(60, 180), L(152, 180)],
        Icon::Outgoing => &[M(50, 190), L(180, 60), M(88, 60), L(180, 60), L(180, 152)],
        Icon::Missed => &[
            M(30, 70),
            L(120, 160),
            L(210, 70),
            M(30, 138),
            L(30, 70),
            L(98, 70),
        ],
        Icon::Chevron => &[M(92, 55), L(157, 120), L(92, 185)],
        Icon::Plus => &[M(120, 45), L(120, 195), M(45, 120), L(195, 120)],
        Icon::Erase => &[
            M(82, 50),
            L(212, 50),
            L(212, 190),
            L(82, 190),
            L(24, 120),
            L(82, 50),
            M(118, 92),
            L(172, 148),
            M(172, 92),
            L(118, 148),
        ],
        Icon::Check => &[M(45, 125), L(98, 178), L(198, 68)],
        Icon::Send => &[M(120, 200), L(120, 45), M(55, 108), L(120, 43), L(185, 108)],
        Icon::Failed => &[O(120, 120, 88), M(120, 72), L(120, 128), D(120, 166, 13)],
        Icon::Lock => &[
            M(52, 108),
            L(188, 108),
            L(188, 205),
            L(52, 205),
            L(52, 108),
            M(78, 108),
            L(78, 78),
            C(78, 22, 162, 22, 162, 78),
            L(162, 108),
        ],
        Icon::Keypad => &[
            D(55, 50, 17),
            D(120, 50, 17),
            D(185, 50, 17),
            D(55, 115, 17),
            D(120, 115, 17),
            D(185, 115, 17),
            D(55, 180, 17),
            D(120, 180, 17),
            D(185, 180, 17),
        ],
        Icon::Clock => &[O(120, 120, 88), M(120, 68), L(120, 122), L(158, 144)],
        Icon::Moon => &[
            M(205, 135),
            C(150, 160, 85, 105, 108, 36),
            C(62, 44, 32, 82, 32, 124),
            C(32, 172, 70, 208, 118, 208),
            C(160, 208, 194, 178, 205, 135),
        ],
        Icon::Text => &[
            M(28, 190),
            L(82, 50),
            L(136, 190),
            M(48, 142),
            L(116, 142),
            M(155, 190),
            L(186, 112),
            L(217, 190),
            M(167, 162),
            L(205, 162),
        ],
        Icon::Globe => &[
            O(120, 120, 88),
            M(32, 120),
            L(208, 120),
            M(120, 32),
            C(72, 82, 72, 158, 120, 208),
            C(168, 158, 168, 82, 120, 32),
        ],
        Icon::Pencil => &[
            M(40, 200),
            L(50, 156),
            L(162, 44),
            L(196, 78),
            L(84, 190),
            L(40, 200),
            M(136, 70),
            L(170, 104),
        ],
        Icon::Bin => &[
            M(38, 62),
            L(202, 62),
            M(88, 62),
            L(88, 34),
            L(152, 34),
            L(152, 62),
            M(58, 62),
            L(68, 206),
            L(172, 206),
            L(182, 62),
        ],
        Icon::BoxEmpty => &[M(40, 40), L(200, 40), L(200, 200), L(40, 200), L(40, 40)],
        Icon::BoxTicked => &[
            M(40, 40),
            L(200, 40),
            L(200, 200),
            L(40, 200),
            L(40, 40),
            M(76, 122),
            L(108, 154),
            L(166, 88),
        ],
    }
}

/// Drawn at four times the size and averaged, because the soft edges of
/// overlapping strokes would otherwise add up to bumps.
pub fn draw(icon: Icon, size: i32) -> Mask {
    const N: i32 = 4;
    let large = outline(icon, size * N).fill();
    let (left, top) = (large.left.div_euclid(N), large.top.div_euclid(N));
    let w = (large.left + large.w - 1).div_euclid(N) + 1 - left;
    let h = (large.top + large.h - 1).div_euclid(N) + 1 - top;
    let mut sums = alloc::vec![0u32; (w * h).max(0) as usize];
    for (at, alpha) in large.alpha.iter().enumerate() {
        let x = (large.left + at as i32 % large.w).div_euclid(N) - left;
        let y = (large.top + at as i32 / large.w).div_euclid(N) - top;
        sums[(y * w + x) as usize] += u32::from(*alpha);
    }
    Mask {
        left,
        top,
        w,
        h,
        alpha: sums.iter().map(|s| (s / (N * N) as u32) as u8).collect(),
    }
}

fn outline(icon: Icon, size: i32) -> Path {
    let scale = |v: i32| v * size * ONE / 240;
    let to = |x, y| (scale(x), scale(y));
    // Thin at large sizes, but never under a pixel and a half.
    let pen = scale(19).max(ONE * 3 / 2) / 2;
    let mut path = Path::default();
    let mut at = (0, 0);
    for step in steps(icon) {
        match *step {
            M(x, y) => at = to(x, y),
            L(x, y) => {
                stroke(&mut path, at, to(x, y), pen);
                at = to(x, y);
            }
            C(a, b, c, d, x, y) => {
                for p in cubic(at, to(a, b), to(c, d), to(x, y)) {
                    stroke(&mut path, at, p, pen);
                    at = p;
                }
            }
            O(x, y, r) => {
                let (centre, r) = (to(x, y), scale(r));
                circle(&mut path, centre, r + pen, false);
                circle(&mut path, centre, r - pen, true);
            }
            D(x, y, r) => circle(&mut path, to(x, y), scale(r), false),
        }
    }
    path
}

fn cubic(a: Point, b: Point, c: Point, d: Point) -> Vec<Point> {
    const N: i64 = 12;
    (1..=N)
        .map(|t| {
            let s = N - t;
            let mix = |a: i32, b: i32, c: i32, d: i32| {
                let sum = s * s * s * i64::from(a)
                    + 3 * s * s * t * i64::from(b)
                    + 3 * s * t * t * i64::from(c)
                    + t * t * t * i64::from(d);
                (sum / (N * N * N)) as i32
            };
            (mix(a.0, b.0, c.0, d.0), mix(a.1, b.1, c.1, d.1))
        })
        .collect()
}

/// Always the same direction, so that overlapping strokes add up.
fn stroke(path: &mut Path, a: Point, b: Point, pen: i32) {
    circle(path, a, pen, false);
    circle(path, b, pen, false);
    let (dx, dy) = (i64::from(b.0 - a.0), i64::from(b.1 - a.1));
    let length = i64::from(isqrt(dx * dx + dy * dy)).max(1);
    let nx = (-dy * i64::from(pen) / length) as i32;
    let ny = (dx * i64::from(pen) / length) as i32;
    path.move_to((a.0 - nx, a.1 - ny));
    path.line_to((b.0 - nx, b.1 - ny));
    path.line_to((b.0 + nx, b.1 + ny));
    path.line_to((a.0 + nx, a.1 + ny));
    path.close();
}

fn circle(path: &mut Path, (x, y): Point, r: i32, hole: bool) {
    // Eight quadratic arcs: tan(22.5 degrees) = 0.4142, cos 45 = 0.7071.
    let (t, d) = (r * 106 / 256, r * 181 / 256);
    let ring = [
        ((r, t), (d, d)),
        ((t, r), (0, r)),
        ((-t, r), (-d, d)),
        ((-r, t), (-r, 0)),
        ((-r, -t), (-d, -d)),
        ((-t, -r), (0, -r)),
        ((t, -r), (d, -d)),
        ((r, -t), (r, 0)),
    ];
    let place = |p: Point| (x + p.0, if hole { y - p.1 } else { y + p.1 });
    path.move_to(place((r, 0)));
    for (c, p) in ring {
        path.quad_to(place(c), place(p));
    }
}
