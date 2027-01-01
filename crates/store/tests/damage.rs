//! Damaged disks: what survives, and that nothing else does. The expected
//! contents come from a second reader of the format, written from
//! docs/architecture/storage-format.md.
mod common;
use common::*;
use littleos_abi::manifest::Program;
use littleos_proto::*;
use littleos_store::{MIN_SECTORS, OpenError, Service, Store};
use std::ops::Range;

const SMALL: usize = MIN_SECTORS as usize;
const REGION: usize = (SMALL - 1) / 2;

struct Bytes<'a>(&'a [u8]);
impl<'a> Bytes<'a> {
    fn take(&mut self, n: usize) -> &'a [u8] {
        let (now, rest) = self.0.split_at(n);
        self.0 = rest;
        now
    }
    fn int(&mut self, n: usize) -> u64 {
        let bytes = self.take(n).iter().rev();
        bytes.fold(0, |value, byte| value << 8 | *byte as u64)
    }
    fn text(&mut self, n: usize) -> String {
        let length = self.int(n) as usize;
        String::from_utf8(self.take(length).to_vec()).unwrap()
    }
    fn time(&mut self) -> Option<Time> {
        let known = self.int(1) == 1;
        let time = self.int(8);
        known.then_some(time)
    }
    fn ids(&mut self) -> Vec<Id> {
        let count = self.int(2);
        (0..count).map(|_| self.int(4) as Id).collect()
    }
}

fn put<T>(list: &mut Vec<T>, item: T, id: fn(&T) -> Id) {
    list.retain(|old| id(old) != id(&item));
    list.push(item);
    list.sort_by_key(id);
}

/// Applies the records of one frame.
fn replay(model: &mut Model, body: &[u8]) {
    use MessageState::*;
    let states = [
        ReceivedUnread,
        ReceivedRead,
        Sending,
        Sent,
        Delivered,
        Failed,
    ];
    let mut b = Bytes(body);
    while !b.0.is_empty() {
        match b.int(1) {
            1 => {
                let id = b.int(4) as Id;
                let (name, number) = (b.text(1), b.text(1));
                put(&mut model.contacts, Contact { id, name, number }, |c| c.id);
            }
            2 => {
                let id = b.int(4) as Id;
                model.contacts.retain(|c| c.id != id);
            }
            3 => {
                let message = Message {
                    id: b.int(4) as Id,
                    number: b.text(1),
                    time: b.int(8),
                    state: states[b.int(1) as usize],
                    text: b.text(2),
                };
                put(&mut model.messages, message, |m| m.id);
            }
            4 => {
                let state = states[b.int(1) as usize];
                let ids = b.ids();
                let all = model.messages.iter_mut();
                all.filter(|m| ids.contains(&m.id))
                    .for_each(|m| m.state = state);
            }
            5 => {
                let ids = b.ids();
                model.messages.retain(|m| !ids.contains(&m.id));
            }
            6 => {
                use CallKind::*;
                let call = CallRecord {
                    id: b.int(4) as Id,
                    number: b.text(1),
                    kind: [Outgoing, Incoming, Missed, Rejected][b.int(1) as usize],
                    time: b.int(8),
                    seconds: b.int(4) as u32,
                    unseen: b.int(1) == 1,
                };
                put(&mut model.calls, call, |c| c.id);
            }
            7 => {
                let ids = b.ids();
                model.calls.retain(|c| !ids.contains(&c.id));
            }
            8 => model.calls.iter_mut().for_each(|c| c.unseen = false),
            9 => {
                model.settings = Settings {
                    language: [Language::English, Language::Korean][b.int(1) as usize],
                    large_text: b.int(1) == 1,
                    theme: [Theme::Light, Theme::Dark, Theme::Terminal][b.int(1) as usize],
                    clock_24h: b.int(1) == 1,
                    utc_offset_minutes: b.int(2) as u16 as i16,
                }
            }
            10 => {
                let (enabled, interval_minutes) = (b.int(1) == 1, b.int(2) as u16);
                let (sent, time) = (b.int(1) == 1, b.int(8));
                model.sharing = Sharing {
                    enabled,
                    interval_minutes,
                    last_tried: sent.then_some(time),
                    last_sent: None,
                    recipients: b.ids(),
                };
            }
            14 => {
                let (enabled, interval_minutes) = (b.int(1) == 1, b.int(2) as u16);
                model.sharing = Sharing {
                    enabled,
                    interval_minutes,
                    last_tried: b.time(),
                    last_sent: b.time(),
                    recipients: b.ids(),
                };
            }
            11 => model.next = model.next.max(b.int(4) as Id),
            12 => {
                model.recovered = b.int(1) == 1;
                b.int(8);
            }
            13 => model.home = Some(b.int(2) as u16),
            tag => panic!("tag {tag}"),
        }
    }
}

