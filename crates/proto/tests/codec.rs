use littleos_abi::MAX_MESSAGE;
use littleos_proto::*;
use std::fmt::Debug;

/// Widest text the limits allow: every character takes four bytes.
fn wide(chars: usize) -> String {
    "\u{1F600}".repeat(chars)
}
fn contact(name: &str) -> Contact {
    Contact {
        id: 7,
        name: name.into(),
        number: "+61491570006".into(),
    }
}
fn message(text: String, state: MessageState) -> Message {
    Message {
        id: u32::MAX,
        number: "+61491570006".into(),
        text,
        time: u64::MAX,
        state,
    }
}
fn widest_message() -> Message {
    Message {
        number: wide(MAX_NUMBER_CHARS),
        ..message(wide(MAX_TEXT_CHARS), MessageState::Sent)
    }
}
fn thread() -> Thread {
    Thread {
        number: wide(MAX_NUMBER_CHARS),
        last: widest_message(),
        unread: u32::MAX,
    }
}
fn call(kind: CallKind) -> CallRecord {
    CallRecord {
        id: 1,
        number: String::new(),
        kind,
        time: 9,
        seconds: 61,
        unseen: kind == CallKind::Missed,
    }
}
fn sharing(recipients: usize) -> Sharing {
    Sharing {
        enabled: true,
        recipients: (0..recipients as u32).collect(),
        interval_minutes: 15,
        last_tried: Some(u64::MAX),
        last_sent: Some(u64::MAX - 1),
    }
}
const STATES: [MessageState; 6] = [
    MessageState::ReceivedUnread,
    MessageState::ReceivedRead,
    MessageState::Sending,
    MessageState::Sent,
    MessageState::Delivered,
    MessageState::Failed,
];
const KINDS: [CallKind; 4] = [
    CallKind::Outgoing,
    CallKind::Incoming,
    CallKind::Missed,
    CallKind::Rejected,
];
const FAULTS: [Fault; 9] = [
    Fault::Malformed,
    Fault::Denied,
    Fault::NotFound,
    Fault::Invalid,
    Fault::Full,
    Fault::Storage,
    Fault::NoNetwork,
    Fault::WrongState,
    Fault::Unavailable,
];
fn settings() -> Vec<Settings> {
    let mut all = vec![];
    for language in [Language::English, Language::Korean] {
        for theme in [Theme::Light, Theme::Dark, Theme::Terminal] {
            for bits in 0..4 {
                for utc_offset_minutes in [-720, -1, 0, 840] {
                    all.push(Settings {
                        language,
                        large_text: bits & 1 != 0,
                        theme,
                        clock_24h: bits & 2 != 0,
                        utc_offset_minutes,
                    });
                }
            }
        }
    }
    all
}

/// Programs built when this byte was a dark flag agree on 0 and 1.
#[test]
fn theme_replaces_the_dark_flag() {
    for (byte, theme) in [(0, Theme::Light), (1, Theme::Dark), (2, Theme::Terminal)] {
        let settings = Settings {
            theme,
            ..settings()[0]
        };
        assert_eq!(
            settings.encode().unwrap(),
            [VERSION, 11, 0, 0, byte, 0, 48, 253]
        );
    }
    for byte in 3..=255 {
        let bytes = [VERSION, 11, 0, 0, byte, 0, 48, 253];
        assert_eq!(Settings::decode(&bytes), Err(Fault::Malformed));
    }
}

