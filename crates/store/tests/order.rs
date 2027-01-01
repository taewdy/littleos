//! Lists are ordered by time, and what has none stays where it arrived. The rule
//! is in docs/architecture/clock.md, "Stored messages and calls".
mod common;
use common::*;
use littleos_proto::*;
use littleos_store::Store;

const A: &str = "+15550101";
const B: &str = "+15550102";

fn text(number: &str, time: Time) -> Message {
    Message {
        id: 0,
        number: number.into(),
        text: "Hi".into(),
        time,
        state: MessageState::ReceivedUnread,
    }
}
fn missed(time: Time) -> CallRecord {
    CallRecord {
        id: 0,
        number: A.into(),
        kind: CallKind::Missed,
        time,
        seconds: 0,
        unseen: true,
    }
}
fn save(store: &mut Store<Sim>, message: Message) -> Id {
    match ask(store, DataRequest::SaveMessage { message }) {
        DataReply::Id(id) => id,
        other => panic!("{other:?}"),
    }
}
fn delete(store: &mut Store<Sim>, number: &str) {
    let number = number.into();
    let reply = ask(store, DataRequest::DeleteThread { number });
    assert_eq!(reply, DataReply::Done);
}
fn ids(messages: &[Message]) -> Vec<Id> {
    messages.iter().map(|m| m.id).collect()
}
/// The latest message of each conversation, as the list shows them.
fn lasts(store: &mut Store<Sim>) -> Vec<Id> {
    threads(store).iter().map(|t| t.last.id).collect()
}

/// Newest first, by the simple model.
fn expected(all: &[Message]) -> Vec<Id> {
    let times: Vec<_> = all.iter().map(|m| (m.id, m.time)).collect();
    let mut places: Vec<_> = times.iter().map(|(i, t)| place(&times, *i, *t)).collect();
    places.sort();
    places.into_iter().rev().map(|(_, id)| id).collect()
}

/// Up to five messages in two conversations, each with one of four times or none,
/// and then the same without the second conversation. With a time missing, four
/// are enough for every order of the others.
#[test]
fn every_mix_of_known_and_unknown_times() {
    let mut store = open(&Sim::new(8192)).unwrap();
    for count in 1..=5 {
        for mix in 0..10_usize.pow(count) {
            if mix % 10 >= 5 {
                continue; // The same with the two conversations exchanged.
            }
            let mut all = vec![];
            for n in 0..count {
                let choice = mix / 10_usize.pow(n) % 10;
                let mut message = text([A, B][choice / 5], choice as Time % 5);
                message.id = save(&mut store, message.clone());
                all.push(message);
            }
            let before = expected(&all);
            check(&mut store, &all, &before);
            let times = all.iter().map(|m| m.time).filter(|t| *t != 0);
            let steady = times.is_sorted();
            if all.iter().any(|m| m.number == B) {
                delete(&mut store, B);
                all.retain(|m| m.number == A);
                let after = expected(&all);
                check(&mut store, &all, &after);
                if steady {
                    // Times that never went back: nothing else moves.
                    let mut rest = before.clone();
                    rest.retain(|id| after.contains(id));
                    assert_eq!(after, rest);
                }
            }
            delete(&mut store, A);
        }
    }
}

fn check(store: &mut Store<Sim>, all: &[Message], order: &[Id]) {
    let of = |number| {
        let ours = |id: &&Id| all.iter().any(|m| m.id == **id && m.number == number);
        order.iter().filter(ours).copied().collect::<Vec<_>>()
    };
    let (a, b) = (of(A), of(B));
    assert_eq!(ids(&messages(store, A)), a, "{all:?}");
    assert_eq!(ids(&messages(store, B)), b, "{all:?}");
    let mut first: Vec<Id> = [a, b].iter().filter_map(|t| t.first().copied()).collect();
    first.sort_by_key(|id| order.iter().position(|i| i == id));
    assert_eq!(lasts(store), first, "{all:?}");
}

#[test]
fn every_mix_of_call_times() {
    for count in 1..=5 {
        for mix in 0..6_usize.pow(count) {
            let mut store = open(&Sim::new(513)).unwrap();
            let mut times = vec![];
            for n in 0..count {
                let time = (mix / 6_usize.pow(n) % 6) as Time;
                ask(&mut store, DataRequest::SaveCall { call: missed(time) });
                times.push((n + 1, time));
            }
            let mut places: Vec<_> = times.iter().map(|(i, t)| place(&times, *i, *t)).collect();
            places.sort();
            let order: Vec<Id> = places.into_iter().rev().map(|(_, id)| id).collect();
            let found: Vec<Id> = calls(&mut store).iter().map(|c| c.id).collect();
            assert_eq!(found, order, "{times:?}");
        }
    }
}

const TODAY: Time = 1_798_761_600;

/// The case that matters: today's order would hide it below everything.
#[test]
fn an_unread_text_without_a_time_is_on_top() {
    let sim = Sim::new(8192);
    let mut store = open(&sim).unwrap();
    for n in 0..40 {
        save(&mut store, text(&format!("+1555010{n:02}"), TODAY + n));
    }
    let id = save(&mut store, text("+155501005", 0));
    // And after a restart, when its order has to come from the disk.
    for mut store in [store, open(&sim).unwrap()] {
        let DataReply::Threads { total, items } =
            ask(&mut store, DataRequest::ListThreads { offset: 0 })
        else {
            panic!()
        };
        assert_eq!(total, 40);
        assert_eq!((items[0].last.id, items[0].last.time), (id, 0));
        assert_eq!(items[0].unread, 2);
        // The last of the conversation, which lists the newest first.
        assert_eq!(ids(&messages(&mut store, "+155501005")), [id, 6]);
    }
}