struct Layout {
    header: usize,
    /// The sectors and body of each frame in use.
    frames: Vec<(Range<usize>, Vec<u8>)>,
}

fn layout(image: &[u8]) -> Layout {
    let generation = |region: usize| {
        let sector = &image[(1 + region * REGION) * 512..];
        (sector[0] == 0xFF).then(|| Bytes(&sector[8..]).int(8))
    };
    let header = 1 + (generation(1) > generation(0)) as usize * REGION;
    let mut frames = vec![];
    let mut at = header + 1;
    let first = image[header * 512 + 8..][..8].to_vec();
    while at < header + REGION {
        let frame = &image[at * 512..];
        let sequence = Bytes(&frame[16..]).int(4) as usize;
        if frame[..4] != *b"\xFFLJ1" || frame[8..16] != first || sequence != frames.len() {
            break;
        }
        let body = Bytes(&frame[20..]).int(4) as usize;
        let end = at + (28 + body).div_ceil(512);
        frames.push((at..end, frame[28..28 + body].to_vec()));
        at = end;
    }
    Layout { header, frames }
}

impl Layout {
    /// The contents without the frame `lost`.
    fn without(&self, lost: Option<usize>) -> Model {
        let mut model = Model::small();
        for (n, (_, body)) in self.frames.iter().enumerate() {
            if Some(n) != lost {
                replay(&mut model, body);
            }
            // Without a lost deletion there can be more than the documented
            // limits. What was saved first goes.
            let contacts = model.contacts.iter();
            let contacts: usize = contacts.map(|c| 7 + c.name.len() + c.number.len()).sum();
            let size = |messages: &[Message]| -> usize {
                let sizes = messages.iter().map(|m| 17 + m.number.len() + m.text.len());
                sizes.sum()
            };
            while contacts + size(&model.messages) > 54_804 {
                assert!(lost.is_some());
                model.messages.remove(0);
            }
            let size = |calls: &[CallRecord]| calls.iter().map(|c| 20 + c.number.len()).sum();
            while model.call_bytes < size(&model.calls) {
                assert!(lost.is_some());
                model.calls.remove(0);
            }
        }
        model
    }
}

/// What recovery adds to what could be read.
fn recovered(mut model: Model) -> Model {
    model.recovered = true;
    model.sharing.enabled = false;
    model.sharing.recipients.clear();
    model
}

fn contact(id: Id, number: &str) -> DataRequest {
    DataRequest::SaveContact {
        contact: Contact {
            id,
            name: "New".into(),
            number: number.into(),
        },
    }
}
fn share(enabled: bool, recipients: Vec<Id>) -> DataRequest {
    DataRequest::SetSharing {
        sharing: Sharing {
            enabled,
            recipients,
            interval_minutes: 60,
            last_tried: None,
            last_sent: None,
        },
    }
}

/// Disks with random contents: one never compacted, others compacted once and
/// twice with a few changes after. None ends in a sharing change. In the second
/// half the service had time to mark the end.
fn disks() -> Vec<(Vec<u8>, Model)> {
    let mut disks = vec![];
    let kinds = [(51, 0, 40), (52, 1, 12), (53, 2, 25)];
    let marked = kinds.map(|(seed, compactions, more)| (seed + 10, compactions, more, true));
    let plain = kinds.map(|(seed, compactions, more)| (seed, compactions, more, false));
    for (seed, compactions, more, idle) in plain.into_iter().chain(marked) {
        let mut rng = Rng(seed);
        let sim = Sim::new(SMALL);
        let mut store = open(&sim).unwrap();
        let mut model = Model::small();
        for number in ["000", "+61491570006", "0491570110"] {
            let request = contact(0, number);
            model.apply(&request);
            ask(&mut store, request);
        }
        let mut seen = 0;
        let mut after = 0;
        let mut header = layout(&sim.image()).header;
        while after < more {
            let request = change(&mut rng, &model, 600);
            let mut next = model.clone();
            next.apply(&request);
            if ask(&mut store, request) != DataReply::Fault(Fault::Full) {
                model = next;
            }
            let now = layout(&sim.image()).header;
            seen += (now != header) as u32;
            header = now;
            after += (seen == compactions) as u32;
        }
        let last = contact(0, "0491570157");
        model.apply(&last);
        assert!(matches!(ask(&mut store, last), DataReply::Id(_)));
        if idle {
            store.idle();
            // An empty change, so that this reader and older builds need no rule.
            assert_eq!(layout(&sim.image()).frames.last().unwrap().1, []);
        }
        disks.push((sim.image(), model));
    }
    disks
}