fn data_requests() -> Vec<DataRequest> {
    use DataRequest::*;
    let number = || "*100#".to_string();
    let mut all = vec![
        ListContacts { offset: u32::MAX },
        GetContact { id: 1 },
        SaveContact {
            contact: contact(&wide(MAX_NAME_CHARS)),
        },
        DeleteContact { id: 2 },
        ListThreads { offset: 3 },
        ListMessages {
            number: number(),
            offset: 4,
        },
        SaveMessage {
            message: widest_message(),
        },
        ListSending,
        MarkRead { number: number() },
        DeleteThread { number: number() },
        ListCalls { offset: 5 },
        MarkCallsSeen,
        Counts,
        GetSettings,
        GetSharing,
        GetHealth,
        AcknowledgeRecovery,
        SetHomeCountry { code: 999 },
        SetSharing {
            sharing: sharing(MAX_CONTACTS),
        },
        SetSharing {
            sharing: Sharing {
                last_tried: Some(1),
                last_sent: None,
                ..sharing(0)
            },
        },
    ];
    all.extend(STATES.map(|state| SetMessageState { id: 6, state }));
    all.extend(KINDS.map(|kind| SaveCall { call: call(kind) }));
    all.extend(
        settings()
            .into_iter()
            .map(|settings| SetSettings { settings }),
    );
    all
}
fn data_replies() -> Vec<DataReply> {
    use DataReply::*;
    let mut all = vec![
        Done,
        Id(8),
        Contact(contact("민지")),
        Contacts {
            total: 500,
            items: vec![contact(&wide(MAX_NAME_CHARS)); MAX_PAGE],
        },
        Contacts {
            total: 0,
            items: vec![],
        },
        Threads {
            total: 9,
            items: page(vec![thread(); MAX_PAGE]),
        },
        Messages {
            total: 9,
            items: page(vec![widest_message(); MAX_PAGE]),
        },
        Calls {
            total: 9,
            items: KINDS.map(call).to_vec(),
        },
        Health {
            recovered: true,
            messages_full: false,
            home_country: None,
        },
        Health {
            recovered: false,
            messages_full: true,
            home_country: Some(61),
        },
        Counts {
            unread: 1,
            missed: 2,
        },
        Sharing(sharing(MAX_CONTACTS)),
    ];
    all.extend(settings().into_iter().map(Settings));
    all.extend(FAULTS.map(Fault));
    all
}
fn phone_requests() -> Vec<PhoneRequest> {
    use PhoneRequest::*;
    vec![
        Status,
        Dial {
            number: "000".into(),
        },
        Answer,
        HangUp,
        DismissEnded,
        Tone { digit: b'#' },
        SendSms {
            number: "1".repeat(MAX_NUMBER_CHARS),
            text: wide(MAX_TEXT_CHARS),
        },
        RetrySms { id: 1 },
        Position,
        CancelQueued,
        SendOutcome { id: 9 },
    ]
}
fn phone_replies() -> Vec<PhoneReply> {
    let number = || "0491570006".to_string();
    let mut calls = vec![
        CallState::Idle,
        CallState::Dialing { number: number() },
        CallState::Ringing { number: number() },
        CallState::Ending { number: number() },
        CallState::Incoming {
            number: String::new(),
        },
        CallState::Active {
            number: number(),
            since: u64::MAX,
        },
    ];
    for reason in [
        EndReason::Local,
        EndReason::Remote,
        EndReason::Busy,
        EndReason::NoAnswer,
        EndReason::NetworkLost,
        EndReason::Rejected,
        EndReason::Failed,
    ] {
        calls.push(CallState::Ended {
            number: number(),
            reason,
            seconds: 3,
        });
    }
    let mut all = vec![
        PhoneReply::Done,
        PhoneReply::Queued(4),
        PhoneReply::Outcome {
            state: MessageState::Failed,
        },
        PhoneReply::Cancelled {
            in_flight: u32::MAX,
        },
        PhoneReply::Position(Fix {
            latitude_e6: i32::MIN,
            longitude_e6: i32::MAX,
            accuracy_m: 5,
            time: 6,
        }),
    ];
    for registration in [
        Registration::NoModem,
        Registration::NoSim,
        Registration::Searching,
        Registration::Denied,
        Registration::Home,
        Registration::Roaming,
    ] {
        for call in &calls {
            let network = Network {
                registration,
                bars: 4,
            };
            all.push(PhoneReply::Status {
                call: call.clone(),
                network,
            });
        }
    }
    all.extend(FAULTS.map(PhoneReply::Fault));
    all
}
fn location_requests() -> Vec<LocationRequest> {
    use LocationRequest::*;
    vec![
        Status,
        Configure {
            enabled: true,
            recipients: (0..MAX_CONTACTS as u32).collect(),
            interval_minutes: 1440,
        },
        Revoke,
        ShareNow,
    ]
}
fn location_replies() -> Vec<LocationReply> {
    let mut all = vec![
        LocationReply::Done,
        LocationReply::Status {
            sharing: sharing(MAX_CONTACTS),
            last_fault: None,
        },
    ];
    for fault in FAULTS {
        all.push(LocationReply::Status {
            sharing: sharing(1),
            last_fault: Some(fault),
        });
        all.push(LocationReply::Fault(fault));
    }
    all
}

