//! Location sharing by SMS, LOC-001. Off until the person turns it on for
//! contacts they choose. Drive it like [`crate::phone::Phone`], with one
//! addition: look for a waiting request between any two actions, so that a
//! `Revoke` stops messages that have not been handed to the phone service yet.
use crate::at::SECOND;
use crate::{Now, date};
use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;
use littleos_abi::manifest::Program;
use littleos_abi::notify;
use littleos_proto::{
    DataReply, DataRequest, Fault, Fix, Id, Language, LocationReply, LocationRequest, PhoneReply,
    PhoneRequest, Settings, Sharing, Time, check,
};

/// Fits the phone service's outbox with room for the person's own messages.
pub const MAX_RECIPIENTS: usize = 10;
const DATA_RETRY: u64 = 5 * SECOND;
/// After a failed share, unless the interval is due later anyway.
const SHARE_RETRY: u64 = 5 * 60 * SECOND;
const DEFAULT_INTERVAL: u16 = 60;

#[derive(Clone, PartialEq, Eq)]
pub enum Action {
    /// Answer with `data_reply`, or `Fault(Unavailable)` if the call failed.
    Data(DataRequest),
    /// Answer with `phone_reply`, or `Fault(Unavailable)` if the call failed.
    Phone(PhoneRequest),
    Reply {
        token: u64,
        reply: LocationReply,
    },
    Notify {
        program: Program,
        bits: u64,
    },
}

/// Names the action only: positions and recipients must not reach a log.
impl fmt::Debug for Action {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Action::Data(_) => "Data",
            Action::Phone(_) => "Phone",
            Action::Reply { .. } => "Reply",
            Action::Notify { .. } => "Notify",
        })
    }
}

pub struct Sharer {
    now: Now,
    actions: VecDeque<Action>,
    /// What applies now. None until loaded.
    sharing: Option<Sharing>,
    last_fault: Option<Fault>,
    load_at: Option<u64>,
    /// Sharing is off here, but the data service could not be told yet.
    unsaved_off: bool,
    due_at: Option<u64>,
    /// The person asked for a share that has not started yet.
    share_now: bool,
    /// Set after a failure.
    not_before: u64,
    job: Option<Job>,
    asked: Asked,
}

/// Whether an answer is still to come, and whether it matters.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Asked {
    Nothing,
    Data,
    Phone,
    /// The job that asked was cancelled.
    Stale,
}

enum Job {
    Load,
    Configure {
        token: u64,
        wanted: Sharing,
        /// How many recipients are known to exist.
        checked: usize,
    },
    /// Stores that sharing is off.
    Off {
        token: Option<u64>,
    },
    Share(Share),
}

struct Share {
    step: Step,
    fix: Option<Fix>,
    text: String,
    previous: Option<Time>,
    recipients: VecDeque<Id>,
    sent: bool,
    fault: Option<Fault>,
}

#[derive(Clone, Copy)]
enum Step {
    Locate,
    Settings,
    /// Reads the recipients again, in case a contact was deleted.
    Recipients,
    /// Stores the time before sending, so that a crash cannot send repeatedly.
    Record,
    Contact,
    Send,
    /// Nothing was sent after all.
    Restore,
}

fn off() -> Sharing {
    Sharing {
        enabled: false,
        recipients: Vec::new(),
        interval_minutes: DEFAULT_INTERVAL,
        last_sent: None,
    }
}

impl Sharer {
    pub fn new(now: Now) -> Self {
        let mut sharer = Sharer {
            now,
            actions: VecDeque::new(),
            sharing: None,
            last_fault: None,
            load_at: Some(now.monotonic),
            unsaved_off: false,
            due_at: None,
            share_now: false,
            not_before: 0,
            job: None,
            asked: Asked::Nothing,
        };
        sharer.settle();
        sharer
    }

    pub fn next_action(&mut self) -> Option<Action> {
        self.actions.pop_front()
    }

    /// Call when the data service signals `CONTACTS_CHANGED` or `SHARING_CHANGED`.
    pub fn data_changed(&mut self, now: Now) {
        self.now = now;
        self.load_at = Some(now.monotonic);
        self.settle();
    }

    pub fn request(&mut self, sender: Program, token: u64, request: LocationRequest, now: Now) {
        self.now = now;
        let outcome = if request.permits(sender) {
            self.on_request(token, request)
        } else {
            Err(Fault::Denied)
        };
        match outcome {
            Ok(Some(reply)) => self.reply(token, reply),
            Ok(None) => {}
            Err(fault) => self.reply(token, LocationReply::Fault(fault)),
        }
        self.settle();
    }

