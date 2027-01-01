//! LOC-001: opt-in, schedule, revocation, deletion and restart.
use littleos_abi::manifest::Program;
use littleos_proto::*;
use littleos_telephony::Now;
use littleos_telephony::sharing::{Action, MAX_RECIPIENTS, Sharer, message_text};

const SECOND: u64 = 1_000_000_000;
const MINUTE: u64 = 60 * SECOND;
const WALL: u64 = 1_798_167_900;
const FIX: Fix = Fix {
    latitude_e6: -33_856_800,
    longitude_e6: 151_215_300,
    accuracy_m: 12,
    time: WALL,
};

struct Rig {
    sharer: Sharer,
    stored: Sharing,
    contacts: Vec<Contact>,
    settings: Settings,
    data_fault: Option<Fault>,
    position: PhoneReply,
    sms: PhoneReply,
    sent: Vec<(String, String)>,
    /// Whom the messages are for that the phone service has not sent yet.
    waiting: Vec<String>,
    /// What became of each message. Its ID is its position plus one.
    outcomes: Vec<MessageState>,
    /// What becomes of the next messages. `Sent` once this is empty.
    fates: Vec<MessageState>,
    /// The phone service has news to signal.
    news: bool,
    /// Fails `SendOutcome`.
    outcome_fault: Option<Fault>,
    cancelled: usize,
    /// Fails `CancelQueued`.
    phone_fault: Option<Fault>,
    replies: Vec<(u64, LocationReply)>,
    /// Contacts whose number has been read.
    read: Vec<Id>,
    /// Actions carried out so far.
    done: usize,
    time: u64,
    wall: u64,
    token: u64,
}

fn off() -> Sharing {
    Sharing {
        enabled: false,
        recipients: vec![],
        interval_minutes: 60,
        last_tried: None,
        last_sent: None,
    }
}

fn on(last_tried: Option<Time>) -> Sharing {
    Sharing {
        enabled: true,
        recipients: vec![1, 2],
        interval_minutes: 30,
        last_tried,
        last_sent: None,
    }
}

impl Rig {
    fn new(stored: Sharing) -> Self {
        let contacts = (1..=20)
            .map(|id| Contact {
                id,
                name: format!("Friend {id}"),
                number: format!("+6149157{id:04}"),
            })
            .collect();
        let mut rig = Rig {
            sharer: Sharer::new(Now {
                monotonic: 0,
                wall: WALL,
            }),
            stored,
            contacts,
            settings: Settings {
                language: Language::English,
                large_text: false,
                theme: Theme::Light,
                clock_24h: true,
                utc_offset_minutes: 660,
            },
            data_fault: None,
            position: PhoneReply::Position(FIX),
            sms: PhoneReply::Queued(1),
            sent: vec![],
            waiting: vec![],
            outcomes: vec![],
            fates: vec![],
            news: false,
            outcome_fault: None,
            cancelled: 0,
            phone_fault: None,
            replies: vec![],
            read: vec![],
            done: 0,
            time: 0,
            wall: WALL,
            token: 0,
        };
        rig.run();
        rig
    }

    fn now(&self) -> Now {
        Now {
            monotonic: self.time,
            wall: self.wall,
        }
    }