#[test]
fn the_second_reader_agrees() {
    for (image, model) in disks() {
        let read = layout(&image).without(None);
        assert_eq!(read.view(), model.view());
        let mut store = open(&Sim::from(image)).unwrap();
        assert_eq!(view(&mut store), model.view());
    }
}

/// Damages every sector in use, in one bit of its used part, one bit of its
/// padding, and entirely. Exactly the frame it belongs to is lost.
#[test]
fn one_bad_sector_costs_one_frame() {
    let mut rng = Rng(54);
    for (image, model) in disks() {
        let layout = layout(&image);
        let last = layout.frames.len() - 1;
        let mut lost_something = 0;
        for sector in (0..SMALL).filter(|s| image[s * 512..][..512].iter().any(|b| *b != 0)) {
            let frame = layout.frames.iter().position(|(s, _)| s.contains(&sector));
            let ours = frame.is_some() || sector == 0 || sector == layout.header;
            let used = match frame {
                Some(n) => {
                    let (sectors, body) = &layout.frames[n];
                    (28 + body.len() - (sector - sectors.start) * 512).min(512)
                }
                None => 20,
            };
            for way in 0..6 {
                let mut bad = image.clone();
                let bytes = &mut bad[sector * 512..][..512];
                match way {
                    0..3 => bytes[rng.below(used)] ^= 1 << rng.below(8),
                    3 if used < 512 && used != 20 => {
                        bytes[used + rng.below(512 - used)] ^= 1 << rng.below(8)
                    }
                    3 => continue,
                    4 => bytes.fill(0),
                    _ => bytes.fill_with(|| rng.next() as u8),
                }
                let version = bad[8..12] != image[8..12] && bad[..512] != [0; 512];
                let sim = Sim::from(bad.clone());
                if sector == 0 && version {
                    // Not to be told from another version.
                    let error = open(&sim).unwrap_err();
                    assert!(matches!(error, OpenError::Unsupported | OpenError::Corrupt));
                    assert_eq!(sim.written(), 0);
                    continue;
                }
                let what = format!("sector {sector} way {way} frame {frame:?} of {last}");
                let mut store = open(&sim).expect(&what);
                if !ours || way == 3 || frame == Some(last) {
                    // Old data, padding, or the same as an interrupted write.
                    let lost = frame.filter(|_| ours && way != 3);
                    assert_eq!(view(&mut store), layout.without(lost).view(), "{what}");
                    assert_eq!(sim.written(), 0, "{what}");
                    continue;
                }
                let expected = recovered(layout.without(frame));
                lost_something += (expected.view() != recovered(model.clone()).view()) as u32;
                assert_eq!(view(&mut store), expected.view(), "{what}");
                // The copy went to the other region.
                let region = layout.header * 512..(layout.header + REGION) * 512;
                assert!(sim.image()[region.clone()] == bad[region.clone()], "{what}");
                // It is found again, without another recovery.
                let written = sim.written();
                let mut reopened = open(&sim).unwrap();
                assert_eq!(view(&mut reopened), expected.view(), "{what}");
                assert_eq!(sim.written(), written);
                if way % 2 == 0 {
                    store = reopened;
                }
                // No ID of the lost frame can come back.
                let DataReply::Id(id) = ask(&mut store, contact(0, "000")) else {
                    panic!("{what}")
                };
                assert!(id > model.next + (1 << 18), "{what}");
                // A sound region with older contents must lose its header now, or
                // it could be taken for the current one later.
                let skip = 512 * (sector == 0) as usize;
                let kept = region.start + skip..region.end;
                assert!(sim.image()[kept.clone()] == bad[kept], "{what}");
                let gone = &sim.image()[region.start..][..skip];
                assert!(gone.iter().all(|b| *b == 0), "{what}");
            }
        }
        assert!(lost_something > 40, "{lost_something}");
    }
}

