//! The location logic with the real phone logic, LOC-001: what reaches the modem
//! counts. The first two come from an independent review.
mod common;
use common::*;
use littleos_abi::manifest::Program;
use littleos_proto::*;
use littleos_telephony::sharing::{Action, Sharer};

struct World {
    s: Sharer,
    r: Rig,
    sharing: Sharing,
    contacts: Vec<Contact>,
    replies: Vec<LocationReply>,
}
impl World {
    fn new(n: u32) -> Self {
        let r = Rig::ready();
        let s = Sharer::new(r.now());
        let sharing = Sharing {
            enabled: true,
            recipients: (1..=n).collect(),
            interval_minutes: 60,
            last_tried: Some(WALL),
            last_sent: None,
        };
        let contacts = (1..=n)
            .map(|id| Contact {
                id,
                name: format!("C{id}"),
                number: format!("+6149157{id:04}"),
            })
            .collect();
        let mut w = World {
            s,
            r,
            sharing,
            contacts,
            replies: vec![],
        };
        w.run();
        w
    }
    fn run(&mut self) {
        while let Some(a) = self.s.next_action() {
            match a {
                Action::Data(q) => {
                    let reply = match q {
                        DataRequest::GetSharing => DataReply::Sharing(self.sharing.clone()),
                        DataRequest::SetSharing { sharing } => {
                            self.sharing = sharing;
                            DataReply::Done
                        }
                        DataRequest::GetContact { id } => self
                            .contacts
                            .iter()
                            .find(|c| c.id == id)
                            .map_or(DataReply::Fault(Fault::NotFound), |c| {
                                DataReply::Contact(c.clone())
                            }),
                        DataRequest::GetSettings => DataReply::Settings(Settings {
                            language: Language::English,
                            large_text: true,
                            theme: Theme::Light,
                            clock_24h: true,
                            utc_offset_minutes: 0,
                        }),
                        q => panic!("{q:?}"),
                    };
                    self.s.data_reply(reply, self.r.now());
                }
                Action::Phone(q) => {
                    let mut reply = self.r.ask_as(Program::Location, q.clone());
                    if reply.is_none() && q == PhoneRequest::Position {
                        self.r
                            .say("+LGNSS: 1,-33.856800,151.215300,12,1798167900|OK");
                        self.r.written.clear();
                        reply = self.r.replies.pop().map(|r| r.1);
                    }
                    self.s.phone_reply(reply.expect("reply"), self.r.now());
                }
                Action::Reply { reply, .. } => self.replies.push(reply),
                Action::Notify { .. } => {}
            }
        }
    }
    /// Passes on what the phone service signalled.
    fn signals(&mut self) {
        let bits = self.r.told_location();
        if bits & littleos_abi::notify::MESSAGES_CHANGED != 0 {
            self.s.phone_changed(self.r.now());
            self.run();
        }
    }
    fn status(&mut self) -> (Option<Time>, Option<Time>, Option<Fault>) {
        self.replies.clear();
        self.ask(LocationRequest::Status);
        match self.replies.pop() {
            Some(LocationReply::Status {
                sharing,
                last_fault,
            }) => (sharing.last_tried, sharing.last_sent, last_fault),
            other => panic!("{other:?}"),
        }
    }
    fn ask(&mut self, q: LocationRequest) {
        self.s.request(Program::Ui, 1, q, self.r.now());
        self.run();
    }
}

/// Plays a modem that sends whatever it gets, and counts it.
fn sent_from_now(r: &mut Rig, limit: usize) -> usize {
    let mut sent = 0;
    for i in 0..60u8 {
        let written = std::mem::take(&mut r.written);
        if written.is_empty() || sent == limit {
            r.written = written;
            break;
        }
        if written.starts_with("AT+CMGS") {
            r.raw("\r\n> ");
        } else if written.ends_with('\u{1A}') {
            sent += 1;
            r.say(&format!("+CMGS: {i}|OK"));
        } else if written.contains("LGNSS") {
            r.say("+LGNSS: 0|OK");
        } else {
            r.say("OK");
        }
    }
    sent
}

