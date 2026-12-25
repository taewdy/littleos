//! Opening a disk in slices: the work in each is bounded whatever the disk holds,
//! nobody waits long, and only a disk that is blank throughout is formatted.
mod common;
use common::Rng;
use littleos_abi::manifest::Program::{self, *};
use littleos_abi::notify::*;
use littleos_proto::*;
use littleos_store::{Answers, Disk, DiskError, Service};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

/// The most that one slice may read: 1 MiB, and a frame that it had begun.
const SLICE: u64 = (1 << 20) + 3 * 65_536;
const SECOND: u64 = 1_000_000_000;
const REGION: u64 = 16_384;

/// A disk that holds only what is not zero, and notes what is asked of it.
#[derive(Default)]
struct Inner {
    sectors: u64,
    held: BTreeMap<u64, [u8; 512]>,
    /// Bytes read since this was last reset.
    read: u64,
    /// All sectors before this were read, in order, since the service started.
    checked: u64,
    /// `checked` at the first write.
    written: Option<u64>,
    bad: Option<u64>,
}

#[derive(Clone)]
struct Sparse(Rc<RefCell<Inner>>);

impl Sparse {
    fn new(sectors: u64) -> Self {
        Self(Rc::new(RefCell::new(Inner {
            sectors,
            ..Inner::default()
        })))
    }
    fn put(&self, at: u64, bytes: &[u8]) {
        for (n, chunk) in bytes.chunks(512).enumerate() {
            let mut sector = [0; 512];
            sector[..chunk.len()].copy_from_slice(chunk);
            self.0.borrow_mut().held.insert(at + n as u64, sector);
        }
    }
    fn service(&self) -> Service<Self, impl FnMut() -> Option<Self>, Program> {
        self.0.borrow_mut().checked = 0;
        let disk = self.clone();
        Service::new(move || Some(disk.clone()))
    }
}

impl Disk for Sparse {
    fn sectors(&self) -> u64 {
        self.0.borrow().sectors
    }
    fn read(&mut self, at: u64, to: &mut [u8]) -> Result<(), DiskError> {
        let mut disk = self.0.borrow_mut();
        let end = at + to.len() as u64 / 512;
        assert!(end <= disk.sectors && to.len() <= 65_536);
        disk.read += to.len() as u64;
        if disk.bad.is_some_and(|bad| (at..end).contains(&bad)) {
            return Err(DiskError);
        }
        if at <= disk.checked {
            disk.checked = disk.checked.max(end);
        }
        to.fill(0);
        for (sector, bytes) in disk.held.range(at..end) {
            to[(sector - at) as usize * 512..][..512].copy_from_slice(bytes);
        }
        Ok(())
    }
    fn write(&mut self, at: u64, from: &[u8]) -> Result<(), DiskError> {
        let checked = self.0.borrow().checked;
        self.0.borrow_mut().written.get_or_insert(checked);
        self.put(at, from);
        Ok(())
    }
    fn flush(&mut self) -> Result<(), DiskError> {
        Ok(())
    }
}

fn counts() -> Vec<u8> {
    DataRequest::Counts.encode().unwrap()
}

const NOTHING: DataReply = DataReply::Counts {
    unread: 0,
    missed: 0,
};

/// Asks and carries on to the end, checking every slice. Returns the reply and
/// the number of slices.
fn open<F: FnMut() -> Option<Sparse>>(
    disk: &Sparse,
    service: &mut Service<Sparse, F, Program>,
) -> (DataReply, usize) {
    let mut slices = 0;
    disk.0.borrow_mut().read = 0;
    let mut answers = service.request(0, Ui, Ui, &counts());
    while service.is_opening() {
        assert!(answers.replies.is_empty());
        answers = service.step(0);
        slices += 1;
        let read = std::mem::take(&mut disk.0.borrow_mut().read);
        assert!(read <= SLICE, "slice {slices} read {read} bytes");
    }
    assert_eq!(answers.replies.len(), 1);
    (answers.replies.remove(0).1, slices)
}

#[test]
fn a_blank_disk_of_any_size_is_checked_in_slices_and_then_formatted() {
    let gib = 1 << 21;
    for sectors in [513, 32_769, 32_770, 131_072, gib, 4 * gib, 4 * gib + 1] {
        let disk = Sparse::new(sectors);
        let (reply, slices) = open(&disk, &mut disk.service());
        assert_eq!(reply, NOTHING, "{sectors}");
        assert_eq!(
            disk.0.borrow().written,
            Some(sectors),
            "before all was read"
        );
        assert!(slices as u64 >= sectors * 512 / SLICE);
        // Formatted, so the next start does not look at the whole of it.
        let (reply, slices) = open(&disk, &mut disk.service());
        assert_eq!((reply, slices <= 20), (NOTHING, true));
    }
}

