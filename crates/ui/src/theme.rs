//! Colour carries meaning only: green for calling, red for ending, deleting
//! and failure. Everything else is ink on paper, and focus is paper on ink.

use littleos_proto::Theme as Choice;

use crate::font::Face;
use crate::scene::Shape;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Theme {
    pub paper: Color,
    /// Raised areas: fields, received messages, on-screen keys.
    pub card: Color,
    pub ink: Color,
    /// Secondary text.
    pub soft: Color,
    pub line: Color,
    pub focus: Color,
    pub on_focus: Color,
    /// Secondary text on focus.
    pub soft_on_focus: Color,
    pub green: Color,
    pub on_green: Color,
    pub red: Color,
    pub on_red: Color,
    /// Red text straight on paper or a card.
    pub alarm: Color,
    /// The same on focus.
    pub alarm_on_focus: Color,
    /// Counts, notices and location sharing.
    pub attention: Color,
    pub regular: Face,
    pub bold: Face,
    pub clock: Face,
    /// Drawn as on a character terminal: square boxes, words and characters
    /// instead of icons, a block cursor, and focus in inverse video.
    pub terminal: bool,
}

impl Theme {
    pub fn round(&self, radius: i32) -> Shape {
        let radius = if self.terminal { 0 } else { radius };
        Shape::Round { radius }
    }

    pub fn ring(&self, radius: i32, width: i32) -> Shape {
        let radius = if self.terminal { 0 } else { radius };
        Shape::Ring { radius, width }
    }
}

const LIGHT: Theme = Theme {
    paper: Color(0xf3f4f1),
    card: Color(0xe4e7e3),
    ink: Color(0x141b1d),
    soft: Color(0x3f494b),
    line: Color(0xcdd2ce),
    focus: Color(0x1c2b30),
    on_focus: Color(0xf7f8f5),
    soft_on_focus: Color(0xc5cfd0),
    green: Color(0x0c5a3b),
    on_green: Color(0xffffff),
    red: Color(0x921b1b),
    on_red: Color(0xffffff),
    alarm: Color(0x8c1717),
    alarm_on_focus: Color(0xffc2ba),
    attention: Color(0x3f494b),
    regular: Face::Regular,
    bold: Face::Bold,
    clock: Face::Clock,
    terminal: false,
};

const DARK: Theme = Theme {
    paper: Color(0x0e1213),
    card: Color(0x20282a),
    ink: Color(0xeef1ed),
    soft: Color(0xb9c2c1),
    line: Color(0x333d3f),
    focus: Color(0xe3e8e3),
    on_focus: Color(0x10181a),
    soft_on_focus: Color(0x364144),
    green: Color(0x8fdcb2),
    on_green: Color(0x06281a),
    red: Color(0xffb3aa),
    on_red: Color(0x3d0707),
    alarm: Color(0xffb3aa),
    alarm_on_focus: Color(0x7d1212),
    attention: Color(0xb9c2c1),
    regular: Face::Regular,
    bold: Face::Bold,
    clock: Face::Clock,
    terminal: false,
};

/// Green phosphor. Amber asks for attention, red ends, deletes or has failed.
const TERMINAL: Theme = Theme {
    paper: Color(0x050b07),
    card: Color(0x0d2214),
    ink: Color(0x6cf598),
    soft: Color(0x4fc077),
    line: Color(0x23603a),
    focus: Color(0x6cf598),
    on_focus: Color(0x050b07),
    soft_on_focus: Color(0x07341a),
    green: Color(0x6cf598),
    on_green: Color(0x050b07),
    red: Color(0xff9285),
    on_red: Color(0x1c0402),
    alarm: Color(0xff9285),
    alarm_on_focus: Color(0x5c0606),
    attention: Color(0xffbe55),
    regular: Face::Mono,
    bold: Face::MonoBold,
    clock: Face::Mono,
    terminal: true,
};

/// Sizes in pixels for a panel of roughly 240 dots per inch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Metrics {
    pub small: i32,
    pub body: i32,
    pub title: i32,
    pub row: i32,
    /// The status line, which has to hold a lot.
    pub status: i32,
    /// On-screen keys, small and large.
    pub keys: (i32, i32),
    /// Left and right of text.
    pub margin: i32,
    /// Between the edge of a box and its text.
    pub pad: i32,
}

/// Smallest side of anything that can be touched.
pub const TOUCH: i32 = 64;
pub const STATUS: i32 = 44;
pub const SOFT: i32 = 72;

pub fn theme(choice: Choice) -> &'static Theme {
    match choice {
        Choice::Dark => &DARK,
        Choice::Light => &LIGHT,
        Choice::Terminal => &TERMINAL,
    }
}

/// Terminal sizes are even, so that a cell is whole pixels wide, and margins
/// leave whole cells of both the body and the small size.
pub fn metrics(theme: &Theme, large: bool) -> &'static Metrics {
    match (theme.terminal, large) {
        (false, true) => &Metrics {
            small: 25,
            body: 31,
            title: 38,
            row: 92,
            status: 23,
            keys: (27, 38),
            margin: 28,
            pad: 18,
        },
        (false, false) => &Metrics {
            small: 21,
            body: 25,
            title: 32,
            row: 76,
            status: 21,
            keys: (27, 38),
            margin: 28,
            pad: 18,
        },
        (true, true) => &Metrics {
            small: 24,
            body: 32,
            title: 32,
            row: 92,
            status: 20,
            keys: (28, 40),
            margin: 24,
            pad: 16,
        },
        (true, false) => &Metrics {
            small: 20,
            body: 24,
            title: 24,
            row: 76,
            status: 20,
            keys: (28, 40),
            margin: 30,
            pad: 12,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Relative luminance and contrast ratio as WCAG 2.2 defines them.
    fn luminance(c: Color) -> f64 {
        let part = |shift: u32| {
            let v = f64::from(c.0 >> shift & 255) / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                // powf needs std, which the test harness has.
                extern crate std;
                std::primitive::f64::powf((v + 0.055) / 1.055, 2.4)
            }
        };
        0.2126 * part(16) + 0.7152 * part(8) + 0.0722 * part(0)
    }

    fn contrast(a: Color, b: Color) -> f64 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn all_text_reaches_seven_to_one() {
        assert!((contrast(Color(0), Color(0xffffff)) - 21.0).abs() < 0.01);
        for choice in [Choice::Light, Choice::Dark, Choice::Terminal] {
            let t = theme(choice);
            for (name, text, ground) in [
                ("ink on paper", t.ink, t.paper),
                ("ink on card", t.ink, t.card),
                ("soft on paper", t.soft, t.paper),
                ("soft on card", t.soft, t.card),
                ("focus", t.on_focus, t.focus),
                ("soft on focus", t.soft_on_focus, t.focus),
                ("green", t.on_green, t.green),
                ("red", t.on_red, t.red),
                ("alarm", t.alarm, t.paper),
                ("alarm on card", t.alarm, t.card),
                ("alarm on focus", t.alarm_on_focus, t.focus),
                ("attention", t.attention, t.paper),
                ("attention on card", t.attention, t.card),
            ] {
                let ratio = contrast(text, ground);
                assert!(ratio >= 7.0, "{name}, {choice:?}: {ratio:.2}");
            }
            // The focused shape itself must stand out from what is around it.
            assert!(contrast(t.focus, t.paper) >= 7.0);
            assert!(contrast(t.focus, t.card) >= 7.0);
        }
    }
}