#[test]
fn nothing_goes_out_after_revoke_is_confirmed() {
    for before in 0..=10 {
        let mut w = World::new(10);
        w.ask(LocationRequest::ShareNow);
        w.replies.clear();
        assert_eq!(sent_from_now(&mut w.r, before), before);
        w.ask(LocationRequest::Revoke);
        assert_eq!(w.replies, [LocationReply::Done]);
        assert!(!w.sharing.enabled);
        assert_eq!(sent_from_now(&mut w.r, 99), 0, "after {before}");
        let states = w.r.store.messages.iter().map(|m| m.state);
        let failed = states.filter(|s| *s == MessageState::Failed).count();
        assert_eq!(failed, 10 - before);
    }
}

/// What the modem already has cannot be called back. It is not hidden either.
#[test]
fn only_the_message_with_the_modem_escapes() {
    let mut w = World::new(10);
    w.ask(LocationRequest::ShareNow);
    w.r.raw("\r\n> ");
    w.r.written.clear();
    w.ask(LocationRequest::Revoke);
    w.r.say("+CMGS: 1|OK");
    assert_eq!(sent_from_now(&mut w.r, 99), 0);
    let states: Vec<_> = w.r.store.messages.iter().map(|m| m.state).collect();
    assert_eq!(states[0], MessageState::Sent);
    assert!(states[1..].iter().all(|s| *s == MessageState::Failed));
}

#[test]
fn a_changed_number_is_not_sent_to_without_asking() {
    let mut w = World::new(1);
    w.contacts[0].number = "+15550100".into();
    w.s.data_changed(w.r.now());
    w.run();
    w.ask(LocationRequest::ShareNow);
    let numbers: Vec<_> =
        w.r.store
            .messages
            .iter()
            .map(|m| m.number.clone())
            .collect();
    assert!(numbers.is_empty());
}

/// The defect the tester found: a refused text was shown as sent.
#[test]
fn a_refused_text_is_never_shown_as_sent() {
    let mut w = World::new(2);
    w.ask(LocationRequest::ShareNow);
    for _ in 0..2 {
        w.r.raw("\r\n> ");
        assert_eq!(w.status(), (Some(w.r.now().wall), None, None));
        w.r.say("+CMS ERROR: 38");
        w.signals();
    }
    let (tried, sent, fault) = w.status();
    assert!(tried.is_some() && sent.is_none() && fault.is_some());
    // Then one goes through and the other does not.
    w.ask(LocationRequest::ShareNow);
    w.r.raw("\r\n> ");
    w.r.say("+CMGS: 1|OK");
    w.signals();
    w.r.raw("\r\n> ");
    w.r.say("+CMS ERROR: 38");
    w.signals();
    let (tried, sent, fault) = w.status();
    assert!(sent.is_some() && sent >= tried && fault.is_some());
}

#[test]
fn a_result_after_the_time_limit_still_counts() {
    for (result, sent, fault) in [
        (Some("+CMGS: 1|OK"), true, None),
        (Some("+CMS ERROR: 38"), false, Some(Fault::NoNetwork)),
        // Never a result: nobody knows.
        (None, false, Some(Fault::Unavailable)),
    ] {
        let mut w = World::new(1);
        w.ask(LocationRequest::ShareNow);
        w.r.raw("\r\n> ");
        w.r.wait(61 * SECOND);
        assert_eq!(w.r.store.messages[0].state, MessageState::Failed);
        w.signals();
        let status = w.status();
        assert_eq!((status.1, status.2), (None, None), "it may still go out");
        match result {
            Some(result) => w.r.say(result),
            None => w.r.wait(121 * SECOND),
        }
        w.signals();
        let status = w.status();
        assert_eq!((status.1.is_some(), status.2), (sent, fault));
    }
}
