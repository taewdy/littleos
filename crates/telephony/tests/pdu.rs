//! MSG-001: SMS PDUs, checked against published examples as well as round trips.
//!
//! Vectors marked PM are from the tests of python-messaging,
//! github.com/pmarti/python-messaging at 8c62c14e519d30de8534de2a4a51fa8d3998c81a.
//! Only the encoded strings and their meanings are used.
use littleos_telephony::gsm7;
use littleos_telephony::pdu::{Concat, Content, Deliver, Incoming, Outcome, decode, submit};

fn length(hex: &str) -> usize {
    let smsc = usize::from_str_radix(&hex[..2], 16).unwrap();
    hex.len() / 2 - 1 - smsc
}

fn deliver(hex: &str) -> Deliver {
    match decode(hex, length(hex)) {
        Some(Incoming::Deliver(d)) => d,
        other => panic!("{other:?}"),
    }
}

fn text(content: &Content) -> String {
    match content {
        Content::Gsm(s) => gsm7::decode(s),
        Content::Ucs2(u) => String::from_utf16(u).unwrap(),
        Content::Unsupported => panic!(),
    }
}

/// Published SUBMITs use other first octets and validity periods than ours.
fn ours(published: &str) -> String {
    let header = u8::from_str_radix(&published[2..4], 16).unwrap() & 0x40 != 0;
    let digits = usize::from_str_radix(&published[6..8], 16).unwrap();
    let address_end = 10 + digits.div_ceil(2) * 2;
    let validity = address_end + 4;
    let has_validity = u8::from_str_radix(&published[2..4], 16).unwrap() & 0x10 != 0;
    let rest = &published[validity + if has_validity { 2 } else { 0 }..];
    let first = if header { "71" } else { "31" };
    format!("00{first}{}A7{rest}", &published[4..validity])
}

#[test]
fn submit_matches_published_examples() {
    // PM
    for (number, text, pdu) in [
        (
            "+34654123456",
            "hey yo",
            "0021000B914356143254F6000006E8721E947F03",
        ),
        (
            "+34654123456",
            "Hölä",
            "0011000B914356143254F60000AA04483E7B0F",
        ),
        (
            "+34654123456",
            "BÄRÇA äñ@",
            "0001000B914356143254F6000009C2AD341104EDFB00",
        ),
        (
            "655345678",
            "Русский",
            "001100098156355476F80008AA0E0420044304410441043A04380439",
        ),
    ] {
        let parts = submit(number, text, 0).unwrap();
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].hex, ours(pdu), "{text}");
        assert_eq!(parts[0].length, length(&parts[0].hex));
    }
}

#[test]
fn long_submit_matches_published_example() {
    // PM, "If" by Rudyard Kipling
    let text = "Or walk with Kings - nor lose the common touch, if neither foes nor loving friends can hurt you, If all men count with you, but none too much; If you can fill the unforgiving minute With sixty seconds' worth of distance run, Yours is the Earth and everything thats in it, And - which is more - you will be a Man, my son";
    let expected = [
        "005100098156355476F80000AAA00500038803019E72D03DCC5E83EE693A1AB44CBBCF73500BE47ECB41ECF7BC0CA2A3CBA0F1BBDD7EBB41F4777D8C6681D26690BB9CA6A3CB7290F95D9E83DC6F3988FDB6A7DD6790599E2EBBC973D038EC06A1EB723A28FFAEB340493328CC6683DA653768FCAEBBE9A07B9A8E06E5DF7516485CA783DC6F7719447FBF41EDFA18BD0325CDA0FCBB0E1A87DD",
        "005100098156355476F80000AAA005000388030240E6349B0DA2A3CBA0BADBFC969FD3F6B4FB0C6AA7DD757A19744DD3D1A0791A4FCF83E6E5F1DB4D9E9F40F7B79C8E06BDCD20727A4E0FBBC76590BCEE6681B2EFBA7C0E4ACF41747419540CCBE96850D84D0695ED65799E8E4EBBCF203A3A4C9F83D26E509ACE0205DD64500B7447A7C768507A0E6ABFE565500B947FD741F7349B0D129741",
        "005100098156355476F80000AA14050003880303C2A066D8CD02B5F3A0F9DB0D",
    ];
    let parts = submit("655345678", text, 136).unwrap();
    assert_eq!(parts.len(), 3);
    for (part, pdu) in parts.iter().zip(expected) {
        assert_eq!(part.hex, ours(pdu));
    }
}

