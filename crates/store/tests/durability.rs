mod common;
use common::*;
use littleos_proto::*;
use littleos_store::{MIN_SECTORS, OpenError, Store};

const SMALL: usize = MIN_SECTORS as usize;

fn full(reply: &DataReply) -> bool {
    *reply == DataReply::Fault(Fault::Full)
}
fn storage(reply: &DataReply) -> bool {
    *reply == DataReply::Fault(Fault::Storage)
}
/// Runs a change against both. Nothing may be dropped except by an honest `Full`.
fn step(store: &mut Store<Sim>, model: &mut Model, request: DataRequest) {
    let mut next = model.clone();
    let expected = next.apply(&request);
    let reply = ask(store, request);
    if !full(&reply) {
        assert_eq!(reply, expected);
        *model = next;
    }
}

/// Cuts power after every sector write and flush of a run that compacts several
/// times. Unflushed writes are lost, kept, or a random mix with torn sectors.
#[test]
fn every_acknowledged_change_survives_a_cut_at_every_write() {
    for seed in [11, 12, 13] {
        let mut rng = Rng(seed);
        let sim = Sim::new(SMALL);
        sim.0.borrow_mut().events = Some(vec![]);
        let mut store = open(&sim).unwrap();
        let mut model = Model::small();
        // states[n] holds after n changes.
        let mut states = vec![model.clone()];
        let switches = |sim: &Sim| {
            let events = &sim.0.borrow().events;
            let headers = events
                .iter()
                .flatten()
                .filter(|e| matches!(e, Event::Write(1 | 257, data) if data[0] != 0));
            headers.count()
        };
        // The first header comes from formatting.
        while switches(&sim) < 4 {
            let n = states.len();
            let request = change(&mut rng, &model, 600);
            step(&mut store, &mut model, request);
            states.push(model.clone());
            sim.0
                .borrow_mut()
                .events
                .as_mut()
                .unwrap()
                .push(Event::Acked(n));
            // Now and then nothing else is waiting, or the service restarts.
            if rng.below(2) == 0 {
                store.idle();
            }
            if rng.below(6) == 0 {
                store = open(&sim).unwrap();
            }
        }
        let events = sim.0.borrow_mut().events.take().unwrap();
        let views: Vec<View> = states.iter().map(Model::view).collect();
        let cut = Sim::new(SMALL);
        let mut acked = 0;
        let mut newer = 0;
        for event in &events {
            {
                let mut disk = cut.0.borrow_mut();
                match event {
                    Event::Write(sector, data) => disk.pending.push((*sector, **data)),
                    Event::Flush => {
                        for (sector, data) in std::mem::take(&mut disk.pending) {
                            disk.durable[sector * 512..][..512].copy_from_slice(&data);
                        }
                    }
                    Event::Acked(n) => {
                        acked = *n;
                        continue;
                    }
                }
            }
            // Every combination of lost, kept and torn, or a sample of them if there
            // are many. Reordering is a later write kept and an earlier one lost.
            let count = cut.0.borrow().pending.len() as u32;
            for way in 0..3_usize.pow(count.min(3)) + 2 * (count > 3) as usize {
                let mut image = cut.0.borrow().durable.clone();
                for (n, (sector, data)) in cut.0.borrow().pending.iter().enumerate() {
                    let fate = match way {
                        0 => 0,
                        1 if count > 3 => 1,
                        _ if n < 3 => way / 3_usize.pow(n as u32) % 3,
                        _ => rng.below(3),
                    };
                    let keep = [0, 512, rng.below(513)][fate];
                    image[sector * 512..][..keep].copy_from_slice(&data[..keep]);
                }
                let after = Sim::from(image);
                let mut store = open(&after).expect("a power cut must not lose the disk");
                let seen = view(&mut store);
                let next = views.get(acked + 1);
                assert!(
                    seen == views[acked] || Some(&seen) == next,
                    "after change {acked}"
                );
                newer += (seen != views[acked]) as u32;
                // It still works, and does not reuse an acknowledged ID.
                let contact = Contact {
                    id: 0,
                    name: "New".into(),
                    number: "000".into(),
                };
                match ask(&mut store, DataRequest::SaveContact { contact }) {
                    DataReply::Id(id) => assert!(id >= states[acked].next),
                    reply => assert!(full(&reply)),
                }
            }
        }
        assert!(
            newer > 50,
            "some cuts must fall between durable and acknowledged"
        );
    }
}