/// The acknowledged end of sharing outlives damage to any one sector.
#[test]
fn sharing_that_ended_stays_off() {
    let setup = |store: &mut Store<Sim>| {
        for number in ["000", "0491570006"] {
            ask(store, contact(0, number));
        }
        ask(store, share(true, vec![1, 2]));
    };
    let ends: [(&str, Vec<DataRequest>); 4] = [
        ("off", vec![share(false, vec![])]),
        ("off with recipients", vec![share(false, vec![1, 2])]),
        (
            "deleted",
            vec![
                DataRequest::DeleteContact { id: 1 },
                DataRequest::DeleteContact { id: 2 },
            ],
        ),
        ("moved", vec![contact(1, "111"), contact(2, "111")]),
    ];
    for (name, requests) in ends {
        let sim = Sim::new(SMALL);
        let mut store = open(&sim).unwrap();
        setup(&mut store);
        for request in requests {
            ask(&mut store, request);
        }
        let image = sim.image();
        let every = [0, 1, 2, 300, 511].map(|at| (at, 0x10_u8));
        for sector in 0..SMALL {
            for (at, flip) in every {
                let mut bad = image.clone();
                bad[sector * 512 + at] ^= flip;
                off(bad, &format!("{name}, sector {sector} byte {at}"));
            }
            let mut bad = image.clone();
            bad[sector * 512..][..512].fill(0);
            off(bad, &format!("{name}, sector {sector} gone"));
        }
    }
    fn off(image: Vec<u8>, what: &str) {
        match open(&Sim::from(image)) {
            Ok(mut store) => assert!(!sharing(&mut store).enabled, "{what}"),
            Err(error) => assert!(what.contains("sector 0 "), "{what}: {error:?}"),
        }
    }
    // One of two recipients removed: the other keeps receiving, or nobody does.
    let sim = Sim::new(SMALL);
    let mut store = open(&sim).unwrap();
    setup(&mut store);
    ask(&mut store, DataRequest::DeleteContact { id: 1 });
    for sector in 1..SMALL {
        let mut bad = sim.image();
        bad[sector * 512 + 30] ^= 4;
        let mut store = open(&Sim::from(bad)).unwrap();
        let sharing = sharing(&mut store);
        assert!(!sharing.recipients.contains(&1), "sector {sector}");
    }
}

/// The second copy fails to be written. It is written as soon as that works.
#[test]
fn the_second_copy_is_made_up_for() {
    let sim = Sim::new(SMALL);
    let mut store = open(&sim).unwrap();
    ask(&mut store, contact(0, "000"));
    ask(&mut store, share(true, vec![1]));
    {
        let mut disk = sim.0.borrow_mut();
        // The first copy takes a write and a flush.
        disk.fail = disk.count + 2..u64::MAX;
        disk.partial = true;
    }
    assert_eq!(ask(&mut store, share(false, vec![])), DataReply::Done);
    ask(&mut store, DataRequest::GetSharing);
    sim.0.borrow_mut().fail = 0..0;
    let count = layout(&sim.image()).frames.len();
    ask(&mut store, DataRequest::GetSharing);
    let image = sim.image();
    let frames = layout(&image).frames;
    assert_eq!(frames.len(), count + 1);
    assert_eq!(frames[count].1, frames[count - 1].1);
    let written = sim.written();
    ask(&mut store, DataRequest::GetSharing);
    assert_eq!(sim.written(), written);
    assert_eq!(view(&mut open(&sim).unwrap()), view(&mut store));
}

fn damaged() -> (Vec<u8>, Model) {
    let (image, _) = disks().swap_remove(1);
    let layout = layout(&image);
    let mut bad = image;
    let lost = layout.frames.len() - 5;
    // In the checksum. Later bytes of a short frame are padding.
    bad[layout.frames[lost].0.start * 512 + 24] ^= 1;
    (bad, recovered(layout.without(Some(lost))))
}

