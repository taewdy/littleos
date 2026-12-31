//! The SIM. Its identity is never read.
use crate::Error;
use crate::qmi::{Kind, Message};
use crate::reader::Reader;

pub const MAX_CARDS: usize = 4;
pub const MAX_APPLICATIONS: usize = 8;
/// No application is used.
const NONE: u16 = 0xFFFF;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sim {
    Missing,
    /// There is a card, but it is not usable yet or not at all.
    NotReady,
    NeedsPin,
    NeedsPuk,
    Ready,
}

impl Sim {
    /// The state of the application that the modem uses for the network.
    pub fn parse(message: &Message) -> Result<Self, Error> {
        if !matches!(
            (message.kind, message.id),
            (Kind::Response, 0x2F) | (Kind::Indication, 0x32)
        ) {
            return Err(Error::Unknown);
        }
        message.check()?;
        let mut r = message.need(0x10)?;
        let primary = r.u16()?;
        // For other networks and a second SIM.
        r.take(6)?;
        let (mut present, mut used) = (false, None);
        for card in 0..count(&mut r, MAX_CARDS)? {
            let [state, _, _, _, _] = r.array()?;
            present |= state != 0;
            for application in 0..count(&mut r, MAX_APPLICATIONS)? {
                let [_kind, sim, _, _, _, _] = r.array()?;
                let identifier = r.u8()?;
                r.take(identifier.into())?;
                // PIN states and how many attempts are left.
                r.take(7)?;
                if primary != NONE && primary.to_be_bytes().map(usize::from) == [card, application]
                {
                    used = (state == 1).then_some(sim);
                }
            }
        }
        r.end()?;
        Ok(match used {
            Some(7) => Sim::Ready,
            Some(2) => Sim::NeedsPin,
            Some(3) => Sim::NeedsPuk,
            _ if present => Sim::NotReady,
            _ => Sim::Missing,
        })
    }
}

fn count(r: &mut Reader, limit: usize) -> Result<usize, Error> {
    let count = r.u8()?.into();
    if count > limit {
        return Err(Error::TooMany);
    }
    Ok(count)
}
