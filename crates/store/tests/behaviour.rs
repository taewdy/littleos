mod common;
use common::*;
use littleos_abi::manifest::{Program, manifest};
use littleos_abi::notify::*;
use littleos_proto::*;
use littleos_store::{MAX_MESSAGES, MIN_SECTORS, Notice, Store};

const BIG: usize = 8192;

fn fresh() -> Store<Sim> {
    open(&Sim::new(BIG)).unwrap()
}
fn contact(id: Id, name: &str) -> DataRequest {
    let contact = Contact {
        id,
        name: name.into(),
        number: "0491570006".into(),
    };
    DataRequest::SaveContact { contact }
}
/// `time` is in seconds after the first one that counts as known, as in `call`.
fn message(id: Id, number: &str, time: Time, state: MessageState) -> DataRequest {
    let message = Message {
        id,
        number: number.into(),
        text: "Hi".into(),
        time: KNOWN + time,
        state,
    };
    DataRequest::SaveMessage { message }
}
fn call(time: Time) -> DataRequest {
    let kind = CallKind::Missed;
    let number = "0491570006".into();
    DataRequest::SaveCall {
        call: CallRecord {
            id: 0,
            number,
            kind,
            time: KNOWN + time,
            seconds: 0,
            unseen: true,
        },
    }
}
fn id(reply: DataReply) -> Id {
    match reply {
        DataReply::Id(id) => id,
        other => panic!("{other:?}"),
    }
}
fn share(recipients: Vec<Id>) -> DataRequest {
    let sharing = Sharing {
        enabled: true,
        recipients,
        interval_minutes: 30,
        last_tried: Some(5),
        last_sent: Some(4),
    };
    DataRequest::SetSharing { sharing }
}
use MessageState::*;

/// Expected notices follow from what changed in the model.
fn expected(before: &Model, after: &Model) -> Vec<Notice> {
    let mut bits = [0; 3];
    let programs = [Program::Phone, Program::Location, Program::Ui];
    let mut tell = |changed: bool, bit: u64, to: &[usize]| {
        if changed {
            to.iter().for_each(|at| bits[*at] |= bit);
        }
    };
    tell(
        before.contacts != after.contacts,
        CONTACTS_CHANGED,
        &[0, 1, 2],
    );
    tell(
        before.settings != after.settings,
        SETTINGS_CHANGED,
        &[0, 1, 2],
    );
    tell(before.sharing != after.sharing, SHARING_CHANGED, &[1, 2]);
    tell(before.messages != after.messages, MESSAGES_CHANGED, &[2]);
    tell(before.calls != after.calls, CALLS_CHANGED, &[2]);
    let health = (before.recovered, before.home) != (after.recovered, after.home);
    tell(health, HEALTH_CHANGED, &[0, 2]);
    // Conversations are grouped by it.
    tell(before.home != after.home, MESSAGES_CHANGED, &[2]);
    let all = programs.into_iter().zip(bits);
    all.filter(|(_, bits)| *bits != 0)
        .map(|(to, bits)| Notice { to, bits })
        .collect()
}

/// Long random runs, on disks of several sizes, with restarts.
#[test]
fn matches_the_model() {
    for (seed, sectors) in [(1, 2048), (2, 4096), (3, BIG), (4, 40_000)] {
        let mut rng = Rng(seed);
        let sim = Sim::new(sectors);
        let mut store = open(&sim).unwrap();
        let mut model = Model::default();
        for step in 0..4000 {
            let request = change(&mut rng, &model, 60);
            let before = model.clone();
            let reply = model.apply(&request);
            let sender = request.allowed()[0];
            let written = sim.written();
            let result = store.handle(sender, request.clone());
            assert_eq!(
                result,
                (reply, expected(&before, &model)),
                "seed {seed} {step} {request:?}"
            );
            // An accepted request that changes nothing does not wear the disk.
            assert_eq!(sim.written() != written, before != model, "{request:?}");
            if step % 50 == 0 {
                store = open(&sim).unwrap();
            }
            if step % 20 == 0 {
                assert_eq!(view(&mut store), model.view(), "seed {seed} step {step}");
            }
        }
    }
}