/// An untimed call does not change where messages go, nor the other way round.
#[test]
fn messages_and_calls_are_ordered_apart() {
    let mut store = open(&Sim::new(8192)).unwrap();
    save(&mut store, text(A, 100));
    ask(&mut store, DataRequest::SaveCall { call: missed(500) });
    save(&mut store, text(A, 0));
    save(&mut store, text(A, 300));
    assert_eq!(ids(&messages(&mut store, A)), [4, 3, 1]);
}

/// From every offset, a page is the same piece of one order, whatever it holds.
#[test]
fn pages_neither_skip_nor_repeat() {
    let mut rng = Rng(8);
    let mut store = open(&Sim::new(8192)).unwrap();
    for n in 0..150 {
        // Few times, so that many are equal, and two in three are missing.
        let time = rng.below(12).saturating_sub(8) as Time;
        let number = match n % 3 {
            0 => A.into(),
            _ => format!("+1444{n:04}"),
        };
        save(&mut store, text(&number, time));
        ask(&mut store, DataRequest::SaveCall { call: missed(time) });
    }
    fn same<T: PartialEq + std::fmt::Debug + Clone>(
        whole: &[T],
        mut get: impl FnMut(u32) -> (u32, Vec<T>),
    ) {
        for offset in 0..=whole.len() {
            let (total, items) = get(offset as u32);
            assert_eq!(total as usize, whole.len());
            assert_eq!(items[..], whole[offset..][..items.len()]);
            assert_eq!(items.is_empty(), offset == whole.len());
        }
    }
    let whole = threads(&mut store);
    assert_eq!(whole.len(), 101);
    same(&whole, |offset| {
        match ask(&mut store, DataRequest::ListThreads { offset }) {
            DataReply::Threads { total, items } => (total, items),
            other => panic!("{other:?}"),
        }
    });
    let whole = messages(&mut store, A);
    let mut found = ids(&whole);
    found.sort();
    assert_eq!(found, (0..50).map(|n| n * 6 + 1).collect::<Vec<Id>>());
    same(&whole, |offset| {
        let number = A.into();
        match ask(&mut store, DataRequest::ListMessages { number, offset }) {
            DataReply::Messages { total, items } => (total, items),
            other => panic!("{other:?}"),
        }
    });
    let whole = calls(&mut store);
    assert_eq!(whole.len(), 150);
    same(&whole, |offset| {
        match ask(&mut store, DataRequest::ListCalls { offset }) {
            DataReply::Calls { total, items } => (total, items),
            other => panic!("{other:?}"),
        }
    });
}

/// What the rule does, which may surprise: 3 has no time and sits above 4 only
/// because of 2. Whoever changes this changes the rule in clock.md.
#[test]
fn deleting_what_an_untimed_text_leans_on_can_move_it() {
    let mut store = open(&Sim::new(8192)).unwrap();
    for (number, time) in [(A, 100), (B, 500), (A, 0), (A, 300)] {
        save(&mut store, text(number, time));
    }
    assert_eq!(ids(&messages(&mut store, A)), [3, 4, 1]);
    delete(&mut store, B);
    assert_eq!(ids(&messages(&mut store, A)), [4, 3, 1]);
}

/// These bytes are the format: a message of `A`, unread, with this time.
fn record(time: u64) -> Vec<u8> {
    let mut bytes = b"\x03\x01\0\0\0\x09+15550101".to_vec();
    bytes.extend(time.to_le_bytes());
    bytes.extend(b"\0\x02\0Hi");
    bytes
}

#[test]
fn the_format_holds_an_unknown_time_as_0() {
    for time in [0, TODAY] {
        let sim = with_record(&record(time));
        let mut store = open(&sim).unwrap();
        assert_eq!(
            messages(&mut store, A),
            [Message {
                id: 1,
                ..text(A, time)
            }]
        );
        assert_eq!(sim.written(), 0);
        // And is written like that.
        let sim = Sim::new(513);
        save(&mut open(&sim).unwrap(), text(A, time));
        assert_eq!(sim.image()[1024 + 28..][..record(time).len()], record(time));
    }
}

/// A disk from an earlier build. Items that have a time keep the order they had.
#[test]
fn an_old_disk_reads_the_same() {
    let old = include_bytes!("before_health.img");
    let mut image = vec![0; 513 * 512];
    image[..512].copy_from_slice(&old[..512]);
    image[257 * 512..][..old.len() - 512].copy_from_slice(&old[512..]);
    let sim = Sim::from(image);
    let seen = view(&mut open(&sim).unwrap());
    let timed = |all: Vec<(Time, Id)>| {
        let mut all: Vec<_> = all.into_iter().filter(|(time, _)| *time != 0).collect();
        let found = all.clone();
        all.sort_by(|a, b| b.cmp(a));
        assert_eq!(found, all);
        found.len()
    };
    let (threads, lists): (Vec<_>, Vec<_>) = seen.threads.into_iter().unzip();
    assert_eq!(
        timed(threads.iter().map(|t| (t.last.time, t.last.id)).collect()),
        2
    );
    let lists = lists.into_iter();
    let lists = lists.map(|all| timed(all.iter().map(|m| (m.time, m.id)).collect()));
    // One of the ten messages has none.
    assert_eq!(lists.sum::<usize>(), 9);
    timed(seen.calls.iter().map(|c| (c.time, c.id)).collect());
    assert_eq!(sim.written(), 0);
}
