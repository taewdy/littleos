//! Lays out every screen. Reads the application state and changes nothing.
use alloc::borrow::Cow;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use littleos_proto::{
    CallKind, CallRecord, CallState, Contact, Fault, Language, MAX_TEXT_CHARS, Message,
    MessageState, Thread, check,
};

use crate::app::{Act, App, Ask, Choice, Page, Screen, Who};
use crate::editor::{self, Editor, Kind, Mode};
use crate::font::{Face, fit, width, wrap};
use crate::geom::Rect;
use crate::icon::Icon;
use crate::keys;
use crate::link::{Purpose, SECOND, Topic};
use crate::number;
use crate::scene::{Op, Shape};
use crate::strings::{self, S};
use crate::theme::{Color, MARGIN, Metrics, SOFT, STATUS, TOUCH, Theme, metrics, theme};
use crate::time;

/// Something that can be pressed.
#[derive(Clone, Debug)]
pub struct Item {
    pub act: Act,
    /// On the screen, which may be scrolled out of sight.
    pub rect: Rect,
    pub label: String,
    /// Reached with the arrow keys. Soft keys and on-screen keys have their
    /// own physical keys instead.
    pub focusable: bool,
    /// Moves with the scrolled content.
    pub scrolls: bool,
}

#[derive(Debug, Default)]
pub struct View {
    pub ops: Vec<Op>,
    pub items: Vec<Item>,
    /// Where scrolled content shows.
    pub window: Rect,
    pub content: i32,
    /// Focus to start with, if not the first item.
    pub start: Option<Act>,
    pub left_soft: Option<Act>,
    /// Everything written on the screen, for tests.
    pub said: Vec<String>,
    /// Fixed wording that did not fit or cannot be drawn. Always a design mistake.
    pub cut: Vec<String>,
}

const RADIUS: i32 = 18;
/// Rows reach a little past the text margin so the focus shape has air.
const INSET: i32 = 12;
const HEADER: i32 = 80;
const PAD_KEY: i32 = 66;
/// Keeps the hint of an empty field clear of the caret.
const CARET_GAP: i32 = 8;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Style {
    Plain,
    Green,
    Red,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Align {
    Left,
    Centre,
    Right,
}

struct Ui<'a> {
    app: &'a App,
    t: &'static Theme,
    m: &'static Metrics,
    lang: Language,
    focus: Option<&'a Act>,
    scroll: i32,
    clip: Rect,
    /// Next free line of scrolled content, on the screen.
    y: i32,
    bounds: Rect,
    view: View,
}

pub fn build(app: &App, focus: Option<&Act>, scroll: i32) -> View {
    let settings = app.settings();
    let bounds = Rect::new(0, 0, app.width, app.height);
    let mut ui = Ui {
        app,
        t: theme(settings.theme),
        m: metrics(settings.large_text),
        lang: settings.language,
        focus,
        scroll,
        clip: bounds,
        y: 0,
        bounds,
        view: View::default(),
    };
    ui.paint();
    ui.view
}

impl<'a> Ui<'a> {
    // Drawing

    fn op(&mut self, area: Rect, color: Color, shape: Shape) {
        let op = Op {
            area,
            clip: self.clip,
            color,
            shape,
        };
        if !op.seen().is_empty() {
            self.view.ops.push(op);
        }
    }

    fn icon(&mut self, icon: Icon, x: i32, y: i32, size: i32, color: Color) {
        self.op(Rect::new(x, y, size, size), color, Shape::Icon(icon));
    }

    fn raw_text(&mut self, x: i32, y: i32, face: Face, size: i32, color: Color, text: String) {
        // A little wider than the advance so that no overhang is lost.
        let area = Rect::new(
            x,
            y,
            width(face, size, &text) + size / 8,
            face.line_height(size),
        );
        self.op(
            area,
            color,
            Shape::Text {
                text,
                face,
                size,
                tabular: false,
            },
        );
    }

    /// One line, shortened to fit. Returns its height.
    fn text(
        &mut self,
        area: (i32, i32, i32),
        align: Align,
        (face, size): (Face, i32),
        color: Color,
        text: &str,
    ) -> i32 {
        let (x, y, w) = area;
        let (shown, _) = fit(face, size, text, w);
        let used = width(face, size, &shown);
        let x = match align {
            Align::Left => x,
            Align::Centre => x + (w - used) / 2,
            Align::Right => x + w - used,
        };
        self.view.said.push(text.into());
        self.raw_text(x, y, face, size, color, shown);
        face.line_height(size)
    }

    /// Fixed wording: it has to fit.
    fn label(
        &mut self,
        area: (i32, i32, i32),
        align: Align,
        font: (Face, i32),
        color: Color,
        text: &str,
    ) -> i32 {
        let missing = text.chars().any(|c| font.0.glyph(c).is_none());
        if missing || width(font.0, font.1, text) > area.2 {
            self.view.cut.push(text.into());
        }
        self.text(area, align, font, color, text)
    }

    /// Wrapped lines. Returns the height used.
    fn para(
        &mut self,
        area: (i32, i32, i32),
        align: Align,
        (face, size): (Face, i32),
        color: Color,
        text: &str,
    ) -> i32 {
        let (x, y, w) = area;
        let line = face.line_height(size) + size / 8;
        let lines = wrap(face, size, text, w);
        self.view.said.push(text.into());
        for (i, &(from, to)) in lines.iter().enumerate() {
            let y = y + i as i32 * line;
            if y < self.clip.bottom() && y + line > self.clip.y {
                let part = text[from..to].trim_end();
                let x = match align {
                    Align::Left => x,
                    Align::Centre => x + (w - width(face, size, part)) / 2,
                    Align::Right => x + w - width(face, size, part),
                };
                self.raw_text(x, y, face, size, color, part.into());
            }
        }
        lines.len() as i32 * line
    }

