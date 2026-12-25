//! Hangul composition for one syllable at a time.
//!
//! Indices follow the Unicode Hangul syllable algorithm (Unicode 16, 3.12).
//! Cheonjiin builds vowels from three strokes: ㅣ, ㆍ and ㅡ.
use alloc::string::String;

const LEADS: [char; 19] = [
    'ㄱ', 'ㄲ', 'ㄴ', 'ㄷ', 'ㄸ', 'ㄹ', 'ㅁ', 'ㅂ', 'ㅃ', 'ㅅ', 'ㅆ', 'ㅇ', 'ㅈ', 'ㅉ', 'ㅊ', 'ㅋ',
    'ㅌ', 'ㅍ', 'ㅎ',
];
const VOWELS: [char; 21] = [
    'ㅏ', 'ㅐ', 'ㅑ', 'ㅒ', 'ㅓ', 'ㅔ', 'ㅕ', 'ㅖ', 'ㅗ', 'ㅘ', 'ㅙ', 'ㅚ', 'ㅛ', 'ㅜ', 'ㅝ', 'ㅞ',
    'ㅟ', 'ㅠ', 'ㅡ', 'ㅢ', 'ㅣ',
];
const TAILS: [char; 27] = [
    'ㄱ', 'ㄲ', 'ㄳ', 'ㄴ', 'ㄵ', 'ㄶ', 'ㄷ', 'ㄹ', 'ㄺ', 'ㄻ', 'ㄼ', 'ㄽ', 'ㄾ', 'ㄿ', 'ㅀ', 'ㅁ',
    'ㅂ', 'ㅄ', 'ㅅ', 'ㅆ', 'ㅇ', 'ㅈ', 'ㅊ', 'ㅋ', 'ㅌ', 'ㅍ', 'ㅎ',
];
const TAIL_PAIRS: [(char, char, char); 11] = [
    ('ㄱ', 'ㅅ', 'ㄳ'),
    ('ㄴ', 'ㅈ', 'ㄵ'),
    ('ㄴ', 'ㅎ', 'ㄶ'),
    ('ㄹ', 'ㄱ', 'ㄺ'),
    ('ㄹ', 'ㅁ', 'ㄻ'),
    ('ㄹ', 'ㅂ', 'ㄼ'),
    ('ㄹ', 'ㅅ', 'ㄽ'),
    ('ㄹ', 'ㅌ', 'ㄾ'),
    ('ㄹ', 'ㅍ', 'ㄿ'),
    ('ㄹ', 'ㅎ', 'ㅀ'),
    ('ㅂ', 'ㅅ', 'ㅄ'),
];
/// Two-set keyboard vowels typed as two keys.
const VOWEL_PAIRS: [(char, char, char); 7] = [
    ('ㅗ', 'ㅏ', 'ㅘ'),
    ('ㅗ', 'ㅐ', 'ㅙ'),
    ('ㅗ', 'ㅣ', 'ㅚ'),
    ('ㅜ', 'ㅓ', 'ㅝ'),
    ('ㅜ', 'ㅔ', 'ㅞ'),
    ('ㅜ', 'ㅣ', 'ㅟ'),
    ('ㅡ', 'ㅣ', 'ㅢ'),
];
/// Not yet a vowel: one or two dots.
const DOT: char = 'ㆍ';
const DOTS: char = '‥';
/// Vowel so far, stroke, result. The last three let a third dot start again.
const STROKES: [(char, char, char); 23] = [
    ('ㅣ', DOT, 'ㅏ'),
    ('ㅏ', DOT, 'ㅑ'),
    (DOT, 'ㅣ', 'ㅓ'),
    (DOTS, 'ㅣ', 'ㅕ'),
    (DOT, 'ㅡ', 'ㅗ'),
    (DOTS, 'ㅡ', 'ㅛ'),
    ('ㅡ', DOT, 'ㅜ'),
    ('ㅜ', DOT, 'ㅠ'),
    ('ㅏ', 'ㅣ', 'ㅐ'),
    ('ㅑ', 'ㅣ', 'ㅒ'),
    ('ㅓ', 'ㅣ', 'ㅔ'),
    ('ㅕ', 'ㅣ', 'ㅖ'),
    ('ㅗ', 'ㅣ', 'ㅚ'),
    ('ㅚ', DOT, 'ㅘ'),
    ('ㅘ', 'ㅣ', 'ㅙ'),
    ('ㅜ', 'ㅣ', 'ㅟ'),
    ('ㅠ', 'ㅣ', 'ㅝ'),
    ('ㅝ', 'ㅣ', 'ㅞ'),
    ('ㅡ', 'ㅣ', 'ㅢ'),
    (DOT, DOT, DOTS),
    ('ㅑ', DOT, 'ㅏ'),
    ('ㅠ', DOT, 'ㅜ'),
    (DOTS, DOT, DOT),
];

