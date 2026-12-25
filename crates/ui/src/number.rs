//! Matching and showing phone numbers.
use alloc::format;
use alloc::string::String;

/// Whether two numbers reach the same person: equal, or one in international
/// form and the other in national form with its leading zero.
pub fn same(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let national = |full: &str, local: &str| {
        let (Some(full), Some(local)) = (full.strip_prefix('+'), local.strip_prefix('0')) else {
            return false;
        };
        local.len() >= 8
            && !local.starts_with('0')
            && full.strip_suffix(local).is_some_and(country_code)
    };
    national(a, b) || national(b, a)
}

/// Whether this is a complete country code, by the zone lengths of ITU E.164.
fn country_code(code: &str) -> bool {
    let Ok(value) = code.parse::<u16>() else {
        return false;
    };
    match code.len() {
        1 => matches!(value, 1 | 7),
        2 => matches!(value, 20 | 27 | 30..=34 | 36 | 39..=41 | 43..=49 | 51..=58
            | 60..=66 | 81 | 82 | 84 | 86 | 90..=95 | 98),
        3 => !matches!(value / 100, 1 | 7) && !country_code(&code[..2]),
        _ => false,
    }
}

/// Groups the mobile layouts we know. Anything else is shown as it is.
pub fn pretty(number: &str) -> String {
    if !number.bytes().all(|b| b.is_ascii_digit()) {
        return number.into();
    }
    match number.len() {
        11 if number.starts_with("010") => {
            format!("{}-{}-{}", &number[..3], &number[3..7], &number[7..])
        }
        11 if number.starts_with("07") => format!("{} {}", &number[..5], &number[5..]),
        10 if number.starts_with("04") => {
            format!("{} {} {}", &number[..4], &number[4..7], &number[7..])
        }
        _ => number.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_national_and_international_forms_only() {
        for (a, b, want) in [
            ("01055501234", "+821055501234", true),
            ("0491570156", "+61491570156", true),
            ("07700900123", "+447700900123", true),
            ("112", "112", true),
            ("112", "+82112", false),
            ("01055501234", "01055501235", false),
            ("01055501234", "+8211055501234", false),
            ("1055501234", "+821055501234", false),
            ("", "", true),
        ] {
            assert_eq!(same(a, b), want, "{a} {b}");
            assert_eq!(same(b, a), want, "{b} {a}");
        }
    }

    #[test]
    fn groups_known_layouts() {
        assert_eq!(pretty("01055501234"), "010-5550-1234");
        assert_eq!(pretty("0491570156"), "0491 570 156");
        assert_eq!(pretty("07700900123"), "07700 900123");
        for same in ["112", "+821055501234", "*#06#", "", "LittleBank"] {
            assert_eq!(pretty(same), same);
        }
    }
}
