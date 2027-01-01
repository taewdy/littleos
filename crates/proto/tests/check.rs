use littleos_proto::*;

const OK: Result<(), Fault> = Ok(());
const BAD: Result<(), Fault> = Err(Fault::Invalid);

#[test]
fn names() {
    for good in ["Sam", "민지", "Dr. O'Neil", &"가".repeat(MAX_NAME_CHARS)] {
        assert_eq!(check::name(good), OK, "{good}");
    }
    for bad in [
        "",
        " ",
        "a\nb",
        "\0",
        "a\u{7f}",
        &"a".repeat(MAX_NAME_CHARS + 1),
    ] {
        assert_eq!(check::name(bad), BAD, "{bad:?}");
    }
}

/// Every string of up to three characters from a set that includes each class.
#[test]
fn numbers() {
    let set = ['0', '9', '*', '#', '+', '-', ' ', 'A', '٣'];
    let mut all = vec![String::new()];
    let mut start = 0;
    for _ in 0..3 {
        let end = all.len();
        for at in start..end {
            for c in set {
                all.push(format!("{}{c}", all[at]));
            }
        }
        start = end;
    }
    for candidate in all {
        let rest = candidate.strip_prefix('+').unwrap_or(&candidate);
        let good = !rest.is_empty() && rest.chars().all(|c| "0123456789*#".contains(c));
        assert_eq!(check::number(&candidate).is_ok(), good, "{candidate}");
    }
    assert_eq!(check::number(&"1".repeat(MAX_NUMBER_CHARS)), OK);
    assert_eq!(check::number(&"1".repeat(MAX_NUMBER_CHARS + 1)), BAD);
}

/// Networks also deliver messages from named senders and with no sender.
#[test]
fn senders() {
    for good in [
        "",
        "+61491570006",
        "LittleBank",
        "배달",
        &"x".repeat(MAX_NUMBER_CHARS),
    ] {
        assert_eq!(check::sender(good), OK, "{good}");
    }
    for bad in ["a\n", "\u{0}", &"x".repeat(MAX_NUMBER_CHARS + 1)] {
        assert_eq!(check::sender(bad), BAD);
    }
    // Every bidirectional embedding, override and isolate, which could disguise a sender.
    for point in (0x202A..=0x202E).chain(0x2066..=0x2069) {
        let c = char::from_u32(point).unwrap();
        assert_eq!(check::sender(&format!("Little{c}Bank")), BAD, "{point:x}");
    }
    assert_eq!(check::sender("בנק"), OK);
}

#[test]
fn texts() {
    for good in ["a", "line\nline", &"😀".repeat(MAX_TEXT_CHARS)] {
        assert_eq!(check::text(good), OK);
        assert_eq!(check::received_text(good), OK);
    }
    assert_eq!(check::text(""), BAD);
    assert_eq!(check::received_text(""), OK);
    let long = "a".repeat(MAX_TEXT_CHARS + 1);
    assert_eq!(check::text(&long), BAD);
    assert_eq!(check::received_text(&long), BAD);
}

#[test]
fn every_utc_offset() {
    for utc_offset_minutes in i16::MIN..=i16::MAX {
        let settings = Settings {
            language: Language::Korean,
            large_text: false,
            theme: Theme::Light,
            clock_24h: true,
            utc_offset_minutes,
        };
        let good = (-720..=840).contains(&utc_offset_minutes);
        assert_eq!(check::settings(&settings), if good { OK } else { BAD });
    }
}

#[test]
fn sharing_rules() {
    let make = |enabled, recipients: &[Id], interval_minutes| Sharing {
        enabled,
        recipients: recipients.to_vec(),
        interval_minutes,
        last_tried: None,
        last_sent: None,
    };
    for interval in 0..=u16::MAX {
        let good = (15..=1440).contains(&interval);
        assert_eq!(
            check::sharing(&make(true, &[1], interval)),
            if good { OK } else { BAD }
        );
    }
    assert_eq!(check::sharing(&make(false, &[], 15)), OK);
    assert_eq!(check::sharing(&make(true, &[], 15)), BAD);
    assert_eq!(check::sharing(&make(true, &[3, 1, 3], 15)), BAD);
    let ids: Vec<Id> = (1..=MAX_CONTACTS as Id + 1).collect();
    assert_eq!(check::sharing(&make(true, &ids[1..], 15)), OK);
    assert_eq!(check::sharing(&make(true, &ids, 15)), BAD);
}

#[test]
fn calls() {
    let make = |kind, number: &str, unseen| CallRecord {
        id: 0,
        number: number.into(),
        kind,
        time: 1,
        seconds: 0,
        unseen,
    };
    for kind in [
        CallKind::Outgoing,
        CallKind::Incoming,
        CallKind::Missed,
        CallKind::Rejected,
    ] {
        let missed = kind == CallKind::Missed;
        // After a restart the phone may not know whom it was calling.
        for number in ["", "0491570006", "*100#"] {
            assert_eq!(check::call(&make(kind, number, false)), OK);
            let unseen = make(kind, number, true);
            assert_eq!(check::call(&unseen), if missed { OK } else { BAD });
        }
        let named = make(kind, "LittleBank", false);
        let outgoing = kind == CallKind::Outgoing;
        assert_eq!(check::call(&named), if outgoing { BAD } else { OK });
        assert_eq!(check::call(&make(kind, "a\n", false)), BAD);
    }
}

#[test]
fn a_failed_try_has_a_time_only_if_somebody_knew_it() {
    const T: Time = 1_800_000_000;
    for (last_tried, last_sent, at) in [
        (None, None, None),
        (Some(UNKNOWN_TIME), None, None),
        (Some(1), Some(UNKNOWN_TIME), None),
        (Some(T), None, Some(T)),
        (Some(T), Some(UNKNOWN_TIME), Some(T)),
        (Some(T), Some(T), Some(T)),
        (Some(T + 1), Some(T), None),
        (Some(T + 2), Some(T), Some(T + 2)),
        (Some(Time::MAX), Some(Time::MAX), Some(Time::MAX)),
    ] {
        let sharing = Sharing {
            enabled: true,
            recipients: vec![1],
            interval_minutes: 60,
            last_tried,
            last_sent,
        };
        assert_eq!(sharing.tried_at(), at, "{last_tried:?} {last_sent:?}");
    }
}
