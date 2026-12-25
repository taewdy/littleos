//! A flat list of drawing steps, and what changed between two of them.
use alloc::string::String;
use alloc::vec::Vec;

use crate::font::Face;
use crate::geom::Rect;
use crate::icon::Icon;
use crate::theme::Color;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shape {
    Fill,
    Round {
        radius: i32,
    },
    Ring {
        radius: i32,
        width: i32,
    },
    Text {
        text: String,
        face: Face,
        size: i32,
        /// All digits the same width, for numbers that count.
        tabular: bool,
    },
    Icon(Icon),
}

/// Nothing is ever drawn outside `area` and `clip`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Op {
    pub area: Rect,
    pub clip: Rect,
    pub color: Color,
    pub shape: Shape,
}

impl Op {
    pub fn seen(&self) -> Rect {
        self.area.intersect(self.clip)
    }
}

/// Regions that differ. Steps present in both lists in the same order leave
/// the same pixels wherever no other step was added, removed or moved.
pub fn changes(old: &[Op], new: &[Op]) -> Vec<Rect> {
    let mut dirty = Vec::new();
    let mut from = 0;
    for op in new {
        match old[from..].iter().position(|o| o == op) {
            Some(skip) => {
                old[from..from + skip]
                    .iter()
                    .for_each(|o| add(&mut dirty, o.seen()));
                from += skip + 1;
            }
            None => add(&mut dirty, op.seen()),
        }
    }
    old[from..].iter().for_each(|o| add(&mut dirty, o.seen()));
    dirty
}

const MAX_REGIONS: usize = 12;

/// Joins regions that touch or nearly fill their union, so pixels are not
/// drawn twice.
fn add(regions: &mut Vec<Rect>, mut rect: Rect) {
    if rect.is_empty() {
        return;
    }
    while let Some(at) = regions.iter().position(|r| {
        let both = r.union(rect);
        !r.intersect(rect).is_empty() || both.area() <= r.area() + rect.area() + 2048
    }) {
        rect = rect.union(regions.swap_remove(at));
    }
    regions.push(rect);
    if regions.len() > MAX_REGIONS {
        let all = regions.drain(..).fold(Rect::default(), Rect::union);
        regions.push(all);
    }
}