/// Crash, recover, continue, many times over on one disk, with random I/O errors.
/// Catches leftovers of an earlier attempt being taken for current data.
#[test]
fn repeated_crashes_and_errors() {
    for seed in 21..27 {
        let mut rng = Rng(seed);
        let sim = Sim::new(SMALL);
        let mut model = Model::small();
        for _ in 0..150 {
            let mut store = open(&sim).unwrap();
            // Failed changes whose outcome on disk is unknown until the next success.
            let mut unknown: Vec<Model> = vec![];
            for _ in 0..rng.below(60) {
                if rng.below(12) == 0 {
                    let mut disk = sim.0.borrow_mut();
                    let start = disk.count + rng.below(4) as u64;
                    disk.fail = start..start + 1 + rng.below(6) as u64;
                    disk.partial = rng.below(2) == 0;
                }
                let request = change(&mut rng, &model, 300);
                let mut next = model.clone();
                let expected = next.apply(&request);
                let reply = ask(&mut store, request);
                if storage(&reply) {
                    assert_ne!(model, next);
                    unknown.push(next);
                } else if !full(&reply) {
                    assert_eq!(reply, expected);
                    if next != model {
                        unknown.clear();
                    }
                    model = next;
                }
                if rng.below(8) == 0 {
                    assert_eq!(view(&mut store), model.view());
                }
                if rng.below(3) == 0 {
                    store.idle();
                }
            }
            // Cut in the middle of one more change.
            let request = change(&mut rng, &model, 300);
            let mut next = model.clone();
            next.apply(&request);
            let start = sim.0.borrow().count + rng.below(5) as u64;
            sim.0.borrow_mut().fail = start..u64::MAX;
            let reply = ask(&mut store, request);
            if storage(&reply) {
                unknown.push(next);
            } else if !full(&reply) {
                model = next;
            }
            // Only the service stops, or the power goes as well. What a restarted
            // service has read must not disappear with a later cut.
            if rng.below(2) == 0 {
                sim.0.borrow_mut().fail = 0..0;
                let seen = view(&mut open(&sim).unwrap());
                sim.cut_power(&mut rng);
                assert_eq!(view(&mut open(&sim).unwrap()), seen);
            } else {
                sim.cut_power(&mut rng);
            }
            let seen = view(&mut open(&sim).unwrap());
            if seen != model.view() {
                let found = unknown.into_iter().find(|m| m.view() == seen);
                model = found.expect("neither the acknowledged state nor a failed change");
            }
        }
    }
}

/// A disk that is about to compact, reached by random changes.
fn nearly_full(rng: &mut Rng) -> (Vec<u8>, Model) {
    let sim = Sim::new(SMALL);
    let mut store = open(&sim).unwrap();
    let mut model = Model::small();
    while sim.image()[240 * 512..257 * 512].iter().all(|b| *b == 0) {
        let request = change(rng, &model, 300);
        step(&mut store, &mut model, request);
    }
    (sim.image(), model)
}

/// One to five disk requests fail, at every position around a compaction.
#[test]
fn an_io_error_changes_nothing() {
    let (image, start) = nearly_full(&mut Rng(31));
    let run = |fail: std::ops::Range<u64>, partial: bool| {
        let mut rng = Rng(32);
        let sim = Sim::from(image.clone());
        let mut store = open(&sim).unwrap();
        {
            let mut disk = sim.0.borrow_mut();
            disk.count = 0;
            disk.fail = fail.clone();
            disk.partial = partial;
        }
        let mut model = start.clone();
        let mut errors = 0;
        for _ in 0..60 {
            let request = change(&mut rng, &model, 300);
            let mut next = model.clone();
            let expected = next.apply(&request);
            let sender = request.allowed()[0];
            let (reply, notices) = store.handle(sender, request);
            if storage(&reply) {
                errors += 1;
                assert_eq!(notices, vec![]);
                assert_eq!(view(&mut store), model.view());
                // The disk works again, so the failed change must already be undone there.
                if !fail.contains(&sim.0.borrow().count) {
                    let copy = Sim::from(sim.image());
                    assert_eq!(view(&mut open(&copy).unwrap()), model.view());
                }
            } else if !full(&reply) {
                assert_eq!(reply, expected);
                model = next;
            }
        }
        sim.0.borrow_mut().fail = 0..0;
        assert_eq!(view(&mut store), model.view());
        assert_eq!(view(&mut open(&sim).unwrap()), model.view());
        (sim.0.borrow().count, errors)
    };
    let (requests, _) = run(0..0, false);
    assert_eq!(run(0..0, false).1, 0);
    let mut errors = 0;
    for at in 0..requests {
        errors += run(at..at + 1, at % 2 == 0).1;
        run(at..at + 5, at % 2 == 1);
    }
    assert!(errors as u64 > requests / 2);
}

