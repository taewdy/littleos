//! Text entry: multi-tap English, Cheonjiin and two-set Korean, digits, and
//! direct letters from a full keyboard.
use alloc::string::String;
use alloc::vec::Vec;

use littleos_proto::Language;

use crate::hangul::Syllable;
use crate::keys;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Name,
    Number,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Hangul,
    /// Lower case, with a capital where a sentence or a name starts.
    Latin,
    Upper,
    Digits,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Mode::Hangul => "가나다",
            Mode::Latin => "Abc",
            Mode::Upper => "ABC",
            Mode::Digits => "123",
        }
    }
}

/// How long a repeated press still changes the same letter.
pub const TAP_NS: u64 = 1_000_000_000;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct State {
    text: String,
    /// Byte position, always on a character boundary.
    cursor: usize,
    /// Forms of the syllable being written, newest last. Its preview is in
    /// `text`, just before the cursor.
    syllable: Vec<Syllable>,
}

#[derive(Clone, Debug)]
struct Tap {
    key: u16,
    index: usize,
    before: State,
    upper: bool,
    expires: u64,
}

#[derive(Clone, Debug)]
pub struct Editor {
    state: State,
    tap: Option<Tap>,
    kind: Kind,
    mode: Mode,
    max: usize,
}

const PUNCTUATION: &str = ".,?!'-:()@/+\"&;";

fn letters(mode: Mode, key: u16) -> &'static str {
    if key == keys::STAR {
        return PUNCTUATION;
    }
    let digit = usize::from(keys::digit(key).unwrap_or(0));
    match mode {
        Mode::Hangul => [
            "ㅇㅁ",
            "ㅣ",
            "ㆍ",
            "ㅡ",
            "ㄱㅋㄲ",
            "ㄴㄹ",
            "ㄷㅌㄸ",
            "ㅂㅍㅃ",
            "ㅅㅎㅆ",
            "ㅈㅊㅉ",
        ][digit],
        Mode::Latin | Mode::Upper => [
            "0", ".,?!'-1", "abc2", "def3", "ghi4", "jkl5", "mno6", "pqrs7", "tuv8", "wxyz9",
        ][digit],
        Mode::Digits => ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"][digit],
    }
}

/// Everything a key can write in either language.
pub fn choices(key: u16) -> impl Iterator<Item = char> {
    letters(Mode::Hangul, key)
        .chars()
        .chain(letters(Mode::Latin, key).chars())
}

/// What the on-screen key shows.
pub fn legend(mode: Mode, key: u16) -> &'static str {
    match (mode, key) {
        (_, keys::STAR) => ".,?!",
        (Mode::Hangul, 11) => "ㅇㅁ",
        (Mode::Hangul, 5) => "ㄱㅋ",
        (Mode::Hangul, 7) => "ㄷㅌ",
        (Mode::Hangul, 8) => "ㅂㅍ",
        (Mode::Hangul, 9) => "ㅅㅎ",
        (Mode::Hangul, 10) => "ㅈㅊ",
        (Mode::Latin | Mode::Upper, 2) => ".,'",
        (Mode::Latin, _) => [
            "0", "", "abc", "def", "ghi", "jkl", "mno", "pqrs", "tuv", "wxyz",
        ][usize::from(keys::digit(key).unwrap_or(0))],
        (Mode::Upper, _) => [
            "0", "", "ABC", "DEF", "GHI", "JKL", "MNO", "PQRS", "TUV", "WXYZ",
        ][usize::from(keys::digit(key).unwrap_or(0))],
        _ => letters(mode, key),
    }
}

/// Unshifted and shifted characters of a US keyboard, without its digit row.
fn typed(code: u16) -> Option<(char, char)> {
    const ROWS: [(u16, &str, &str); 3] = [
        (16, "qwertyuiop[]", "QWERTYUIOP{}"),
        (30, "asdfghjkl;'`", "ASDFGHJKL:\"~"),
        (44, "zxcvbnm,./", "ZXCVBNM<>?"),
    ];
    match code {
        12 => return Some(('-', '_')),
        13 => return Some(('=', '+')),
        57 => return Some((' ', ' ')),
        78 => return Some(('+', '+')),
        _ => {}
    }
    ROWS.iter().find_map(|(start, low, high)| {
        let at = usize::from(code.checked_sub(*start)?);
        Some((low.chars().nth(at)?, high.chars().nth(at)?))
    })
}

