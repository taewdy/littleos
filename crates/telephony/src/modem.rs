//! What the rules for calls and texts need from a modem, whatever language it
//! speaks. The rules say what they want done and are told what happened. How a
//! session starts, which command may follow which and what a late answer means
//! is the modem's side of it.
use crate::pdu::Submit;
use alloc::string::String;
use alloc::vec::Vec;
use littleos_proto::{Fault, Fix, Id, Network};

/// Tells one call of ours from the next. The modem only gives it back.
pub type CallKey = u32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Ok,
    NoCarrier,
    Busy,
    NoAnswer,
    /// With the modem's error number if there was one.
    Refused(Option<u16>),
    /// Unknown result: the modem may or may not have acted.
    TimedOut,
    /// Given up before the modem had all of it, so nothing was done.
    Cancelled,
}

/// Something the rules want done. Each is answered by the report named here.
pub enum Wish {
    /// `Calls`
    ListCalls(CallKey),
    /// `Dialled`
    Dial(CallKey, String),
    /// `Answered`
    Answer(CallKey),
    /// `HungUp`
    HangUp(CallKey),
    /// `SecondRejected`. It is `waiting` if there is also a call of ours.
    RejectSecond { waiting: bool },
    /// Nothing.
    Tone(u8),
    /// `Acknowledged`. For the latest `Text`.
    Acknowledge { stored: bool },
    /// `Part` or `PartPending`
    SendPart(Id, Submit),
    /// `Position`
    Position,
}

/// Which wish the modem could take now.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// Any about a call. These come before everything else.
    Call,
    /// `ListCalls`, which cannot be declined.
    CallList,
    /// Any other.
    Other,
}

pub enum Report {
    /// Bytes for the port.
    Write(Vec<u8>),
    /// Drop everything written that the port has not taken.
    Discard,
    /// Whatever the modem was waiting for is forgotten.
    SessionOver,
    SessionReady,
    /// Also each time that it is still missing.
    NotRegistered,
    /// The calling code of the SIM's country.
    HomeCountry(u16),
    /// A call rings. The number is None if not told, and empty if withheld.
    Ringing(Option<String>),
    /// A second call is waiting.
    Waiting(String),
    /// A call ended. It is not said which.
    CallEnded(Outcome),
    /// A PDU as hexadecimal digits, and its announced length. An empty one means
    /// that it was lost.
    Text(String, usize),
    Calls(CallKey, Outcome, Vec<Call>),
    Dialled(CallKey, Outcome),
    Answered(CallKey, Outcome),
    HungUp(CallKey, Outcome),
    SecondRejected(Outcome),
    Acknowledged(bool),
    /// With the reference that a delivery report will have.
    Part(Id, Outcome, Option<u8>),
    /// Given up for something else, until this time at most. `LatePart` or
    /// `LatePartLost` follows.
    PartPending(Id, u64),
    LatePart(Outcome, Option<u8>),
    /// No answer will come any more.
    LatePartLost,
    Position(Result<Fix, Fault>),
}

/// A call as the modem lists it.
pub struct Call {
    pub incoming: bool,
    pub stage: Stage,
    /// May be empty.
    pub number: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Active,
    Held,
    Dialling,
    Alerting,
    Incoming,
    Waiting,
}

impl Call {
    /// Nobody has answered it here.
    pub fn is_waiting(&self) -> bool {
        matches!(self.stage, Stage::Incoming | Stage::Waiting)
    }

    pub fn is_connected(&self) -> bool {
        matches!(self.stage, Stage::Active | Stage::Held)
    }
}

pub struct State {
    pub is_connected: bool,
    pub network: Network,
    /// What the modem last said, whether or not there is a SIM.
    pub is_registered: bool,
    pub texts: Texts,
    /// The message of which a part is with the modem.
    pub sending: Option<Id>,
    /// Another wish than one about a call could start.
    pub is_free: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Texts {
    /// Not in this state of the modem or the network.
    Unavailable,
    /// Not before the last part is settled, or its answer would be mistaken for
    /// that of the next.
    Unsettled,
    Ready,
}

/// Look for reports after every call but `state` and `next_deadline`. Times are
/// monotonic nanoseconds. `unanswered` tells that the latest `Text` still waits
/// for its `Acknowledge`.
pub trait Modem {
    /// The connection came or went. The first may be repeated without effect.
    fn link(&mut self, connected: bool, now: u64);

    /// Takes bytes until there is something to report, at least one. Returns how
    /// many.
    fn input(&mut self, bytes: &[u8], now: u64) -> usize;

    /// Does what is due.
    fn tick(&mut self, now: u64);

    fn next_deadline(&self, unanswered: bool) -> Option<u64>;

    /// Does what the modem needs for itself at this point, or asks for a wish.
    /// Answer with `start`, or say that there was none in `declined`. Nothing
    /// can start at present if it returns None.
    fn next_ask(&mut self, declined: Option<Ask>, unanswered: bool, now: u64) -> Option<Ask>;

    fn start(&mut self, wish: Wish, now: u64);

    fn next_report(&mut self) -> Option<Report>;

    fn state(&self) -> State;

    /// Keeps the part in `State::sending` from going out if it can. False if it
    /// is too late. `limit` shortens the wait for its answer.
    fn withdraw_part(&mut self, limit: Option<u64>) -> bool;

    /// Shortens the wait for the answer to `Dial` or `Answer`.
    fn hurry_call(&mut self, limit: u64);
}
