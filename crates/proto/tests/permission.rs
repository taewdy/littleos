//! The doc comment on each request is the specification, so read it from the source.
use littleos_abi::manifest::{Program, manifest};
use littleos_proto::*;

/// (variant, allowed senders) as written in `lib.rs`.
fn documented(name: &str) -> Vec<(String, Vec<Program>)> {
    let source = include_str!("../src/lib.rs");
    let start = source.find(&format!("pub enum {name} {{")).unwrap();
    let body = &source[start..start + source[start..].find("\n}").unwrap()];
    let mut found = vec![];
    let mut senders = None;
    for line in body.lines().skip(1) {
        let depth = line.len() - line.trim_start().len();
        let line = line.trim();
        if depth != 4 || line.starts_with('}') {
            continue;
        }
        if let Some(doc) = line.strip_prefix("///") {
            if let Some(list) = doc.trim().strip_prefix('[') {
                let list = &list[..list.find(']').unwrap()];
                senders = Some(list.split(", ").map(program).collect());
            }
            continue;
        }
        let end = line.find(|c: char| !c.is_alphanumeric()).unwrap();
        let senders = senders.take().expect("undocumented request");
        found.push((line[..end].to_string(), senders));
    }
    found
}
fn program(name: &str) -> Program {
    match name {
        "ui" => Program::Ui,
        "phone" => Program::Phone,
        "location" => Program::Location,
        other => panic!("{other}"),
    }
}
fn verify<T: std::fmt::Debug>(
    name: &str,
    receiver: Program,
    all: &[T],
    permits: fn(&T, Program) -> bool,
) {
    let documented = documented(name);
    assert_eq!(documented.len(), all.len());
    for ((variant, senders), request) in documented.iter().zip(all) {
        let debug = format!("{request:?}");
        let shown = debug.split(|c: char| !c.is_alphanumeric()).next();
        assert_eq!(
            shown,
            Some(variant.as_str()),
            "samples must follow source order"
        );
        for sender in Program::ALL {
            assert_eq!(
                permits(request, sender),
                senders.contains(&sender),
                "{variant} {sender:?}"
            );
            if senders.contains(&sender) {
                assert!(manifest(sender).may_call.contains(&receiver));
            }
        }
    }
}

#[test]
fn data() {
    use DataRequest::*;
    let contact = Contact {
        id: 0,
        name: "Sam".into(),
        number: "000".into(),
    };
    let message = Message {
        id: 0,
        number: "000".into(),
        text: "Hi".into(),
        time: 0,
        state: MessageState::Sending,
    };
    let call = CallRecord {
        id: 0,
        number: "000".into(),
        kind: CallKind::Outgoing,
        time: 0,
        seconds: 0,
        unseen: false,
    };
    let settings = littleos_proto::Settings {
        language: Language::English,
        large_text: false,
        theme: Theme::Light,
        clock_24h: false,
        utc_offset_minutes: 0,
    };
    let sharing = Sharing {
        enabled: false,
        recipients: vec![],
        interval_minutes: 15,
        last_tried: None,
        last_sent: None,
    };
    let all = [
        ListContacts { offset: 0 },
        GetContact { id: 1 },
        SaveContact { contact },
        DeleteContact { id: 1 },
        ListThreads { offset: 0 },
        ListMessages {
            number: "000".into(),
            offset: 0,
        },
        SaveMessage { message },
        SetMessageState {
            id: 1,
            state: MessageState::Sent,
        },
        ListSending,
        MarkRead {
            number: "000".into(),
        },
        DeleteThread {
            number: "000".into(),
        },
        ListCalls { offset: 0 },
        SaveCall { call },
        MarkCallsSeen,
        Counts,
        GetSettings,
        SetSettings { settings },
        GetSharing,
        SetSharing { sharing },
        GetHealth,
        AcknowledgeRecovery,
        SetHomeCountry { code: 61 },
    ];
    verify("DataRequest", Program::Data, &all, DataRequest::permits);
}

#[test]
fn phone() {
    use PhoneRequest::*;
    let all = [
        Status,
        Dial {
            number: "000".into(),
        },
        Answer,
        HangUp,
        DismissEnded,
        Tone { digit: b'1' },
        SendSms {
            number: "000".into(),
            text: "Hi".into(),
        },
        RetrySms { id: 1 },
        Position,
        CancelQueued,
        SendOutcome { id: 1 },
    ];
    verify("PhoneRequest", Program::Phone, &all, PhoneRequest::permits);
}

#[test]
fn location() {
    use LocationRequest::*;
    let all = [
        Status,
        Configure {
            enabled: false,
            recipients: vec![],
            interval_minutes: 15,
        },
        Revoke,
        ShareNow,
    ];
    verify(
        "LocationRequest",
        Program::Location,
        &all,
        LocationRequest::permits,
    );
}