/// Two-set (Dubeolsik, KS X 5002) letter on a US key.
fn jamo(low: char, shift: bool) -> Option<char> {
    const PLAIN: [(char, char); 26] = [
        ('q', 'ㅂ'),
        ('w', 'ㅈ'),
        ('e', 'ㄷ'),
        ('r', 'ㄱ'),
        ('t', 'ㅅ'),
        ('y', 'ㅛ'),
        ('u', 'ㅕ'),
        ('i', 'ㅑ'),
        ('o', 'ㅐ'),
        ('p', 'ㅔ'),
        ('a', 'ㅁ'),
        ('s', 'ㄴ'),
        ('d', 'ㅇ'),
        ('f', 'ㄹ'),
        ('g', 'ㅎ'),
        ('h', 'ㅗ'),
        ('j', 'ㅓ'),
        ('k', 'ㅏ'),
        ('l', 'ㅣ'),
        ('z', 'ㅋ'),
        ('x', 'ㅌ'),
        ('c', 'ㅊ'),
        ('v', 'ㅍ'),
        ('b', 'ㅠ'),
        ('n', 'ㅜ'),
        ('m', 'ㅡ'),
    ];
    let shifted = match low {
        'q' => 'ㅃ',
        'w' => 'ㅉ',
        'e' => 'ㄸ',
        'r' => 'ㄲ',
        't' => 'ㅆ',
        'o' => 'ㅒ',
        'p' => 'ㅖ',
        _ => return PLAIN.iter().find(|p| p.0 == low).map(|p| p.1),
    };
    if shift {
        Some(shifted)
    } else {
        PLAIN.iter().find(|p| p.0 == low).map(|p| p.1)
    }
}

fn is_vowel(c: char) -> bool {
    ('ㅏ'..='ㅣ').contains(&c)
}

impl State {
    fn before(&self) -> Option<char> {
        self.text[..self.cursor].chars().next_back()
    }

    fn insert(&mut self, ch: char) {
        self.text.insert(self.cursor, ch);
        self.cursor += ch.len_utf8();
    }

    fn remove_before(&mut self) {
        if let Some(ch) = self.before() {
            self.cursor -= ch.len_utf8();
            self.text.remove(self.cursor);
        }
    }

    fn preview(&self) -> String {
        self.syllable
            .last()
            .map(Syllable::preview)
            .unwrap_or_default()
    }

    /// Changes the syllable being written and the text showing it.
    fn edit(&mut self, change: impl FnOnce(&mut Self)) {
        for _ in self.preview().chars() {
            self.remove_before();
        }
        change(self);
        for ch in self.preview().chars() {
            self.insert(ch);
        }
    }

    fn compose(&mut self, add: impl FnOnce(&mut Syllable) -> Option<Syllable>) {
        self.edit(|s| {
            let mut next = s.syllable.last().copied().unwrap_or_default();
            if let Some(done) = add(&mut next) {
                if let Some(ch) = done.finished() {
                    s.insert(ch);
                }
                s.syllable.clear();
                // A consonant taken from the syllable before was typed first.
                s.syllable.extend(next.first_step());
            }
            s.syllable.push(next);
        });
    }

    fn finish(&mut self) {
        self.edit(|s| {
            if let Some(ch) = s.syllable.pop().and_then(|l| l.finished()) {
                s.insert(ch);
            }
            s.syllable.clear();
        });
    }

    fn put(&mut self, ch: char) {
        match ch {
            'ㅣ' | 'ㆍ' | 'ㅡ' => self.compose(|s| s.stroke(ch)),
            'ㄱ'..='ㅎ' => self.compose(|s| s.consonant(ch)),
            _ => {
                self.finish();
                self.insert(ch);
            }
        }
    }