fn pair(table: &[(char, char, char)], a: char, b: char) -> Option<char> {
    table.iter().find(|p| (p.0, p.1) == (a, b)).map(|p| p.2)
}

/// The syllable being written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Syllable {
    lead: Option<char>,
    vowel: Option<char>,
    tail: Option<char>,
}

impl Syllable {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    fn whole(&self) -> Option<char> {
        let lead = LEADS.iter().position(|c| Some(*c) == self.lead)? as u32;
        let vowel = VOWELS.iter().position(|c| Some(*c) == self.vowel)? as u32;
        let tail = match self.tail {
            Some(t) => TAILS.iter().position(|c| *c == t)? as u32 + 1,
            None => 0,
        };
        char::from_u32(0xAC00 + (lead * 21 + vowel) * 28 + tail)
    }

    /// What to show while it is being written.
    pub fn preview(&self) -> String {
        if let Some(ch) = self.whole() {
            return String::from(ch);
        }
        let mut out: String = self.lead.into_iter().collect();
        match self.vowel {
            Some(DOTS) => out.extend([DOT, DOT]),
            other => out.extend(other),
        }
        out
    }

    /// What it leaves behind once finished. Loose dots are not text.
    pub fn finished(&self) -> Option<char> {
        self.whole()
            .or(self.lead)
            .or(self.vowel.filter(|v| VOWELS.contains(v)))
    }

    /// The consonant alone, if a vowel has followed it.
    pub fn first_step(&self) -> Option<Self> {
        (self.lead.is_some() && self.vowel.is_some()).then_some(Self {
            lead: self.lead,
            ..Self::default()
        })
    }

    /// Adds a consonant. Returns a finished syllable if a new one was started.
    pub fn consonant(&mut self, c: char) -> Option<Self> {
        let tail = match (self.whole(), self.tail) {
            (None, _) => None,
            (Some(_), None) => TAILS.contains(&c).then_some(c),
            (Some(_), Some(t)) => pair(&TAIL_PAIRS, t, c),
        };
        if tail.is_some() {
            self.tail = tail;
            return None;
        }
        self.restart(Self {
            lead: Some(c),
            ..Self::default()
        })
    }

    /// Adds a two-set keyboard vowel.
    pub fn vowel(&mut self, v: char) -> Option<Self> {
        self.any_vowel(v, &VOWEL_PAIRS)
    }

    /// Adds a Cheonjiin stroke: `ㅣ`, `ㆍ` or `ㅡ`.
    pub fn stroke(&mut self, s: char) -> Option<Self> {
        self.any_vowel(s, &STROKES)
    }

    fn any_vowel(&mut self, v: char, joins: &[(char, char, char)]) -> Option<Self> {
        if let Some(tail) = self.tail {
            // The last consonant belongs to the vowel that follows it.
            let split = TAIL_PAIRS.iter().find(|p| p.2 == tail);
            let (rest, lead) = split.map_or((None, tail), |p| (Some(p.0), p.1));
            let done = Self {
                tail: rest,
                ..*self
            };
            *self = Self {
                lead: Some(lead),
                vowel: Some(v),
                tail: None,
            };
            return Some(done);
        }
        let joined = match self.vowel {
            None => Some(v),
            Some(before) => pair(joins, before, v),
        };
        if joined.is_some() {
            self.vowel = joined;
            return None;
        }
        self.restart(Self {
            vowel: Some(v),
            ..Self::default()
        })
    }