/// Wherever it is, also far beyond what this version uses.
#[test]
fn a_disk_with_a_single_bit_set_anywhere_is_refused_and_not_written() {
    let sectors = 1 << 20;
    let mut rng = Rng(77);
    let mut places = vec![2, REGION, REGION + 1, 2 * REGION + 1, sectors - 1];
    // Next to where a slice may end.
    places.extend((1..5).flat_map(|n| [n * 2048 - 1, n * 2048, n * 2048 + 1]));
    places.extend((0..20).map(|_| 2 + rng.below(sectors as usize - 2) as u64));
    for at in places {
        let disk = Sparse::new(sectors);
        let mut sector = [0; 512];
        sector[rng.below(512)] = 1 << rng.below(8);
        disk.put(at, &sector);
        let mut service = disk.service();
        assert_eq!(
            open(&disk, &mut service).0,
            DataReply::Fault(Fault::Storage)
        );
        // And not examined again.
        assert_eq!(open(&disk, &mut service).1, 0);
        assert_eq!(disk.0.borrow().written, None, "sector {at}");
    }
}

/// A restart must not rely on what was checked before it.
#[test]
fn a_check_that_was_cut_short_starts_again() {
    let disk = Sparse::new(1 << 20);
    let mut service = disk.service();
    service.request(0, Ui, Ui, &counts());
    for _ in 0..100 {
        assert!(service.step(0).replies.is_empty() && service.is_opening());
    }
    assert_eq!(disk.0.borrow().written, None);
    drop(service);
    disk.put(5, &[1]);
    let (reply, _) = open(&disk, &mut disk.service());
    assert_eq!(reply, DataReply::Fault(Fault::Storage));
    assert_eq!(disk.0.borrow().written, None);
}

fn replies(answers: &Answers<Program>) -> Vec<(Program, DataReply)> {
    answers.replies.clone()
}

#[test]
fn nobody_waits_longer_than_a_second_and_all_are_told_when_it_is_ready() {
    let disk = Sparse::new(1 << 20);
    let mut service = disk.service();
    let start = 5 * SECOND;
    let unavailable = DataReply::Fault(Fault::Unavailable);
    for (n, who) in [Ui, Phone].into_iter().enumerate() {
        let body = if who == Ui {
            counts()
        } else {
            DataRequest::ListSending.encode().unwrap()
        };
        let answers = service.request(start + n as u64, who, who, &body);
        assert!(answers.replies.is_empty() && answers.notices.is_empty());
    }
    // What is wrong with a request is known without the disk.
    let answers = service.request(start, Location, Location, &counts());
    assert_eq!(
        replies(&answers),
        [(Location, DataReply::Fault(Fault::Denied))]
    );

    let answers = service.step(start + SECOND - 1);
    assert!(answers.replies.is_empty() && service.is_opening());
    let answers = service.step(start + SECOND);
    let both = [(Ui, unavailable.clone()), (Phone, unavailable.clone())];
    assert_eq!(replies(&answers), both);
    assert_eq!(answers.notices, []);
    let answers = service.request(start + SECOND + 1, Ui, Ui, &counts());
    assert_eq!(replies(&answers), [(Ui, unavailable)]);

    let last = loop {
        let answers = service.step(start + 2 * SECOND);
        assert!(answers.replies.is_empty());
        if !service.is_opening() {
            break answers;
        }
        assert_eq!(answers.notices, []);
    };
    let told: Vec<_> = last.notices.iter().map(|n| (n.to, n.bits)).collect();
    let everyone = CONTACTS_CHANGED | SETTINGS_CHANGED;
    let all = everyone | SHARING_CHANGED | MESSAGES_CHANGED | CALLS_CHANGED | HEALTH_CHANGED;
    let expected = [
        (Phone, everyone | HEALTH_CHANGED),
        (Location, everyone | SHARING_CHANGED),
        (Ui, all),
    ];
    assert_eq!(told, expected);
    // Once only.
    let answers = service.request(start + 3 * SECOND, Ui, Ui, &counts());
    assert_eq!(replies(&answers), [(Ui, NOTHING)]);
    assert_eq!(answers.notices, []);
}