    fn s(&self, s: S) -> &'static str {
        s.get(self.lang)
    }

    fn focused(&self, act: &Act) -> bool {
        self.focus == Some(act)
    }

    fn item(&mut self, act: Act, rect: Rect, label: &str, focusable: bool) {
        let scrolls = self.clip != self.bounds;
        self.view.items.push(Item {
            act,
            rect,
            // Enough to tell items apart; texts can be long.
            label: label.chars().take(64).collect(),
            focusable,
            scrolls,
        });
    }

    fn visible(&self, rect: Rect) -> bool {
        !rect.intersect(self.clip).is_empty()
    }

    // Shared parts

    fn status_bar(&mut self, with_time: bool) {
        let (t, size) = (self.t, self.m.small.min(23));
        let y = (STATUS - Face::Regular.line_height(size)) / 2 + 2;
        let trouble = self.app.trouble();
        let bars = self.app.network.map_or(0, |n| n.bars.min(4)) as i32;
        for i in 0..4 {
            let h = 7 + i * 5;
            let lit = trouble.is_none() && i < bars;
            let area = Rect::new(MARGIN + i * 8, STATUS - 11 - h, 5, h);
            self.op(
                area,
                if lit { t.ink } else { t.line },
                Shape::Round { radius: 2 },
            );
        }
        let mut right = self.app.width - MARGIN;
        if with_time {
            let now = time::clock_line(self.app.local_now(), &self.app.settings());
            let w = width(Face::Bold, size, &now);
            self.text(
                (right - w, y, w),
                Align::Left,
                (Face::Bold, size),
                t.ink,
                &now,
            );
            right -= w + 16;
        }
        // Being located is never silent: this shows on every screen.
        let sharing = match (&self.app.sharing, self.app.sharing_unsure()) {
            (_, true) => Some(S::SharingUnsure),
            (Some(s), _) if s.enabled => Some(S::SharingShort),
            _ => None,
        };
        let left = MARGIN + 44;
        if let Some(s) = sharing {
            let text = self.s(s);
            let w = width(Face::Bold, size, text);
            let wide = Rect::new(right - w - 34, 6, w + 44, STATUS - 10);
            self.op(wide, t.card, Shape::Round { radius: 12 });
            self.icon(Icon::Pin, wide.x + 7, wide.y + 7, 20, t.ink);
            self.label(
                (wide.x + 32, y, w),
                Align::Left,
                (Face::Bold, size),
                t.ink,
                text,
            );
            right = wide.x - 10;
        }
        if let Some(s) = trouble {
            let text = self.s(s);
            // Sharing matters more when both cannot fit; the dialler repeats this.
            if width(Face::Regular, size, text) <= right - left {
                self.label(
                    (left, y, right - left),
                    Align::Left,
                    (Face::Regular, size),
                    t.ink,
                    text,
                );
            }
        }
    }

    fn header(&mut self, title: &str) {
        let size = self.m.title;
        let y = STATUS + (HEADER - Face::Bold.line_height(size)) / 2;
        let w = self.app.width - 2 * MARGIN;
        self.text(
            (MARGIN, y, w),
            Align::Left,
            (Face::Bold, size),
            self.t.ink,
            title,
        );
    }

    fn soft_bar(&mut self, left: Option<(&str, Act)>, right: Option<(&str, Act)>) {
        let top = self.app.height - SOFT;
        let w = self.app.width;
        self.op(Rect::new(0, top, w, 1), self.t.line, Shape::Fill);
        let half = w / 2;
        let size = self.m.body;
        let y = top + (SOFT - Face::Bold.line_height(size)) / 2;
        for (part, x, align) in [(&left, 0, Align::Left), (&right, half, Align::Right)] {
            if let Some((text, act)) = part {
                let inner = (x + if x == 0 { MARGIN } else { 0 }, y, half - MARGIN);
                self.label(inner, align, (Face::Bold, size), self.t.ink, text);
                self.item(act.clone(), Rect::new(x, top, half, SOFT), text, false);
            }
        }
        self.view.left_soft = left.map(|l| l.1);
    }

    /// Reserves the scrolled area between `top` and `bottom` and any notice.
    fn begin(&mut self, top: i32, mut bottom: i32) {
        if let Some(notice) = &self.app.notice {
            let size = self.m.small;
            let w = self.app.width - 2 * MARGIN - 44;
            let lines = wrap(Face::Bold, size, &notice.text, w).len() as i32;
            let h = lines * (Face::Bold.line_height(size) + size / 8) + 28;
            let area = Rect::new(INSET, bottom - h - 6, self.app.width - 2 * INSET, h);
            let (ground, ink, icon) = if notice.bad {
                (self.t.red, self.t.on_red, Icon::Failed)
            } else {
                (self.t.card, self.t.ink, Icon::Check)
            };
            self.op(area, ground, Shape::Round { radius: RADIUS });
            self.icon(icon, area.x + 16, area.y + (h - 28) / 2, 28, ink);
            self.para(
                (area.x + 58, area.y + 15, w),
                Align::Left,
                (Face::Bold, size),
                ink,
                &notice.text,
            );
            bottom = area.y - 6;
        }
        self.view.window = Rect::new(0, top, self.app.width, (bottom - top).max(0));
        self.clip = self.view.window;
        self.y = top + 4 - self.scroll;
    }

    fn end(&mut self) {
        if !self.view.items.iter().any(|i| i.focusable) {
            // Something to rest the focus on when there is only text.
            let text = self.s(S::Back);
            self.wide_button(Act::Back, None, text, Style::Plain);
        }
        let window = self.view.window;
        self.view.content = self.y + self.scroll - window.y + 8;
        self.clip = self.bounds;
        // Shows that there is more, and how much.
        if self.view.content > window.h && window.h > 0 {
            let track = window.h - 16;
            let long = (track * window.h / self.view.content).max(40).min(track);
            let room = (self.view.content - window.h).max(1);
            let at = (track - long) * self.scroll.clamp(0, room) / room;
            let bar = Rect::new(self.app.width - 7, window.y + 8 + at, 4, long);
            self.op(bar, self.t.soft, Shape::Round { radius: 2 });
        }
    }

    /// Ground and text colours for something that may have the focus.
    fn tones(&self, focused: bool) -> (Color, Color) {
        if focused {
            (self.t.on_focus, self.t.soft_on_focus)
        } else {
            (self.t.ink, self.t.soft)
        }
    }

    /// A full-width entry with up to two lines and something on the right.
    fn row(&mut self, act: Act, icon: Option<(Icon, bool)>, title: &str, under: &str, right: &str) {
        let (title_font, small) = ((Face::Bold, self.m.body), (Face::Regular, self.m.small));
        let two = !under.is_empty();
        let tall = Face::Bold.line_height(self.m.body);
        let height = if two {
            self.m
                .row
                .max(tall + Face::Regular.line_height(self.m.small) + 24)
        } else {
            self.m.row
        };
        let rect = Rect::new(INSET, self.y, self.app.width - 2 * INSET, height);
        self.y += height;
        let on = self.focused(&act);
        let (ink, soft) = self.tones(on);
        self.item(act, rect, title, true);
        if !self.visible(rect) {
            return;
        }
        if on {
            let shape = Shape::Round { radius: RADIUS };
            self.op(rect.inset(1), self.t.focus, shape);
        } else if rect.bottom() + 16 < self.clip.bottom() {
            let line = Rect::new(MARGIN, rect.bottom() - 1, self.app.width - 2 * MARGIN, 1);
            self.op(line, self.t.line, Shape::Fill);
        }
        if !on
            && self
                .app
                .pressed(&self.view.items[self.view.items.len() - 1].act)
        {
            self.op(rect.inset(1), self.t.card, Shape::Round { radius: RADIUS });
        }
        let mut x = MARGIN;
        if let Some((icon, alarm)) = icon {
            let size = self.m.body + 3;
            let color = match (alarm, on) {
                (false, _) => ink,
                (true, false) => self.t.alarm,
                (true, true) => self.t.alarm_on_focus,
            };
            self.icon(icon, x, rect.y + (height - size) / 2, size, color);
            x += size + 18;
        }
        let end = self.app.width - MARGIN;
        let used = width(Face::Regular, self.m.small, right).min((end - x) / 2);
        let room = end - x - if used > 0 { used + 14 } else { 0 };
        let block = if two {
            tall + Face::Regular.line_height(self.m.small)
        } else {
            tall
        };
        let y = rect.y + (height - block) / 2;
        self.text((x, y, room), Align::Left, title_font, ink, title);
        if used > 0 {
            let nudge = Face::Bold.ascent(self.m.body) - Face::Regular.ascent(self.m.small);
            self.text(
                (end - used, y + nudge, used),
                Align::Right,
                small,
                soft,
                right,
            );
        }
        if two {
            self.text((x, y + tall, end - x), Align::Left, small, soft, under);
        }
    }

    fn button(&mut self, act: Act, rect: Rect, icon: Option<Icon>, text: &str, style: Style) {
        let on = self.focused(&act);
        let (ground, ink) = match style {
            Style::Green => (self.t.green, self.t.on_green),
            Style::Red => (self.t.red, self.t.on_red),
            Style::Plain if on => (self.t.focus, self.t.on_focus),
            Style::Plain if self.app.pressed(&act) => (self.t.line, self.t.ink),
            Style::Plain => (self.t.card, self.t.ink),
        };
        if on && style != Style::Plain {
            // Coloured buttons keep their meaning and gain a heavy outline.
            let shape = Shape::Ring {
                radius: RADIUS + 6,
                width: 4,
            };
            self.op(rect, self.t.focus, shape);
        }
        self.op(rect.inset(7), ground, Shape::Round { radius: RADIUS });
        let size = self.m.body;
        let mark = if icon.is_some() { size + 14 } else { 0 };
        let w = width(Face::Bold, size, text);
        let x = rect.x + (rect.w - w - mark) / 2;
        if let Some(icon) = icon {
            self.icon(icon, x, rect.y + (rect.h - size - 2) / 2, size + 2, ink);
        }
        let y = rect.y + (rect.h - Face::Bold.line_height(size)) / 2;
        self.label(
            (x + mark, y, rect.right() - 12 - x - mark),
            Align::Left,
            (Face::Bold, size),
            ink,
            text,
        );
        self.item(act, rect, text, true);
    }

    /// A button across the content area.
    fn wide_button(&mut self, act: Act, icon: Option<Icon>, text: &str, style: Style) {
        let h = self.m.row.min(84);
        let rect = Rect::new(MARGIN - 7, self.y, self.app.width - 2 * MARGIN + 14, h);
        self.y += h;
        if self.visible(rect) {
            self.button(act, rect, icon, text, style);
        } else {
            self.item(act, rect, text, true);
        }
    }

    fn say(&mut self, bold: bool, color: Color, text: &str) {
        let font = if bold {
            (Face::Bold, self.m.body)
        } else {
            (Face::Regular, self.m.body)
        };
        let area = (MARGIN, self.y + 8, self.app.width - 2 * MARGIN);
        self.y += self.para(area, Align::Left, font, color, text) + 16;
    }

    /// Loading, failed and empty states of a list. True if there are entries.
    fn list_state(&mut self, topic: Topic, count: usize, empty: S) -> bool {
        let feed = self.app.feed(topic);
        if feed.failed {
            let text = if feed.loaded { S::Stale } else { S::LoadFailed };
            let text = self.s(text);
            self.say(false, self.t.alarm, text);
            let again = self.s(S::TryAgain);
            self.wide_button(Act::Reload(topic), None, again, Style::Plain);
            self.y += 8;
        } else if !feed.loaded {
            let text = self.s(S::Loading);
            self.say(false, self.t.soft, text);
        } else if count == 0 {
            let text = self.s(empty);
            self.say(false, self.t.soft, text);
        }
        count > 0
    }

    /// Text box. `rect` is its outline.
    fn field(
        &mut self,
        act: Act,
        rect: Rect,
        editor: &Editor,
        hint: &str,
        size: i32,
        lines: usize,
    ) {
        let on = self.focused(&act);
        self.item(act, rect, hint, true);
        self.op(rect, self.t.card, Shape::Round { radius: RADIUS });
        let ring = Shape::Ring {
            radius: RADIUS,
            width: if on { 4 } else { 1 },
        };
        self.op(rect, if on { self.t.focus } else { self.t.soft }, ring);
        let (x, w) = (rect.x + 18, rect.w - 36);
        let face = Face::Regular;
        let line = face.line_height(size);
        let shown = ((rect.h - 26) / line).max(1);
        let inset = (rect.h - shown * line) / 2;
        if editor.is_empty() {
            self.text(
                (x + CARET_GAP, rect.y + inset, w - CARET_GAP),
                Align::Left,
                (face, size),
                self.t.soft,
                hint,
            );
        }
        let text = editor.shown();
        let rows = wrap(face, size, text, w);
        let cursor = editor.cursor();
        let at = rows.iter().rposition(|r| r.0 <= cursor).unwrap_or_default();
        // Keep the line being written in sight.
        let first = (at + 1).saturating_sub(lines);
        let first = first.min(rows.len().saturating_sub(1));
        self.view.said.push(text.into());
        let (from, to) = editor.writing();
        for (i, &(a, b)) in rows.iter().enumerate().skip(first).take(lines) {
            let y = rect.y + inset + (i - first) as i32 * line;
            self.raw_text(x, y, face, size, self.t.ink, text[a..b].into());
            let offset = |p: usize| width(face, size, &text[a..p.clamp(a, b)]);
            if on && to > from && from < b && to > a {
                let area = Rect::new(x + offset(from), y + line - 4, offset(to) - offset(from), 3);
                self.op(area, self.t.ink, Shape::Fill);
            }
            if on && i == at {
                let area = Rect::new(
                    (x + offset(cursor)).min(rect.right() - 8),
                    y + 2,
                    3,
                    line - 4,
                );
                self.op(area, self.t.ink, Shape::Fill);
            }
        }
    }

    fn field_height(&self, editor: &Editor, w: i32, size: i32, lines: usize) -> i32 {
        let rows = wrap(Face::Regular, size, editor.shown(), w - 36).len();
        let h = rows.min(lines) as i32 * Face::Regular.line_height(size) + 26;
        h.max(TOUCH)
    }

    /// On-screen keys for typing. Returns the top of the panel.
    fn pad(&mut self, editor: &Editor, bottom: i32) -> i32 {
        let top = bottom - 4 * PAD_KEY - 6;
        self.op(
            Rect::new(0, top, self.app.width, 1),
            self.t.line,
            Shape::Fill,
        );
        let number = editor.kind() == Kind::Number;
        let mode = editor.mode();
        let side: [(Act, Option<Icon>, Cow<str>); 4] = [
            (Act::Key(keys::DELETE), Some(Icon::Erase), "".into()),
            if number {
                (Act::Key(78), None, "+".into())
            } else {
                (Act::Mode, None, mode.label().into())
            },
            (Act::Key(keys::LEFT), None, "←".into()),
            (Act::Key(keys::RIGHT), None, "→".into()),
        ];
        let w = self.app.width / 4;
        for (i, code) in PAD.into_iter().enumerate() {
            let (col, row) = (i as i32 % 3, i as i32 / 3);
            let rect = Rect::new(col * w, top + 4 + row * PAD_KEY, w, PAD_KEY);
            let digit = keys::digit(code)
                .filter(|d| !number && mode != Mode::Digits && (*d != 0 || mode == Mode::Hangul));
            let text: Cow<str> = match code {
                keys::STAR if number => "*".into(),
                keys::HASH if number => "#".into(),
                keys::HASH => {
                    self.key(Act::Key(code), rect, None, "␣", None);
                    continue;
                }
                _ => editor::legend(mode, code).into(),
            };
            self.key(Act::Key(code), rect, None, &text, digit);
        }
        for (row, (act, icon, text)) in side.into_iter().enumerate() {
            let rect = Rect::new(
                3 * w,
                top + 4 + row as i32 * PAD_KEY,
                self.app.width - 3 * w,
                PAD_KEY,
            );
            self.key(act, rect, icon, &text, None);
        }
        top
    }

    fn key(&mut self, act: Act, rect: Rect, icon: Option<Icon>, text: &str, digit: Option<u8>) {
        let held = self.app.pressed(&act);
        let (ground, ink) = if held {
            (self.t.focus, self.t.on_focus)
        } else {
            (self.t.card, self.t.ink)
        };
        self.op(rect.inset(3), ground, Shape::Round { radius: 12 });
        let size = if rect.h > 80 { 38 } else { 27 };
        if let Some(icon) = icon {
            let s = size + 4;
            self.icon(
                icon,
                rect.x + (rect.w - s) / 2,
                rect.y + (rect.h - s) / 2,
                s,
                ink,
            );
        } else if text == "␣" {
            // The space bar is drawn: a wide open bracket.
            let (x, y) = (rect.x + rect.w / 2 - 20, rect.y + rect.h / 2 + 4);
            self.op(Rect::new(x, y, 40, 3), ink, Shape::Fill);
            self.op(Rect::new(x, y - 9, 3, 9), ink, Shape::Fill);
            self.op(Rect::new(x + 37, y - 9, 3, 9), ink, Shape::Fill);
        } else {
            let face = if rect.h > 80 {
                Face::Regular
            } else {
                Face::Bold
            };
            let y = rect.y + (rect.h - face.line_height(size)) / 2;
            let small = i32::from(digit.is_some()) * 10;
            self.label(
                (rect.x + 6, y + small / 2, rect.w - 12 - small),
                Align::Centre,
                (face, size),
                ink,
                text,
            );
            if let Some(d) = digit {
                let d = char::from(b'0' + d);
                let soft = if held {
                    self.t.soft_on_focus
                } else {
                    self.t.soft
                };
                let corner = (rect.right() - 25, rect.y + 5, 18);
                self.text(
                    corner,
                    Align::Right,
                    (Face::Bold, 18),
                    soft,
                    d.encode_utf8(&mut [0; 4]),
                );
            }
        }
        self.item(
            act,
            rect,
            if text.is_empty() { "erase" } else { text },
            false,
        );
    }

    // Screens

    fn paint(&mut self) {
        let app = self.app;
        if !app.screen_on {
            self.op(self.bounds, Color(0), Shape::Fill);
            return;
        }
        self.op(self.bounds, self.t.paper, Shape::Fill);
        if app.in_call_screen() {
            self.status_bar(true);
            return self.call();
        }
        if app.locked {
            self.status_bar(false);
            return self.lock();
        }
        let page: &'a Page = app.top();
        self.status_bar(!matches!(page.screen, Screen::Home));
        let bottom = app.height - SOFT;
        let back = Some((self.s(S::Back), Act::Back));
        match &page.screen {
            Screen::Home => self.home(),
            Screen::Dialler(editor) => self.dialler(editor),
            Screen::Conversation { number, editor } => self.conversation(number, editor),
            Screen::Phone => {
                self.header(S::Phone.get(self.lang));
                self.soft_bar(Some((self.s(S::Dial), Act::OpenDialler)), back);
                self.begin(STATUS + HEADER, bottom);
                self.row(
                    Act::OpenDialler,
                    Some((Icon::Keypad, false)),
                    S::DialNumber.get(self.lang),
                    "",
                    "",
                );
                if self.list_state(Topic::Calls, app.calls.items.len(), S::NoCalls) {
                    for call in &app.calls.items {
                        self.call_row(call);
                    }
                    if app.calls.is_cut() {
                        self.say(false, self.t.soft, S::OlderCalls.get(self.lang));
                    }
                }
                self.end();
            }
            Screen::Messages => {
                self.header(S::Messages.get(self.lang));
                let options = match self.focus {
                    Some(Act::Thread(n)) => {
                        Some((self.s(S::Options), Act::Person(Who::Thread(n.clone()))))
                    }
                    _ => Some((self.s(S::New), Act::NewMessage)),
                };
                self.soft_bar(options, back);
                self.begin(STATUS + HEADER, bottom);
                self.row(
                    Act::NewMessage,
                    Some((Icon::Pencil, false)),
                    S::NewMessage.get(self.lang),
                    "",
                    "",
                );
                if self.list_state(Topic::Threads, app.threads.items.len(), S::NoMessages) {
                    for thread in &app.threads.items {
                        self.thread_row(thread);
                    }
                    if app.threads.is_cut() {
                        self.say(false, self.t.soft, S::OlderCalls.get(self.lang));
                    }
                }
                self.end();
            }
            Screen::Contacts { writing } => {
                self.header(self.s(if *writing { S::SendTo } else { S::Contacts }));
                self.soft_bar((!writing).then(|| (self.s(S::New), Act::NewContact)), back);
                self.begin(STATUS + HEADER, bottom);
                if *writing {
                    self.row(
                        Act::TypeNumber,
                        Some((Icon::Keypad, false)),
                        S::EnterNumber.get(self.lang),
                        "",
                        "",
                    );
                } else {
                    self.row(
                        Act::NewContact,
                        Some((Icon::Plus, false)),
                        S::NewContact.get(self.lang),
                        "",
                        "",
                    );
                }
                if self.list_state(Topic::Contacts, app.contacts.items.len(), S::NoContacts) {
                    for c in &app.contacts.items {
                        let act = if *writing {
                            Act::Write(c.number.clone())
                        } else {
                            Act::Person(Who::Contact(c.id))
                        };
                        self.contact_row(c, act, None);
                    }
                }
                self.end();
            }
            Screen::Recipients => {
                self.header(S::ChoosePeople.get(self.lang));
                self.soft_bar(Some((self.s(S::Done), Act::Back)), back);
                self.begin(STATUS + HEADER, bottom);
                if self.list_state(Topic::Contacts, app.contacts.items.len(), S::NoContacts) {
                    let chosen = app.chosen_recipients();
                    for c in &app.contacts.items {
                        let ticked = chosen.contains(&c.id);
                        self.contact_row(c, Act::Tick(c.id), Some(ticked));
                    }
                }
                self.end();
            }
            Screen::TypeNumber(editor) => {
                self.header(S::EnterNumber.get(self.lang));
                self.soft_bar(Some((self.s(S::Next), Act::Next)), back);
                let bottom = if app.touching {
                    self.pad(editor, bottom)
                } else {
                    bottom
                };
                self.begin(STATUS + HEADER, bottom);
                self.labelled_field(0, S::Number, editor, None);
                self.wide_button(Act::Next, None, S::Next.get(self.lang), Style::Plain);
                self.end();
            }
            Screen::Person(who) => self.person(who),
            Screen::EditContact(edit) => {
                self.header(self.s(if edit.id == 0 {
                    S::NewContact
                } else {
                    S::EditContact
                }));
                let current = match self.focus {
                    Some(Act::Field(1)) => Some(&edit.number),
                    Some(Act::Field(_)) | None => Some(&edit.name),
                    _ => None,
                };
                let soft = match current.filter(|e| e.kind() != Kind::Number) {
                    Some(e) => (e.mode().label(), Act::Mode),
                    None => (self.s(S::Save), Act::SaveContact),
                };
                self.soft_bar(Some(soft), back);
                let bottom = match current {
                    Some(e) if app.touching => self.pad(e, bottom),
                    _ => bottom,
                };
                self.begin(STATUS + HEADER, bottom);
                self.labelled_field(0, S::Name, &edit.name, edit.bad_name.then_some(S::BadName));
                self.labelled_field(
                    1,
                    S::Number,
                    &edit.number,
                    edit.bad_number.then_some(S::BadNumber),
                );
                let busy = app.waiting(|p| *p == Purpose::SaveContact);
                let text = self.s(if busy { S::Saving } else { S::Save });
                self.wide_button(Act::SaveContact, None, text, Style::Plain);
                self.end();
            }
            Screen::Confirm(ask) => self.confirm(ask),
            Screen::Settings => self.settings(),
            Screen::TimeZone(minutes) => {
                self.header(S::TimeZone.get(self.lang));
                self.soft_bar(Some((self.s(S::Save), Act::SaveZone)), back);
                self.begin(STATUS + HEADER, bottom);
                self.say(false, self.t.soft, S::TimeZoneHelp.get(self.lang));
                let big = (Face::Bold, self.m.title + 12);
                let area = (MARGIN, self.y + 12, app.width - 2 * MARGIN);
                self.y +=
                    12 + self.text(area, Align::Left, big, self.t.ink, &time::offset(*minutes));
                let now = time::clock_line(time::local(app.wall, *minutes), &app.settings());
                let text = strings::local_time(&now, self.lang);
                self.say(false, self.t.ink, &text);
                let (w, h) = ((app.width - 2 * MARGIN + 14) / 2, self.m.row);
                for (i, (step, text)) in ZONE_STEPS.into_iter().enumerate() {
                    let (col, row) = (i as i32 % 2, i as i32 / 2);
                    let rect = Rect::new(MARGIN - 7 + col * w, self.y + row * h, w, h);
                    let text = strings::pick(text, self.lang);
                    self.button(Act::Zone(step), rect, None, text, Style::Plain);
                }
                self.y += 2 * h + 8;
                self.wide_button(Act::SaveZone, None, S::Save.get(self.lang), Style::Plain);
                self.end();
            }
            Screen::Location(choice) => self.location(choice),
        }
    }

    fn big_clock(&mut self, top: i32) -> i32 {
        let app = self.app;
        let settings = app.settings();
        let now = app.local_now();
        let (digits, half) = time::clock(now, &settings);
        let mut size = 148;
        let half_font = (Face::Regular, self.m.title);
        let extra = half.map_or(0, |h| width(half_font.0, half_font.1, h) + 14);
        while size > 60 && width(Face::Clock, size, &digits) + extra > app.width - 2 * MARGIN {
            size -= 4;
        }
        // Line the first digit's stem up with the text below it.
        let x = MARGIN - size / 18;
        let w = width(Face::Clock, size, &digits);
        self.view.said.push(digits.clone());
        self.raw_text(x, top, Face::Clock, size, self.t.ink, digits);
        let base = top + Face::Clock.ascent(size);
        if let Some(half) = half {
            let y = base - half_font.0.ascent(half_font.1);
            self.text(
                (x + w + 14, y, extra),
                Align::Left,
                half_font,
                self.t.ink,
                half,
            );
        }
        let y = base + size / 5;
        let area = (MARGIN, y, app.width - 2 * MARGIN);
        let date = time::date(now, self.lang);
        y + self.text(
            area,
            Align::Left,
            (Face::Regular, self.m.body + 2),
            self.t.soft,
            &date,
        )
    }

    fn home(&mut self) {
        let app = self.app;
        self.soft_bar(Some((self.s(S::Lock), Act::Lock)), None);
        self.big_clock(STATUS + 24);
        let (unread, missed) = app.counts.unwrap_or_default();
        let rows = [
            (
                Act::OpenPhone,
                Icon::Phone,
                S::Phone,
                (missed > 0).then(|| strings::missed(missed, self.lang)),
            ),
            (
                Act::OpenMessages,
                Icon::Message,
                S::Messages,
                (unread > 0).then(|| strings::unread(unread, self.lang)),
            ),
            (Act::OpenContacts, Icon::Person, S::Contacts, None),
            (Act::OpenSettings, Icon::Settings, S::Settings, None),
        ];
        let top = app.height - SOFT - 4 * self.m.row - 12;
        self.begin(top.max(STATUS), app.height - SOFT);
        for (act, icon, title, count) in rows {
            self.row(
                act,
                Some((icon, false)),
                title.get(self.lang),
                "",
                count.as_deref().unwrap_or(""),
            );
        }
        self.end();
    }

    fn lock(&mut self) {
        let app = self.app;
        let mut y = self.big_clock(STATUS + 24) + 28;
        let (unread, missed) = app.counts.unwrap_or_default();
        let counts = [
            (missed, Icon::Phone, strings::missed(missed, self.lang)),
            (unread, Icon::Message, strings::unread(unread, self.lang)),
        ];
        for (_, icon, text) in counts.into_iter().filter(|c| c.0 > 0) {
            let size = self.m.body;
            self.icon(icon, MARGIN, y + 4, size + 2, self.t.ink);
            let area = (MARGIN + size + 18, y, app.width - 2 * MARGIN - size - 18);
            y += self.text(area, Align::Left, (Face::Bold, size), self.t.ink, &text) + 14;
        }
        let h = 96;
        let mut top = app.height - 2 * h - 24;
        for (act, icon, text) in [
            (Act::Unlock, Icon::Lock, S::HoldToUnlock),
            (Act::LockDial, Icon::Keypad, S::HoldToDial),
        ] {
            let rect = Rect::new(MARGIN - 7, top, app.width - 2 * MARGIN + 14, h);
            self.hold_button(act, rect, Some(icon), self.s(text), Style::Plain);
            top += h;
        }
    }

    /// A button that fills while it is held and only then acts.
    fn hold_button(&mut self, act: Act, rect: Rect, icon: Option<Icon>, text: &str, style: Style) {
        let part = self.app.hold_part(&act);
        let text = if part.is_some() {
            self.s(S::KeepHolding)
        } else {
            text
        };
        self.button(act, rect, icon, text, style);
        if let Some(part) = part {
            let inner = rect.inset(20);
            let area = Rect::new(inner.x, rect.bottom() - 19, inner.w * part / 100, 5);
            let ink = match style {
                Style::Plain => self.t.on_focus,
                Style::Green => self.t.on_green,
                Style::Red => self.t.on_red,
            };
            self.op(area, ink, Shape::Fill);
        }
    }

    fn call(&mut self) {
        let app = self.app;
        let (lang, w) = (self.lang, app.width);
        let none = String::new();
        let mut timer = None;
        let mut pair: Vec<(Act, Option<Icon>, S, Style)> = Vec::new();
        let end_or = |waiting| if waiting { S::Ending } else { S::EndCall };
        let ending = app.waiting(|p| *p == Purpose::HangUp);
        let (number, status): (&String, &str) = match (&app.attempt, &app.call) {
            (Some(a), _) if a.failed.is_some() => {
                pair.push((Act::CloseCall, None, S::Close, Style::Plain));
                pair.push((
                    Act::Dial(a.number.clone()),
                    Some(Icon::Phone),
                    S::CallAgain,
                    Style::Green,
                ));
                (&a.number, S::CallFailed.get(lang))
            }
            (Some(a), _) => {
                pair.push((Act::HangUp, Some(Icon::EndCall), end_or(ending), Style::Red));
                (&a.number, S::Calling.get(lang))
            }
            (None, CallState::Idle) => (&none, ""),
            (None, CallState::Dialing { number } | CallState::Ringing { number }) => {
                pair.push((Act::HangUp, Some(Icon::EndCall), end_or(ending), Style::Red));
                let ringing = matches!(app.call, CallState::Ringing { .. });
                (
                    number,
                    self.s(if ringing { S::Ringing } else { S::Calling }),
                )
            }
            (None, CallState::Incoming { number }) => {
                let answering = app.waiting(|p| *p == Purpose::Answer);
                let answer = if answering { S::Answering } else { S::Answer };
                pair.push((Act::HangUp, Some(Icon::EndCall), S::Decline, Style::Red));
                pair.push((Act::Answer, Some(Icon::Phone), answer, Style::Green));
                (number, S::IncomingCall.get(lang))
            }
            (None, CallState::Active { number, since }) => {
                timer = Some(time::length(app.now.saturating_sub(*since) / SECOND));
                let pad = if app.tone_pad {
                    S::HideKeypad
                } else {
                    S::Keypad
                };
                pair.push((Act::HangUp, Some(Icon::EndCall), end_or(ending), Style::Red));
                pair.push((Act::TonePad, Some(Icon::Keypad), pad, Style::Plain));
                (number, S::InCall.get(lang))
            }
            (
                None,
                CallState::Ended {
                    number,
                    reason,
                    seconds,
                },
            ) => {
                pair.push((Act::CloseCall, None, S::Close, Style::Plain));
                if check::number(number).is_ok() {
                    pair.push((
                        Act::Dial(number.clone()),
                        Some(Icon::Phone),
                        S::CallAgain,
                        Style::Green,
                    ));
                }
                if *seconds > 0 {
                    timer = Some(time::length((*seconds).into()));
                }
                (number, strings::pick(strings::ended(*reason).0, lang))
            }
        };
        let inner = w - 2 * MARGIN;
        let mut y = STATUS + 44;
        let status_font = (Face::Regular, self.m.body);
        // The keypad needs the room of the large timer.
        let pad = app.tone_pad && matches!(app.call, CallState::Active { .. });
        let status: Cow<str> = match timer.take_if(|_| pad) {
            Some(timer) => format!("{status} · {timer}").into(),
            None => status.into(),
        };
        y += self.para(
            (MARGIN, y, inner),
            Align::Left,
            status_font,
            self.t.soft,
            &status,
        ) + 10;
        let name = app.name_of(number);
        let big = if width(Face::Bold, 54, &name) <= inner {
            54
        } else {
            42
        };
        let font = (Face::Bold, big);
        y += 4 + if pad {
            self.text((MARGIN, y, inner), Align::Left, font, self.t.ink, &name)
        } else {
            self.para((MARGIN, y, inner), Align::Left, font, self.t.ink, &name)
        };
        let shown = number::pretty(number);
        if shown != name && !shown.is_empty() {
            y += self.text(
                (MARGIN, y, inner),
                Align::Left,
                status_font,
                self.t.soft,
                &shown,
            );
        }
        if let Some(timer) = timer {
            let size = 64;
            y += 18;
            self.view.said.push(timer.clone());
            let area = Rect::new(MARGIN - 3, y, inner, Face::Clock.line_height(size));
            let shape = Shape::Text {
                text: timer,
                face: Face::Clock,
                size,
                tabular: true,
            };
            self.op(area, self.t.ink, shape);
            y += area.h;
        }
        let mut notes: Vec<Cow<str>> = Vec::new();
        if let Some(fault) = app.attempt.as_ref().and_then(|a| a.failed) {
            let code = fault == Some(Fault::Invalid) && number.contains(['*', '#']);
            notes.push(if code {
                self.s(S::NoCodes).into()
            } else {
                strings::pick(strings::why(fault), lang).into()
            });
        }
        if app.call_unsure() {
            notes.push(self.s(S::CallLost).into());
        }
        if let Some(notice) = &app.notice {
            notes.push(notice.text.as_str().into());
        }
        if !app.tones.is_empty() {
            notes.push(app.tones.as_str().into());
        }
        for note in notes {
            y += 14
                + self.para(
                    (MARGIN, y + 14, inner),
                    Align::Left,
                    (Face::Bold, self.m.small),
                    self.t.ink,
                    &note,
                );
        }
        // Ending sits lowest in every state, so a second press never redials.
        let h = 96;
        let guarded = app.call_guarded();
        let mut top = app.height - 20 - h * pair.len() as i32;
        if guarded {
            let text = self.s(S::HoldButton);
            let size = self.m.small;
            let area = (MARGIN, top - size * 2, inner);
            self.label(
                area,
                Align::Centre,
                (Face::Regular, size),
                self.t.soft,
                text,
            );
        }
        if pad {
            let (kw, kh) = (w / 3, 66);
            let pad_top = (top - 4 * kh - 6).max(STATUS);
            // Covers whatever long names pushed down here.
            self.op(
                Rect::new(0, pad_top - 4, w, top - pad_top + 4),
                self.t.paper,
                Shape::Fill,
            );
            for (i, code) in PAD.into_iter().enumerate() {
                let rect = Rect::new(i as i32 % 3 * kw, pad_top + i as i32 / 3 * kh, kw, kh);
                self.key(Act::Tone(tone(code)), rect, None, dial_label(code), None);
            }
        }
        pair.reverse();
        for (act, icon, text, style) in pair {
            let rect = Rect::new(MARGIN - 7, top, inner + 14, h);
            let text = self.s(text);
            if guarded {
                self.hold_button(act, rect, icon, text, style);
            } else {
                self.button(act, rect, icon, text, style);
            }
            top += h;
        }
        self.view.start = app.call_focus();
    }

    fn dialler(&mut self, editor: &Editor) {
        let app = self.app;
        let (w, t) = (app.width, self.t);
        let back = (self.s(S::Back), Act::Back);
        let save = (!editor.is_empty()).then(|| (self.s(S::Save), Act::SaveTyped));
        self.soft_bar(save, Some(back));
        let bottom = app.height - SOFT;
        let call_h = 88;
        let key_h = ((bottom - STATUS - call_h - 172) / 4).clamp(TOUCH, 92);
        let call_top = bottom - call_h - 6;
        let pad_top = call_top - 4 * key_h - 6;
        // Number, name and any trouble share the space above the keys.
        let area = Rect::new(INSET, STATUS + 6, w - 2 * INSET, pad_top - STATUS - 12);
        let act = Act::Field(0);
        if self.focused(&act) {
            let ring = Shape::Ring {
                radius: RADIUS,
                width: 4,
            };
            self.op(area, t.focus, ring);
        }
        let hint = self.s(S::EnterNumber);
        self.item(act, area, hint, true);
        let inner = w - 2 * MARGIN - 8;
        let text = editor.shown();
        let mut y = area.y + 16;
        if text.is_empty() {
            self.label(
                (MARGIN + CARET_GAP, y + 10, inner - CARET_GAP),
                Align::Left,
                (Face::Regular, self.m.body),
                t.soft,
                hint,
            );
            let caret = Rect::new(MARGIN, y + 10, 3, Face::Regular.line_height(self.m.body));
            self.op(caret, t.ink, Shape::Fill);
        } else {
            let size = [50, 42, 34, 28]
                .into_iter()
                .find(|s| width(Face::Regular, *s, text) <= inner)
                .unwrap_or(28);
            self.text(
                (MARGIN, y, w),
                Align::Left,
                (Face::Regular, size),
                t.ink,
                text,
            );
            let at = MARGIN + width(Face::Regular, size, &text[..editor.cursor()]);
            self.op(Rect::new(at + 1, y + 6, 3, size), t.ink, Shape::Fill);
        }
        y += 64;
        if let Some(notice) = &app.notice {
            self.para(
                (MARGIN, y, inner),
                Align::Left,
                (Face::Bold, self.m.small),
                t.alarm,
                &notice.text,
            );
        } else {
            if let Some(c) = app.contact_for(text) {
                y += self.text(
                    (MARGIN, y, inner),
                    Align::Left,
                    (Face::Bold, self.m.body),
                    t.ink,
                    &c.name,
                );
            }
            if let Some(s) = app.trouble() {
                // Only information. Calling stays possible whatever this says.
                let text = self.s(s);
                self.label(
                    (MARGIN, y, inner),
                    Align::Left,
                    (Face::Regular, self.m.small),
                    t.soft,
                    text,
                );
            }
        }
        let kw = w / 3;
        for (i, code) in PAD.into_iter().enumerate() {
            let rect = Rect::new(i as i32 % 3 * kw, pad_top + i as i32 / 3 * key_h, kw, key_h);
            self.key(Act::Key(code), rect, None, dial_label(code), None);
        }
        let erase = Rect::new(w - 124, call_top, 124 - INSET, call_h);
        let call = Rect::new(INSET, call_top, erase.x - INSET, call_h);
        self.button(
            Act::DialTyped,
            call,
            Some(Icon::Phone),
            S::Call.get(self.lang),
            Style::Green,
        );
        self.button(Act::Key(keys::DELETE), erase, None, "", Style::Plain);
        let ink = if self.focused(&Act::Key(keys::DELETE)) {
            t.on_focus
        } else {
            t.ink
        };
        if let Some(item) = self.view.items.last_mut() {
            item.label = "erase".into();
        }
        self.icon(
            Icon::Erase,
            erase.x + (erase.w - 34) / 2,
            erase.y + (call_h - 34) / 2,
            34,
            ink,
        );
    }

    fn call_row(&mut self, call: &CallRecord) {
        let icon = match call.kind {
            CallKind::Outgoing => (Icon::Outgoing, false),
            CallKind::Incoming => (Icon::Incoming, false),
            CallKind::Missed => (Icon::Missed, true),
            CallKind::Rejected => (Icon::EndCall, false),
        };
        let kind = match (call.kind, self.lang) {
            (CallKind::Outgoing, Language::English) => "Outgoing",
            (CallKind::Incoming, Language::English) => "Incoming",
            (CallKind::Missed, Language::English) => "Missed",
            (CallKind::Rejected, Language::English) => "Declined",
            (CallKind::Outgoing, Language::Korean) => "건 전화",
            (CallKind::Incoming, Language::Korean) => "받은 전화",
            (CallKind::Missed, Language::Korean) => "부재중 전화",
            (CallKind::Rejected, Language::Korean) => "거절한 전화",
        };
        let under = if call.seconds > 0 {
            format!("{kind} · {}", time::length(call.seconds.into()))
        } else {
            kind.into()
        };
        let when = time::brief(call.time, self.app.wall, &self.app.settings());
        let name = self.app.name_of(&call.number);
        self.row(Act::CallRow(call.id), Some(icon), &name, &under, &when);
    }

    fn thread_row(&mut self, thread: &Thread) {
        let app = self.app;
        let when = time::brief(thread.last.time, app.wall, &app.settings());
        let mut under = if thread.last.text.is_empty() {
            self.s(S::EmptyMessage).into()
        } else {
            thread.last.text.replace('\n', " ")
        };
        if thread.last.state == MessageState::Failed {
            under = format!(
                "{}: {under}",
                strings::pick(("Not sent", "전송 실패"), self.lang)
            );
        }
        let when = if thread.unread > 0 {
            strings::unread(thread.unread, self.lang)
        } else {
            when
        };
        let icon = (Icon::Message, false);
        let name = app.name_of(&thread.number);
        // Only unread conversations carry a mark.
        self.row(
            Act::Thread(thread.number.clone()),
            (thread.unread > 0).then_some(icon),
            &name,
            &under,
            &when,
        );
    }

    fn contact_row(&mut self, c: &Contact, act: Act, ticked: Option<bool>) {
        let icon = ticked.map(|t| (if t { Icon::BoxTicked } else { Icon::BoxEmpty }, false));
        self.row(act, icon, &c.name, &number::pretty(&c.number), "");
    }

    fn labelled_field(&mut self, n: u8, label: S, editor: &Editor, error: Option<S>) {
        let w = self.app.width - 2 * MARGIN;
        let small = (Face::Bold, self.m.small);
        let text = self.s(label);
        self.y += 4 + self.label((MARGIN, self.y, w), Align::Left, small, self.t.ink, text);
        let h = self.field_height(editor, w, self.m.body, 3);
        let rect = Rect::new(MARGIN, self.y, w, h);
        self.field(Act::Field(n), rect, editor, "", self.m.body, 3);
        self.y += h + 6;
        if let Some(error) = error {
            let text = self.s(error);
            self.y += self.para((MARGIN, self.y, w), Align::Left, small, self.t.alarm, text);
        }
        self.y += 12;
    }

    /// Why a number cannot be called or written to, if so.
    fn unreachable(&self, number: &str, named: S, hidden: S) -> Option<&'static str> {
        if check::number(number).is_ok() {
            None
        } else {
            Some(self.s(if number.is_empty() { hidden } else { named }))
        }
    }

    fn person(&mut self, who: &Who) {
        let app = self.app;
        let contact = app.contact_of(who);
        let number = match (who, contact) {
            (_, Some(c)) => c.number.clone(),
            (Who::Number(n) | Who::Thread(n), None) => n.clone(),
            (Who::Contact(_), None) => String::new(),
        };
        let gone = matches!(who, Who::Contact(_)) && contact.is_none();
        let title = match contact {
            Some(c) => c.name.clone(),
            None if gone => self.s(S::Contacts).into(),
            None => app.name_of(&number),
        };
        self.header(&title);
        let edit = contact.map(|c| (self.s(S::Edit), Act::Edit(c.id)));
        self.soft_bar(edit, Some((self.s(S::Back), Act::Back)));
        self.begin(STATUS + HEADER, app.height - SOFT);
        if gone {
            let feed = app.feed(Topic::Contacts);
            if feed.loaded && !feed.failed {
                self.say(false, self.t.ink, S::ContactGone.get(self.lang));
            } else {
                self.list_state(Topic::Contacts, 1, S::NoContacts);
            }
            return self.end();
        }
        let shown = number::pretty(&number);
        if shown != title && !shown.is_empty() {
            self.say(false, self.t.ink, &shown);
        }
        if let Some(why) = self.unreachable(&number, S::CantCall, S::CantCallHidden) {
            self.say(false, self.t.ink, why);
        } else {
            let lang = self.lang;
            self.row(
                Act::Dial(number.clone()),
                Some((Icon::Phone, false)),
                S::Call.get(lang),
                "",
                "",
            );
            self.row(
                Act::Write(number.clone()),
                Some((Icon::Message, false)),
                S::Message.get(lang),
                "",
                "",
            );
            if let Some(c) = contact {
                self.row(
                    Act::Edit(c.id),
                    Some((Icon::Pencil, false)),
                    S::Edit.get(lang),
                    "",
                    "",
                );
            } else {
                self.row(
                    Act::Add(number.clone()),
                    Some((Icon::Plus, false)),
                    S::AddContact.get(lang),
                    "",
                    "",
                );
            }
        }
        if let (Who::Contact(id), Some(_)) = (who, contact) {
            self.row(
                Act::AskDelete(*id),
                Some((Icon::Bin, true)),
                S::DeleteContact.get(self.lang),
                "",
                "",
            );
        }
        if let Who::Thread(n) = who {
            let text = S::DeleteConversation.get(self.lang);
            self.row(
                Act::AskDeleteThread(n.clone()),
                Some((Icon::Bin, true)),
                text,
                "",
                "",
            );
        }
        self.end();
    }

    fn conversation(&mut self, number: &str, editor: &Editor) {
        let app = self.app;
        let w = app.width;
        // The name is a button: call, contact and delete live behind it.
        let act = Act::Person(Who::Thread(number.into()));
        let name = app.name_of(number);
        let rect = Rect::new(INSET, STATUS + 4, w - 2 * INSET, HEADER - 8);
        let on = self.focused(&act);
        let (ink, _) = self.tones(on);
        if on {
            self.op(rect, self.t.focus, Shape::Round { radius: RADIUS });
        }
        let size = self.m.title;
        let y = rect.y + (rect.h - Face::Bold.line_height(size)) / 2;
        self.text(
            (MARGIN, y, rect.w - 70),
            Align::Left,
            (Face::Bold, size),
            ink,
            &name,
        );
        self.icon(
            Icon::Chevron,
            rect.right() - 44,
            rect.y + (rect.h - 28) / 2,
            28,
            ink,
        );
        let person = act.clone();
        self.item(act, rect, &name, true);

        let writing = self.focused(&Act::Field(0)) || self.focus.is_none();
        let options = (self.s(S::Options), person);
        let reachable = self.unreachable(number, S::CantReply, S::CantReplyHidden);
        let mode = (writing && reachable.is_none()).then(|| (editor.mode().label(), Act::Mode));
        self.soft_bar(mode.or(Some(options)), Some((self.s(S::Back), Act::Back)));
        let mut bottom = app.height - SOFT;
        // Field and button are listed after the messages, so note them for now.
        let items = core::mem::take(&mut self.view.items);
        if let Some(why) = reachable {
            let font = (Face::Regular, self.m.small);
            let room = w - 2 * MARGIN;
            let lines = wrap(font.0, font.1, why, room).len() as i32;
            let h = lines * (font.0.line_height(font.1) + font.1 / 8) + 24;
            bottom -= h;
            self.op(Rect::new(0, bottom, w, 1), self.t.line, Shape::Fill);
            self.para(
                (MARGIN, bottom + 12, room),
                Align::Left,
                font,
                self.t.soft,
                why,
            );
        } else {
            if app.touching && writing {
                bottom = self.pad(editor, bottom);
            }
            let send = 84;
            let field_w = w - 2 * INSET - send;
            let h = self.field_height(editor, field_w, self.m.body, 3);
            let count = editor.shown().chars().count();
            let busy = app.waiting(|p| matches!(p, Purpose::Send { number: n, .. } if n == number));
            let above = if busy {
                Some(self.s(S::Sending).into())
            } else {
                (count + 100 > MAX_TEXT_CHARS).then(|| format!("{count} / {MAX_TEXT_CHARS}"))
            };
            if let Some(text) = above {
                let line = Face::Regular.line_height(self.m.small);
                let area = (MARGIN, bottom - line - 4, field_w);
                self.text(
                    area,
                    Align::Left,
                    (Face::Regular, self.m.small),
                    self.t.soft,
                    &text,
                );
                bottom -= line + 4;
            }
            bottom -= h + 8;
            let hint = self.s(S::WriteHere);
            let field = Rect::new(INSET, bottom, field_w, h);
            self.field(Act::Field(0), field, editor, hint, self.m.body, 3);
            let button = Rect::new(w - INSET - send + 4, bottom + h - 72, send - 4, 80);
            self.button(Act::Send, button.down(-4), None, "", Style::Plain);
            let ink = if self.focused(&Act::Send) {
                self.t.on_focus
            } else {
                self.t.ink
            };
            let icon = if busy { Icon::Clock } else { Icon::Send };
            self.icon(icon, button.x + (button.w - 34) / 2, button.y + 19, 34, ink);
            if let Some(item) = self.view.items.last_mut() {
                item.label = S::Send.get(self.lang).into();
            }
            bottom -= 8;
        }
        let after = core::mem::replace(&mut self.view.items, items);
        self.begin(STATUS + HEADER, bottom);
        if self.list_state(Topic::Messages, app.messages.items.len(), S::NoTexts) {
            if app.messages.is_cut() {
                self.say(false, self.t.soft, S::OlderHidden.get(self.lang));
            }
            let mut day = None;
            for message in app.messages.items.iter().rev() {
                let offset = app.settings().utc_offset_minutes;
                let on = time::local(message.time, offset);
                if day != Some(on.day) {
                    day = Some(on.day);
                    let today = on.day == app.local_now().day;
                    let text = if today {
                        strings::pick(("Today", "오늘"), self.lang).into()
                    } else {
                        time::brief(message.time, app.wall, &app.settings())
                    };
                    let area = (MARGIN, self.y + 8, w - 2 * MARGIN);
                    self.y += 16
                        + self.text(
                            area,
                            Align::Centre,
                            (Face::Regular, self.m.small),
                            self.t.soft,
                            &text,
                        );
                }
                self.bubble(message);
            }
        }
        self.end();
        self.view.items.extend(after);
        self.view.start = Some(if reachable.is_none() {
            Act::Field(0)
        } else {
            app.messages
                .items
                .first()
                .map_or(Act::Person(Who::Thread(number.into())), |m| {
                    Act::Bubble(m.id)
                })
        });
    }

    fn bubble(&mut self, message: &Message) {
        let mine = !matches!(
            message.state,
            MessageState::ReceivedUnread | MessageState::ReceivedRead
        );
        let act = Act::Bubble(message.id);
        let on = self.focused(&act);
        let size = self.m.body;
        let line = Face::Regular.line_height(size) + size / 8;
        let widest = (self.app.width - 2 * INSET) * 84 / 100;
        let text = if message.text.is_empty() {
            self.s(S::EmptyMessage)
        } else {
            &message.text
        };
        let lines = wrap(Face::Regular, size, text, widest - 36);
        let small = Face::Regular.line_height(self.m.small);
        let failed = message.state == MessageState::Failed;
        let note: Cow<str> = match message.state {
            MessageState::ReceivedUnread | MessageState::ReceivedRead => "".into(),
            MessageState::Sending => self.s(S::Sending).into(),
            MessageState::Sent => self.s(S::Sent).into(),
            MessageState::Delivered => self.s(S::Delivered).into(),
            MessageState::Failed if self.app.waiting(|p| *p == Purpose::Retry(message.id)) => {
                self.s(S::Retrying).into()
            }
            MessageState::Failed => self.s(S::NotSent).into(),
        };
        let at = time::clock_line(
            time::local(message.time, self.app.settings().utc_offset_minutes),
            &self.app.settings(),
        );
        let caption: Cow<str> = if failed || note.is_empty() {
            if failed { note } else { at.into() }
        } else {
            format!("{at} · {note}").into()
        };
        let (cap_face, cap_color) = if failed {
            (Face::Bold, self.t.alarm)
        } else {
            (Face::Regular, self.t.soft)
        };
        let room = self.app.width - 2 * MARGIN;
        let cap_lines = wrap(cap_face, self.m.small, &caption, room).len() as i32;
        let cap_h = cap_lines * (small + self.m.small / 8);
        let h = lines.len() as i32 * line + 22;
        let whole = Rect::new(INSET, self.y, self.app.width - 2 * INSET, h + cap_h + 12);
        self.y += whole.h;
        self.item(act, whole, text, true);
        if !self.visible(whole) {
            return;
        }
        let used = lines
            .iter()
            .map(|&(a, b)| width(Face::Regular, size, text[a..b].trim_end()))
            .max()
            .unwrap_or(0);
        let w = used + 36;
        let x = if mine { whole.right() - w } else { whole.x };
        let area = Rect::new(x, whole.y, w, h);
        let ink = if on { self.t.on_focus } else { self.t.ink };
        if on {
            self.op(area, self.t.focus, Shape::Round { radius: RADIUS });
        } else if mine {
            let color = if failed { self.t.alarm } else { self.t.soft };
            self.op(
                area,
                color,
                Shape::Ring {
                    radius: RADIUS,
                    width: 2,
                },
            );
        } else {
            self.op(area, self.t.card, Shape::Round { radius: RADIUS });
        }
        self.para(
            (x + 18, area.y + 11, w),
            Align::Left,
            (Face::Regular, size),
            ink,
            text,
        );
        let align = if mine { Align::Right } else { Align::Left };
        self.para(
            (MARGIN, area.bottom() + 3, room),
            align,
            (cap_face, self.m.small),
            cap_color,
            &caption,
        );
    }

    fn confirm(&mut self, ask: &Ask) {
        let app = self.app;
        let lang = self.lang;
        let (title, body, yes, no): (Cow<str>, Cow<str>, S, S) = match ask {
            Ask::DeleteContact(_, name) => (
                strings::delete_contact(name, lang).into(),
                self.s(S::CannotUndo).into(),
                S::Delete,
                S::Cancel,
            ),
            Ask::DeleteThread(_) => (
                self.s(S::DeleteConversationAsk).into(),
                self.s(S::CannotUndo).into(),
                S::Delete,
                S::Cancel,
            ),
            Ask::Discard { .. } => (
                self.s(S::DiscardAsk).into(),
                self.s(S::DiscardBody).into(),
                S::Discard,
                S::KeepEditing,
            ),
            Ask::Share(choice) => {
                let names: Vec<&str> = choice
                    .recipients
                    .iter()
                    .filter_map(|id| app.contact(*id))
                    .map(|c| c.name.as_str())
                    .collect();
                (
                    self.s(S::StartAsk).into(),
                    strings::sharing_ask(&names.join(", "), choice.interval, lang).into(),
                    S::StartSharing,
                    S::Cancel,
                )
            }
        };
        let busy = app.waiting(|p| match (p, ask) {
            (Purpose::DeleteContact, Ask::DeleteContact(..))
            | (Purpose::Configure, Ask::Share(_)) => true,
            (Purpose::DeleteThread(a), Ask::DeleteThread(b)) => a == b,
            _ => false,
        });
        self.soft_bar(None, Some((self.s(S::Back), Act::Back)));
        self.begin(STATUS + 24, app.height - SOFT);
        let font = (Face::Bold, self.m.title);
        self.y += self.para(
            (MARGIN, self.y, app.width - 2 * MARGIN),
            Align::Left,
            font,
            self.t.ink,
            &title,
        );
        self.say(false, self.t.ink, &body);
        self.y += 16;
        let style = if matches!(ask, Ask::Share(_)) {
            Style::Plain
        } else {
            Style::Red
        };
        let text = self.s(if busy { S::Working } else { yes });
        self.wide_button(Act::Yes, None, text, style);
        let text = self.s(no);
        self.wide_button(Act::Back, None, text, Style::Plain);
        self.end();
        self.view.start = Some(Act::Back);
    }

    fn settings(&mut self) {
        let app = self.app;
        let lang = self.lang;
        self.header(S::Settings.get(lang));
        self.soft_bar(None, Some((self.s(S::Back), Act::Back)));
        self.begin(STATUS + HEADER, app.height - SOFT);
        let s = app.settings();
        if app.saved_settings.is_none() {
            // Changing one setting saves all, so the others must be known first.
            self.list_state(Topic::Settings, 1, S::Loading);
        } else {
            let pick = |on, yes: S, no: S| if on { yes.get(lang) } else { no.get(lang) };
            let language = match lang {
                Language::English => "English",
                Language::Korean => "한국어",
            };
            // The other language names itself, for whoever cannot read this one.
            let other = match lang {
                Language::English => "한국어로 바꾸기",
                Language::Korean => "Change to English",
            };
            self.row(
                Act::SetLanguage,
                Some((Icon::Globe, false)),
                S::Language.get(lang),
                other,
                language,
            );
            self.row(
                Act::SetSize,
                Some((Icon::Text, false)),
                S::TextSize.get(lang),
                "",
                pick(s.large_text, S::Large, S::Normal),
            );
            self.row(
                Act::SetTheme,
                Some((Icon::Moon, false)),
                S::Appearance.get(lang),
                "",
                pick(s.theme == littleos_proto::Theme::Dark, S::Dark, S::Light),
            );
            self.row(
                Act::Set24,
                Some((Icon::Clock, false)),
                S::Clock24.get(lang),
                "",
                pick(s.clock_24h, S::On, S::Off),
            );
            let zone = time::offset(s.utc_offset_minutes);
            self.row(
                Act::OpenZone,
                Some((Icon::Globe, false)),
                S::TimeZone.get(lang),
                "",
                &zone,
            );
        }
        let on = app
            .sharing
            .as_ref()
            .map(|s| pick_on(s.enabled, lang))
            .unwrap_or("");
        self.row(
            Act::OpenLocation,
            Some((Icon::Pin, false)),
            S::LocationSharing.get(lang),
            "",
            on,
        );
        self.end();
    }

    fn location(&mut self, choice: &Choice) {
        let app = self.app;
        let lang = self.lang;
        self.header(S::LocationSharing.get(lang));
        self.soft_bar(None, Some((self.s(S::Back), Act::Back)));
        self.begin(STATUS + HEADER, app.height - SOFT);
        let small = (Face::Regular, self.m.small);
        let area = (MARGIN, self.y, app.width - 2 * MARGIN);
        self.y += self.para(
            area,
            Align::Left,
            small,
            self.t.soft,
            strings::sharing_help(lang),
        ) + 4;
        let on = app.sharing.as_ref().is_some_and(|s| s.enabled);
        if app.sharing.is_none() || app.sharing_unsure() {
            self.list_state(Topic::Sharing, 1, S::Loading);
        }
        if let Some(s) = &app.sharing {
            self.say(
                true,
                self.t.ink,
                self.s(if on { S::SharingOn } else { S::SharingOff }),
            );
            if on {
                let last = match s.last_sent {
                    Some(at) => {
                        strings::last_sent(&time::brief(at, app.wall, &app.settings()), lang)
                    }
                    None => self.s(S::NotYetSent).into(),
                };
                self.y -= 12;
                let area = (MARGIN, self.y, app.width - 2 * MARGIN);
                self.y += self.para(area, Align::Left, small, self.t.soft, &last) + 4;
                if app.sharing_fault.is_some() {
                    let text = self.s(S::LastProblem);
                    let area = (MARGIN, self.y, app.width - 2 * MARGIN);
                    self.y += self.para(
                        area,
                        Align::Left,
                        (Face::Bold, self.m.small),
                        self.t.alarm,
                        text,
                    ) + 4;
                }
            }
            let names: Vec<&str> = choice
                .recipients
                .iter()
                .filter_map(|id| app.contact(*id))
                .map(|c| c.name.as_str())
                .collect();
            let count = strings::people(choice.recipients.len(), lang);
            self.row(
                Act::OpenRecipients,
                Some((Icon::Person, false)),
                S::People.get(lang),
                &names.join(", "),
                &count,
            );
            let often = strings::every(choice.interval, lang);
            self.row(
                Act::NextInterval,
                Some((Icon::Clock, false)),
                S::HowOften.get(lang),
                &often,
                "",
            );
            self.y += 10;
            let working = app.waiting(|p| *p == Purpose::Configure);
            if !on || choice.changed {
                let text = if working {
                    S::Working
                } else if on {
                    S::SaveChanges
                } else {
                    S::StartSharing
                };
                self.wide_button(Act::AskShare, None, text.get(lang), Style::Plain);
            }
            if on {
                self.wide_button(Act::ShareNow, None, S::ShareNow.get(lang), Style::Plain);
            }
        }
        // Stopping is offered whenever sharing is not known to be off.
        if on || app.sharing.is_none() || app.sharing_unsure() {
            let busy = app.waiting(|p| *p == Purpose::Revoke);
            let text = if busy { S::Stopping } else { S::StopSharing };
            self.wide_button(Act::StopSharing, None, text.get(lang), Style::Red);
        }
        self.end();
    }
}

fn pick_on(on: bool, lang: Language) -> &'static str {
    if on { S::On } else { S::Off }.get(lang)
}

const ZONE_STEPS: [(i16, strings::S2); 4] = [
    (-60, ("− 1 hour", "− 1시간")),
    (60, ("+ 1 hour", "+ 1시간")),
    (-15, ("− 15 min", "− 15분")),
    (15, ("+ 15 min", "+ 15분")),
];

const PAD: [u16; 12] = [2, 3, 4, 5, 6, 7, 8, 9, 10, keys::STAR, 11, keys::HASH];

fn dial_label(code: u16) -> &'static str {
    match code {
        keys::STAR => "*",
        keys::HASH => "#",
        _ => editor::legend(Mode::Digits, code),
    }
}

/// The dialling tone for a key.
pub fn tone(code: u16) -> u8 {
    dial_label(code).as_bytes()[0]
}

/// Contact names that begin with one of a key's letters.
pub fn begins(name: &str, digit: u16) -> bool {
    let Some(first) = name.trim_start().chars().next() else {
        return false;
    };
    let first = crate::hangul::initial(first)
        .unwrap_or(first)
        .to_ascii_lowercase();
    editor::choices(digit).any(|c| c == first)
}