    fn capital_due(&self, kind: Kind) -> bool {
        let before = &self.text[..self.cursor];
        let words = before.trim_end();
        match kind {
            Kind::Name => words.len() < before.len() || words.is_empty(),
            _ => {
                words.is_empty() || (words.len() < before.len() && words.ends_with(['.', '!', '?']))
            }
        }
    }
}

impl Editor {
    pub fn new(kind: Kind, max: usize, text: &str, language: Language) -> Self {
        Self {
            state: State {
                text: text.into(),
                cursor: text.len(),
                syllable: Vec::new(),
            },
            tap: None,
            kind,
            mode: match (kind, language) {
                (Kind::Number, _) => Mode::Digits,
                (_, Language::Korean) => Mode::Hangul,
                (_, Language::English) => Mode::Latin,
            },
            max,
        }
    }

    /// As shown, including an unfinished syllable.
    pub fn shown(&self) -> &str {
        &self.state.text
    }

    pub fn cursor(&self) -> usize {
        self.state.cursor
    }

    /// Byte range still being written, for underlining.
    pub fn writing(&self) -> (usize, usize) {
        let end = self.state.cursor;
        let size = match (&self.tap, self.state.syllable.is_empty()) {
            (_, false) => self.state.preview().len(),
            (Some(_), true) => self.state.before().map_or(0, char::len_utf8),
            (None, true) => 0,
        };
        (end - size.min(end), end)
    }

    /// Text without loose strokes.
    pub fn text(&self) -> String {
        let mut state = self.state.clone();
        state.finish();
        state.text
    }