#[test]
fn denied_senders_learn_and_change_nothing() {
    let sim = Sim::new(BIG);
    let mut store = open(&sim).unwrap();
    let mut rng = Rng(9);
    let model = Model::default();
    let before = view(&mut store);
    let written = sim.written();
    let mut denied = 0;
    let reads = [
        DataRequest::ListContacts { offset: 0 },
        DataRequest::GetContact { id: 1 },
        DataRequest::ListThreads { offset: 0 },
        DataRequest::ListMessages {
            number: "000".into(),
            offset: 0,
        },
        DataRequest::ListSending,
        DataRequest::ListCalls { offset: 0 },
        DataRequest::Counts,
        DataRequest::GetSettings,
        DataRequest::GetSharing,
        DataRequest::GetHealth,
    ];
    let changes: Vec<_> = (0..500).map(|_| change(&mut rng, &model, 5)).collect();
    for request in reads.iter().chain(&changes) {
        for sender in Program::ALL.into_iter().filter(|p| !request.permits(*p)) {
            let result = store.handle(sender, request.clone());
            assert_eq!(result, (DataReply::Fault(Fault::Denied), vec![]));
            denied += 1;
        }
    }
    assert!(denied > 1000);
    assert_eq!(sim.written(), written);
    assert_eq!(view(&mut store), before);
}

#[test]
fn notices_stay_within_the_manifest() {
    let mut store = fresh();
    let sam = contact(0, "Sam");
    let (_, notices) = store.handle(Program::Ui, sam);
    assert_eq!(notices.len(), 3);
    for notice in notices {
        assert!(manifest(Program::Data).may_notify.contains(&notice.to));
        assert!(notice.bits >= 1 << 16, "low bits belong to the kernel");
    }
}

/// One frame holds the deletion and the sharing change, so no crash can separate them.
#[test]
fn deleting_the_last_recipient_turns_sharing_off() {
    let sim = Sim::new(BIG);
    let mut store = open(&sim).unwrap();
    let a = id(ask(&mut store, contact(0, "A")));
    let b = id(ask(&mut store, contact(0, "B")));
    // An unknown contact is dropped without comment.
    assert_eq!(ask(&mut store, share(vec![b, 999, a])), DataReply::Done);
    assert_eq!(sharing(&mut store).recipients, [b, a]);
    ask(&mut store, DataRequest::DeleteContact { id: a });
    assert!(sharing(&mut store).enabled);
    let written = sim.written();
    let (_, notices) = store.handle(Program::Ui, DataRequest::DeleteContact { id: b });
    let last = |back: u64| {
        let end = sim.image().iter().rposition(|b| *b != 0).unwrap() / 512;
        sim.image()[(end - back as usize) * 512 + 28..][..484].to_vec()
    };
    assert_eq!(sim.written(), written + 2);
    assert_eq!(last(0), last(1), "both changes in one sector, twice");
    let bits = CONTACTS_CHANGED | SHARING_CHANGED;
    assert!(notices.contains(&Notice {
        to: Program::Location,
        bits
    }));
    let off = Sharing {
        enabled: false,
        recipients: vec![],
        interval_minutes: 30,
        last_tried: Some(5),
        last_sent: Some(4),
    };
    assert_eq!(sharing(&mut store), off);
    ask(&mut store, share(vec![a, b]));
    assert_eq!(sharing(&mut store), off, "deleted contacts cannot return");
    assert_eq!(sharing(&mut open(&sim).unwrap()), off);
}

/// Compaction forgets deleted items, but not that their IDs were used.
#[test]
fn ids_are_never_reused() {
    let sim = Sim::new(MIN_SECTORS as usize);
    let mut store = open(&sim).unwrap();
    let mut last = 0;
    for round in 0..1500 {
        let new = id(ask(&mut store, contact(0, "Sam")));
        assert!(new > last);
        last = new;
        assert_eq!(
            ask(&mut store, DataRequest::DeleteContact { id: new }),
            DataReply::Done
        );
        assert_eq!(
            ask(&mut store, contact(new, "Sam")),
            DataReply::Fault(Fault::NotFound)
        );
        if round % 10 == 0 {
            store = open(&sim).unwrap();
        }
    }
}

