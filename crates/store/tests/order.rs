//! Lists are ordered by time, and what has none stays where it arrived. The rule
//! is in docs/architecture/clock.md, "Stored messages and calls".
mod common;
use common::*;
use littleos_proto::*;
use littleos_store::Store;

const A: &str = "+15550101";
const B: &str = "+15550102";
const C: &str = "+15550103";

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

/// What was saved, newest first by the simple model: each conversation on its own,
/// and the last messages by their place among all.
fn lists(all: &[Message], numbers: &[&str]) -> (Vec<Vec<Id>>, Vec<Id>) {
    let places = |all: &[&Message]| {
        let times: Vec<_> = all.iter().map(|m| (m.id, m.time)).collect();
        let mut places: Vec<_> = times.iter().map(|(i, t)| place(&times, *i, *t)).collect();
        places.sort_by(|a, b| b.cmp(a));
        places.into_iter().map(|(_, id)| id).collect::<Vec<Id>>()
    };
    let inside: Vec<_> = numbers
        .iter()
        .map(|n| places(&all.iter().filter(|m| m.number == *n).collect::<Vec<_>>()))
        .collect();
    let mut lasts = places(&all.iter().collect::<Vec<_>>());
    lasts.retain(|id| inside.iter().any(|ids| ids.first() == Some(id)));
    (inside, lasts)
}

/// Each message has one of four times or none, and is in one of up to three
/// conversations. Then one conversation is deleted. With a time missing, four are
/// enough for every order of the others.
#[test]
fn every_mix_of_known_and_unknown_times() {
    let mut store = open(&Sim::new(8192)).unwrap();
    for count in 1..=5 {
        let numbers = &[A, B, C][..if count == 5 { 2 } else { 3 }];
        let choices = numbers.len() * 5;
        for mix in 0..choices.pow(count) {
            let mut all = vec![];
            for n in 0..count as usize {
                let choice = mix / choices.pow(n as u32) % choices;
                let time = match choice % 5 {
                    0 => UNKNOWN[(mix + n) % 4],
                    n => KNOWN + n as Time - 1,
                };
                let mut message = text(numbers[choice / 5], time);
                message.id = save(&mut store, message.clone());
                all.push(message);
            }
            let (inside, list) = lists(&all, numbers);
            check(&mut store, &inside, &list, numbers, &all);
            let newest = all.last().unwrap();
            if newest.time < KNOWN {
                // Just arrived: the last of its conversation, which is on top.
                let first = messages(&mut store, &newest.number)[0].id;
                assert_eq!((first, lasts(&mut store)[0]), (newest.id, newest.id));
            }
            let steady = all.iter().map(|m| m.time).filter(|t| *t >= KNOWN);
            let steady = steady.is_sorted();
            if !inside[1].is_empty() {
                delete(&mut store, B);
                all.retain(|m| m.number != B);
                let (left, rest) = lists(&all, numbers);
                check(&mut store, &left, &rest, numbers, &all);
                // Nothing moves inside the others, whatever the times.
                assert_eq!((&left[0], left.get(2)), (&inside[0], inside.get(2)));
                if steady {
                    let mut before = list;
                    before.retain(|id| rest.contains(id));
                    assert_eq!(rest, before);
                }
            }
            for number in [A, C] {
                if all.iter().any(|m| m.number == number) {
                    delete(&mut store, number);
                }
            }
        }
    }
}

fn check(
    store: &mut Store<Sim>,
    inside: &[Vec<Id>],
    list: &[Id],
    numbers: &[&str],
    all: &[Message],
) {
    for (number, expected) in numbers.iter().zip(inside) {
        assert_eq!(ids(&messages(store, number)), *expected, "{all:?}");
    }
    assert_eq!(lasts(store), list, "{all:?}");
}