/// A compaction fails at each step in turn. Neither its header nor its frames may
/// be taken for current data later, when the state has shrunk by a whole frame.
#[test]
fn an_abandoned_compaction_leaves_nothing_behind() {
    let message = |id, number: &str, text: String| DataRequest::SaveMessage {
        message: Message {
            id,
            number: number.into(),
            text,
            time: KNOWN + 1,
            state: MessageState::Sent,
        },
    };
    let toggle = |model: &Model| {
        let states = [MessageState::Sent, MessageState::Delivered];
        let state = states[(model.messages[0].state == states[0]) as usize];
        DataRequest::SetMessageState { id: 1, state }
    };
    let sim = Sim::new(SMALL);
    let mut store = open(&sim).unwrap();
    let mut model = Model::small();
    // The first 102 fill one snapshot frame to its last sector, the rest a second.
    for n in 0..142 {
        let number = if n < 102 { "000" } else { "111" };
        step(&mut store, &mut model, message(0, number, "a".repeat(300)));
    }
    // Stop when a large change no longer fits but a small one does.
    let large = message(142, "111", "글".repeat(600));
    loop {
        let copy = Sim::from(sim.image());
        ask(&mut open(&copy).unwrap(), large.clone());
        if copy.written() > 10 {
            break;
        }
        let request = toggle(&model);
        step(&mut store, &mut model, request);
    }
    let image = sim.image();
    let mut failures = 0;
    for at in 0..12 {
        for (width, partial) in [(1, false), (1, true), (2, false), (2, true)] {
            let sim = Sim::from(image.clone());
            let mut model = model.clone();
            let mut store = open(&sim).unwrap();
            {
                let mut disk = sim.0.borrow_mut();
                disk.fail = disk.count + at..disk.count + at + width;
                disk.partial = partial;
            }
            if storage(&ask(&mut store, large.clone())) {
                failures += 1;
            } else {
                model.apply(&large);
            }
            sim.0.borrow_mut().fail = 0..0;
            let check = |store: &mut Store<Sim>, model: &mut Model, request: DataRequest| {
                step(store, model, request);
                sim.cut_power(&mut Rng(at + 71));
                *store = open(&sim).unwrap();
                assert!(view(store) == model.view(), "failure at {at}");
            };
            let request = toggle(&model);
            check(&mut store, &mut model, request);
            check(
                &mut store,
                &mut model,
                DataRequest::DeleteThread {
                    number: "111".into(),
                },
            );
            // Cut power at every step of the next change, until one has compacted.
            // Just after the switch, only stale frames follow the snapshot.
            for change in 0..8 {
                let request = toggle(&model);
                let mut next = model.clone();
                next.apply(&request);
                for step in 0..10 {
                    let copy = Sim::from(sim.image());
                    let mut store = open(&copy).unwrap();
                    let count = copy.0.borrow().count;
                    copy.0.borrow_mut().fail = count + step..u64::MAX;
                    ask(&mut store, request.clone());
                    copy.cut_power(&mut Rng(step + 81));
                    let seen = view(&mut open(&copy).unwrap());
                    let good = seen == model.view() || seen == next.view();
                    assert!(good, "failure at {at}, change {change}, cut at {step}");
                }
                check(&mut store, &mut model, request);
            }
        }
    }
    assert!(failures >= 20, "{failures}");
}

#[test]
fn an_error_while_opening_is_not_corruption() {
    let (sim, model) = sample();
    let before = sim.image();
    sim.0.borrow_mut().count = 0;
    open(&sim).unwrap();
    let requests = sim.0.borrow().count;
    assert!(requests > 3);
    for at in 0..requests {
        sim.0.borrow_mut().count = 0;
        sim.0.borrow_mut().fail = at..at + 1;
        assert_eq!(open(&sim).unwrap_err(), OpenError::Storage);
        assert!(sim.image() == before);
    }
    sim.0.borrow_mut().fail = 0..0;
    assert_eq!(view(&mut open(&sim).unwrap()), model.view());
}