#[test]
fn message_state_rules() {
    let states = [
        ReceivedUnread,
        ReceivedRead,
        Sending,
        Sent,
        Delivered,
        Failed,
    ];
    for from in states {
        for to in states {
            let mut store = fresh();
            let id = id(ask(&mut store, message(0, "000", 1, from)));
            let good = received(from) == received(to) && (to != Sending || from == Failed);
            let reply = ask(&mut store, DataRequest::SetMessageState { id, state: to });
            let wrong = DataReply::Fault(Fault::WrongState);
            assert_eq!(
                reply,
                if good { DataReply::Done } else { wrong },
                "{from:?} {to:?}"
            );
            let kept = messages(&mut store, "000")[0].state;
            assert_eq!(kept, if good { to } else { from });
        }
    }
    let missing = DataRequest::SetMessageState {
        id: 1,
        state: Sending,
    };
    assert_eq!(
        ask(&mut fresh(), missing),
        DataReply::Fault(Fault::NotFound)
    );
}

/// A long SMS grows as its parts arrive.
#[test]
fn replacing_a_message() {
    let mut store = fresh();
    let id = id(ask(&mut store, message(0, "000", 1, ReceivedUnread)));
    ask(
        &mut store,
        DataRequest::MarkRead {
            number: "000".into(),
        },
    );
    assert_eq!(threads(&mut store)[0].unread, 0);
    let grown = Message {
        id,
        number: "000".into(),
        text: "Hi, and the rest".into(),
        time: KNOWN + 2,
        state: ReceivedUnread,
    };
    let save = DataRequest::SaveMessage {
        message: grown.clone(),
    };
    assert_eq!(ask(&mut store, save.clone()), DataReply::Id(id));
    assert_eq!(messages(&mut store, "000"), [grown]);
    assert_eq!(threads(&mut store)[0].unread, 1);
    ask(
        &mut store,
        DataRequest::DeleteThread {
            number: "000".into(),
        },
    );
    assert_eq!(ask(&mut store, save), DataReply::Fault(Fault::NotFound));
    assert_eq!(threads(&mut store), []);
}

fn grouped(home: Option<u16>, numbers: &[&str]) -> Vec<String> {
    let mut store = fresh();
    if let Some(code) = home {
        let done = ask(&mut store, DataRequest::SetHomeCountry { code });
        assert_eq!(done, DataReply::Done);
    }
    for (time, number) in numbers.iter().enumerate() {
        ask(&mut store, message(0, number, time as u64, ReceivedUnread));
    }
    let mut keys: Vec<_> = threads(&mut store).into_iter().map(|t| t.number).collect();
    keys.sort();
    keys
}

#[test]
fn a_national_number_joins_its_home_country() {
    for (home, a, b) in [
        (61, "0491570006", "+61491570006"),
        (1, "2025550123", "+12025550123"),
        // Italy keeps the leading zero.
        (39, "0655501234", "+390655501234"),
    ] {
        for numbers in [[a, b], [b, a]] {
            assert_eq!(grouped(Some(home), &numbers), [b]);
            assert_eq!(grouped(None, &numbers).len(), 2);
            assert_eq!(grouped(Some(44), &numbers).len(), 2);
        }
    }
    // Both work as the name of the conversation, and it changes with the country.
    let mut store = fresh();
    ask(&mut store, message(0, "0491570006", 1, Sent));
    ask(&mut store, message(0, "+61491570006", 2, ReceivedUnread));
    assert_eq!(messages(&mut store, "0491570006").len(), 1);
    ask(&mut store, DataRequest::SetHomeCountry { code: 61 });
    for number in ["0491570006", "+61491570006"] {
        assert_eq!(messages(&mut store, number).len(), 2);
    }
    ask(&mut store, DataRequest::SetHomeCountry { code: 39 });
    assert_eq!(messages(&mut store, "0491570006").len(), 1);
}

