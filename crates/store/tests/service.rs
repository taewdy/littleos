mod common;
use common::*;
use littleos_abi::manifest::Program;
use littleos_proto::*;
use littleos_store::{MIN_SECTORS, Service};
use std::cell::Cell;

const SMALL: usize = MIN_SECTORS as usize;

fn save() -> Vec<u8> {
    let contact = Contact {
        id: 0,
        name: "Sam".into(),
        number: "0491570006".into(),
    };
    DataRequest::SaveContact { contact }.encode().unwrap()
}

#[test]
fn answers_over_a_disk() {
    let sim = Sim::new(SMALL);
    let mut service = Service::new(|| Some(sim.clone()));
    let (reply, notices) = answer(&mut service, Program::Ui, &save());
    assert_eq!((reply, notices.len()), (DataReply::Id(1), 3));
    // Restart.
    let mut service = Service::new(|| Some(sim.clone()));
    let list = DataRequest::ListContacts { offset: 0 }.encode().unwrap();
    let (reply, _) = answer(&mut service, Program::Phone, &list);
    assert!(matches!(reply, DataReply::Contacts { total: 1, .. }));
}

#[test]
fn bad_messages_and_senders_are_told_so_in_every_state() {
    let good = Sim::new(SMALL);
    let bad = Sim::from(vec![7; SMALL * 512]);
    for disk in [None, Some(good), Some(bad)] {
        let mut service = Service::new(|| disk.clone());
        for body in [&[][..], &[0; 40], b"\x01\x02\x00", &save()[..9]] {
            let (reply, notices) = answer(&mut service, Program::Ui, body);
            assert_eq!(
                (reply, notices),
                (DataReply::Fault(Fault::Malformed), vec![])
            );
        }
        let (reply, _) = answer(&mut service, Program::Location, &save());
        assert_eq!(reply, DataReply::Fault(Fault::Denied));
    }
}

#[test]
fn no_disk_is_unavailable_until_there_is_one() {
    let sim = Sim::new(SMALL);
    let present = Cell::new(false);
    let mut service = Service::new(|| present.get().then(|| sim.clone()));
    for _ in 0..3 {
        let (reply, _) = answer(&mut service, Program::Ui, &save());
        assert_eq!(reply, DataReply::Fault(Fault::Unavailable));
    }
    present.set(true);
    assert_eq!(
        answer(&mut service, Program::Ui, &save()).0,
        DataReply::Id(1)
    );
}

#[test]
fn an_unreadable_disk_is_tried_again() {
    let sim = Sim::new(SMALL);
    open(&sim).unwrap();
    sim.0.borrow_mut().fail = 0..u64::MAX;
    let mut service = Service::new(|| Some(sim.clone()));
    for _ in 0..3 {
        let (reply, _) = answer(&mut service, Program::Ui, &save());
        assert_eq!(reply, DataReply::Fault(Fault::Storage));
    }
    sim.0.borrow_mut().fail = 0..0;
    assert_eq!(
        answer(&mut service, Program::Ui, &save()).0,
        DataReply::Id(1)
    );
}

/// Examining a refused disk again would cost a full read on every request.
#[test]
fn a_refused_disk_is_left_alone() {
    let foreign = Sim::from(vec![7; SMALL * 512]);
    let small = Sim::new(100);
    for sim in [foreign, small] {
        let mut service = Service::new(|| Some(sim.clone()));
        let (reply, _) = answer(&mut service, Program::Ui, &save());
        assert_eq!(reply, DataReply::Fault(Fault::Storage));
        let requests = sim.0.borrow().count;
        let (reply, _) = answer(&mut service, Program::Ui, &save());
        assert_eq!(reply, DataReply::Fault(Fault::Storage));
        assert_eq!(sim.0.borrow().count, requests);
        assert_eq!(sim.written(), 0);
    }
}