#[test]
fn deliver_matches_published_examples() {
    // PM
    let d = deliver(
        "07919471060040340409D0C6A733390400009060920173018093CC74595C96838C4F6772085AD6DDE4320B444E9741D4B03C6D7EC3E9E9B71B9474D3CB727799DEA286CFE5B9991DA6CBC3F432E85E9793CBA0F09A9EB6A7CB72BA0B9474D3CB727799DE72D6E9FABAFB0CBAA7E56490BA4CD7D34170F91BE4ACD3F575F7794E0F9F4161F1B92C2F8FD1EE32DD054AA2E520E3D3991C82A8E5701B",
    );
    assert_eq!(d.sender, "FONIC");
    assert_eq!(
        text(&d.content),
        "Lieber FONIC Kunde, die Tarifoption Internet-Tagesflatrate wurde aktiviert. Internet-Nutzung wird jetzt pro Nutzungstag abgerechnet. Ihr FONIC Team"
    );
    assert_eq!(d.concat, None);
    let d = deliver(
        "07919333852804000412D0F7FBDD454FB75D693A0000903002801153402BCD301E9F0605D9E971191483C140412A35690D52832063D2F9040599A058EE05A3BD6430580E",
    );
    assert_eq!(d.sender, "www.tim.it");
    assert_eq!(
        text(&d.content),
        "Maxxi Alice 100 ATTIVATA FINO AL 19/04/2009"
    );
    // PM, 11 September 2010 15:10:11 at UTC-3
    let d = deliver(
        "0791553001000001040491578800000190115101112979CF340B342F9FEBE536E83D0791C3E4F71C440E83E6F53068FE66A7C7697A781C7EBB4050F99BFE1EBFD96F1D48068BC16030182E66ABD560B41988FC06D1D3F03768FA66A7C7697A781C7E83CCEF34282C2ECBE96F50B90D8AC55EB0DC4B068BC140B1994E16D3D1622E",
    );
    assert_eq!(d.time, Some(1_284_228_611));
    assert_eq!(d.sender, "+7588");
}

#[test]
fn concatenated_deliver_matches_published_example() {
    // PM
    let first = deliver(
        "07919471227210244405852122F039F101506271217180A005000319020198E9B2B82C0759DFE4B0F9ED2EB7967537B9CC02B5D37450122D2FCB41EE303DFD7687D96537881A96A7CD6F383DFD7683F46134BBEC064DD36550DA0D22A7CBF3721BE42CD3F5A0198B56036DCA20B8FC0D6A0A4170767D0EAAE540433A082E7F83A6E5F93CFD76BB40D7B2DB0D9AA6CB2072BA3C2F83926EF31BE44E8FD17450BB8C9683CA",
    );
    let second = deliver(
        "07919471227210244405852122F039F1015062712181804F050003190202E4E8309B5E7683DAFC319A5E76B340F73D9A5D7683A6E93268FD9ED3CB6EF67B0E5AD172B19B2C2693C9602E90355D6683A6F0B007946E8382F5393BEC26BB00",
    );
    let of = |part| {
        Some(Concat {
            reference: 25,
            total: 2,
            part,
        })
    };
    assert_eq!((first.concat, second.concat), (of(1), of(2)));
    assert_eq!(first.sender, "12220");
    assert_eq!(
        text(&first.content) + &text(&second.content),
        "Lieber Vodafone-Kunde, mit Ihrer nationalen Tarifoption zahlen Sie in diesem Netz 3,45 € pro MB plus 59 Ct pro Session. Wenn Sie diese Info nicht mehr erhalten möchten, wählen Sie kostenlos +4917212220. Viel Spaß im Ausland."
    );
}

#[test]
fn reports_match_published_examples() {
    // PM
    for (hex, reference) in [
        (
            "0791538375000075061805810531F1019082416500400190824165004000",
            24,
        ),
        ("00060505810531F1010150610000400101506100004000", 5),
    ] {
        let Some(Incoming::Report(r)) = decode(hex, length(hex)) else {
            panic!("{hex}")
        };
        assert_eq!((r.reference, r.recipient.as_str()), (reference, "50131"));
        assert_eq!(r.outcome, Outcome::Delivered);
    }
}

#[test]
fn every_report_status() {
    // TS 23.040 clause 9.2.3.15
    for status in 0..=255u8 {
        let hex = format!("00060505810531F10101506100004001015061000040{status:02X}");
        let Some(Incoming::Report(r)) = decode(&hex, length(&hex)) else {
            panic!()
        };
        let expected = match status {
            0x00 => Outcome::Delivered,
            0x40..=0x7F => Outcome::Failed,
            _ => Outcome::Pending,
        };
        assert_eq!(r.outcome, expected, "{status:#x}");
    }
}