#[test]
fn the_copy_cannot_be_written() {
    let (image, expected) = damaged();
    let sim = Sim::from(image.clone());
    // Find the first write of the recovery, and how many requests it takes.
    let probe = Sim::from(image.clone());
    open(&probe).unwrap();
    let requests = probe.0.borrow().count;
    let mut late = 0;
    for from in 0..requests {
        let sim = Sim::from(image.clone());
        sim.0.borrow_mut().fail = from..u64::MAX;
        sim.0.borrow_mut().partial = from % 2 == 0;
        match open(&sim) {
            // The disk could not be read.
            Err(error) => {
                assert_eq!(error, OpenError::Storage);
                assert_eq!(sim.written(), 0);
                sim.0.borrow_mut().fail = 0..0;
            }
            Ok(mut store) => {
                late += 1;
                assert_eq!(view(&mut store), expected.view());
                let refused = DataReply::Fault(Fault::Storage);
                assert_eq!(ask(&mut store, contact(0, "000")), refused);
                let ack = DataRequest::AcknowledgeRecovery;
                assert_eq!(ask(&mut store, ack.clone()), refused);
                assert_eq!(view(&mut store), expected.view());
                // The disk works again. Being idle must not touch what is damaged.
                sim.0.borrow_mut().fail = 0..0;
                store.idle();
                let mut model = expected.clone();
                model.apply(&ack);
                assert_eq!(ask(&mut store, ack), DataReply::Done);
                assert_eq!(view(&mut store), model.view());
                let start = layout(&image).header * 512;
                let region = start..start + REGION * 512;
                assert!(sim.image()[region.clone()] == image[region], "from {from}");
                assert_eq!(view(&mut open(&sim).unwrap()), model.view());
                continue;
            }
        }
        assert_eq!(view(&mut open(&sim).unwrap()), expected.view());
    }
    assert!(late >= 4, "{late}");
    // Through the service, which clients talk to.
    sim.0.borrow_mut().fail = requests - 1..u64::MAX;
    let mut service = Service::new(|| Some(sim.clone()));
    let list = DataRequest::ListContacts { offset: 0 }.encode().unwrap();
    let (reply, _) = answer(&mut service, Program::Ui, &list);
    assert!(matches!(reply, DataReply::Contacts { .. }));
}

/// Power is cut at every step of a recovery and of the changes after it.
#[test]
fn a_recovery_survives_power_cuts() {
    let (image, expected) = damaged();
    let mut rng = Rng(55);
    let mut acked = expected.clone();
    acked.apply(&DataRequest::AcknowledgeRecovery);
    let mut results = [0; 2];
    for step in 0.. {
        let mut done = false;
        for _ in 0..6 {
            let sim = Sim::from(image.clone());
            sim.0.borrow_mut().fail = step..u64::MAX;
            sim.0.borrow_mut().partial = true;
            if let Ok(mut store) = open(&sim) {
                let reply = ask(&mut store, DataRequest::AcknowledgeRecovery);
                done = reply == DataReply::Done;
            }
            sim.cut_power(&mut rng);
            let seen = view(&mut open(&sim).unwrap());
            let after = seen == acked.view();
            assert!(after || !done && seen == expected.view(), "step {step}");
            results[after as usize] += 1;
        }
        if done {
            break;
        }
    }
    assert!(results[0] > 20 && results[1] > 0, "{results:?}");
}

/// Recovery, use past several compactions, and a second recovery.
#[test]
fn life_goes_on_after_a_recovery() {
    let (image, mut model) = damaged();
    let sim = Sim::from(image);
    let mut rng = Rng(56);
    for round in 0..3 {
        let mut store = open(&sim).unwrap();
        assert!(health(&mut store).0);
        model.recovered = true;
        assert_eq!(view(&mut store), model.view());
        // Later IDs differ from the model's by the jump.
        let DataReply::Id(id) = ask(&mut store, contact(0, "000")) else {
            panic!()
        };
        assert!(id > model.next);
        model.next = id;
        model.apply(&contact(0, "000"));
        for _ in 0..600 {
            let request = change(&mut rng, &model, 300);
            let mut next = model.clone();
            let expected = next.apply(&request);
            let reply = ask(&mut store, request);
            if reply != DataReply::Fault(Fault::Full) {
                assert_eq!(reply, expected);
                model = next;
            }
            if rng.below(20) == 0 {
                store = open(&sim).unwrap();
                assert_eq!(view(&mut store), model.view());
            }
        }
        for _ in 0..2 {
            let last = contact(0, "0491570157");
            model.apply(&last);
            ask(&mut store, last);
        }
        let layout = layout(&sim.image());
        let lost = layout.frames.len() - 2;
        sim.0.borrow_mut().visible[layout.frames[lost].0.start * 512] ^= 1;
        model = recovered(layout.without(Some(lost)));
        assert!(round < 3);
    }
}

