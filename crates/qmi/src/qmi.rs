//! QMI messages: a header, then fields.
use crate::Error;
use crate::reader::Reader;

pub const MAX_FIELDS: usize = 64;
const RESULT: u8 = 0x02;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Request,
    Response,
    Indication,
}

/// The length of every field is checked, and no type appears twice.
#[derive(Clone, Copy)]
pub struct Message<'a> {
    pub kind: Kind,
    pub transaction: u16,
    pub id: u16,
    fields: &'a [u8],
}

impl<'a> Message<'a> {
    /// Reads the content of one `Data` packet.
    pub fn parse(data: &'a [u8]) -> Result<Self, Error> {
        let mut r = Reader(data);
        let kind = match r.u8()? {
            0 => Kind::Request,
            2 => Kind::Response,
            4 => Kind::Indication,
            _ => return Err(Error::Unknown),
        };
        let (transaction, id, length) = (r.u16()?, r.u16()?, r.u16()?);
        if usize::from(length) != r.0.len() {
            return Err(Error::Length);
        }
        let fields = r.0;
        let mut seen = [false; 256];
        let mut count = 0;
        while !r.0.is_empty() {
            let (id, _) = field(&mut r)?;
            count += 1;
            if count > MAX_FIELDS {
                return Err(Error::TooMany);
            }
            let seen = seen.get_mut(usize::from(id)).ok_or(Error::Unknown)?;
            if core::mem::replace(seen, true) {
                return Err(Error::Repeated);
            }
        }
        Ok(Message {
            kind,
            transaction,
            id,
            fields,
        })
    }

    /// The value of a field, if it is there.
    pub fn field(&self, id: u8) -> Option<&'a [u8]> {
        let mut r = Reader(self.fields);
        while let Ok((other, value)) = field(&mut r) {
            if other == id {
                return Some(value);
            }
        }
        None
    }

    pub(crate) fn need(&self, id: u8) -> Result<Reader<'a>, Error> {
        self.field(id).map(Reader).ok_or(Error::Missing)
    }

    /// `Refused` if this is the answer to something that failed.
    pub fn check(&self) -> Result<(), Error> {
        if self.kind != Kind::Response {
            return Ok(());
        }
        let mut r = self.need(RESULT)?;
        let (status, error) = (r.u16()?, r.u16()?);
        r.end()?;
        match status {
            0 => Ok(()),
            _ => Err(Error::Refused(error)),
        }
    }

    /// Checks that it is this message, and not one that says it failed.
    pub(crate) fn expect(&self, kind: Kind, id: u16) -> Result<(), Error> {
        if (self.kind, self.id) != (kind, id) {
            return Err(Error::Unknown);
        }
        self.check()
    }
}

fn field<'a>(r: &mut Reader<'a>) -> Result<(u8, &'a [u8]), Error> {
    let (id, length) = (r.u8()?, r.u16()?);
    Ok((id, r.take(length.into())?))
}