    fn restart(&mut self, next: Self) -> Option<Self> {
        let done = core::mem::replace(self, next);
        (!done.is_empty()).then_some(done)
    }
}

/// First consonant of a syllable, for jumping through names.
pub fn initial(ch: char) -> Option<char> {
    let index = (ch as u32).checked_sub(0xAC00).filter(|i| *i < 11172)?;
    LEADS.get((index / 588) as usize).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Strokes that make each vowel on a Cheonjiin keypad.
    fn strokes(vowel: char) -> &'static str {
        const TABLE: [&str; 21] = [
            "ㅣㆍ",
            "ㅣㆍㅣ",
            "ㅣㆍㆍ",
            "ㅣㆍㆍㅣ",
            "ㆍㅣ",
            "ㆍㅣㅣ",
            "ㆍㆍㅣ",
            "ㆍㆍㅣㅣ",
            "ㆍㅡ",
            "ㆍㅡㅣㆍ",
            "ㆍㅡㅣㆍㅣ",
            "ㆍㅡㅣ",
            "ㆍㆍㅡ",
            "ㅡㆍ",
            "ㅡㆍㆍㅣ",
            "ㅡㆍㆍㅣㅣ",
            "ㅡㆍㅣ",
            "ㅡㆍㆍ",
            "ㅡ",
            "ㅡㅣ",
            "ㅣ",
        ];
        TABLE[VOWELS.iter().position(|v| *v == vowel).unwrap()]
    }

    fn halves(table: &[(char, char, char)], c: char) -> alloc::vec::Vec<char> {
        table
            .iter()
            .find(|p| p.2 == c)
            .map_or(alloc::vec![c], |p| alloc::vec![p.0, p.1])
    }

    /// All 11,172 syllables can be written both ways, alone and before a vowel.
    #[test]
    fn every_modern_syllable_composes_both_ways() {
        for code in 0..11172u32 {
            let want = char::from_u32(0xAC00 + code).unwrap();
            let lead = LEADS[(code / 588) as usize];
            let vowel = VOWELS[(code / 28 % 21) as usize];
            let tail = (code % 28).checked_sub(1).map(|t| TAILS[t as usize]);
            assert_eq!(initial(want), Some(lead));

            let mut a = Syllable::default();
            let mut b = Syllable::default();
            assert_eq!(a.consonant(lead), None);
            assert_eq!(b.consonant(lead), None);
            for s in strokes(vowel).chars() {
                assert_eq!(a.stroke(s), None, "{want}");
            }
            for v in halves(&VOWEL_PAIRS, vowel) {
                assert_eq!(b.vowel(v), None, "{want}");
            }
            for t in tail.into_iter().flat_map(|t| halves(&TAIL_PAIRS, t)) {
                assert_eq!(a.consonant(t), None, "{want}");
                assert_eq!(b.consonant(t), None, "{want}");
            }
            assert_eq!(a.preview(), String::from(want));
            assert_eq!(a, b);
            assert_eq!(a.finished(), Some(want));

            // A following vowel takes the last consonant with it.
            if let Some(tail) = tail {
                let parts = halves(&TAIL_PAIRS, tail);
                let done = a.stroke('ㅣ').unwrap();
                let mut kept = done;
                assert_eq!(kept.tail, (parts.len() == 2).then(|| parts[0]));
                assert_eq!(a.lead, parts.last().copied());
                kept.tail = Some(tail);
                assert_eq!(kept, b);
            }
        }
    }

    #[test]
    fn loose_dots_show_but_are_not_kept() {
        let mut s = Syllable::default();
        s.consonant('ㄱ');
        s.stroke('ㆍ');
        assert_eq!(s.preview(), "ㄱㆍ");
        s.stroke('ㆍ');
        assert_eq!(s.preview(), "ㄱㆍㆍ");
        assert_eq!(s.finished(), Some('ㄱ'));
        let mut dot = Syllable::default();
        dot.stroke('ㆍ');
        assert_eq!(dot.finished(), None);
    }
}