/// A foreign number that ends in the same digits must not take over a
/// conversation with somebody at home.
#[test]
fn a_foreign_number_never_joins() {
    for home in [None, Some(61)] {
        let numbers = ["0491570006", "+39491570006", "+82491570006"];
        assert_eq!(grouped(home, &numbers).len(), 3);
    }
}

#[test]
fn doubtful_numbers_stay_apart() {
    for apart in [
        // Without the 0 it could be a local number somewhere else.
        &["+61491570006", "491570006"][..],
        // Too short to be sure.
        &["+611234567", "01234567"],
        &["+61491570006", "61491570006"],
        &["+61491570006", "0061491570006"],
        &["LittleBank", "littlebank"],
        &["", "000", "+61491570006"],
        &["+61491570006", "*491570006", "049157000６"],
        &["+61491570006#", "0491570006"],
    ] {
        assert_eq!(grouped(Some(61), apart).len(), apart.len(), "{apart:?}");
    }
}

#[test]
fn an_unknown_country_is_refused() {
    let mut store = fresh();
    for code in [0, 6, 612, 999, 1000, u16::MAX] {
        let reply = ask(&mut store, DataRequest::SetHomeCountry { code });
        let real = code == 999;
        let bad = DataReply::Fault(Fault::Invalid);
        assert_eq!(reply, if real { DataReply::Done } else { bad }, "{code}");
    }
    assert_eq!(health(&mut store).2, Some(999));
}

/// Somebody else may have the new number.
#[test]
fn a_recipient_with_a_new_number_is_removed_from_sharing() {
    let sim = Sim::new(BIG);
    let mut store = open(&sim).unwrap();
    let edit = |id, name: &str, number: &str| DataRequest::SaveContact {
        contact: Contact {
            id,
            name: name.into(),
            number: number.into(),
        },
    };
    for name in ["A", "B", "C"] {
        ask(&mut store, edit(0, name, "0491570006"));
    }
    ask(&mut store, share(vec![1, 2]));
    let on = sharing(&mut store);
    let bits = |notices: Vec<Notice>| {
        let to = |p| notices.iter().find(|n| n.to == p).map_or(0, |n| n.bits);
        [Program::Phone, Program::Location, Program::Ui].map(to)
    };
    let both = CONTACTS_CHANGED | SHARING_CHANGED;
    // A new name, or somebody who is not a recipient.
    for request in [edit(1, "Ann", "0491570006"), edit(3, "C", "0491570110")] {
        let (_, notices) = store.handle(Program::Ui, request);
        assert_eq!(bits(notices), [CONTACTS_CHANGED; 3]);
        assert_eq!(sharing(&mut store), on);
    }
    let (_, notices) = store.handle(Program::Ui, edit(1, "Ann", "0491570157"));
    assert_eq!(bits(notices), [CONTACTS_CHANGED, both, both]);
    let one = Sharing {
        recipients: vec![2],
        ..on.clone()
    };
    assert_eq!(sharing(&mut store), one);
    // Nobody is left. The disk has both changes or neither at every cut.
    let image = sim.image();
    let mut seen = [0; 2];
    for step in 0..6 {
        let copy = Sim::from(image.clone());
        let mut store = open(&copy).unwrap();
        let count = copy.0.borrow().count;
        copy.0.borrow_mut().fail = count + step..u64::MAX;
        ask(&mut store, edit(2, "B", "0491570158"));
        copy.cut_power(&mut Rng(step + 5));
        let mut store = open(&copy).unwrap();
        let moved = contacts(&mut store)[1].number == "0491570158";
        let after = sharing(&mut store);
        assert_eq!(
            (after.enabled, after.recipients.is_empty()),
            (!moved, moved)
        );
        seen[moved as usize] += 1;
    }
    assert!(seen[0] > 0 && seen[1] > 0);
}

