//! Location sharing by SMS, LOC-001. Off until the person turns it on for
//! contacts they choose. Drive it like [`crate::phone::Phone`], with one
//! addition: look for a waiting request between any two actions, so that a
//! `Revoke` stops messages that have not been handed to the phone service yet.
//! Those that wait there are cancelled before a `Revoke` is confirmed. Only what
//! the modem is already sending can still arrive.
use crate::at::SECOND;
use crate::{Now, date};
use alloc::collections::{BTreeMap, VecDeque};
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
const RETRY: u64 = 5 * SECOND;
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
    /// Messages that wait in the phone service must be cancelled, at this time.
    /// Until that is done nothing new is shared.
    cancel_at: Option<u64>,
    /// The numbers of the recipients when the person agreed, or when this
    /// service started. Another number may be another person.
    numbers: BTreeMap<Id, String>,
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
    /// Cancels what waits in the phone service.
    Cancel,
    Load(Load),
    Configure {
        token: u64,
        wanted: Sharing,
        /// Those that exist, in the order of `wanted`.
        numbers: Vec<String>,
    },
    /// Cancels what waits in the phone service and stores that sharing is off.
    Off {
        token: Option<u64>,
        /// Why it could not be cancelled.
        fault: Option<Fault>,
        /// Whether that was tried.
        tried: bool,
    },
    Share(Share),
}