    /// Carries out one action. False if there was none.
    fn step(&mut self) -> bool {
        let Some(action) = self.sharer.next_action() else {
            return false;
        };
        self.done += 1;
        match action {
            Action::Data(request) => {
                assert!(request.permits(Program::Location) && request.encode().is_ok());
                let reply = match (self.data_fault, request) {
                    (Some(fault), _) => DataReply::Fault(fault),
                    (_, DataRequest::GetSharing) => DataReply::Sharing(self.stored.clone()),
                    (_, DataRequest::GetSettings) => DataReply::Settings(self.settings),
                    (_, DataRequest::GetContact { id }) => {
                        self.read.push(id);
                        match self.contacts.iter().find(|c| c.id == id) {
                            Some(c) => DataReply::Contact(c.clone()),
                            None => DataReply::Fault(Fault::NotFound),
                        }
                    }
                    (_, DataRequest::SetSharing { sharing }) => {
                        self.stored = sharing;
                        DataReply::Done
                    }
                    _ => panic!(),
                };
                self.sharer.data_reply(reply, self.now());
            }
            Action::Phone(request) => {
                assert!(request.permits(Program::Location) && request.encode().is_ok());
                let reply = match request {
                    PhoneRequest::Position => self.position.clone(),
                    PhoneRequest::SendSms { number, text } => {
                        if matches!(self.sms, PhoneReply::Queued(_)) {
                            self.sent.push((number.clone(), text));
                            self.waiting.push(number);
                            let fate = if self.fates.is_empty() {
                                MessageState::Sent
                            } else {
                                self.fates.remove(0)
                            };
                            self.outcomes.push(fate);
                            self.news |= fate != MessageState::Sending;
                            PhoneReply::Queued(self.outcomes.len() as Id)
                        } else {
                            self.sms.clone()
                        }
                    }
                    PhoneRequest::CancelQueued => match self.phone_fault {
                        Some(fault) => PhoneReply::Fault(fault),
                        None => {
                            self.waiting.clear();
                            self.settle(MessageState::Failed);
                            self.news = true;
                            self.cancelled += 1;
                            PhoneReply::Cancelled { in_flight: 0 }
                        }
                    },
                    PhoneRequest::SendOutcome { id } => match self.outcome_fault {
                        Some(fault) => PhoneReply::Fault(fault),
                        None => PhoneReply::Outcome {
                            state: self.outcomes[id as usize - 1],
                        },
                    },
                    _ => panic!(),
                };
                self.sharer.phone_reply(reply, self.now());
            }
            Action::Reply { token, reply } => self.replies.push((token, reply)),
            Action::Notify { program, .. } => assert_eq!(program, Program::Ui),
        }
        true
    }

    fn run(&mut self) {
        // Ends a mistake that sends for ever, before it fills the memory.
        let mut steps = 0;
        loop {
            while self.step() {
                steps += 1;
                assert!(steps < 1000, "never ends");
            }
            if !std::mem::take(&mut self.news) {
                break;
            }
            self.sharer.phone_changed(self.now());
        }
    }

    /// Whatever is still being sent ends like this.
    fn settle(&mut self, state: MessageState) {
        for outcome in &mut self.outcomes {
            if *outcome == MessageState::Sending {
                *outcome = state;
            }
        }
    }

    /// The phone service signals that a message has settled.
    fn signal(&mut self) {
        self.sharer.phone_changed(self.now());
        self.run();
    }

    fn status(&mut self) -> (Option<Time>, Option<Time>, Option<Fault>) {
        match self.ask(LocationRequest::Status) {
            LocationReply::Status {
                sharing,
                last_fault,
            } => (sharing.last_tried, sharing.last_sent, last_fault),
            other => panic!("{other:?}"),
        }
    }

    fn restart(&mut self) {
        self.sharer = Sharer::new(self.now());
        self.run();
    }

    fn begin(&mut self, request: LocationRequest) -> u64 {
        self.token += 1;
        self.sharer
            .request(Program::Ui, self.token, request, self.now());
        self.token
    }

    fn reply_to(&mut self, token: u64) -> LocationReply {
        let at = self
            .replies
            .iter()
            .position(|(t, _)| *t == token)
            .expect("no reply");
        self.replies.remove(at).1
    }

    fn ask(&mut self, request: LocationRequest) -> LocationReply {
        let token = self.begin(request);
        self.run();
        self.reply_to(token)
    }

    fn configure(
        &mut self,
        enabled: bool,
        recipients: Vec<Id>,
        interval_minutes: u16,
    ) -> LocationReply {
        self.ask(LocationRequest::Configure {
            enabled,
            recipients,
            interval_minutes,
        })
    }

    fn wait(&mut self, time: u64) {
        let end = self.time + time;
        while let Some(at) = self.sharer.next_deadline().filter(|at| *at <= end) {
            assert!(at >= self.time);
            self.wall += (at - self.time) / SECOND;
            self.time = at;
            self.sharer.tick(self.now());
            self.run();
            assert!(
                self.sharer.next_deadline().is_none_or(|next| next > at),
                "stuck"
            );
        }
        self.wall += (end - self.time) / SECOND;
        self.time = end;
    }