    pub fn data_reply(&mut self, reply: DataReply, now: Now) {
        self.now = now;
        match core::mem::replace(&mut self.asked, Asked::Nothing) {
            Asked::Data => self.on_data(reply),
            Asked::Stale | Asked::Nothing => {}
            Asked::Phone => self.asked = Asked::Phone,
        }
        self.settle();
    }

    pub fn phone_reply(&mut self, reply: PhoneReply, now: Now) {
        self.now = now;
        match core::mem::replace(&mut self.asked, Asked::Nothing) {
            Asked::Phone => self.on_phone(reply),
            Asked::Stale | Asked::Nothing => {}
            Asked::Data => self.asked = Asked::Data,
        }
        self.settle();
    }

    pub fn tick(&mut self, now: Now) {
        self.now = now;
        self.settle();
    }

    pub fn next_deadline(&self) -> Option<u64> {
        if self.job.is_some() || self.asked != Asked::Nothing {
            return None;
        }
        [self.load_at, self.due_at].into_iter().flatten().min()
    }

    fn on_request(
        &mut self,
        token: u64,
        request: LocationRequest,
    ) -> Result<Option<LocationReply>, Fault> {
        match request {
            LocationRequest::Status => {
                let sharing = self.sharing.clone().ok_or(Fault::Unavailable)?;
                let last_fault = self.last_fault;
                Ok(Some(LocationReply::Status {
                    sharing,
                    last_fault,
                }))
            }
            LocationRequest::Revoke => {
                self.turn_off(off(), Some(token));
                Ok(None)
            }
            LocationRequest::ShareNow => {
                if !self.sharing.as_ref().is_some_and(|s| s.enabled) {
                    return Err(Fault::WrongState);
                }
                if !matches!(self.job, Some(Job::Share(_))) {
                    self.share_now = true;
                    self.schedule();
                }
                Ok(Some(LocationReply::Done))
            }
            LocationRequest::Configure {
                enabled,
                recipients,
                interval_minutes,
            } => {
                let last_sent = match &self.sharing {
                    Some(old) if old.enabled && enabled => old.last_sent,
                    _ => None,
                };
                let wanted = Sharing {
                    enabled,
                    recipients,
                    interval_minutes,
                    last_sent,
                };
                check::sharing(&wanted)?;
                if wanted.recipients.len() > MAX_RECIPIENTS {
                    return Err(Fault::Full);
                }
                if !enabled {
                    self.turn_off(wanted, Some(token));
                    return Ok(None);
                }
                if self.sharing.is_none() || self.unsaved_off {
                    return Err(Fault::Unavailable);
                }
                self.cancel_job();
                self.job = Some(Job::Configure {
                    token,
                    wanted,
                    checked: 0,
                });
                Ok(None)
            }
        }
    }

    /// Takes effect here at once, whatever the data or phone service is doing.
    fn turn_off(&mut self, sharing: Sharing, token: Option<u64>) {
        self.cancel_job();
        self.sharing = Some(sharing);
        self.unsaved_off = true;
        self.last_fault = None;
        self.due_at = None;
        self.share_now = false;
        self.not_before = 0;
        self.load_at = None;
        self.job = Some(Job::Off { token });
        self.notify();
    }

    fn cancel_job(&mut self) {
        let Some(job) = self.job.take() else { return };
        let before = self.actions.len();
        self.actions
            .retain(|a| !matches!(a, Action::Data(_) | Action::Phone(_)));
        if self.actions.len() < before {
            self.asked = Asked::Nothing;
        } else if self.asked != Asked::Nothing {
            self.asked = Asked::Stale;
        }
        match job {
            Job::Configure { token, .. } | Job::Off { token: Some(token) } => {
                self.reply(token, LocationReply::Fault(Fault::WrongState));
            }
            Job::Load => self.load_at = Some(self.now.monotonic),
            Job::Off { token: None } | Job::Share(_) => {}
        }
    }

    fn reply(&mut self, token: u64, reply: LocationReply) {
        self.actions.push_back(Action::Reply { token, reply });
    }

    fn notify(&mut self) {
        let action = Action::Notify {
            program: Program::Ui,
            bits: notify::SHARING_CHANGED,
        };
        if !self.actions.contains(&action) {
            self.actions.push_back(action);
        }
    }