/// Round trip, limit, version, truncation, trailing byte and every single-byte change.
fn exercise<T: Wire + PartialEq + Debug>(values: Vec<T>) {
    for value in values {
        let bytes = value.encode().unwrap();
        assert!(bytes.len() <= MAX_MESSAGE);
        assert_eq!(bytes[0], VERSION);
        assert_eq!(T::decode(&bytes).as_ref(), Ok(&value));
        for len in 0..bytes.len() {
            assert_eq!(T::decode(&bytes[..len]), Err(Fault::Malformed));
        }
        let mut longer = bytes.clone();
        longer.push(0);
        assert_eq!(T::decode(&longer), Err(Fault::Malformed));
        for version in (0..=255).filter(|v| *v != VERSION) {
            let mut other = bytes.clone();
            other[0] = version;
            assert_eq!(T::decode(&other), Err(Fault::Malformed));
        }
        // Anything accepted must be canonical, so no two encodings mean one value.
        // Long messages are mostly text or IDs, so vary only their ends.
        let edge = if bytes.len() > 256 { 16 } else { 128 };
        for at in (0..bytes.len()).filter(|at| *at < edge || at + edge >= bytes.len()) {
            for byte in 0..=255 {
                let mut other = bytes.clone();
                other[at] = byte;
                if let Ok(decoded) = T::decode(&other) {
                    assert_eq!(decoded.encode().unwrap(), other);
                }
            }
        }
    }
}

#[test]
fn data_messages() {
    exercise(data_requests());
    exercise(data_replies());
}
#[test]
fn phone_messages() {
    exercise(phone_requests());
    exercise(phone_replies());
}
#[test]
fn location_messages() {
    exercise(location_requests());
    exercise(location_replies());
}
#[test]
fn storable_types() {
    exercise(vec![contact("Sam")]);
    exercise(STATES.map(|s| message("안녕".into(), s)).to_vec());
    exercise(vec![thread()]);
    exercise(KINDS.map(call).to_vec());
    exercise(settings());
    exercise(vec![sharing(3)]);
}

#[test]
fn message_types_are_not_interchangeable() {
    let bytes = DataRequest::ListSending.encode().unwrap();
    assert_eq!(DataReply::decode(&bytes), Err(Fault::Malformed));
    let bytes = PhoneRequest::Status.encode().unwrap();
    assert_eq!(LocationRequest::decode(&bytes), Err(Fault::Malformed));
}

#[test]
fn unknown_tags_and_bad_text_are_refused() {
    let request = DataRequest::ListSending.encode().unwrap();
    for tag in 22..=255 {
        assert_eq!(
            DataRequest::decode(&[request[0], request[1], tag]),
            Err(Fault::Malformed)
        );
    }
    let good = PhoneRequest::Dial {
        number: "000".into(),
    }
    .encode()
    .unwrap();
    for bad in [
        [0xFF, b'0', b'0'],
        [b'0', b'0', 0xC3],
        [0xED, 0xA0, 0x80],
        [0xC0, 0x80, b'0'],
    ] {
        let mut bytes = good.clone();
        let at = bytes.len() - 3;
        bytes[at..].copy_from_slice(&bad);
        assert_eq!(PhoneRequest::decode(&bytes), Err(Fault::Malformed));
    }
}