    fn fault(&mut self) -> Option<Fault> {
        match self.ask(LocationRequest::Status) {
            LocationReply::Status { last_fault, .. } => last_fault,
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn off_until_turned_on() {
    let mut rig = Rig::new(off());
    rig.wait(48 * 60 * MINUTE);
    assert!(rig.sent.is_empty());
    assert_eq!(
        rig.ask(LocationRequest::ShareNow),
        LocationReply::Fault(Fault::WrongState)
    );
    // Nor by recipients alone.
    assert_eq!(rig.configure(false, vec![1], 15), LocationReply::Done);
    rig.wait(48 * 60 * MINUTE);
    assert!(rig.sent.is_empty());
}

#[test]
fn only_the_interface_may_ask() {
    let requests = [
        LocationRequest::Status,
        LocationRequest::Configure {
            enabled: true,
            recipients: vec![1],
            interval_minutes: 15,
        },
        LocationRequest::Revoke,
        LocationRequest::ShareNow,
    ];
    for request in requests {
        for sender in Program::ALL {
            let mut rig = Rig::new(on(Some(WALL)));
            rig.sharer.request(sender, 9, request.clone(), rig.now());
            rig.run();
            let denied = rig.reply_to(9) == LocationReply::Fault(Fault::Denied);
            assert_eq!(denied, sender != Program::Ui);
            if denied {
                assert_eq!(rig.stored, on(Some(WALL)));
                assert!(rig.sent.is_empty());
            }
        }
    }
}

#[test]
fn turning_on_is_checked_and_stored_first() {
    let mut rig = Rig::new(off());
    for (recipients, interval, fault) in [
        (vec![], 15, Fault::Invalid),
        (vec![1], 14, Fault::Invalid),
        (vec![1], 1441, Fault::Invalid),
        (vec![1, 1], 15, Fault::Invalid),
        (vec![1, 99], 15, Fault::NotFound),
        ((1..=MAX_RECIPIENTS as Id + 1).collect(), 15, Fault::Full),
    ] {
        assert_eq!(
            rig.configure(true, recipients, interval),
            LocationReply::Fault(fault)
        );
    }
    rig.data_fault = Some(Fault::Storage);
    assert_eq!(
        rig.configure(true, vec![1], 15),
        LocationReply::Fault(Fault::Storage)
    );
    assert_eq!(rig.stored, off());
    rig.data_fault = None;
    rig.wait(60 * MINUTE);
    assert!(rig.sent.is_empty());
    assert_eq!(rig.configure(true, vec![1], 15), LocationReply::Done);
    assert_eq!(rig.sent.len(), 1);
    assert_eq!(rig.sent[0].0, "+61491570001");
}

#[test]
fn every_interval_sends_once_to_each() {
    for interval in [15u16, 16, 60, 1440] {
        let mut rig = Rig::new(off());
        rig.configure(true, vec![1, 2], interval);
        assert_eq!(rig.sent.len(), 2);
        for round in 2..=5 {
            rig.wait(u64::from(interval) * MINUTE - SECOND);
            assert_eq!(rig.sent.len(), 2 * (round - 1));
            rig.wait(SECOND);
            assert_eq!(rig.sent.len(), 2 * round);
        }
        assert_eq!(rig.stored.last_tried, Some(rig.wall));
    }
}

#[test]
fn after_a_restart_it_does_what_was_stored() {
    // Not yet due.
    let mut rig = Rig::new(on(Some(WALL - 10 * 60)));
    rig.wait(20 * MINUTE - SECOND);
    assert!(rig.sent.is_empty());
    rig.wait(SECOND);
    assert_eq!(rig.sent.len(), 2);
    // Many intervals missed: one message each, then the usual rhythm.
    let mut rig = Rig::new(on(Some(WALL - 7 * 86_400)));
    assert_eq!(rig.sent.len(), 2);
    rig.wait(30 * MINUTE - SECOND);
    assert_eq!(rig.sent.len(), 2);
    // The clock was set back: wait an interval at most.
    let mut rig = Rig::new(on(Some(WALL + 86_400)));
    rig.wait(30 * MINUTE);
    assert_eq!(rig.sent.len(), 2);
    // Off stays off.
    let mut rig = Rig::new(Sharing {
        enabled: false,
        ..on(None)
    });
    rig.wait(600 * MINUTE);
    assert!(rig.sent.is_empty());
}

#[test]
fn restarting_again_and_again_does_not_send_again_and_again() {
    let mut stored = on(None);
    let mut sent = 0;
    // Stops after each possible number of actions, as a crash would.
    for actions in 0..40 {
        let mut rig = Rig::new(off());
        rig.stored = stored.clone();
        rig.sharer = Sharer::new(rig.now());
        for _ in 0..actions {
            rig.step();
        }
        stored = rig.stored.clone();
        sent += rig.sent.len();
    }
    assert!(sent <= 2, "{sent}");
}

#[test]
fn revoking_at_any_moment_stops_everything_not_handed_over() {
    let mut total = 0;
    for steps in 0..30 {
        let mut rig = Rig::new(on(Some(WALL)));
        assert_eq!(rig.ask(LocationRequest::ShareNow), LocationReply::Done);
        rig.sent.clear();
        rig.begin(LocationRequest::ShareNow);
        for _ in 0..steps {
            rig.step();
        }
        let handed_over = rig.sent.len();
        total += handed_over;
        assert_eq!(rig.ask(LocationRequest::Revoke), LocationReply::Done);
        assert_eq!(rig.sent.len(), handed_over, "after {steps} steps");
        assert!(rig.waiting.is_empty(), "after {steps} steps");
        assert!(!rig.stored.enabled && rig.stored.recipients.is_empty());
        rig.wait(3000 * MINUTE);
        assert_eq!(rig.sent.len(), handed_over);
    }
    assert!(total > 0);
}

#[test]
fn revoking_works_without_network_modem_or_storage() {
    let mut rig = Rig::new(on(Some(WALL)));
    rig.position = PhoneReply::Fault(Fault::Unavailable);
    rig.sms = PhoneReply::Fault(Fault::Unavailable);
    assert_eq!(rig.ask(LocationRequest::Revoke), LocationReply::Done);

    let mut rig = Rig::new(on(Some(WALL)));
    rig.data_fault = Some(Fault::Unavailable);
    // Off here at once, but the person learns that it is not stored yet.
    assert_eq!(
        rig.ask(LocationRequest::Revoke),
        LocationReply::Fault(Fault::Unavailable)
    );
    let LocationReply::Status { sharing, .. } = rig.ask(LocationRequest::Status) else {
        panic!()
    };
    assert!(!sharing.enabled);
    rig.wait(100 * MINUTE);
    rig.data_fault = None;
    rig.sharer.data_changed(rig.now());
    rig.run();
    rig.wait(MINUTE);
    assert_eq!(rig.stored, off());
    assert!(rig.sent.is_empty());

    // Even before the stored state could be read.
    let mut rig = Rig::new(off());
    rig.stored = on(None);
    rig.sharer = Sharer::new(rig.now());
    assert_eq!(rig.ask(LocationRequest::Revoke), LocationReply::Done);
    assert!(rig.sent.is_empty());
    assert_eq!(rig.stored, off());
}

#[test]
fn an_answer_that_arrives_after_revoking_is_ignored() {
    let mut rig = Rig::new(on(Some(WALL)));
    rig.begin(LocationRequest::ShareNow);
    let position = loop {
        match rig.sharer.next_action() {
            Some(Action::Phone(request)) => break request,
            Some(_) => {}
            None => panic!(),
        }
    };
    assert_eq!(position, PhoneRequest::Position);
    let token = rig.begin(LocationRequest::Revoke);
    rig.sharer.phone_reply(PhoneReply::Position(FIX), rig.now());
    rig.run();
    assert_eq!(rig.reply_to(token), LocationReply::Done);
    assert!(rig.sent.is_empty());
}

#[test]
fn a_deleted_contact_gets_nothing() {
    // Before the share, and between reading the list and sending.
    let mut checked = 0;
    for steps in 0..12 {
        let mut rig = Rig::new(on(Some(WALL)));
        rig.begin(LocationRequest::ShareNow);
        rig.read.clear();
        for _ in 0..steps {
            rig.step();
        }
        // Once its number has been read, the message is as good as handed over.
        let too_late = rig.read.contains(&2);
        checked += usize::from(!too_late);
        rig.contacts.retain(|c| c.id != 2);
        rig.stored.recipients.retain(|id| *id != 2);
        rig.run();
        let got_one = rig.sent.iter().any(|(n, _)| n.ends_with("0002"));
        assert_eq!(got_one, too_late, "{steps}");
        assert_eq!(rig.fault(), None);
    }
    assert!((5..12).contains(&checked));
    // The last recipient is gone.
    let mut rig = Rig::new(on(Some(WALL)));
    rig.contacts.clear();
    rig.ask(LocationRequest::ShareNow);
    assert!(rig.sent.is_empty());
    // Nobody is left, so it is off, without waiting for the data service.
    assert!(!rig.stored.enabled && rig.stored.recipients.is_empty());
    rig.stored = off();
    rig.sharer.data_changed(rig.now());
    rig.run();
    rig.wait(600 * MINUTE);
    assert!(rig.sent.is_empty());
}

#[test]
fn revoking_is_confirmed_only_when_nothing_waits_any_more() {
    for storage in [None, Some(Fault::Storage)] {
        let mut rig = Rig::new(on(Some(WALL)));
        rig.ask(LocationRequest::ShareNow);
        assert_eq!(rig.waiting.len(), 2);
        rig.phone_fault = Some(Fault::Unavailable);
        rig.data_fault = storage;
        let refused = LocationReply::Fault(storage.unwrap_or(Fault::Unavailable));
        assert_eq!(rig.ask(LocationRequest::Revoke), refused);
        assert!(rig.fault().is_some());
        assert_eq!(rig.stored.enabled, storage.is_some());
        rig.wait(60 * MINUTE);
        assert!(rig.fault().is_some());
        assert_eq!(rig.sent.len(), 2, "off all the same");
        // It is finished as soon as that is possible, without another request.
        rig.phone_fault = None;
        rig.data_fault = None;
        rig.wait(6 * SECOND);
        assert!(rig.waiting.is_empty() && !rig.stored.enabled);
        assert_eq!(rig.fault(), None);
    }
}

#[test]
fn a_change_of_recipients_cancels_what_waits() {
    let shared = || {
        let mut rig = Rig::new(on(Some(WALL)));
        rig.ask(LocationRequest::ShareNow);
        assert_eq!(rig.waiting.len(), 2);
        rig
    };
    // Removed by the person.
    let mut rig = shared();
    assert_eq!(rig.configure(true, vec![1], 30), LocationReply::Done);
    assert!(rig.waiting.is_empty());
    // Not confirmed while the phone service cannot be reached.
    let mut rig = shared();
    rig.phone_fault = Some(Fault::Unavailable);
    assert_eq!(
        rig.configure(true, vec![1], 30),
        LocationReply::Fault(Fault::Unavailable)
    );
    assert_eq!(rig.stored.recipients, [1, 2]);
    rig.phone_fault = None;
    rig.wait(6 * SECOND);
    assert!(rig.waiting.is_empty());
    // Somebody added, or another interval, stops nothing.
    let mut rig = shared();
    assert_eq!(rig.configure(true, vec![1, 2, 3], 60), LocationReply::Done);
    assert_eq!(rig.waiting.len(), 2);

    // Deleted, or with another number, whether or not the data service has
    // taken it off the list.
    for dropped in [false, true] {
        for deleted in [false, true] {
            let mut rig = shared();
            if deleted {
                rig.contacts.retain(|c| c.id != 2);
            } else {
                rig.contacts[1].number = "+15550100".into();
            }
            if dropped {
                rig.stored.recipients = vec![1];
            }
            rig.sharer.data_changed(rig.now());
            rig.run();
            assert!(rig.waiting.is_empty(), "{dropped} {deleted}");
            assert_eq!(rig.stored.recipients, [1]);
            rig.sent.clear();
            rig.ask(LocationRequest::ShareNow);
            assert_eq!(rig.sent.len(), 1);
        }
    }
    // The last one gone turns it off.
    let mut rig = shared();
    rig.contacts.clear();
    rig.sharer.data_changed(rig.now());
    rig.run();
    assert!(!rig.stored.enabled && rig.waiting.is_empty());
    // An unrelated change stops nothing.
    let mut rig = shared();
    rig.contacts[7].number = "+15550100".into();
    rig.contacts[0].name = "Renamed".into();
    rig.sharer.data_changed(rig.now());
    rig.run();
    assert_eq!(rig.waiting.len(), 2);
    // Agreeing to the new number is possible.
    rig.contacts[0].number = "+15550101".into();
    rig.configure(true, vec![1], 30);
    rig.sent.clear();
    rig.ask(LocationRequest::ShareNow);
    assert_eq!(rig.sent[0].0, "+15550101");
}

#[test]
fn a_number_that_changes_during_a_share_is_not_used() {
    let mut rig = Rig::new(on(Some(WALL)));
    rig.begin(LocationRequest::ShareNow);
    rig.contacts[1].number = "+15550100".into();
    rig.run();
    assert_eq!(rig.sent.len(), 1);
    assert_eq!(rig.stored.recipients, [1]);
}

#[test]
fn a_restart_cancels_what_the_last_run_left() {
    let mut rig = Rig::new(on(Some(WALL)));
    assert_eq!(rig.cancelled, 1);
    rig.phone_fault = Some(Fault::Unavailable);
    rig.sharer = Sharer::new(rig.now());
    rig.run();
    rig.ask(LocationRequest::ShareNow);
    assert!(rig.sent.is_empty(), "nothing new before that is done");
    rig.phone_fault = None;
    rig.wait(6 * SECOND);
    assert_eq!((rig.cancelled, rig.sent.len()), (2, 2));
}

#[test]
fn a_failure_is_shown_and_tried_again_calmly() {
    for (position, sms) in [
        (PhoneReply::Fault(Fault::NotFound), PhoneReply::Queued(1)),
        (
            PhoneReply::Position(FIX),
            PhoneReply::Fault(Fault::NotFound),
        ),
    ] {
        let mut rig = Rig::new(off());
        (rig.position, rig.sms) = (position, sms);
        rig.configure(true, vec![1], 15);
        assert_eq!(rig.fault(), Some(Fault::NotFound));
        assert_eq!(rig.stored.last_tried, Some(WALL));
        assert_eq!(rig.stored.last_sent, None, "not claimed as sent");
        let before = rig.done;
        rig.wait(4 * MINUTE);
        assert_eq!(rig.done, before);
        rig.position = PhoneReply::Position(FIX);
        rig.sms = PhoneReply::Queued(1);
        rig.wait(MINUTE);
        assert_eq!(rig.sent.len(), 1);
        assert_eq!(rig.fault(), None);
    }
}

use MessageState::{Delivered, Failed, Sending, Sent};

/// A round with two recipients that has been queued and not settled.
fn waiting_round() -> Rig {
    let mut rig = Rig::new(on(Some(WALL - 60)));
    rig.fates = vec![Sending, Sending];
    rig.ask(LocationRequest::ShareNow);
    assert_eq!(rig.sent.len(), 2);
    rig
}

#[test]
fn sent_is_claimed_only_once_the_network_accepted_a_text() {
    for accepted in [Sent, Delivered] {
        let mut rig = waiting_round();
        assert_eq!(rig.status(), (Some(WALL), None, None));
        rig.wait(60 * SECOND);
        assert_eq!(rig.status(), (Some(WALL), None, None));
        rig.outcomes[0] = accepted;
        rig.signal();
        let sent = Some(rig.wall);
        // The other one may still go through, so nothing is said to have failed.
        assert_eq!(rig.status(), (Some(WALL), sent, None));
        assert_eq!(rig.stored.last_sent, sent);
        rig.wait(20 * SECOND);
        rig.settle(Sent);
        rig.signal();
        assert_eq!(rig.status(), (Some(WALL), sent, None));
    }
}

#[test]
fn a_refused_round_is_a_failure_when_it_has_settled() {
    let mut rig = waiting_round();
    rig.outcomes[0] = Failed;
    rig.signal();
    assert_eq!(rig.status(), (Some(WALL), None, None), "not settled yet");
    rig.settle(Failed);
    rig.signal();
    let (tried, sent, fault) = rig.status();
    assert_eq!((tried, sent), (Some(WALL), None));
    assert_eq!(fault, Some(Fault::NoNetwork));
    // It tries again by itself, and says nothing bad while that one is going.
    rig.fates = vec![Sending, Sending];
    rig.wait(30 * MINUTE);
    assert_eq!(rig.sent.len(), 4);
    assert_eq!(rig.status(), (Some(WALL + 1800), None, None));
    rig.settle(Sent);
    rig.signal();
    let (tried, sent, fault) = rig.status();
    assert!(sent >= tried && fault.is_none());
}

#[test]
fn a_text_that_only_some_got_is_told_apart_from_one_nobody_got() {
    for order in [[Sent, Failed], [Failed, Sent]] {
        let mut rig = waiting_round();
        rig.outcomes = order.into();
        rig.signal();
        let (tried, sent, fault) = rig.status();
        assert!(sent >= tried && fault.is_some(), "partial");
        // Now nobody gets it, for each reason there is.
        for reason in 0..4 {
            let mut rig = waiting_round();
            rig.outcomes = order.into();
            rig.signal();
            match reason {
                0 => rig.fates = vec![Failed, Failed],
                1 => rig.sms = PhoneReply::Fault(Fault::Full),
                2 => rig.position = PhoneReply::Fault(Fault::NotFound),
                _ => rig.data_fault = Some(Fault::Storage),
            }
            // Even within the same second.
            rig.ask(LocationRequest::ShareNow);
            let (tried, sent, fault) = rig.status();
            assert!(sent.is_some() && fault.is_some());
            assert!(tried > sent, "reason {reason}: {tried:?} {sent:?}");
            // Storage that comes back does not bring the old time back.
            rig.data_fault = None;
            rig.wait(6 * SECOND);
            assert_eq!((rig.stored.last_tried, rig.stored.last_sent), (tried, sent));
            assert_eq!(rig.status(), (tried, sent, fault));
        }
    }
    // One that could not be queued counts as one that did not get it.
    let mut rig = Rig::new(on(Some(WALL - 60)));
    rig.begin(LocationRequest::ShareNow);
    while rig.sent.is_empty() {
        rig.step();
    }
    rig.sms = PhoneReply::Fault(Fault::Full);
    rig.run();
    assert_eq!(rig.status(), (Some(WALL), Some(WALL), Some(Fault::Full)));
}

#[test]
fn a_failure_is_called_certain_only_if_it_is() {
    // Refused for one and unknown for the other, in both orders.
    for refused in [0, 1] {
        let mut rig = waiting_round();
        rig.outcomes[refused] = Failed;
        rig.signal();
        rig.outcome_fault = Some(Fault::NotFound);
        rig.signal();
        assert_eq!(rig.status().2, Some(Fault::Unavailable));
    }
    // Nothing was handed over, whatever could not be reached.
    let gone = PhoneReply::Fault(Fault::Unavailable);
    for data in [false, true] {
        let mut rig = Rig::new(on(Some(WALL - 60)));
        if data {
            rig.data_fault = Some(Fault::Unavailable);
        } else {
            rig.position = gone.clone();
        }
        rig.ask(LocationRequest::ShareNow);
        let fault = rig.status().2;
        assert!(fault.is_some() && fault != Some(Fault::Unavailable));
    }
    // The phone service may have taken it although it did not answer.
    let mut rig = Rig::new(on(Some(WALL - 60)));
    rig.sms = gone;
    rig.ask(LocationRequest::ShareNow);
    assert_eq!(rig.status().2, Some(Fault::Unavailable));
}

#[test]
fn a_new_round_waits_for_the_one_before() {
    let mut rig = waiting_round();
    rig.ask(LocationRequest::ShareNow);
    rig.wait(45 * MINUTE);
    assert_eq!(rig.sent.len(), 2, "texts do not pile up");
    rig.settle(Failed);
    rig.signal();
    assert_eq!(rig.sent.len(), 4);
    let (tried, sent, fault) = rig.status();
    assert!(sent >= tried && fault.is_none());
}

#[test]
fn a_lost_signal_only_delays_the_outcome() {
    let mut rig = waiting_round();
    rig.settle(Sent);
    rig.wait(10 * SECOND);
    assert!(rig.status().1.is_some());
    // Settled: no reason to wake up before the next interval.
    let before = rig.done;
    rig.wait(20 * MINUTE);
    assert_eq!(rig.done, before);
}

#[test]
fn a_late_outcome_never_undoes_what_the_person_decided() {
    // Let it arrive at every moment around the change.
    for steps in 0..12 {
        for accepted in [Sent, Failed] {
            let mut rig = waiting_round();
            rig.settle(accepted);
            rig.sharer.phone_changed(rig.now());
            for _ in 0..steps {
                rig.step();
            }
            assert_eq!(rig.ask(LocationRequest::Revoke), LocationReply::Done);
            assert_eq!(rig.stored, off());
            rig.signal();
            rig.wait(100 * MINUTE);
            assert_eq!(rig.stored, off(), "{steps}");
            assert_eq!(rig.status(), (None, None, None));
            assert_eq!(rig.sent.len(), 2);

            let mut rig = waiting_round();
            rig.settle(accepted);
            rig.sharer.phone_changed(rig.now());
            for _ in 0..steps {
                rig.step();
            }
            assert_eq!(rig.configure(true, vec![1], 30), LocationReply::Done);
            rig.signal();
            assert_eq!(rig.stored.recipients, [1], "{steps}");

            // The data service takes a deleted contact off the list.
            let mut rig = waiting_round();
            rig.settle(accepted);
            rig.sharer.phone_changed(rig.now());
            for _ in 0..steps {
                rig.step();
            }
            rig.contacts.retain(|c| c.id != 2);
            rig.stored.recipients.retain(|id| *id != 2);
            rig.sharer.data_changed(rig.now());
            rig.run();
            rig.signal();
            assert_eq!(rig.stored.recipients, [1], "{steps}");
        }
    }
}

#[test]
fn whoever_was_taken_off_the_list_does_not_count_as_a_failure() {
    let mut rig = waiting_round();
    rig.outcomes[0] = Sent;
    rig.signal();
    assert_eq!(rig.configure(true, vec![1], 30), LocationReply::Done);
    rig.signal();
    assert_eq!(rig.status(), (Some(WALL), Some(WALL), None));
}

#[test]
fn a_restart_before_the_outcome_claims_nothing() {
    // Of the phone service, which then knows none of the messages.
    let mut rig = waiting_round();
    rig.outcome_fault = Some(Fault::Unavailable);
    rig.wait(MINUTE);
    assert_eq!(rig.status(), (Some(WALL), None, None), "it may come back");
    rig.outcome_fault = Some(Fault::NotFound);
    rig.wait(10 * SECOND);
    let (tried, sent, fault) = rig.status();
    assert_eq!((tried, sent), (Some(WALL), None));
    assert_eq!(fault, Some(Fault::Unavailable), "it may have gone out");
    rig.outcome_fault = None;
    rig.wait(30 * MINUTE);
    assert_eq!(rig.sent.len(), 4);

    // Of this service, at every moment.
    for steps in 0..20 {
        let mut rig = Rig::new(on(Some(WALL - 60)));
        rig.fates = vec![Sending, Sending];
        rig.begin(LocationRequest::ShareNow);
        for _ in 0..steps {
            rig.step();
        }
        let sent = rig.sent.len();
        rig.restart();
        let (tried, accepted, fault) = rig.status();
        assert_eq!(accepted, None);
        assert!(tried.is_some(), "{steps}");
        assert_eq!(fault, Some(Fault::Unavailable), "{steps}");
        assert_eq!(rig.sent.len(), sent, "{steps}");
        rig.wait(30 * MINUTE);
        assert_eq!(rig.sent.len(), sent + 2, "{steps}");
    }
    // What was known stays known.
    let mut rig = waiting_round();
    rig.settle(Sent);
    rig.signal();
    let before = rig.status();
    rig.restart();
    assert_eq!(rig.status(), before);
}

#[test]
fn the_order_of_the_times_survives_a_clock_that_is_set_back() {
    let mut rig = waiting_round();
    rig.settle(Sent);
    rig.signal();
    rig.wall -= 86_400;
    rig.fates = vec![Failed, Failed];
    rig.ask(LocationRequest::ShareNow);
    let (tried, sent, fault) = rig.status();
    assert!(tried > sent && fault.is_some());
    rig.ask(LocationRequest::ShareNow);
    let (tried, sent, fault) = rig.status();
    assert!(sent >= tried && fault.is_none());
    assert_eq!(sent, Some(rig.wall), "and the times are right again");
}

#[test]
fn unreadable_state_means_no_sharing_until_it_can_be_read() {
    let mut rig = Rig::new(off());
    rig.stored = on(None);
    rig.data_fault = Some(Fault::Storage);
    rig.sharer = Sharer::new(rig.now());
    rig.run();
    assert_eq!(
        rig.ask(LocationRequest::Status),
        LocationReply::Fault(Fault::Unavailable)
    );
    rig.wait(MINUTE);
    assert!(rig.sent.is_empty());
    rig.data_fault = None;
    rig.wait(6 * SECOND);
    assert_eq!(rig.sent.len(), 2);
}

#[test]
fn text_in_both_languages() {
    let mut settings = Rig::new(off()).settings;
    assert_eq!(
        message_text(&settings, &FIX),
        "My location: -33.856800, 151.215300 (within 12 m)\nAt 2026-12-25 14:05 UTC+11:00"
    );
    settings.language = Language::Korean;
    settings.utc_offset_minutes = -210;
    assert_eq!(
        message_text(&settings, &FIX),
        "내 위치: -33.856800, 151.215300 (오차 12m)\n2026-12-24 23:35 UTC-03:30"
    );
    let longest = Fix {
        latitude_e6: -89_999_999,
        longitude_e6: -179_999_999,
        accuracy_m: u32::MAX,
        time: u64::MAX,
    };
    let small = Fix {
        latitude_e6: -1,
        longitude_e6: 0,
        accuracy_m: 0,
        time: 0,
    };
    assert!(message_text(&settings, &small).contains("-0.000001, 0.000000"));
    for language in [Language::English, Language::Korean] {
        for utc_offset_minutes in -720..=840 {
            let settings = Settings {
                language,
                utc_offset_minutes,
                ..settings
            };
            for fix in [&longest, &small] {
                let text = message_text(&settings, fix);
                assert!(!text.contains("http"));
                let parts = littleos_telephony::pdu::submit("000", &text, 0).unwrap();
                assert_eq!(parts.len(), 1, "{text}");
            }
        }
    }
}

#[test]
fn actions_do_not_print_personal_data() {
    let action = Action::Phone(PhoneRequest::SendSms {
        number: "1".into(),
        text: "2".into(),
    });
    assert_eq!(format!("{action:?}"), "Phone");
}
