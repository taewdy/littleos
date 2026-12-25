use littleos_proto::number::*;

const AU: Option<u16> = Some(61);

#[test]
fn national_numbers_belong_to_the_home_country() {
    for (a, b, home) in [
        ("0491570006", "+61491570006", 61),
        ("01055501234", "+821055501234", 82),
        ("07700900123", "+447700900123", 44),
        ("2025550123", "+12025550123", 1),
        ("12025550123", "+12025550123", 1),
        ("0655501234", "+390655501234", 39),
        ("3335550123", "+393335550123", 39),
    ] {
        assert!(same(a, b, Some(home)) && same(b, a, Some(home)), "{a} {b}");
        assert!(!same(a, b, None) && !same(b, a, None), "{a} {b} away");
        for other in (0..1000).filter(|c| *c != home) {
            assert!(!same(a, b, Some(other)), "{a} {b} at home in {other}");
        }
    }
}

#[test]
fn doubtful_numbers_differ() {
    for (a, b) in [
        ("0491570006", "+39491570006"),
        ("491570006", "+61491570006"),
        ("61491570006", "+61491570006"),
        ("0061491570006", "+61491570006"),
        ("01234567", "+611234567"),
        ("112", "+61112"),
        ("0491570006", "0491570110"),
        ("0491570006#", "+61491570006"),
        ("LittleBank", "littlebank"),
        ("", "0491570006"),
        ("", "+"),
        ("+0491570006", "+61491570006"),
        ("٠491570006", "+61491570006"),
    ] {
        assert!(!same(a, b, AU) && !same(b, a, AU), "{a} {b}");
    }
}

/// Codes of one, two and three digits never overlap.
#[test]
fn every_code_reads_back() {
    let mut count = 0;
    for code in 0..=u16::MAX {
        let number = format!("+{code}55501234");
        let read = country(&number).map(|(c, _)| c);
        assert_eq!(read == Some(code), is_country_code(code), "{code}");
        count += is_country_code(code) as u32;
    }
    assert!(count > 200);
}

#[test]
fn same_is_an_equivalence_and_never_panics() {
    let numbers = [
        "",
        "+",
        "0",
        "00",
        "+6",
        "+61",
        "+61491570006",
        "0491570006",
        "491570006",
        "1",
        "+1",
        "12025550123",
        "2025550123",
        "+12025550123",
        "é",
        "+é1",
        "LittleBank",
        "*100#",
        "0é",
    ];
    for home in [None, Some(0), Some(1), Some(39), AU, Some(u16::MAX)] {
        for a in numbers {
            assert!(same(a, a, home));
            for b in numbers {
                assert_eq!(same(a, b, home), same(b, a, home));
                for c in numbers {
                    assert!(!(same(a, b, home) && same(b, c, home)) || same(a, c, home));
                }
            }
        }
    }
}