/// A lost deletion can bring back more than fits. The oldest items give way.
#[test]
fn a_lost_deletion_does_not_overfill() {
    let sim = Sim::new(SMALL);
    let mut store = open(&sim).unwrap();
    let message = |time| DataRequest::SaveMessage {
        message: Message {
            id: 0,
            number: "000".into(),
            // One sector each, so both fillings fit in a region.
            text: "a".repeat(464),
            time,
            state: MessageState::Sent,
        },
    };
    let mut times = KNOWN..;
    let mut fill = |store: &mut Store<Sim>| {
        let mut saved = 0;
        while let DataReply::Id(_) = ask(store, message(times.next().unwrap())) {
            saved += 1;
        }
        saved
    };
    let first = fill(&mut store);
    ask(&mut store, contact(0, "000"));
    let all = DataRequest::DeleteThread {
        number: "000".into(),
    };
    ask(&mut store, all);
    let deletion = layout(&sim.image()).frames.len() - 1;
    let header = layout(&sim.image()).header;
    let second = fill(&mut store);
    let layout = layout(&sim.image());
    assert_eq!(layout.header, header, "no compaction may hide the deletion");
    let mut bad = sim.image();
    bad[layout.frames[deletion].0.start * 512 + 30] ^= 1;
    let kept = messages(&mut open(&Sim::from(bad)).unwrap(), "000");
    assert!(first > 50 && second > 50 && kept.len() >= second);
    let newest: Vec<_> = kept.iter().map(|m| m.time).collect();
    assert!(newest.is_sorted_by(|a, b| a > b));
    let written = messages(&mut store, "000");
    assert_eq!(kept[..second], written[..]);
}

#[test]
fn random_corruption_never_panics() {
    let mut rng = Rng(61);
    let mut opened = 0;
    for (image, _) in disks() {
        for _ in 0..1500 {
            let mut bad = image.clone();
            for _ in 0..1 + rng.below(4) {
                // Mostly in the first sectors of each region, where the structure is.
                let sector = [rng.below(12), 257 + rng.below(12), rng.below(SMALL)][rng.below(3)];
                let at = sector * 512 + rng.below(512);
                match rng.below(3) {
                    0 => bad[at] = rng.next() as u8,
                    1 => bad[at..(at + 600).min(SMALL * 512)].fill(rng.next() as u8),
                    _ => {
                        let from = rng.below(SMALL) * 512;
                        bad.copy_within(from..from + 512, sector * 512);
                    }
                }
            }
            let disk = Sim::from(bad.clone());
            match open(&disk) {
                Err(_) => assert!(disk.image() == bad),
                Ok(mut store) => {
                    opened += 1;
                    let seen = view(&mut store);
                    assert_eq!(view(&mut open(&disk).unwrap()), seen);
                    if seen.recovered {
                        assert!(!seen.sharing.enabled);
                    }
                    ask(&mut store, contact(0, "000"));
                }
            }
        }
    }
    assert!(opened > 3000, "{opened}");
}

/// Only a disk that carries our own marks is repaired.
#[test]
fn a_damaged_foreign_disk_is_never_written() {
    let (image, _) = disks().swap_remove(0);
    // Another version whose magic is damaged as well.
    for version in [2_u32, 3, 77, u32::MAX] {
        let mut other = image.clone();
        other[0] ^= 1;
        other[8..12].copy_from_slice(&version.to_le_bytes());
        let sim = Sim::from(other);
        assert_eq!(open(&sim).unwrap_err(), OpenError::Corrupt);
        assert_eq!(sim.written(), 0);
    }
    // Our marks inside somebody else's data.
    let mut rng = Rng(62);
    let mut other = image.clone();
    for (n, sector) in other.chunks_mut(512).enumerate() {
        if n < 2 {
            sector.fill_with(|| rng.next() as u8);
        }
    }
    let sim = Sim::from(other);
    assert_eq!(open(&sim).unwrap_err(), OpenError::Corrupt);
    assert_eq!(sim.written(), 0);
}