#[derive(Default)]
struct Load {
    sharing: Option<Sharing>,
    /// Recipients still to be compared with what was agreed.
    unchecked: VecDeque<Id>,
    /// A recipient is gone or has another number.
    dropped: bool,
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
        last_tried: None,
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
            // A restart may have hidden a change of recipients.
            cancel_at: Some(now.monotonic),
            numbers: BTreeMap::new(),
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
        let due_at = self.due_at.filter(|_| self.cancel_at.is_none());
        [self.load_at, due_at, self.cancel_at]
            .into_iter()
            .flatten()
            .min()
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
                let (last_tried, last_sent) = match &self.sharing {
                    Some(old) if old.enabled && enabled => (old.last_tried, old.last_sent),
                    _ => (None, None),
                };
                let wanted = Sharing {
                    enabled,
                    recipients,
                    interval_minutes,
                    last_tried,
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
                let changed = |old: &Sharing| {
                    old.recipients
                        .iter()
                        .any(|id| !wanted.recipients.contains(id))
                };
                if self.sharing.as_ref().is_some_and(changed) {
                    self.cancel_at = Some(self.now.monotonic);
                }
                self.job = Some(Job::Configure {
                    token,
                    wanted,
                    numbers: Vec::new(),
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
        self.cancel_at = Some(self.now.monotonic);
        self.numbers.clear();
        self.last_fault = None;
        self.due_at = None;
        self.share_now = false;
        self.not_before = 0;
        self.load_at = None;
        self.job = Some(Job::Off {
            token,
            fault: None,
            tried: false,
        });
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
            Job::Configure { token, .. }
            | Job::Off {
                token: Some(token), ..
            } => {
                self.reply(token, LocationReply::Fault(Fault::WrongState));
            }
            Job::Load(_) => self.load_at = Some(self.now.monotonic),
            // The time is still set.
            Job::Cancel | Job::Off { token: None, .. } | Job::Share(_) => {}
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
                    Job::Off {
                        token: None,
                        fault: None,
                        tried: self.cancel_at.is_none(),
                    }
                } else {
                    Job::Load(Load::default())
                });
            } else if self.cancel_at.is_some() {
                if self.cancel_at.is_some_and(|at| time >= at) {
                    self.job = Some(Job::Cancel);
                }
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
            Job::Cancel | Job::Off { tried: false, .. } => {
                Action::Phone(PhoneRequest::CancelQueued)
            }
            Job::Load(load) => match (&load.sharing, load.unchecked.front()) {
                (None, _) => Action::Data(DataRequest::GetSharing),
                (_, Some(id)) => Action::Data(DataRequest::GetContact { id: *id }),
                (Some(sharing), None) => set(sharing),
            },
            Job::Off { .. } => set(self.sharing.as_ref()?),
            Job::Configure {
                wanted, numbers, ..
            } => match wanted.recipients.get(numbers.len()) {
                Some(id) => Action::Data(DataRequest::GetContact { id: *id }),
                None if self.cancel_at.is_some() => Action::Phone(PhoneRequest::CancelQueued),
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
            None | Some(Job::Cancel) => {}
            Some(Job::Load(load)) => self.loaded(load, reply),
            Some(Job::Off {
                token,
                fault: not_cancelled,
                ..
            }) => {
                match fault {
                    None => self.unsaved_off = false,
                    Some(_) => self.load_later(),
                }
                let fault = fault.or(not_cancelled);
                self.last_fault = fault;
                self.finish_request(token, fault);
                self.notify();
            }
            Some(Job::Configure {
                token,
                wanted,
                mut numbers,
            }) => match reply {
                DataReply::Contact(contact) if numbers.len() < wanted.recipients.len() => {
                    let agreed = self.numbers.get(&contact.id);
                    if agreed.is_some_and(|n| *n != contact.number) {
                        self.cancel_at = Some(self.now.monotonic);
                    }
                    numbers.push(contact.number);
                    self.job = Some(Job::Configure {
                        token,
                        wanted,
                        numbers,
                    });
                }
                DataReply::Done if numbers.len() == wanted.recipients.len() => {
                    self.last_fault = None;
                    self.not_before = 0;
                    self.numbers = wanted.recipients.iter().copied().zip(numbers).collect();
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

    fn loaded(&mut self, mut load: Load, reply: DataReply) {
        match (reply, &mut load.sharing) {
            (DataReply::Sharing(sharing), None) => {
                if sharing.enabled {
                    load.unchecked = sharing.recipients.iter().copied().collect();
                }
                // Dropped by the data service.
                let gone = |old: &Sharing| {
                    let kept = |id: &Id| sharing.enabled && sharing.recipients.contains(id);
                    old.enabled && !old.recipients.iter().all(kept)
                };
                if self.sharing.as_ref().is_some_and(gone) {
                    self.cancel_at = Some(self.now.monotonic);
                }
                self.numbers.retain(|id, _| sharing.recipients.contains(id));
                load.sharing = Some(sharing);
            }
            (DataReply::Contact(contact), Some(_)) => {
                load.unchecked.pop_front();
                let number = contact.number;
                let agreed = self.numbers.entry(contact.id);
                if *agreed.or_insert_with(|| number.clone()) != number {
                    self.drop_recipient(&mut load, contact.id);
                }
            }
            (DataReply::Fault(Fault::NotFound), Some(_)) if !load.unchecked.is_empty() => {
                if let Some(id) = load.unchecked.pop_front() {
                    self.drop_recipient(&mut load, id);
                }
            }
            // What was dropped is stored.
            (DataReply::Done, Some(_)) if load.unchecked.is_empty() => load.dropped = false,
            _ => return self.load_later(),
        }
        match load.sharing.take() {
            Some(sharing) if load.unchecked.is_empty() && !load.dropped => self.apply(sharing),
            sharing => {
                load.sharing = sharing;
                self.job = Some(Job::Load(load));
            }
        }
    }

    /// The person agreed to share with somebody who is no longer there.
    fn drop_recipient(&mut self, load: &mut Load, gone: Id) {
        load.dropped = true;
        self.cancel_at = Some(self.now.monotonic);
        for sharing in load.sharing.iter_mut().chain(&mut self.sharing) {
            sharing.recipients.retain(|id| *id != gone);
            sharing.enabled &= !sharing.recipients.is_empty();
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
        self.load_at = Some(self.now.monotonic.saturating_add(RETRY));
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
            let wait = match s.last_tried {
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
        let mut share = match self.job.take() {
            Some(Job::Share(share)) => share,
            Some(job) => return self.cancelled(job, reply),
            None => return,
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

    /// The phone service answered `CancelQueued`.
    fn cancelled(&mut self, job: Job, reply: PhoneReply) {
        let failure = match reply {
            PhoneReply::Cancelled { .. } => None,
            PhoneReply::Fault(fault) => Some(fault),
            _ => Some(Fault::Unavailable),
        };
        let again = self.now.monotonic.saturating_add(RETRY);
        self.cancel_at = failure.map(|_| again);
        match (job, failure) {
            (Job::Off { token, .. }, fault) => {
                self.job = Some(Job::Off {
                    token,
                    fault,
                    tried: true,
                });
            }
            // Nothing is changed, so the person can try again.
            (Job::Configure { token, .. }, Some(fault)) => {
                self.finish_request(Some(token), Some(fault));
            }
            (job @ Job::Configure { .. }, None) => self.job = Some(job),
            (_, None) if !self.unsaved_off && self.sharing.as_ref().is_some_and(|s| !s.enabled) => {
                // A `Revoke` that could not be confirmed is complete now.
                if self.last_fault.take().is_some() {
                    self.notify();
                }
            }
            _ => {}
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
                share.previous = sharing.last_tried;
                self.sharing = Some(Sharing {
                    last_tried: Some(self.now.wall),
                    ..sharing
                });
                share.step = Step::Record;
            }
            (Step::Record, DataReply::Done) => share.step = Step::Contact,
            (Step::Contact, DataReply::Contact(contact)) => {
                if self.numbers.get(&contact.id) != Some(&contact.number) {
                    // Changed since. Find out what else did.
                    self.load_at = Some(self.now.monotonic);
                    return self.next_recipient(share);
                }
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
            sharing.last_tried = share.previous;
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