    pub fn is_empty(&self) -> bool {
        self.state.text.is_empty()
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// When the current letter becomes final by itself.
    pub fn deadline(&self) -> Option<u64> {
        self.tap.as_ref().map(|t| t.expires)
    }

    pub fn advance(&mut self, now: u64) {
        if self.deadline().is_some_and(|at| at <= now) {
            self.tap = None;
        }
    }

    pub fn next_mode(&mut self) {
        if self.kind == Kind::Number {
            return;
        }
        self.settle();
        self.mode = match self.mode {
            Mode::Hangul => Mode::Latin,
            Mode::Latin => Mode::Upper,
            Mode::Upper => Mode::Digits,
            Mode::Digits => Mode::Hangul,
        };
    }

    pub fn settle(&mut self) {
        self.tap = None;
        self.state.finish();
    }

    /// Keeps the change only if the text stays within its limit.
    fn accept(&mut self, next: State) -> bool {
        let mut whole = next.clone();
        whole.finish();
        let fits = whole.text.chars().count() <= self.max;
        if fits {
            self.state = next;
        }
        fits
    }

    fn put(&mut self, ch: char) {
        self.tap = None;
        let mut next = self.state.clone();
        next.finish();
        next.insert(ch);
        self.accept(next);
    }

    /// Handles a key press. False if the key means nothing here.
    pub fn press(&mut self, code: u16, shift: bool, now: u64) -> bool {
        self.advance(now);
        match code {
            keys::DELETE => self.erase(),
            keys::LEFT => {
                self.settle();
                if let Some(ch) = self.state.before() {
                    self.state.cursor -= ch.len_utf8();
                }
            }
            keys::RIGHT => {
                self.settle();
                if let Some(ch) = self.state.text[self.state.cursor..].chars().next() {
                    self.state.cursor += ch.len_utf8();
                }
            }
            _ if self.kind == Kind::Number => return self.press_number(code),
            keys::HASH => self.put(' '),
            keys::STAR | 2..=11 => self.tap(code, now),
            _ => return self.press_letter(code, shift),
        }
        true
    }

    fn press_number(&mut self, code: u16) -> bool {
        let ch = match (code, keys::digit(code)) {
            (_, Some(d)) => char::from(b'0' + d),
            (keys::STAR, _) => '*',
            (keys::HASH, _) => '#',
            (13 | 78, _) => '+',
            _ => return false,
        };
        self.put(ch);
        true
    }

    /// Turns a held 0 into the `+` of an international number.
    pub fn hold_zero(&mut self) {
        if self.kind == Kind::Number && self.state.before() == Some('0') {
            self.state.remove_before();
            self.put('+');
        }
    }

    fn press_letter(&mut self, code: u16, shift: bool) -> bool {
        let Some((low, high)) = typed(code) else {
            return false;
        };
        let hangul = (self.mode == Mode::Hangul)
            .then(|| jamo(low, shift))
            .flatten();
        if let Some(c) = hangul {
            self.tap = None;
            let mut next = self.state.clone();
            next.compose(|s| {
                if is_vowel(c) {
                    s.vowel(c)
                } else {
                    s.consonant(c)
                }
            });
            self.accept(next);
        } else {
            let capital = self.mode == Mode::Upper
                || (self.mode == Mode::Latin && self.state.capital_due(self.kind));
            self.put(if shift || (low.is_ascii_lowercase() && capital) {
                high
            } else {
                low
            });
        }
        true
    }

    fn tap(&mut self, key: u16, now: u64) {
        let choices = letters(self.mode, key);
        let count = choices.chars().count();
        let tap = match self.tap.take() {
            Some(t) if t.key == key => Tap {
                index: (t.index + 1) % count,
                ..t
            },
            _ => Tap {
                key,
                index: 0,
                before: self.state.clone(),
                upper: self.mode == Mode::Upper
                    || (self.mode == Mode::Latin && self.state.capital_due(self.kind)),
                expires: 0,
            },
        };
        let Some(mut ch) = choices.chars().nth(tap.index) else {
            return;
        };
        if tap.upper {
            ch = ch.to_ascii_uppercase();
        }
        let mut next = tap.before.clone();
        next.put(ch);
        if self.accept(next) && count > 1 {
            self.tap = Some(Tap {
                expires: now.saturating_add(TAP_NS),
                ..tap
            });
        }
    }

    /// Takes back the last stroke of a syllable, or a whole character.
    fn erase(&mut self) {
        self.tap = None;
        if self.state.syllable.is_empty() {
            self.state.remove_before();
        } else {
            self.state.edit(|s| {
                s.syllable.pop();
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LATER: u64 = TAP_NS + 1;

    fn code(c: char) -> u16 {
        match c {
            '1'..='9' => c as u16 - '0' as u16 + 1,
            '0' => 11,
            '*' => keys::STAR,
            '#' => keys::HASH,
            '<' => keys::DELETE,
            _ => panic!("{c}"),
        }
    }

    /// Presses each key at once; a space waits for the letter to settle.
    fn type_on(editor: &mut Editor, script: &str) -> String {
        let mut now = 0;
        for c in script.chars() {
            if c == ' ' {
                now += LATER;
            } else {
                assert!(editor.press(code(c), false, now));
            }
        }
        editor.text()
    }

    fn korean(script: &str) -> String {
        type_on(
            &mut Editor::new(Kind::Text, 600, "", Language::Korean),
            script,
        )
    }

    fn english(script: &str) -> String {
        type_on(
            &mut Editor::new(Kind::Text, 600, "", Language::English),
            script,
        )
    }

    #[test]
    fn cheonjiin_words() {
        for (script, want) in [
            // 안녕하세요: ㅇㅣㆍㄴ ㄴㆍㆍㅣㅇ ㅎㅣㆍ ㅅㆍㅣㅣ ㅇㆍㆍㅡ
            ("0125 52210881282110223", "안녕하세요"),
            ("0125 5221088128211 0223", "안녕하세요"),
            ("6612", "타"),
            ("66612", "따"),
            // 같은 key twice needs a pause.
            ("412 4 412", "각가"),
            // 닭이: a pair splits before a vowel.
            ("61255 40 1", "닭이"),
            ("61255 41", "달기"),
            // 없다
            ("0217 8612", "없다"),
            // 의 와 왜 워 웨
            ("031", "의"),
            ("023 12", "와"),
            ("023121", "왜"),
            ("03221", "워"),
            ("032211", "웨"),
            ("888 12", "싸"),
            // Space, then punctuation.
            ("512#512***", "나 나?"),
            // Backspace takes back strokes, then whole syllables.
            ("4124<", "가"),
            ("4124<<", "기"),
        ] {
            assert_eq!(korean(script), want, "{script}");
        }
    }

    #[test]
    fn backspace_undoes_one_stroke_at_a_time() {
        let mut e = Editor::new(Kind::Text, 600, "", Language::Korean);
        type_on(&mut e, "0125 5221");
        let mut seen = Vec::new();
        while !e.is_empty() {
            e.press(keys::DELETE, false, 0);
            seen.push(String::from(e.shown()));
        }
        assert_eq!(seen, ["안ㄴㆍㆍ", "안ㄴㆍ", "안ㄴ", "안", ""]);
        e.press(keys::DELETE, false, 0);
    }

    #[test]
    fn english_multitap() {
        for (script, want) in [
            ("44 444 555 555 666", "Hillo"),
            ("4433555 555666", "Hello"),
            ("2222", "2"),
            ("22222", "A"),
            ("2 1#2", "A. A"),
            ("2#2", "A a"),
            ("23<", "A"),
            ("*", "."),
        ] {
            assert_eq!(english(script), want, "{script}");
        }
    }

    #[test]
    fn full_keyboard_types_both_languages() {
        let find = |c: char| {
            (16..58)
                .find(|k| typed(*k).is_some_and(|t| t.0 == c))
                .unwrap()
        };
        let mut e = Editor::new(Kind::Text, 600, "", Language::English);
        for c in "hi, ok".chars() {
            e.press(find(c), false, 0);
        }
        e.press(find('a'), true, 0);
        assert_eq!(e.text(), "Hi, okA");
        let mut e = Editor::new(Kind::Text, 600, "", Language::Korean);
        for c in "dkssudgktpdy".chars() {
            e.press(find(c), false, 0);
        }
        e.press(find('r'), true, 0);
        e.press(find('k'), false, 0);
        assert_eq!(e.text(), "안녕하세요까");
        for want in ["안녕하세요ㄲ", "안녕하세요", "안녕하세"] {
            e.press(keys::DELETE, false, 0);
            assert_eq!(e.text(), want);
        }
    }

    #[test]
    fn numbers_and_plus() {
        let mut e = Editor::new(Kind::Number, 20, "", Language::Korean);
        e.press(11, false, 0);
        e.hold_zero();
        assert_eq!(type_on(&mut e, "8210#*"), "+8210#*");
        assert!(!e.press(30, false, 0));
        e.next_mode();
        assert_eq!(e.mode(), Mode::Digits);
    }

    #[test]
    fn cursor_moves_and_inserts_inside_text() {
        let mut e = Editor::new(Kind::Text, 600, "가나", Language::Korean);
        e.press(keys::LEFT, false, 0);
        type_on(&mut e, "612");
        assert_eq!(e.text(), "가다나");
        for _ in 0..3 {
            e.press(keys::LEFT, false, 0);
        }
        assert_eq!(e.cursor(), 0);
        e.press(keys::DELETE, false, 0);
        assert_eq!(e.text(), "가다나");
    }

    #[test]
    fn limit_holds_for_every_way_of_typing() {
        let mut e = Editor::new(Kind::Name, 3, "가나", Language::Korean);
        assert_eq!(type_on(&mut e, "0125 5"), "가나안");
        assert_eq!(type_on(&mut e, "#*0 <"), "가나아");
        let mut e = Editor::new(Kind::Text, 2, "ab", Language::English);
        for key in 0..120 {
            e.press(key, false, 0);
            assert!(e.text().chars().count() <= 2);
        }
    }

    #[test]
    fn random_keys_never_break_the_text() {
        let mut seed = 7u64;
        for language in [Language::Korean, Language::English] {
            let mut e = Editor::new(Kind::Text, 40, "", language);
            for step in 0..200_000u64 {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let r = (seed >> 33) as u16;
                match r % 40 {
                    0 => e.next_mode(),
                    _ => {
                        e.press(r / 40 % 110, r & 4096 != 0, step * 200_000_000);
                    }
                }
                let (from, to) = e.writing();
                assert!(e.shown().get(from..to).is_some());
                assert_eq!(to, e.cursor());
                assert!(e.text().chars().count() <= 40);
                assert!(!e.text().contains('ㆍ'));
            }
        }
    }
}