/// Turns our SUBMIT into the DELIVER the other phone would get.
fn as_deliver(hex: &str) -> String {
    let first = u8::from_str_radix(&hex[2..4], 16).unwrap() & 0x40 | 0x04;
    let digits = usize::from_str_radix(&hex[6..8], 16).unwrap();
    let end = 10 + digits.div_ceil(2) * 2;
    let (address, dcs, data) = (&hex[6..end], &hex[end..end + 4], &hex[end + 6..]);
    format!("00{first:02X}{address}{dcs}62215241500044{data}")
}

fn round_trip(sent: &str) -> usize {
    let parts = submit("+61491570156", sent, 7).unwrap();
    let mut septets = Vec::new();
    let mut units = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        assert_eq!(part.length, length(&part.hex));
        assert!(part.length <= 164 + 12, "{}", part.length);
        let d = deliver(&as_deliver(&part.hex));
        assert_eq!(d.sender, "+61491570156");
        let concat = Concat {
            reference: 7,
            total: parts.len() as u8,
            part: i as u8 + 1,
        };
        assert_eq!(d.concat, (parts.len() > 1).then_some(concat));
        // Each part must be readable alone: no split escape or surrogate pair.
        match d.content {
            Content::Gsm(s) => {
                assert_ne!(s.last(), Some(&0x1B));
                septets.extend(s);
            }
            Content::Ucs2(u) => {
                assert!(String::from_utf16(&u).is_ok());
                units.extend(u);
            }
            Content::Unsupported => panic!(),
        }
    }
    let got = if units.is_empty() {
        gsm7::decode(&septets)
    } else {
        String::from_utf16(&units).unwrap()
    };
    assert_eq!(got, sent);
    parts.len()
}

#[test]
fn part_boundaries() {
    // TS 23.040 clause 9.2.3.24.1: 160 or 153 septets, 70 or 67 UCS-2 units.
    for (unit, count, parts) in [
        ("x", 160, 1),
        ("x", 161, 2),
        ("x", 306, 2),
        ("x", 307, 3),
        ("x", 600, 4),
        ("€", 80, 1),
        ("€", 81, 2),
        ("€", 152, 2),
        ("€", 153, 3),
        ("한", 70, 1),
        ("한", 71, 2),
        ("한", 134, 2),
        ("한", 135, 3),
        ("한", 600, 9),
        ("😀", 35, 1),
        ("😀", 36, 2),
        ("😀", 66, 2),
        ("😀", 67, 3),
        ("😀", 600, 19),
    ] {
        assert_eq!(round_trip(&unit.repeat(count)), parts, "{unit} x {count}");
    }
}

#[test]
fn a_wide_character_at_every_position() {
    for at in 0..320 {
        round_trip(&format!("{}€{}", "a".repeat(at), "b".repeat(20)));
    }
    for at in 0..140 {
        round_trip(&format!("{}😀{}", "가".repeat(at), "나".repeat(20)));
    }
}

#[test]
fn every_length() {
    for n in 1..=600 {
        round_trip(&"abc[".chars().cycle().take(n).collect::<String>());
        round_trip(&"안녕 a😀".chars().cycle().take(n).collect::<String>());
    }
}

#[test]
fn every_address_length_and_symbol() {
    for n in 1..=20usize {
        let digits: String = "0123456789*#".chars().cycle().take(n).collect();
        let sent = submit(&digits, "x", 0).unwrap();
        assert_eq!(deliver(&as_deliver(&sent[0].hex)).sender, digits);
        if n < 20 {
            let number = format!("+{digits}");
            let sent = submit(&number, "x", 0).unwrap();
            assert_eq!(deliver(&as_deliver(&sent[0].hex)).sender, number);
        }
    }
    for bad in [
        "",
        "+",
        "12a",
        "1+2",
        "12\r",
        "LittleBank",
        "012345678901234567890",
    ] {
        assert!(submit(bad, "x", 0).is_err(), "{bad}");
    }
    assert!(submit("123", "", 0).is_err());
    assert!(submit("123", &"x".repeat(601), 0).is_err());
}

#[test]
fn timestamps() {
    let at = |scts: &str| deliver(&format!("0004038121F30000{scts}0161")).time;
    let cases = [
        // YYMMDDhhmmss with swapped digits, then the zone in quarter hours.
        ("62215241500044", Some(1_798_167_900)),
        ("62215241500000", Some(1_798_167_900 + 11 * 3600)),
        ("62215241500029", Some(1_798_167_900 + 11 * 3600 + 12 * 900)),
        ("00209200000000", Some(951_782_400)),
        ("62211000000000", Some(1_796_083_200)),
    ];
    for (scts, expected) in cases {
        assert_eq!(at(scts), expected, "{scts}");
    }
    for bad in [
        "62315241500044",
        "62005241500044",
        "62210041500044",
        "62219999500044",
        "62215242500044",
        "62215241060044",
        "622152415000F4",
        "FFFFFFFFFFFFFF",
        "62209241500000",
    ] {
        assert_eq!(at(bad), None, "{bad}");
    }
}