/// Everybody who was in time gets a real answer, in order, and no notice.
#[test]
fn requests_in_time_are_carried_out() {
    let disk = Sparse::new(131_072);
    let mut service = disk.service();
    let contact = Contact {
        id: 0,
        name: "Sam".into(),
        number: "0491570006".into(),
    };
    let save = DataRequest::SaveContact { contact }.encode().unwrap();
    let list = DataRequest::ListContacts { offset: 0 }.encode().unwrap();
    service.request(0, Ui, Ui, &save);
    service.request(0, Location, Location, &list);
    let answers = loop {
        let answers = service.step(1);
        if !service.is_opening() {
            break answers;
        }
        assert!(answers.replies.is_empty());
    };
    assert_eq!(answers.replies[0], (Ui, DataReply::Id(1)));
    let (who, DataReply::Contacts { total: 1, .. }) = &answers.replies[1] else {
        panic!("{:?}", answers.replies);
    };
    assert_eq!((*who, answers.replies.len()), (Location, 2));
    // Only for the new contact.
    assert!(answers.notices.iter().all(|n| n.bits == CONTACTS_CHANGED));
}

#[test]
fn an_unreadable_sector_far_in_is_an_error_and_the_check_starts_again() {
    let disk = Sparse::new(1 << 20);
    disk.0.borrow_mut().bad = Some(700_000);
    let mut service = disk.service();
    for _ in 0..2 {
        disk.0.borrow_mut().checked = 0;
        assert_eq!(
            open(&disk, &mut service).0,
            DataReply::Fault(Fault::Storage)
        );
    }
    assert_eq!(disk.0.borrow().written, None);
    disk.0.borrow_mut().bad = None;
    disk.0.borrow_mut().checked = 0;
    assert_eq!(open(&disk, &mut service).0, NOTHING);
    assert_eq!(disk.0.borrow().written, Some(1 << 20));
}

fn crc(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0, |value: u32, byte| {
        (0..8).fold(value ^ *byte as u32, |v, _| {
            (v >> 1) ^ (0xEDB8_8320 * (v & 1))
        })
    })
}

fn frame(kind: u8, sequence: u32, body: &[u8], claimed: usize) -> Vec<u8> {
    let mut bytes = b"\xFFLJ1".to_vec();
    bytes.extend([kind, 0, 0, 0]);
    bytes.extend(1u64.to_le_bytes());
    bytes.extend(sequence.to_le_bytes());
    bytes.extend((claimed as u32).to_le_bytes());
    let sum = crc(&[&bytes, body].concat());
    bytes.extend(sum.to_le_bytes());
    bytes.extend(body);
    bytes
}

/// Every sector claims to start the largest frame, and each has to be checked.
#[test]
fn false_frame_headers_do_not_make_a_slice_longer() {
    let disk = Sparse::new(1 << 16);
    open(&disk, &mut disk.service());
    for at in 2..1 + REGION {
        // Past the end of the journal, so that it looks for a later one.
        disk.put(at, &frame(2, at as u32, &[], 65_508));
    }
    let (reply, slices) = open(&disk, &mut disk.service());
    assert_eq!((reply, slices > 1000), (NOTHING, true));
}

/// Finding what to delete costs more than reading that it was deleted.
#[test]
fn a_journal_full_of_deletions_is_replayed_in_slices() {
    let disk = Sparse::new(1 << 16);
    open(&disk, &mut disk.service());
    let mut at = 2;
    let mut sequence = 0;
    let mut add = |body: &[u8]| {
        let bytes = frame(2, sequence, body, body.len());
        disk.put(at, &bytes);
        at += bytes.len().div_ceil(512) as u64;
        sequence += 1;
    };
    let message = |id: u32| {
        let mut bytes = vec![3];
        bytes.extend(id.to_le_bytes());
        bytes.extend([3, b'1', b'2', b'3']);
        bytes.extend([0; 11]);
        bytes
    };
    for ids in (1..=10_000).collect::<Vec<_>>().chunks(1000) {
        add(&ids.iter().flat_map(|id| message(*id)).collect::<Vec<_>>());
    }
    let count = 15_000;
    for n in 0..count {
        // The oldest goes and a new one comes.
        let mut body = vec![5, 1, 0];
        body.extend((n + 1u32).to_le_bytes());
        body.extend(message(10_001 + n));
        add(&body);
    }
    let (reply, slices) = open(&disk, &mut disk.service());
    let unread = 10_000;
    assert_eq!(reply, DataReply::Counts { unread, missed: 0 });
    // By reading alone it would be about 10.
    assert!(slices > 100, "{slices}");
}