/// A used disk that has compacted and then appended a little.
fn sample() -> (Sim, Model) {
    let sim = Sim::new(SMALL);
    let mut store = open(&sim).unwrap();
    let mut model = Model::small();
    let mut rng = Rng(41);
    let mut compacted = false;
    let mut after = 0;
    while after < 6 {
        let request = change(&mut rng, &model, 20);
        let before = sim.written();
        step(&mut store, &mut model, request);
        let wrote = sim.written() - before;
        compacted |= wrote > 3;
        after += (compacted && wrote > 0) as u32;
    }
    (sim, model)
}

#[test]
fn only_a_blank_disk_is_formatted() {
    let blank = Sim::new(SMALL);
    let mut store = open(&blank).unwrap();
    assert_eq!(view(&mut store), Model::small().view());
    // One set bit anywhere that is not our own format means the disk holds something.
    for at in [0, 511, 512, 5000, SMALL * 512 - 1] {
        let mut image = vec![0; SMALL * 512];
        image[at] = 0x55;
        let disk = Sim::from(image);
        assert_eq!(open(&disk).unwrap_err(), OpenError::Corrupt);
        assert_eq!(disk.written(), 0);
    }
    let small = Sim::new(SMALL - 1);
    assert_eq!(open(&small).unwrap_err(), OpenError::TooSmall);
    assert_eq!(small.written(), 0);
}

#[test]
fn every_other_version_is_refused_untouched() {
    let (sim, _) = sample();
    for version in (0..70_000).filter(|v| *v != 1).chain([u32::MAX]) {
        let mut image = if version < 40 {
            sim.image()
        } else {
            vec![0; SMALL * 512]
        };
        image[..8].copy_from_slice(b"LittleOS");
        image[8..12].copy_from_slice(&version.to_le_bytes());
        if version > 300 && version % 97 != 0 {
            continue;
        }
        let disk = Sim::from(image);
        let error = open(&disk).map(|_| ());
        if version > 0 {
            assert_eq!(error, Err(OpenError::Unsupported));
        } else {
            assert_eq!(error, Err(OpenError::Corrupt));
        }
        assert_eq!(disk.written(), 0);
    }
}

/// Every combination of kept lengths of the two sectors that formatting writes.
#[test]
fn an_interrupted_format_is_finished() {
    let done = Sim::new(SMALL);
    open(&done).unwrap();
    let done = done.image();
    assert!(done[1024..].iter().all(|b| *b == 0));
    for first in (0..=40).chain([512]) {
        for second in (0..=40).chain([512]) {
            let mut image = vec![0; SMALL * 512];
            image[..first].copy_from_slice(&done[..first]);
            image[512..512 + second].copy_from_slice(&done[512..512 + second]);
            let disk = Sim::from(image);
            open(&disk).unwrap();
            assert!(disk.image() == done);
        }
    }
}

/// The bytes promised by docs/architecture/storage-format.md. Never edit these
/// for version 1: disks in use depend on them.
#[test]
fn golden_bytes() {
    let sim = Sim::new(SMALL);
    let mut store = open(&sim).unwrap();
    let contact = Contact {
        id: 0,
        name: "민".into(),
        number: "000".into(),
    };
    ask(&mut store, DataRequest::SaveContact { contact });
    let message = Message {
        id: 0,
        number: "000".into(),
        text: "Hi".into(),
        time: 0x0102,
        state: MessageState::Failed,
    };
    ask(&mut store, DataRequest::SaveMessage { message });
    let hex = |at: usize, len: usize| -> String {
        sim.image()[at..at + len]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    };
    assert_eq!(hex(0, 16), "4c6974746c654f530100000000010000");
    assert_eq!(hex(512, 20), "ff524547494f4e31010000000000000000000000");
    // Frame: magic, kind, generation, sequence, length, checksum, then the record.
    assert_eq!(hex(1024, 20), "ff4c4a3102000000010000000000000000000000");
    assert_eq!(hex(1024 + 28, 13), "010100000003ebafbc03303030");
    assert_eq!(
        hex(1536 + 28, 22),
        "030200000003303030020100000000000005020048".to_owned() + "69"
    );
}