#[test]
fn every_data_coding_scheme() {
    // TS 23.038 clause 4.
    for dcs in 0..=255u8 {
        let d = deliver(&format!("0004038121F300{dcs:02X}6221524150004402AC00"));
        let kind = match dcs {
            0x00..=0x7F if dcs & 0x20 != 0 => Content::Unsupported,
            0x00..=0x7F => match dcs >> 2 & 3 {
                1 => Content::Unsupported,
                2 => Content::Ucs2(vec![0xAC00]),
                _ => Content::Gsm(vec![0x2C, 0x01]),
            },
            0xE0..=0xEF => Content::Ucs2(vec![0xAC00]),
            0xF0..=0xFF if dcs & 4 != 0 => Content::Unsupported,
            _ => Content::Gsm(vec![0x2C, 0x01]),
        };
        assert_eq!(d.content, kind, "{dcs:#x}");
    }
}

fn with_header(header: &str, dcs: &str, udl: u8, body: &str) -> Option<Incoming> {
    let hex = format!("0044038121F300{dcs}62215241500044{udl:02X}{header}{body}");
    decode(&hex, length(&hex))
}

#[test]
fn headers() {
    let concat = |header: &str| {
        let udl = (header.len() / 2 + 2) as u8;
        match with_header(header, "08", udl, "AC00") {
            Some(Incoming::Deliver(d)) => (d.concat, d.content),
            other => panic!("{other:?}"),
        }
    };
    let text = Content::Ucs2(vec![0xAC00]);
    let some = |reference, total, part| {
        Some(Concat {
            reference,
            total,
            part,
        })
    };
    assert_eq!(concat("050003AA0301"), (some(0xAA, 3, 1), text.clone()));
    assert_eq!(concat("060804ABCD0302"), (some(0xABCD, 3, 2), text.clone()));
    assert_eq!(
        concat("0824010100031902 02".replace(' ', "").as_str()),
        (some(0x19, 2, 2), text.clone())
    );
    // Clause 9.2.3.24.1: zero or excessive values mean the element is ignored.
    for ignored in [
        "050003AA0001",
        "050003AA0300",
        "050003AA0304",
        "0300010A",
        "00",
    ] {
        assert_eq!(concat(ignored), (None, text.clone()), "{ignored}");
    }
    // An element or header running past its end leaves nothing readable.
    for broken in ["050009AA0301", "7F0003AA0301"] {
        assert_eq!(concat(broken), (None, Content::Unsupported), "{broken}");
    }
}

#[test]
fn damaged_pdus_are_refused_without_panicking() {
    let good = "07919471060040340409D0C6A733390400009060920173018006CC74595C9603";
    assert!(decode(good, length(good)).is_some());
    for cut in 0..good.len() {
        assert_eq!(decode(&good[..cut], length(good)), None, "{cut}");
        // Even with a matching length, a short PDU has no readable content.
        if cut % 2 == 0 && cut >= 16 {
            decode(&good[..cut], cut / 2 - 8);
        }
    }
    for wrong in [0, 1, length(good) - 1, length(good) + 1, usize::MAX] {
        assert_eq!(decode(good, wrong), None);
    }
    assert_eq!(decode("zz", 0), None);
    assert_eq!(decode("한", 0), None);
    assert!(decode(&good.to_lowercase(), length(good)).is_some());

    let mut seed = 0x1234_5678_9ABC_DEF1u64;
    let mut random = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for _ in 0..200_000 {
        let mut bytes: Vec<u8> = (0..good.len() / 2)
            .map(|i| u8::from_str_radix(&good[i * 2..i * 2 + 2], 16).unwrap())
            .collect();
        for _ in 0..random() % 6 {
            let at = random() as usize % bytes.len();
            bytes[at] = random() as u8;
        }
        bytes.truncate(random() as usize % 40 + 1);
        let hex: String = bytes.iter().map(|b| format!("{b:02X}")).collect();
        decode(&hex, bytes.len().wrapping_sub(1 + bytes[0] as usize));
    }
}

#[test]
fn oversized_and_strange_senders_stay_within_the_store_limit() {
    // 20 international digits would need 21 characters with the plus.
    let d = deliver(
        "0004149121436587092143658709000062215241500044 0161"
            .replace(' ', "")
            .as_str(),
    );
    assert_eq!(d.sender.chars().count(), 20);
    assert!(d.sender.starts_with("+1234567890"));
    let none = deliver("00040081000062215241500044 0161".replace(' ', "").as_str());
    assert_eq!(none.sender, "");
}
