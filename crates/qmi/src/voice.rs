//! Calls.
use crate::Error;
use crate::qmi::{Kind, Message};
use crate::reader::Reader;

pub const MAX_CALLS: usize = 8;
pub const MAX_DIGITS: usize = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Starting,
    /// It rings here and can be answered.
    Incoming,
    Talking,
    Connecting,
    /// It rings at the other end.
    Alerting,
    Held,
    /// A second call.
    Waiting,
    Ending,
    Ended,
    /// An incoming call that cannot be answered yet.
    Setup,
    /// The call is there, but we do not know this state.
    Unknown(u8),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Number<'a> {
    Digits(&'a str),
    Withheld,
    /// Also if it holds anything but digits.
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Call<'a> {
    pub id: u8,
    pub state: State,
    pub incoming: bool,
    /// The modem treats it as an emergency call.
    pub emergency: bool,
    pub number: Number<'a>,
}

/// All calls that exist. It replaces any earlier list.
pub struct Calls<'a>([Option<Call<'a>>; MAX_CALLS]);

impl<'a> Calls<'a> {
    /// From an answer with the list, or an event about any call.
    pub fn parse(message: &Message<'a>) -> Result<Self, Error> {
        let (calls, numbers) = match (message.kind, message.id) {
            (Kind::Response, 0x2F) => (0x10, 0x11),
            (Kind::Indication, 0x2E) => (0x01, 0x10),
            _ => return Err(Error::Unknown),
        };
        message.check()?;
        let mut list = Calls([None; MAX_CALLS]);
        let mut r = message.need(calls)?;
        let count = count(&mut r)?;
        for at in 0..count {
            let call = call(&mut r)?;
            if list.iter().any(|c| c.id == call.id) {
                return Err(Error::Repeated);
            }
            *list.0.get_mut(at).ok_or(Error::TooMany)? = Some(call);
        }
        r.end()?;
        if let Some(numbers) = message.field(numbers) {
            list.add_numbers(Reader(numbers))?;
        }
        Ok(list)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Call<'a>> {
        self.0.iter().flatten()
    }

    fn add_numbers(&mut self, mut r: Reader<'a>) -> Result<(), Error> {
        let mut seen = [0; MAX_CALLS];
        for at in 0..count(&mut r)? {
            let (id, presentation, length) = (r.u8()?, r.u8()?, r.u8()?);
            let digits = r.take(length.into())?;
            if seen.contains(&id) && id != 0 {
                return Err(Error::Repeated);
            }
            *seen.get_mut(at).ok_or(Error::TooMany)? = id;
            // The number of no call is the sign of a wrong length before it.
            let call = self.0.iter_mut().flatten().find(|c| c.id == id);
            call.ok_or(Error::Unknown)?.number = number(presentation, digits);
        }
        r.end()
    }
}

fn count(r: &mut Reader) -> Result<usize, Error> {
    let count = r.u8()?.into();
    if count > MAX_CALLS {
        return Err(Error::TooMany);
    }
    Ok(count)
}

fn call<'a>(r: &mut Reader<'a>) -> Result<Call<'a>, Error> {
    let [id, state, kind, direction, _, _, _] = r.array()?;
    if id == 0 {
        return Err(Error::Unknown);
    }
    Ok(Call {
        id,
        state: match state {
            1 => State::Starting,
            2 => State::Incoming,
            3 => State::Talking,
            4 => State::Connecting,
            5 => State::Alerting,
            6 => State::Held,
            7 => State::Waiting,
            8 => State::Ending,
            9 => State::Ended,
            10 => State::Setup,
            other => State::Unknown(other),
        },
        incoming: match direction {
            1 => false,
            2 => true,
            _ => return Err(Error::Unknown),
        },
        emergency: kind == 9,
        number: Number::Unknown,
    })
}

fn number(presentation: u8, digits: &[u8]) -> Number<'_> {
    let good = |b: &u8| b.is_ascii_digit() || b"+*#".contains(b);
    match (presentation, core::str::from_utf8(digits)) {
        (1, _) => Number::Withheld,
        (0, Ok(text)) if (1..=MAX_DIGITS).contains(&text.len()) && digits.iter().all(good) => {
            Number::Digits(text)
        }
        _ => Number::Unknown,
    }
}

/// The id of the call that was just dialled.
pub fn dialled(message: &Message) -> Result<u8, Error> {
    message.expect(Kind::Response, 0x20)?;
    let mut r = message.need(0x10)?;
    let id = r.u8()?;
    r.end()?;
    if id == 0 {
        return Err(Error::Unknown);
    }
    Ok(id)
}