    /// Starts the next job if none is running, and asks its next question.
    fn settle(&mut self) {
        let time = self.now.monotonic;
        if self.job.is_none() {
            if self.load_at.take_if(|at| time >= *at).is_some() {
                self.job = Some(if self.unsaved_off {
                    Job::Off { token: None }
                } else {
                    Job::Load
                });
            } else if self.due_at.take_if(|at| time >= *at).is_some() {
                self.share_now = false;
                self.job = Some(Job::Share(Share {
                    step: Step::Locate,
                    fix: None,
                    text: String::new(),
                    previous: None,
                    recipients: VecDeque::new(),
                    sent: false,
                    fault: None,
                }));
            }
        }
        if self.asked != Asked::Nothing {
            return;
        }
        if let Some(question) = self.question() {
            self.asked = match question {
                Action::Phone(_) => Asked::Phone,
                _ => Asked::Data,
            };
            self.actions.push_back(question);
        }
    }

    fn question(&self) -> Option<Action> {
        let set = |sharing: &Sharing| {
            Action::Data(DataRequest::SetSharing {
                sharing: sharing.clone(),
            })
        };
        Some(match self.job.as_ref()? {
            Job::Load => Action::Data(DataRequest::GetSharing),
            Job::Off { .. } => set(self.sharing.as_ref()?),
            Job::Configure {
                wanted, checked, ..
            } => match wanted.recipients.get(*checked) {
                Some(id) => Action::Data(DataRequest::GetContact { id: *id }),
                None => set(wanted),
            },
            Job::Share(share) => match share.step {
                Step::Locate => Action::Phone(PhoneRequest::Position),
                Step::Settings => Action::Data(DataRequest::GetSettings),
                Step::Recipients => Action::Data(DataRequest::GetSharing),
                Step::Record | Step::Restore => set(self.sharing.as_ref()?),
                Step::Contact | Step::Send => Action::Data(DataRequest::GetContact {
                    id: *share.recipients.front()?,
                }),
            },
        })
    }

    fn on_data(&mut self, reply: DataReply) {
        let fault = match &reply {
            DataReply::Fault(fault) => Some(*fault),
            _ => None,
        };
        match self.job.take() {
            None => {}
            Some(Job::Load) => match reply {
                DataReply::Sharing(sharing) => self.apply(sharing),
                _ => self.load_later(),
            },
            Some(Job::Off { token }) => {
                match fault {
                    None => self.unsaved_off = false,
                    Some(_) => self.load_later(),
                }
                self.finish_request(token, fault);
            }
            Some(Job::Configure {
                token,
                wanted,
                checked,
            }) => match reply {
                DataReply::Contact(_) if checked < wanted.recipients.len() => {
                    self.job = Some(Job::Configure {
                        token,
                        wanted,
                        checked: checked + 1,
                    });
                }
                DataReply::Done if checked == wanted.recipients.len() => {
                    self.last_fault = None;
                    self.not_before = 0;
                    self.apply(wanted);
                    self.finish_request(Some(token), None);
                }
                _ => {
                    // The write may have happened although its answer was lost.
                    self.load_at = Some(self.now.monotonic);
                    self.finish_request(Some(token), Some(fault.unwrap_or(Fault::Unavailable)));
                }
            },
            Some(Job::Share(share)) => self.share_data(share, reply),
        }
    }

    fn finish_request(&mut self, token: Option<u64>, fault: Option<Fault>) {
        if let Some(token) = token {
            self.reply(
                token,
                fault.map_or(LocationReply::Done, LocationReply::Fault),
            );
        }
    }

    fn load_later(&mut self) {
        self.load_at = Some(self.now.monotonic.saturating_add(DATA_RETRY));
    }

    fn apply(&mut self, sharing: Sharing) {
        if self.sharing.as_ref() != Some(&sharing) {
            self.notify();
        }
        self.sharing = Some(sharing);
        self.schedule();
    }

    /// Missed intervals lead to one message, not to one each.
    fn schedule(&mut self) {
        self.due_at = self.sharing.as_ref().and_then(|s| {
            if !s.enabled || s.recipients.is_empty() {
                return None;
            }
            if self.share_now {
                return Some(self.now.monotonic);
            }
            let interval = u64::from(s.interval_minutes) * 60;
            let wait = match s.last_sent {
                None => 0,
                Some(last) => last
                    .saturating_add(interval)
                    .saturating_sub(self.now.wall)
                    // The clock may have been set back.
                    .min(interval),
            };
            let due = self.now.monotonic.saturating_add(wait * SECOND);
            Some(due.max(self.not_before))
        });
    }

