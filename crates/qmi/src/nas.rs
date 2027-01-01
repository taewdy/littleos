//! Registration, signal and time.
use crate::Error;
use crate::qmi::{Kind, Message};
use crate::reader::Reader;

pub const MAX_NAME: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Registration {
    No,
    Yes,
    Searching,
    Denied,
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Network<'a> {
    pub country: u16,
    pub code: u16,
    /// None if it is not a text fit to show.
    pub name: Option<&'a str>,
}

pub struct Serving<'a> {
    pub registration: Registration,
    /// 4 is 2G, 5 is 3G, 8 is 4G.
    pub radios: &'a [u8],
    pub network: Option<Network<'a>>,
}

impl<'a> Serving<'a> {
    pub fn parse(message: &Message<'a>) -> Result<Self, Error> {
        if message.kind == Kind::Request || message.id != 0x24 {
            return Err(Error::Unknown);
        }
        message.check()?;
        let mut r = message.need(0x01)?;
        let [state, _calls, _data, _network, count] = r.array()?;
        let radios = r.take(count.into())?;
        r.end()?;
        Ok(Serving {
            registration: match state {
                0 => Registration::No,
                1 => Registration::Yes,
                2 => Registration::Searching,
                3 => Registration::Denied,
                _ => Registration::Unknown,
            },
            radios,
            network: message.field(0x12).map(network).transpose()?,
        })
    }
}

/// The network that the SIM belongs to.
pub fn home<'a>(message: &Message<'a>) -> Result<Network<'a>, Error> {
    message.expect(Kind::Response, 0x25)?;
    network(message.need(0x01)?.0)
}

fn network(field: &[u8]) -> Result<Network<'_>, Error> {
    let mut r = Reader(field);
    let (country, code, length) = (r.u16()?, r.u16()?, r.u8()?);
    let name = r.take(length.into())?;
    r.end()?;
    let name = core::str::from_utf8(name)
        .ok()
        .filter(|name| (1..=MAX_NAME).contains(&name.len()) && !name.chars().any(char::is_control));
    Ok(Network {
        country,
        code,
        name,
    })
}

/// Whether 4G calls are possible in this place. None is "not told".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Voice {
    pub lte: Option<bool>,
    pub ims: Option<bool>,
    /// 1 is IMS.
    pub domain: Option<u32>,
}

impl Voice {
    /// Only the answer to a question. The event numbers its fields differently
    /// from 0x24 on, and has no known field for the last two.
    pub fn parse(message: &Message) -> Result<Self, Error> {
        message.expect(Kind::Response, 0x4D)?;
        let flag = |id| {
            let Some(field) = message.field(id) else {
                return Ok(None);
            };
            match field {
                [value @ (0 | 1)] => Ok(Some(*value == 1)),
                [_] => Err(Error::Unknown),
                _ => Err(Error::Length),
            }
        };
        let domain = message.field(0x2A).map(|field| {
            let mut r = Reader(field);
            let domain = r.u32()?;
            r.end()?;
            Ok(domain)
        });
        Ok(Voice {
            lte: flag(0x21)?,
            ims: flag(0x29)?,
            domain: domain.transpose()?,
        })
    }
}

/// For 4G. Without meaning while another radio is in use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Signal {
    pub rssi: i8,
    pub rsrq: i8,
    pub rsrp: i16,
    pub snr: i16,
}

impl Signal {
    /// None if the message is only about other radios.
    pub fn parse(message: &Message) -> Result<Option<Self>, Error> {
        if !matches!(
            (message.kind, message.id),
            (Kind::Response, 0x4F) | (Kind::Indication, 0x51)
        ) {
            return Err(Error::Unknown);
        }
        message.check()?;
        let Some(field) = message.field(0x14) else {
            return Ok(None);
        };
        let mut r = Reader(field);
        let signal = Signal {
            rssi: r.i8()?,
            rsrq: r.i8()?,
            rsrp: r.i16()?,
            snr: r.i16()?,
        };
        r.end()?;
        Ok(Some(signal))
    }
}

/// Universal time from the network.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Time {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    /// Quarter hours from universal time to local time.
    pub offset: Option<i8>,
}

impl Time {
    pub fn parse(message: &Message) -> Result<Self, Error> {
        match (message.kind, message.id) {
            (Kind::Indication, 0x4C) => {
                let mut r = message.need(0x01)?;
                let time = time(&mut r)?;
                r.end()?;
                let Some(field) = message.field(0x10) else {
                    return Ok(time);
                };
                let mut r = Reader(field);
                let offset = offset(&mut r)?;
                r.end()?;
                Ok(Time { offset, ..time })
            }
            (Kind::Response, 0x7D) => {
                message.check()?;
                let mut r = message.need(0x11)?;
                let time = time(&mut r)?;
                let offset = offset(&mut r)?;
                let [_summer, _radio] = r.array()?;
                r.end()?;
                Ok(Time { offset, ..time })
            }
            _ => Err(Error::Unknown),
        }
    }
}

fn time(r: &mut Reader) -> Result<Time, Error> {
    let year = r.u16()?;
    let [month, day, hour, minute, second, _weekday] = r.array()?;
    let days = match month {
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => return Err(Error::Unknown),
    };
    if !(1..=days).contains(&day) || hour > 23 || minute > 59 || second > 59 {
        return Err(Error::Unknown);
    }
    Ok(Time {
        year,
        month,
        day,
        hour,
        minute,
        second,
        offset: None,
    })
}

/// From 12 hours behind to 14 hours ahead.
fn offset(r: &mut Reader) -> Result<Option<i8>, Error> {
    let offset = r.i8()?;
    if !(-48..=56).contains(&offset) {
        return Err(Error::Unknown);
    }
    Ok(Some(offset))
}
