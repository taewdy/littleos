//! QRTR, the packets between the processors of the phone.
use crate::Error;
use crate::reader::Reader;

/// The longest frame for the phone service, and for the program that owns the
/// link.
pub const PHONE_FRAME: usize = 4 << 10;
pub const LINK_FRAME: usize = 16 << 10;
/// The modem's own node.
pub const MODEM: u32 = 0;
/// The port where services are announced.
pub const CONTROL: u32 = 0xFFFF_FFFE;
/// How the control port may be written in 16 bits.
const SHORT_CONTROL: u32 = 0xFFFE;
/// How older software writes it as a destination.
const OLD_CONTROL: u32 = 0xFFFF;
pub const MAX_SERVICES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Address {
    pub node: u32,
    pub port: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Server {
    pub service: u32,
    pub version: u8,
    pub instance: u32,
    pub address: Address,
}

/// What a packet is. All but `Data` and `Resume` go to the control port.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Content<'a> {
    Data(&'a [u8]),
    Hello,
    /// The node is gone, and everything on it.
    Bye,
    NewServer(Server),
    ServerGone(Server),
    ClientGone(Address),
    /// The address can take more.
    Resume(Address),
    /// Nothing that we need, with its type.
    Other(u32),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Packet<'a> {
    pub from: Address,
    pub to: Address,
    /// The sender stops unless this is answered with a `Resume`.
    pub confirm: bool,
    pub content: Content<'a>,
}

impl<'a> Packet<'a> {
    /// Reads one frame of at most `limit` bytes.
    pub fn parse(frame: &'a [u8], limit: usize) -> Result<Self, Error> {
        if frame.len() > limit {
            return Err(Error::TooLong);
        }
        let mut r = Reader(frame);
        let (kind, size, confirm, from, mut to);
        match frame.first() {
            Some(1) => {
                if r.u32()? != 1 {
                    return Err(Error::Unknown);
                }
                kind = r.u32()?;
                from = address(&mut r)?;
                confirm = r.u32()? != 0;
                size = r.u32()?;
                to = address(&mut r)?;
            }
            // Version 2 has the number 3.
            Some(3) => {
                r.u8()?;
                kind = r.u8()?.into();
                confirm = r.u8()? & 1 != 0;
                let options = r.u8()?;
                size = r.u32()?;
                from = short_address(&mut r)?;
                to = short_address(&mut r)?;
                r.take(options.into())?;
            }
            Some(_) => return Err(Error::Unknown),
            None => return Err(Error::Length),
        }
        if to.port == OLD_CONTROL {
            to.port = CONTROL;
        }
        // Filled up to a multiple of 4.
        let size = usize::try_from(size).map_err(|_| Error::Length)?;
        if size == 0 || size.checked_next_multiple_of(4) != Some(r.0.len()) {
            return Err(Error::Length);
        }
        let content = Content::parse(kind, r.take(size)?)?;
        let for_anyone = matches!(content, Content::Data(_) | Content::Resume(_));
        if to.port != CONTROL && !for_anyone {
            return Err(Error::Unknown);
        }
        Ok(Packet {
            from,
            to,
            confirm,
            content,
        })
    }
}

impl<'a> Content<'a> {
    fn parse(kind: u32, payload: &'a [u8]) -> Result<Self, Error> {
        if kind == 1 {
            return Ok(Content::Data(payload));
        }
        if !matches!(kind, 2..=7) {
            return Ok(Content::Other(kind));
        }
        // The type again, then a server or a client, always 20 bytes.
        let mut r = Reader(payload);
        if r.u32()? != kind {
            return Err(Error::Unknown);
        }
        let mut client = Reader(r.0);
        let server = Server {
            service: r.u32()?,
            version: r.u8()?,
            instance: {
                let [a, b, c] = r.array()?;
                u32::from_le_bytes([a, b, c, 0])
            },
            address: address(&mut r)?,
        };
        r.end()?;
        Ok(match kind {
            2 => Content::Hello,
            3 => Content::Bye,
            4 => Content::NewServer(server),
            5 => Content::ServerGone(server),
            6 => Content::ClientGone(address(&mut client)?),
            _ => Content::Resume(address(&mut client)?),
        })
    }
}

fn address(r: &mut Reader) -> Result<Address, Error> {
    Ok(Address {
        node: r.u32()?,
        port: r.u32()?,
    })
}

fn short_address(r: &mut Reader) -> Result<Address, Error> {
    let node = r.u16()?.into();
    let port = match r.u16()?.into() {
        SHORT_CONTROL => CONTROL,
        port => port,
    };
    Ok(Address { node, port })
}

/// The services that the modem has announced.
pub struct Services([Option<Server>; MAX_SERVICES]);

impl Default for Services {
    fn default() -> Self {
        Services([None; MAX_SERVICES])
    }
}

impl Services {
    /// Takes an announcement. Ignores what is not from the modem about itself.
    pub fn update(&mut self, packet: &Packet) -> Result<(), Error> {
        if packet.from.node != MODEM {
            return Ok(());
        }
        match packet.content {
            Content::NewServer(server) if server.address.node == MODEM => {
                let same = |s: &Option<Server>| s.is_some_and(|s| s.address == server.address);
                let place = match self.0.iter().position(same) {
                    Some(at) => self.0.get_mut(at),
                    None => self.0.iter_mut().find(|s| s.is_none()),
                };
                *place.ok_or(Error::TooMany)? = Some(server);
            }
            Content::ServerGone(server) => {
                self.remove(|s| s.address == server.address && s.service == server.service);
            }
            Content::Bye => self.remove(|_| true),
            _ => {}
        }
        Ok(())
    }

    /// Any of them if there are more.
    pub fn find(&self, service: u32) -> Option<Server> {
        self.0
            .iter()
            .flatten()
            .find(|s| s.service == service)
            .copied()
    }

    fn remove(&mut self, which: impl Fn(&Server) -> bool) {
        for place in &mut self.0 {
            if place.as_ref().is_some_and(&which) {
                *place = None;
            }
        }
    }
}