#[test]
fn every_mix_of_call_times() {
    for count in 1..=5 {
        for mix in 0..6_usize.pow(count) {
            let mut store = open(&Sim::new(513)).unwrap();
            let mut times = vec![];
            for n in 0..count {
                let time = match mix / 6_usize.pow(n) % 6 {
                    0 => UNKNOWN[(mix + n as usize) % 4],
                    n => KNOWN + n as Time - 1,
                };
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
    for unknown in UNKNOWN {
        on_top(&sim, &mut store, unknown);
    }
}

fn on_top(sim: &Sim, store: &mut Store<Sim>, time: Time) {
    let count = messages(store, "+155501005").len();
    let id = save(store, text("+155501005", time));
    // And after a restart, when its order has to come from the disk.
    for store in [store, &mut open(sim).unwrap()] {
        let DataReply::Threads { total, items } =
            ask(store, DataRequest::ListThreads { offset: 0 })
        else {
            panic!()
        };
        assert_eq!(total, 40);
        assert_eq!((items[0].last.id, items[0].last.time), (id, time));
        assert_eq!(items[0].unread as usize, count + 1);
        // The last of the conversation, which lists the newest first.
        let listed = messages(store, "+155501005");
        assert_eq!((listed[0].id, listed[count].id), (id, 6));
    }
}

/// An untimed call does not change where messages go, nor the other way round.
#[test]
fn messages_and_calls_are_ordered_apart() {
    let mut store = open(&Sim::new(8192)).unwrap();
    save(&mut store, text(A, KNOWN + 100));
    ask(
        &mut store,
        DataRequest::SaveCall {
            call: missed(KNOWN + 500),
        },
    );
    save(&mut store, text(A, 0));
    save(&mut store, text(A, KNOWN + 300));
    assert_eq!(ids(&messages(&mut store, A)), [4, 3, 1]);
}

/// From every offset, a page is the same piece of one order, whatever it holds.
#[test]
fn pages_neither_skip_nor_repeat() {
    let mut rng = Rng(8);
    let mut store = open(&Sim::new(8192)).unwrap();
    for n in 0..150 {
        // Few times, so that many are equal, and two in three are missing.
        let time = match rng.below(12) {
            n if n < 8 => UNKNOWN[n % 4],
            n => KNOWN + n as Time,
        };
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

/// The time of 3 is unknown. Among all messages it leans on 2, but inside its own
/// conversation only on 1.
#[test]
fn deleting_a_conversation_moves_nothing_in_another() {
    let mut store = open(&Sim::new(8192)).unwrap();
    for (number, time) in [(A, 100), (B, 500), (A, 0), (A, 300)] {
        let time = if time == 0 { 0 } else { KNOWN + time };
        save(&mut store, text(number, time));
    }
    assert_eq!(ids(&messages(&mut store, A)), [4, 3, 1]);
    assert_eq!(lasts(&mut store), [2, 4]);
    delete(&mut store, B);
    assert_eq!(ids(&messages(&mut store, A)), [4, 3, 1]);
}

/// What can still move: in the list, 3 is above 4 only because of 2. Whoever
/// changes this changes the rule in storage-format.md.
#[test]
fn deleting_a_conversation_can_move_another_in_the_list() {
    let mut store = open(&Sim::new(8192)).unwrap();
    for (number, time) in [(A, 100), (B, 500), (A, 0), (C, 300)] {
        let time = if time == 0 { 0 } else { KNOWN + time };
        save(&mut store, text(number, time));
    }
    assert_eq!(lasts(&mut store), [3, 2, 4]);
    delete(&mut store, B);
    assert_eq!(lasts(&mut store), [4, 3]);
}

/// The service centre's clock was wrong, or the phone's was. The stamp is kept as
/// it came, but a time before 2020 places nothing.
#[test]
fn a_stamp_from_before_2020_counts_as_no_time() {
    for (stamp, unknown) in [(KNOWN - 1, true), (946_684_800, true), (KNOWN, false)] {
        let mut store = open(&Sim::new(8192)).unwrap();
        for (number, time) in [(A, TODAY), (B, TODAY + 1), (A, stamp), (A, TODAY + 2)] {
            save(&mut store, text(number, time));
        }
        let order = if unknown { [4, 3, 1] } else { [4, 1, 3] };
        assert_eq!(ids(&messages(&mut store, A)), order);
        let third = messages(&mut store, A).into_iter().find(|m| m.id == 3);
        assert_eq!(third.unwrap().time, stamp);

        save(&mut store, text(C, stamp));
        let order = if unknown { [5, 4, 2] } else { [4, 2, 5] };
        assert_eq!(lasts(&mut store), order);

        for time in [TODAY, stamp, TODAY + 1] {
            ask(&mut store, DataRequest::SaveCall { call: missed(time) });
        }
        let found = calls(&mut store);
        let order = if unknown { [8, 7, 6] } else { [8, 6, 7] };
        assert_eq!(found.iter().map(|c| c.id).collect::<Vec<_>>(), order);
        assert!(found.iter().any(|c| c.id == 7 && c.time == stamp));
    }
}

/// Wrong, but nothing tells that it is.
#[test]
fn a_plausible_old_stamp_is_believed() {
    let in_2021 = 1_620_000_000;
    let mut store = open(&Sim::new(8192)).unwrap();
    for (number, time) in [(A, TODAY), (B, TODAY), (A, in_2021)] {
        save(&mut store, text(number, time));
    }
    assert_eq!(ids(&messages(&mut store, A)), [1, 3]);
    assert_eq!(lasts(&mut store), [2, 1]);
}

/// These bytes are the format: an unread message of `A`.
fn record(id: u8, time: u64) -> Vec<u8> {
    let mut bytes = [3, id, 0, 0, 0, 9].to_vec();
    bytes.extend(A.as_bytes());
    bytes.extend(time.to_le_bytes());
    bytes.extend(b"\0\x02\0Hi");
    bytes
}

#[test]
fn a_time_is_stored_as_it_was_given() {
    for time in UNKNOWN.into_iter().chain([KNOWN, TODAY, Time::MAX]) {
        let sim = with_record(&record(1, time));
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
        assert_eq!(
            sim.image()[1024 + 28..][..record(1, time).len()],
            record(1, time)
        );
    }
}

/// Ordinary times on a disk that no code under test wrote: latest first, as ever.
#[test]
fn an_old_disk_reads_the_same() {
    let times = [TODAY + 5, TODAY, TODAY + 9, KNOWN, TODAY + 5, TODAY + 2];
    let records = times
        .iter()
        .zip(1..)
        .flat_map(|(time, id)| record(id, *time));
    let sim = with_record(&records.collect::<Vec<_>>());
    let mut store = open(&sim).unwrap();
    assert_eq!(ids(&messages(&mut store, A)), [3, 5, 1, 6, 2, 4]);
    assert_eq!(sim.written(), 0);
}

/// The disk of an earlier build in `before_health.img` holds test times from 0 to
/// 49. So the time of all its items is now seen as unknown, and they are listed as
/// they arrived. The times themselves are still there.
#[test]
fn an_old_disk_with_unknown_times_is_listed_by_arrival() {
    let old = include_bytes!("before_health.img");
    let mut image = vec![0; 513 * 512];
    image[..512].copy_from_slice(&old[..512]);
    image[257 * 512..][..old.len() - 512].copy_from_slice(&old[512..]);
    let sim = Sim::from(image);
    let seen = view(&mut open(&sim).unwrap());
    let arrived = |ids: &[Id]| ids.iter().rev().is_sorted();
    let (threads, lists): (Vec<_>, Vec<_>) = seen.threads.into_iter().unzip();
    assert!(arrived(
        &threads.iter().map(|t| t.last.id).collect::<Vec<_>>()
    ));
    assert!(lists.iter().all(|all| arrived(&ids(all))));
    let mut times: Vec<_> = lists.iter().flatten().map(|m| m.time).collect();
    times.extend(seen.calls.iter().map(|c| c.time));
    assert_eq!(times.len(), 11);
    assert!(times.iter().all(|time| *time < 50));
    assert!(times.iter().any(|time| *time != 0));
    assert_eq!(sim.written(), 0);
}