/// Over-limit values fail in the sender, not as truncated data at the receiver.
#[test]
fn values_beyond_limits_do_not_encode() {
    let long_name = DataRequest::SaveContact {
        contact: contact(&"a".repeat(MAX_NAME_CHARS + 1)),
    };
    let long_number = PhoneRequest::Dial {
        number: "1".repeat(MAX_NUMBER_CHARS + 1),
    };
    assert_eq!(long_name.encode(), Err(Fault::Invalid));
    assert_eq!(long_number.encode(), Err(Fault::Invalid));
    for chars in [MAX_TEXT_CHARS + 1, 70_000] {
        let message = message("a".repeat(chars), MessageState::Sent);
        assert_eq!(
            DataRequest::SaveMessage { message }.encode(),
            Err(Fault::Invalid)
        );
    }
    assert_eq!(sharing(MAX_CONTACTS + 1).encode(), Err(Fault::Invalid));
    let items = vec![contact("Sam"); MAX_PAGE + 1];
    assert_eq!(
        DataReply::Contacts { total: 17, items }.encode(),
        Err(Fault::Invalid)
    );
    let items = vec![widest_message(); 4];
    assert_eq!(
        DataReply::Messages { total: 4, items }.encode(),
        Err(Fault::Invalid)
    );
}

/// Every declared length is patched to exceed its limit or the input.
#[test]
fn oversize_lengths_are_refused() {
    let bytes = LocationRequest::Configure {
        enabled: true,
        recipients: vec![1, 2],
        interval_minutes: 15,
    }
    .encode()
    .unwrap();
    // version, family, tag, enabled, then the u16 count.
    assert_eq!(bytes[4..6], [2, 0]);
    for count in (0..=u16::MAX).filter(|c| *c != 2) {
        let mut bad = bytes.clone();
        bad[4..6].copy_from_slice(&count.to_le_bytes());
        assert_eq!(LocationRequest::decode(&bad), Err(Fault::Malformed));
    }
    // 41 characters, with every byte present.
    let mut bytes = DataRequest::SaveContact {
        contact: contact(&"a".repeat(MAX_NAME_CHARS)),
    }
    .encode()
    .unwrap();
    assert_eq!(bytes[7], MAX_NAME_CHARS as u8);
    bytes[7] += 1;
    bytes.insert(8, b'a');
    assert_eq!(DataRequest::decode(&bytes), Err(Fault::Malformed));
}

#[test]
fn seeded_garbage_never_panics() {
    let mut seed = 0x5EED_u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let samples: Vec<Vec<u8>> = data_replies().iter().map(|v| v.encode().unwrap()).collect();
    for round in 0..10_000 {
        let mut bytes = if round % 2 == 0 {
            (0..next() % 64).map(|_| next() as u8).collect()
        } else {
            samples[next() as usize % samples.len()].clone()
        };
        for _ in 0..=next() % 4 {
            if !bytes.is_empty() {
                let at = next() as usize % bytes.len();
                bytes[at] = next() as u8;
            }
        }
        for family in 0..16 {
            if bytes.len() > 1 {
                bytes[0] = VERSION;
                bytes[1] = family;
            }
            let _ = DataRequest::decode(&bytes);
            let _ = DataReply::decode(&bytes);
            let _ = PhoneRequest::decode(&bytes);
            let _ = PhoneReply::decode(&bytes);
            let _ = LocationRequest::decode(&bytes);
            let _ = LocationReply::decode(&bytes);
        }
    }
}

/// A page is the longest prefix that both limits allow.
#[test]
fn pages_are_maximal_and_fit() {
    for chars in 0..=MAX_TEXT_CHARS {
        let one = message(wide(chars), MessageState::Sent);
        let items = page(vec![one.clone(); 40]);
        assert!(!items.is_empty() && items.len() <= MAX_PAGE);
        let reply = |items| DataReply::Messages { total: 40, items };
        assert!(reply(items.clone()).encode().is_ok());
        let mut more = items;
        more.push(one);
        assert_eq!(reply(more).encode(), Err(Fault::Invalid));
    }
    assert!(!page(vec![thread(); 2]).is_empty());
    assert_eq!(page(vec![contact("Sam"); 40]).len(), MAX_PAGE);
    assert_eq!(page(vec![contact("Sam"); 3]).len(), 3);
    assert_eq!(page(Vec::<Contact>::new()), vec![]);
}