/// The highest ID may be mentioned only in the frame that is lost and in the
/// region before.
#[test]
fn ids_of_the_region_before_count() {
    let sim = with_record(&[11, 0x40, 0x4B, 0x4C, 0]);
    let mut store = open(&sim).unwrap();
    while layout(&sim.image()).header == 1 {
        let set = |code| DataRequest::SetHomeCountry { code };
        ask(&mut store, set(61));
        ask(&mut store, set(82));
    }
    let layout = layout(&sim.image());
    let mut bad = sim.image();
    bad[layout.frames[0].0.start * 512 + 30] ^= 1;
    let mut store = open(&Sim::from(bad)).unwrap();
    assert!(health(&mut store).0);
    let DataReply::Id(id) = ask(&mut store, contact(0, "000")) else {
        panic!()
    };
    assert!(id > 5_000_000);
}

/// A compaction is abandoned, the messages are deleted, and a shorter
/// compaction takes its place. Neither what the first left in the spare region nor
/// what the second did not overwrite may bring messages back.
#[test]
fn an_abandoned_compaction_is_not_recovered() {
    let message = |id, number: &str, text: String| DataRequest::SaveMessage {
        message: Message {
            id,
            number: number.into(),
            text,
            time: KNOWN + 1,
            state: MessageState::Sent,
        },
    };
    let toggle = |n: usize| DataRequest::SetMessageState {
        id: 1,
        state: [MessageState::Sent, MessageState::Delivered][n % 2],
    };
    // Damage to each sector gives what the frames in use say, and no more.
    let check = |image: &[u8]| {
        let layout = layout(image);
        let sectors = layout.frames.iter().map(|(s, _)| s.start);
        for (n, at) in [layout.header].into_iter().chain(sectors).enumerate() {
            let mut bad = image.to_vec();
            bad[at * 512 + 9] ^= 1;
            let lost = n.checked_sub(1);
            let mut store = open(&Sim::from(bad)).unwrap();
            let read = layout.without(lost);
            let last = lost == Some(layout.frames.len() - 1);
            let expected = if last { read } else { recovered(read) };
            assert!(view(&mut store) == expected.view(), "sector {at}");
        }
    };
    let sim = Sim::new(SMALL);
    let mut store = open(&sim).unwrap();
    for n in 0..142 {
        let number = if n < 102 { "000" } else { "111" };
        ask(&mut store, message(0, number, "a".repeat(300)));
    }
    let large = message(142, "111", "글".repeat(600));
    for n in 0.. {
        let copy = Sim::from(sim.image());
        ask(&mut open(&copy).unwrap(), large.clone());
        if copy.written() > 10 {
            break;
        }
        ask(&mut store, toggle(n));
    }
    let image = sim.image();
    let mut abandoned = 0;
    for at in 0..8 {
        let sim = Sim::from(image.clone());
        let mut store = open(&sim).unwrap();
        let count = sim.0.borrow().count;
        sim.0.borrow_mut().fail = count + at..count + at + 1;
        let reply = ask(&mut store, large.clone());
        if reply != DataReply::Fault(Fault::Storage) {
            continue;
        }
        if layout(&sim.image()).header != layout(&image).header {
            // The change failed after its compaction.
            continue;
        }
        abandoned += 1;
        for number in ["000", "111"] {
            let number = number.into();
            let deleted = ask(&mut store, DataRequest::DeleteThread { number });
            assert_eq!(deleted, DataReply::Done);
        }
        let change = |n: usize| DataRequest::SetHomeCountry {
            code: [61, 82][n % 2],
        };
        ask(&mut store, change(0));
        check(&sim.image());
        let before = layout(&sim.image()).header;
        let mut n = 1;
        while layout(&sim.image()).header == before {
            ask(&mut store, change(n));
            n += 1;
        }
        ask(&mut store, change(n));
        ask(&mut store, change(n + 1));
        check(&sim.image());
    }
    assert!(abandoned >= 4, "{abandoned}");
}