/// `messages_full` says whether the longest message would be refused.
#[test]
fn health_says_when_messages_no_longer_fit() {
    let sim = Sim::new(MIN_SECTORS as usize);
    let mut store = open(&sim).unwrap();
    let longest = |id| DataRequest::SaveMessage {
        message: Message {
            id,
            number: "😀".repeat(20),
            text: "😀".repeat(600),
            time: KNOWN + 1,
            state: ReceivedUnread,
        },
    };
    let mut changes = 0;
    for round in 0..200 {
        let full = health(&mut store).1;
        // Tried on a copy, so that only the shorter messages fill the disk.
        let copy = Sim::from(sim.image());
        let reply = ask(&mut open(&copy).unwrap(), longest(0));
        assert_eq!(reply == DataReply::Fault(Fault::Full), full);
        let request = match round % 60 {
            59 => DataRequest::DeleteThread {
                number: "000".into(),
            },
            _ => DataRequest::SaveMessage {
                message: Message {
                    id: 0,
                    number: "000".into(),
                    text: ["a", "글"][round % 2].repeat(300 + round % 2 * 300),
                    time: KNOWN + 1,
                    state: ReceivedUnread,
                },
            },
        };
        let (_, notices) = store.handle(request.allowed()[0], request);
        let changed = health(&mut store).1 != full;
        changes += changed as u32;
        for to in [Program::Phone, Program::Ui] {
            let told = |n: &Notice| n.to == to && n.bits & HEALTH_CHANGED != 0;
            assert_eq!(notices.iter().any(told), changed);
        }
        assert_eq!(health(&mut open(&sim).unwrap()), health(&mut store));
    }
    assert!(changes >= 5, "{changes}");
}

#[test]
fn an_outgoing_call_may_have_no_number() {
    let sim = Sim::new(BIG);
    let mut store = open(&sim).unwrap();
    let call = CallRecord {
        id: 0,
        number: "".into(),
        kind: CallKind::Outgoing,
        time: KNOWN + 1,
        seconds: 60,
        unseen: false,
    };
    assert_eq!(
        ask(&mut store, DataRequest::SaveCall { call }),
        DataReply::Id(1)
    );
    assert_eq!(calls(&mut open(&sim).unwrap()).len(), 1);
}

#[test]
fn threads_without_a_dialable_number_work() {
    for number in ["", "LittleBank", "배달"] {
        let mut store = fresh();
        ask(&mut store, message(0, "+61491570006", 9, ReceivedUnread));
        ask(&mut store, message(0, number, 1, ReceivedUnread));
        assert_eq!(messages(&mut store, number).len(), 1);
        ask(
            &mut store,
            DataRequest::MarkRead {
                number: number.into(),
            },
        );
        assert_eq!(
            ask(&mut store, DataRequest::Counts),
            DataReply::Counts {
                unread: 1,
                missed: 0
            }
        );
        ask(
            &mut store,
            DataRequest::DeleteThread {
                number: number.into(),
            },
        );
        assert_eq!(threads(&mut store).len(), 1);
        let send = message(0, number, 1, Sending);
        assert_eq!(ask(&mut store, send), DataReply::Fault(Fault::Invalid));
    }
}

#[test]
fn sending_messages_come_back_in_order_until_none_are_left() {
    let mut store = fresh();
    let text = "😀".repeat(MAX_TEXT_CHARS);
    for time in (0..20).rev() {
        let message = Message {
            id: 0,
            number: "000".into(),
            text: text.clone(),
            time,
            state: Sending,
        };
        ask(&mut store, DataRequest::SaveMessage { message });
    }
    let mut seen = vec![];
    while let DataReply::Messages { total, items } = ask(&mut store, DataRequest::ListSending) {
        assert_eq!(total as usize, 20 - seen.len());
        if items.is_empty() {
            break;
        }
        for item in items {
            seen.push(item.id);
            ask(
                &mut store,
                DataRequest::SetMessageState {
                    id: item.id,
                    state: Sent,
                },
            );
        }
    }
    assert_eq!(seen.len(), 20);
    assert!(seen.is_sorted());
}