/// The theme byte was a dark flag at first. Such disks still open.
#[test]
fn settings_written_with_the_dark_flag() {
    for (byte, theme) in [(0, Theme::Light), (1, Theme::Dark), (2, Theme::Terminal)] {
        let sim = with_record(&[9, 1, 0, byte, 1, 88, 2]);
        let read = Settings {
            language: Language::Korean,
            large_text: false,
            theme,
            clock_24h: true,
            utc_offset_minutes: 600,
        };
        assert_eq!(view(&mut open(&sim).unwrap()).settings, read);
    }
    // The checksum is right, so this is not damage but something newer.
    for byte in 3..=255 {
        let sim = with_record(&[9, 1, 0, byte, 1, 88, 2]);
        assert_eq!(open(&sim).unwrap_err(), OpenError::Corrupt);
        assert_eq!(sim.written(), 0);
    }
}

/// A disk written by commit 2463d2c, before health and home country existed:
/// its first sector, and all that is used of its second region.
#[test]
fn a_disk_from_before_health_still_opens() {
    let old = include_bytes!("before_health.img");
    let mut image = vec![0; SMALL * 512];
    image[..512].copy_from_slice(&old[..512]);
    image[257 * 512..][..old.len() - 512].copy_from_slice(&old[512..]);
    let sim = Sim::from(image);
    let mut store = open(&sim).unwrap();
    assert_eq!(sim.written(), 0);
    assert_eq!(health(&mut store), (false, false, None));
    let seen = view(&mut store);
    let names: Vec<_> = seen.contacts.iter().map(|c| (c.id, &*c.name)).collect();
    assert_eq!(names, [(15, "After"), (2, "Sam B"), (1, "민지")]);
    let counts = seen.threads.iter().map(|(t, m)| (t.unread, m.len()));
    assert_eq!(counts.collect::<Vec<_>>(), [(4, 4), (4, 6)]);
    assert_eq!((seen.calls.len(), seen.counts), (1, (8, 1)));
    assert_eq!(seen.settings.theme, Theme::Terminal);
    assert_eq!(seen.sharing.recipients, [2, 1]);
    assert!(seen.sharing.enabled);
    // It was written before sending, so it says no more than that.
    let times = (seen.sharing.last_tried, seen.sharing.last_sent);
    assert_eq!(times, (Some(9), None));
    let home = DataRequest::SetHomeCountry { code: 61 };
    assert_eq!(ask(&mut store, home), DataReply::Done);
    assert_eq!(view(&mut open(&sim).unwrap()), view(&mut store));
}

#[test]
fn golden_bytes_of_health() {
    let mut store = open(&with_record(&[13, 61, 0])).unwrap();
    assert_eq!(health(&mut store), (false, false, Some(61)));
    let mut store = open(&with_record(&[12, 1, 7, 0, 0, 0, 0, 0, 0, 0])).unwrap();
    assert!(health(&mut store).0);
    for bad in [&[13, 0, 0][..], &[12, 2, 7, 0, 0, 0, 0, 0, 0, 0], &[15]] {
        let sim = with_record(bad);
        assert_eq!(open(&sim).unwrap_err(), OpenError::Corrupt);
    }
}

/// Tag 10 was one time, written before sending. Tag 14 has both.
#[test]
fn golden_bytes_of_sharing() {
    let old = [10, 1, 30, 0, 1, 9, 0, 0, 0, 0, 0, 0, 0, 1, 0, 1, 0, 0, 0];
    let mut store = open(&with_record(&old)).unwrap();
    let mut expected = Sharing {
        enabled: true,
        recipients: vec![1],
        interval_minutes: 30,
        last_tried: Some(9),
        last_sent: None,
    };
    assert_eq!(sharing(&mut store), expected);
    let mut new = vec![14, 1, 30, 0];
    new.extend([1, 9, 0, 0, 0, 0, 0, 0, 0]);
    new.extend([1, 7, 0, 0, 0, 0, 0, 0, 0]);
    new.extend([1, 0, 1, 0, 0, 0]);
    expected.last_sent = Some(7);
    let mut store = open(&with_record(&new)).unwrap();
    assert_eq!(sharing(&mut store), expected);
    // What the store writes, twice.
    let sim = Sim::new(SMALL);
    let mut store = open(&sim).unwrap();
    let contact = Contact {
        id: 0,
        name: "Sam".into(),
        number: "000".into(),
    };
    ask(&mut store, DataRequest::SaveContact { contact });
    ask(&mut store, DataRequest::SetSharing { sharing: expected });
    for sector in [3, 4] {
        assert_eq!(sim.image()[sector * 512 + 28..][..new.len()], new);
    }
    new[13] = 2;
    let error = open(&with_record(&new)).unwrap_err();
    assert_eq!(error, OpenError::Corrupt);
}
