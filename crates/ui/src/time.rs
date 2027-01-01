//! Calendar arithmetic and how times are written.
use alloc::format;
use alloc::string::String;

use littleos_proto::{Language, Settings, Time, is_known};

use crate::strings::S;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Moment {
    /// Days since 1970-01-01.
    pub day: i64,
    pub year: i64,
    pub month: u8,
    pub date: u8,
    /// 0 is Sunday.
    pub weekday: u8,
    pub hour: u8,
    pub minute: u8,
}

/// Local time for a Unix time. Proleptic Gregorian calendar.
pub fn local(time: Time, offset_minutes: i16) -> Moment {
    // Far beyond any real clock, but arithmetic must not overflow.
    let seconds = time.min(1 << 40) as i64 + i64::from(offset_minutes) * 60;
    let day = seconds.div_euclid(86_400);
    let minutes = seconds.rem_euclid(86_400) / 60;
    // Howard Hinnant's civil_from_days, counting years from 1 March.
    let shifted = day + 719_468;
    let era = shifted.div_euclid(146_097);
    let doe = shifted.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    Moment {
        day,
        year: yoe + era * 400 + i64::from(month <= 2),
        month: month as u8,
        date: (doy - (153 * mp + 2) / 5 + 1) as u8,
        weekday: (day + 4).rem_euclid(7) as u8,
        hour: (minutes / 60) as u8,
        minute: (minutes % 60) as u8,
    }
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const DAYS: [(&str, &str); 7] = [
    ("Sunday", "일요일"),
    ("Monday", "월요일"),
    ("Tuesday", "화요일"),
    ("Wednesday", "수요일"),
    ("Thursday", "목요일"),
    ("Friday", "금요일"),
    ("Saturday", "토요일"),
];

/// Digits of the clock and, for a 12-hour clock, which half of the day.
pub fn clock(m: Moment, s: &Settings) -> (String, Option<&'static str>) {
    if s.clock_24h {
        return (format!("{:02}:{:02}", m.hour, m.minute), None);
    }
    let half = match (s.language, m.hour < 12) {
        (Language::English, true) => "am",
        (Language::English, false) => "pm",
        (Language::Korean, true) => "오전",
        (Language::Korean, false) => "오후",
    };
    (
        format!("{}:{:02}", (m.hour + 11) % 12 + 1, m.minute),
        Some(half),
    )
}

pub fn clock_line(m: Moment, s: &Settings) -> String {
    match (clock(m, s), s.language) {
        ((digits, None), _) => digits,
        ((digits, Some(half)), Language::English) => format!("{digits} {half}"),
        ((digits, Some(half)), Language::Korean) => format!("{half} {digits}"),
    }
}

pub fn date(m: Moment, language: Language) -> String {
    let day = DAYS[usize::from(m.weekday) % 7];
    match language {
        Language::English => format!(
            "{}, {} {}",
            day.0,
            m.date,
            MONTHS[usize::from(m.month - 1) % 12]
        ),
        Language::Korean => format!("{}월 {}일 {}", m.month, m.date, day.1),
    }
}

/// The time of day of something that happened, or that nobody knows it.
pub fn of_day(time: Time, s: &Settings) -> String {
    if is_known(time) {
        clock_line(local(time, s.utc_offset_minutes), s)
    } else {
        S::TimeUnknown.get(s.language).into()
    }
}

/// For lists: the time today, then the day. While the time now is not known, a
/// known time is given with its year.
pub fn brief(time: Time, now: Time, s: &Settings) -> String {
    if !is_known(time) {
        return of_day(time, s);
    }
    let (then, now) = (
        local(time, s.utc_offset_minutes),
        local(now, s.utc_offset_minutes),
    );
    let month = &MONTHS[usize::from(then.month - 1) % 12][..3];
    match (now.day - then.day, s.language) {
        (0, _) => clock_line(then, s),
        (1, Language::English) => "Yesterday".into(),
        (1, Language::Korean) => "어제".into(),
        (_, Language::English) if then.year == now.year => format!("{} {month}", then.date),
        (_, Language::English) => format!("{} {month} {}", then.date, then.year),
        (_, Language::Korean) if then.year == now.year => {
            format!("{}월 {}일", then.month, then.date)
        }
        (_, Language::Korean) => format!("{}. {}. {}.", then.year, then.month, then.date),
    }
}

/// `1:05` or `1:02:03`.
pub fn length(seconds: u64) -> String {
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

pub fn offset(minutes: i16) -> String {
    let sign = if minutes < 0 { '-' } else { '+' };
    let size = minutes.unsigned_abs();
    format!("UTC{sign}{}:{:02}", size / 60, size % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Settings = Settings {
        language: Language::English,
        large_text: true,
        theme: littleos_proto::Theme::Light,
        clock_24h: true,
        utc_offset_minutes: 0,
    };

    #[test]
    fn known_dates() {
        let m = local(0, 0);
        assert_eq!((m.year, m.month, m.date, m.weekday), (1970, 1, 1, 4));
        let m = local(951_782_400, 0);
        assert_eq!((m.year, m.month, m.date, m.weekday), (2000, 2, 29, 2));
        let m = local(1_798_156_740, 540);
        assert_eq!(
            (m.year, m.month, m.date, m.hour, m.minute),
            (2026, 12, 25, 8, 59)
        );
        assert_eq!(date(m, Language::English), "Friday, 25 December");
        assert_eq!(date(m, Language::Korean), "12월 25일 금요일");
        let m = local(0, -720);
        assert_eq!((m.year, m.month, m.date, m.hour), (1969, 12, 31, 12));
        local(u64::MAX, 840);
    }

    /// Two centuries of consecutive days step correctly through the calendar.
    #[test]
    fn days_follow_each_other() {
        let mut before = local(0, 0);
        for day in 1..73_000u64 {
            let m = local(day * 86_400, 0);
            assert_eq!(m.weekday, (before.weekday + 1) % 7);
            let next = (m.year, m.month, m.date) == (before.year, before.month, before.date + 1);
            let month = (m.year, m.month, m.date) == (before.year, before.month + 1, 1);
            let year = (m.year, m.month, m.date) == (before.year + 1, 1, 1) && before.month == 12;
            assert!(next || (before.date >= 28 && (month || year)), "{m:?}");
            assert!(m.date <= 31);
            before = m;
        }
    }

    #[test]
    fn twelve_hour_clock_has_no_zero_hour() {
        let s = Settings {
            clock_24h: false,
            ..S
        };
        for (hour, want) in [
            (0, "12:00 am"),
            (1, "1:00 am"),
            (12, "12:00 pm"),
            (23, "11:00 pm"),
        ] {
            assert_eq!(clock_line(local(hour * 3600, 0), &s), want);
        }
        let k = Settings {
            language: Language::Korean,
            ..s
        };
        assert_eq!(clock_line(local(13 * 3600, 0), &k), "오후 1:00");
    }

    #[test]
    fn brief_and_length() {
        let now = 1_798_156_740;
        assert_eq!(brief(now - 60, now, &S), "23:58");
        assert_eq!(brief(now - 86_400, now, &S), "Yesterday");
        assert_eq!(brief(now - 10 * 86_400, now, &S), "14 Dec");
        assert_eq!(brief(now - 400 * 86_400, now, &S), "19 Nov 2025");
        assert_eq!(length(65), "1:05");
        assert_eq!(length(3723), "1:02:03");
        assert_eq!(offset(-570), "UTC-9:30");
    }
}