/// Damage to the newest change, sector by sector, once the service was idle.
#[test]
fn a_lost_last_change_is_noticed() {
    let message = |time, length| DataRequest::SaveMessage {
        message: Message {
            id: 0,
            number: "000".into(),
            text: "a".repeat(length),
            time,
            state: MessageState::ReceivedUnread,
        },
    };
    // Whether the disk had been closed and opened, and by what the end is marked.
    for (reopened, length) in [(false, 9), (false, 600), (true, 9), (true, 600)] {
        let sim = Sim::new(SMALL);
        let mut store = open(&sim).unwrap();
        ask(&mut store, message(1, 9));
        store.idle();
        ask(&mut store, message(2, length));
        if reopened {
            // Killed before it was idle. The next start makes up for it.
            store = open(&sim).unwrap();
        }
        let ended = sim.image();
        store.idle();
        let marked = sim.image();
        assert_eq!(
            layout(&ended).frames.len() + 1,
            layout(&marked).frames.len()
        );
        let (sectors, _) = layout(&ended).frames.last().unwrap().clone();
        for sector in sectors {
            for (image, noticed) in [(&ended, false), (&marked, true)] {
                let mut bad = image.clone();
                bad[sector * 512 + 20] ^= 1;
                let mut store = open(&Sim::from(bad)).unwrap();
                assert_eq!(messages(&mut store, "000").len(), 1);
                assert_eq!(health(&mut store).0, noticed);
            }
        }
        // Without its marker the change is only unprotected, however that is lost.
        let at = layout(&marked).frames.last().unwrap().0.start * 512;
        for byte in 0..28 {
            let mut bad = marked.clone();
            bad[at + byte] ^= 0x10;
            let mut store = open(&Sim::from(bad)).unwrap();
            assert_eq!(messages(&mut store, "000").len(), 2);
            assert!(!health(&mut store).0);
        }
    }
}

/// The marker takes one write and one flush after a change, and nothing else.
#[test]
fn being_idle_costs_nothing_without_changes() {
    let sim = Sim::new(SMALL);
    let mut store = open(&sim).unwrap();
    let requests = |sim: &Sim| sim.0.borrow().count;
    let mut frames = 0;
    for round in 0..40 {
        let before = requests(&sim);
        store.idle();
        assert_eq!(requests(&sim), before, "round {round}");
        ask(&mut store, contact(0, "000"));
        let before = requests(&sim);
        store.idle();
        assert_eq!(requests(&sim), before + 2);
        // The next change takes its place, also after a restart.
        frames += 1;
        assert_eq!(layout(&sim.image()).frames.len(), frames + 1);
        if round % 4 == 0 {
            store = open(&sim).unwrap();
        }
    }
    // A sharing change has its copy already.
    ask(&mut store, share(true, vec![1]));
    let before = requests(&sim);
    store.idle();
    assert_eq!(requests(&sim), before);
}

/// Changes until the region is full: there is always room for the marker.
#[test]
fn the_end_of_a_region_is_marked_too() {
    for length in [9, 600, 1200] {
        let sim = Sim::new(SMALL);
        let mut store = open(&sim).unwrap();
        ask(&mut store, contact(0, "000"));
        let mut headers = vec![];
        while headers.len() < 4 {
            let name = ["a", "b"][headers.len() % 2];
            let text = name.repeat(length.min(600));
            let message = Message {
                id: 0,
                number: "000".into(),
                text,
                time: KNOWN + 1,
                state: MessageState::Sent,
            };
            ask(&mut store, DataRequest::SaveMessage { message });
            let number = "000".into();
            ask(&mut store, DataRequest::DeleteThread { number });
            store.idle();
            let layout = layout(&sim.image());
            assert_eq!(layout.frames.last().unwrap().1, []);
            headers.dedup();
            if headers.last() != Some(&layout.header) {
                headers.push(layout.header);
            }
        }
    }
}

/// A marker that cannot be written is tried again, and never reported.
#[test]
fn a_failed_marker_harms_nothing() {
    for (at, width, partial) in [(0, 1, false), (0, 1, true), (1, 1, false), (0, 9, true)] {
        let sim = Sim::new(SMALL);
        let mut store = open(&sim).unwrap();
        ask(&mut store, contact(0, "000"));
        {
            let mut disk = sim.0.borrow_mut();
            disk.fail = disk.count + at..disk.count + at + width;
            disk.partial = partial;
        }
        store.idle();
        let copy = Sim::from(sim.image());
        assert_eq!(view(&mut open(&copy).unwrap()), {
            sim.0.borrow_mut().fail = 0..0;
            view(&mut store)
        });
        store.idle();
        assert_eq!(layout(&sim.image()).frames.last().unwrap().1, []);
        // A change that fails takes the marker with it, but not for long.
        let count = sim.0.borrow().count;
        sim.0.borrow_mut().fail = count + 1..count + 2;
        let refused = DataReply::Fault(Fault::Storage);
        assert_eq!(ask(&mut store, contact(0, "111")), refused);
        store.idle();
        assert_eq!(layout(&sim.image()).frames.last().unwrap().1, []);
        ask(&mut store, contact(0, "111"));
        assert_eq!(contacts(&mut open(&sim).unwrap()).len(), 2);
    }
}