/// Fills disks of several sizes with short or long messages.
#[test]
fn a_full_disk_refuses_messages_and_loses_none() {
    let full = DataReply::Fault(Fault::Full);
    for (sectors, chars) in [
        (MIN_SECTORS as usize, 0),
        (MIN_SECTORS as usize, 600),
        (1500, 160),
    ] {
        let sim = Sim::new(sectors);
        let mut store = open(&sim).unwrap();
        let sam = id(ask(&mut store, contact(0, "Sam")));
        let save = |id, chars| DataRequest::SaveMessage {
            message: Message {
                id,
                number: "+61491570006".into(),
                text: "글".repeat(chars),
                time: KNOWN + 1,
                state: ReceivedUnread,
            },
        };
        let mut saved = vec![];
        loop {
            match ask(&mut store, save(0, chars)) {
                DataReply::Id(id) => saved.push(id),
                reply => break assert_eq!(reply, full),
            }
        }
        assert!(
            saved.len() * (30 + 3 * chars) > sectors * 512 / 8,
            "wasteful: {}",
            saved.len()
        );
        while let DataReply::Id(id) = ask(&mut store, save(0, 0)) {
            saved.push(id);
        }
        assert_eq!(
            ask(&mut store, save(saved[saved.len() - 1], 600)),
            full,
            "growth is refused"
        );
        assert_eq!(ask(&mut store, save(0, 0)), full);
        // Everything that does not need space still works, many times over.
        for round in 0..600 {
            assert!(matches!(ask(&mut store, call(round)), DataReply::Id(_)));
            assert_eq!(ask(&mut store, share(vec![sam])), DataReply::Done);
            let state = [ReceivedRead, ReceivedUnread][round as usize % 2];
            let set = DataRequest::SetMessageState {
                id: saved[0],
                state,
            };
            assert_eq!(ask(&mut store, set), DataReply::Done);
        }
        ask(
            &mut store,
            DataRequest::MarkRead {
                number: "+61491570006".into(),
            },
        );
        store = open(&sim).unwrap();
        let mut kept: Vec<Id> = messages(&mut store, "+61491570006")
            .iter()
            .map(|m| m.id)
            .collect();
        kept.reverse();
        assert_eq!(kept, saved);
        // Calls gave way to newer calls, not to nothing.
        let log = calls(&mut store);
        assert!(log.len() >= 50, "{}", log.len());
        assert!(
            log.iter()
                .map(|c| c.time - KNOWN)
                .eq((0..600).rev().take(log.len()))
        );
        assert_eq!(
            ask(
                &mut store,
                DataRequest::DeleteThread {
                    number: "+61491570006".into()
                }
            ),
            DataReply::Done
        );
        assert!(matches!(ask(&mut store, save(0, chars)), DataReply::Id(_)));
        assert_eq!(messages(&mut open(&sim).unwrap(), "+61491570006").len(), 1);
    }
}

#[test]
fn count_limits() {
    let sim = Sim::new(40_000);
    let mut store = open(&sim).unwrap();
    for n in 0..MAX_CONTACTS {
        id(ask(&mut store, contact(0, &format!("N{n}"))));
    }
    assert_eq!(
        ask(&mut store, contact(0, "One more")),
        DataReply::Fault(Fault::Full)
    );
    for n in 0..MAX_MESSAGES as u64 {
        id(ask(&mut store, message(0, "000", n, ReceivedUnread)));
    }
    let more = message(0, "000", 0, ReceivedUnread);
    assert_eq!(ask(&mut store, more), DataReply::Fault(Fault::Full));
    assert_eq!(
        ask(
            &mut store,
            DataRequest::MarkRead {
                number: "000".into()
            }
        ),
        DataReply::Done
    );
    let mut store = open(&sim).unwrap();
    assert_eq!(contacts(&mut store).len(), MAX_CONTACTS);
    let DataReply::Messages { total, .. } = ask(
        &mut store,
        DataRequest::ListMessages {
            number: "000".into(),
            offset: 0,
        },
    ) else {
        panic!()
    };
    assert_eq!(total as usize, MAX_MESSAGES);
    ask(
        &mut store,
        DataRequest::DeleteThread {
            number: "000".into(),
        },
    );
    assert_eq!(threads(&mut open(&sim).unwrap()), []);
}