    fn on_phone(&mut self, reply: PhoneReply) {
        let Some(Job::Share(mut share)) = self.job.take() else {
            return;
        };
        match (share.step, reply) {
            (Step::Locate, PhoneReply::Position(fix)) => {
                share.fix = Some(fix);
                share.step = Step::Settings;
                self.job = Some(Job::Share(share));
            }
            (Step::Send, PhoneReply::Queued(_)) => {
                share.sent = true;
                self.next_recipient(share);
            }
            (step, reply) => {
                share.fault = Some(match reply {
                    PhoneReply::Fault(fault) => fault,
                    _ => Fault::Unavailable,
                });
                match step {
                    Step::Send => self.next_recipient(share),
                    _ => self.share_finished(share),
                }
            }
        }
    }

    fn share_data(&mut self, mut share: Share, reply: DataReply) {
        match (share.step, reply) {
            (Step::Settings, DataReply::Settings(settings)) => {
                if let Some(fix) = &share.fix {
                    share.text = message_text(&settings, fix);
                }
                share.step = Step::Recipients;
            }
            (Step::Recipients, DataReply::Sharing(sharing)) => {
                if !sharing.enabled || sharing.recipients.is_empty() {
                    return self.apply(sharing);
                }
                share.recipients = sharing.recipients.iter().copied().collect();
                share.previous = sharing.last_sent;
                self.sharing = Some(Sharing {
                    last_sent: Some(self.now.wall),
                    ..sharing
                });
                share.step = Step::Record;
            }
            (Step::Record, DataReply::Done) => share.step = Step::Contact,
            (Step::Contact, DataReply::Contact(contact)) => {
                let request = PhoneRequest::SendSms {
                    number: contact.number,
                    text: share.text.clone(),
                };
                share.step = Step::Send;
                self.actions.push_back(Action::Phone(request));
                self.asked = Asked::Phone;
            }
            // Deleted since. Nothing to report.
            (Step::Contact, DataReply::Fault(Fault::NotFound)) => {
                return self.next_recipient(share);
            }
            (Step::Restore, _) => return self.share_finished(share),
            (step, reply) => {
                share.fault = Some(match reply {
                    DataReply::Fault(fault) => fault,
                    _ => Fault::Unavailable,
                });
                match step {
                    Step::Contact => return self.next_recipient(share),
                    Step::Record => return self.restore(share),
                    _ => return self.share_finished(share),
                }
            }
        }
        self.job = Some(Job::Share(share));
    }

    fn next_recipient(&mut self, mut share: Share) {
        share.recipients.pop_front();
        if !share.recipients.is_empty() {
            share.step = Step::Contact;
            self.job = Some(Job::Share(share));
        } else if share.sent {
            self.share_finished(share);
        } else {
            share.fault = share.fault.or(Some(Fault::NotFound));
            self.restore(share);
        }
    }

    fn restore(&mut self, mut share: Share) {
        if let Some(sharing) = &mut self.sharing {
            sharing.last_sent = share.previous;
        }
        share.step = Step::Restore;
        self.job = Some(Job::Share(share));
    }

    fn share_finished(&mut self, share: Share) {
        self.last_fault = share.fault;
        self.not_before = if share.sent {
            0
        } else {
            self.now.monotonic.saturating_add(SHARE_RETRY)
        };
        self.schedule();
        self.notify();
    }
}

/// Readable without any service: coordinates, accuracy and local time. Always
/// fits one SMS.
pub fn message_text(settings: &Settings, fix: &Fix) -> String {
    let degrees = |e6: i32| {
        let sign = if e6 < 0 { "-" } else { "" };
        let size = e6.unsigned_abs();
        format!("{sign}{}.{:06}", size / 1_000_000, size % 1_000_000)
    };
    let (latitude, longitude) = (degrees(fix.latitude_e6), degrees(fix.longitude_e6));
    let accuracy = fix.accuracy_m.min(99_999);
    let offset = i64::from(settings.utc_offset_minutes);
    // 9999-12-31. Keeps the date to ten characters.
    let time = fix.time.min(253_402_214_400) as i64 + offset * 60;
    let (year, month, day) = date::civil(time.div_euclid(86_400));
    let minutes = time.rem_euclid(86_400) / 60;
    let (hour, minute) = (minutes / 60, minutes % 60);
    let sign = if offset < 0 { '-' } else { '+' };
    let zone = format!("UTC{sign}{:02}:{:02}", offset.abs() / 60, offset.abs() % 60);
    let when = format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02} {zone}");
    match settings.language {
        Language::English => {
            format!("My location: {latitude}, {longitude} (within {accuracy} m)\nAt {when}")
        }
        Language::Korean => {
            format!("내 위치: {latitude}, {longitude} (오차 {accuracy}m)\n{when}")
        }
    }
}
