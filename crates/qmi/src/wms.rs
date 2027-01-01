//! Texts.
use crate::Error;
use crate::qmi::{Kind, Message};
use crate::reader::Reader;

pub const MAX_PDU: usize = 176;
/// More are listed again once these are dealt with.
pub const MAX_STORED: usize = 255;
/// 3GPP point to point.
const FORMAT: u8 = 6;

/// A text or a delivery report that the network delivers now.
pub struct Arrival<'a> {
    pub wants_acknowledgement: bool,
    /// Names it in the acknowledgement.
    pub key: u32,
    /// Without the address of the service centre.
    pub tpdu: &'a [u8],
}

impl<'a> Arrival<'a> {
    pub fn parse(message: &Message<'a>) -> Result<Self, Error> {
        message.expect(Kind::Indication, 0x01)?;
        let mut r = message.need(0x11)?;
        let wants_acknowledgement = match r.u8()? {
            0 => true,
            1 => false,
            _ => return Err(Error::Unknown),
        };
        Ok(Arrival {
            wants_acknowledgement,
            key: r.u32()?,
            tpdu: pdu(r)?,
        })
    }
}

/// Why a text was not sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cause {
    pub error: u16,
    pub rp: Option<u16>,
    pub tp: Option<u8>,
    /// Trying again would not help, or may help. None if not told.
    pub permanent: Option<bool>,
}

/// The answer to a text that was handed over, with the reference that its
/// delivery report will have.
pub fn sent(message: &Message) -> Result<Result<u16, Cause>, Error> {
    match message.expect(Kind::Response, 0x20) {
        Ok(()) => {
            let mut r = message.need(0x01)?;
            let reference = r.u16()?;
            r.end()?;
            Ok(Ok(reference))
        }
        Err(Error::Refused(error)) => {
            let mut cause = Cause {
                error,
                rp: None,
                tp: None,
                permanent: None,
            };
            if let Some(field) = message.field(0x12) {
                let mut r = Reader(field);
                (cause.rp, cause.tp) = (Some(r.u16()?), Some(r.u8()?));
                r.end()?;
            }
            if let Some(field) = message.field(0x13) {
                let mut r = Reader(field);
                cause.permanent = match r.u8()? {
                    0 => Some(false),
                    1 => Some(true),
                    _ => None,
                };
                r.end()?;
            }
            Ok(Err(cause))
        }
        Err(error) => Err(error),
    }
}

/// Texts that the modem kept: the index and tag of each.
pub struct Stored<'a>(&'a [[u8; 5]]);

impl<'a> Stored<'a> {
    pub fn parse(message: &Message<'a>) -> Result<Self, Error> {
        message.expect(Kind::Response, 0x31)?;
        let mut r = message.need(0x01)?;
        let count = r.u32()?;
        let (items, rest) = r.0.as_chunks();
        if !rest.is_empty() || u32::try_from(items.len()) != Ok(count) {
            return Err(Error::Length);
        }
        Ok(Stored(items))
    }

    /// At most `MAX_STORED`.
    pub fn iter(&self) -> impl Iterator<Item = (u32, u8)> {
        let split = |[a, b, c, d, tag]: &[u8; 5]| (u32::from_le_bytes([*a, *b, *c, *d]), *tag);
        self.0.iter().take(MAX_STORED).map(split)
    }

    pub fn has_more(&self) -> bool {
        self.0.len() > MAX_STORED
    }
}

/// One of them. Whether the address of the service centre comes first is not
/// known before a phone shows it.
pub fn read<'a>(message: &Message<'a>) -> Result<&'a [u8], Error> {
    message.expect(Kind::Response, 0x22)?;
    let mut r = message.need(0x01)?;
    let _tag = r.u8()?;
    pdu(r)
}

/// Format, length and bytes, and nothing after them.
fn pdu(mut r: Reader<'_>) -> Result<&[u8], Error> {
    if r.u8()? != FORMAT {
        return Err(Error::Unknown);
    }
    let length = r.u16()?.into();
    let pdu = r.take(length)?;
    r.end()?;
    match length {
        0 => Err(Error::Length),
        1..=MAX_PDU => Ok(pdu),
        _ => Err(Error::TooLong),
    }
}
