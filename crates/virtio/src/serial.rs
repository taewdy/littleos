//! virtio-console with multiple ports, exposing the modem port.
//!
//! The device announces ports by number and name. This driver opens only the
//! one called [`PORT_NAME`]. Queues for all supported port numbers are set up
//! in advance because the specification does not allow it once the device is
//! live, but buffers are posted for the modem port alone.

use crate::queue::{self, Queue, Segment};
use crate::transport::{CONFIG, Core};
use crate::{Barrier, DeviceType, Dma, Error, Mmio};

/// Name of the one port this driver opens.
pub const PORT_NAME: &[u8] = b"littleos.modem";
/// The modem must have a port number below this.
pub const MAX_PORTS: usize = 8;
/// DMA region the kernel supplies, aligned to [`crate::DMA_ALIGN`].
pub const DMA_BYTES: usize = PORT_BUFFERS + MAX_PORTS * 2 * BUFFERS * BUFFER;
/// Most bytes that can be queued in each direction.
pub const BUFFERED: usize = BUFFERS * BUFFER;

const BUFFERS: usize = 8;
const BUFFER: usize = 256;
const RING: usize = queue::bytes(BUFFERS);

/// Enough for an announcement of every port the specification's 31-port
/// devices have, since a device may drop messages that find no buffer.
const INCOMING: usize = 32;
const INCOMING_BYTES: usize = 128;
const OUTGOING: usize = 16;
const MESSAGE: usize = 8;

const CONTROL_RECEIVE: u16 = 2;
const CONTROL_RECEIVE_RING: usize = 0;
const CONTROL_SEND_RING: usize = queue::bytes(INCOMING);
const PORT_RINGS: usize = CONTROL_SEND_RING + queue::bytes(OUTGOING);
const OUTGOING_BUFFERS: usize = PORT_RINGS + MAX_PORTS * 2 * RING;
const INCOMING_BUFFERS: usize = OUTGOING_BUFFERS + OUTGOING * MESSAGE;
const PORT_BUFFERS: usize = (INCOMING_BUFFERS + INCOMING * INCOMING_BYTES).next_multiple_of(4096);

const FEATURE_MULTIPORT: u64 = 1 << 1;

const DEVICE_READY: u16 = 0;
const PORT_ADD: u16 = 1;
const PORT_REMOVE: u16 = 2;
const PORT_READY: u16 = 3;
const CONSOLE_PORT: u16 = 4;
const PORT_OPEN: u16 = 6;
const PORT_NAMED: u16 = 7;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Events {
    /// `read` will return bytes.
    pub readable: bool,
    /// Space appeared after `write` had accepted less than it was offered.
    pub writable: bool,
    /// The modem link came up or went away, possibly both.
    pub changed: bool,
}

struct Port {
    receive: Queue<BUFFERS>,
    transmit: Queue<BUFFERS>,
    present: bool,
    host_open: bool,
    /// Messages still to be sent.
    owes_ready: bool,
    owes_open: bool,
    /// Transmit buffers the device had not returned when the host closed.
    lost: [bool; BUFFERS],
}

impl Port {
    const fn new(number: usize) -> Port {
        let first = if number == 0 { 0 } else { 2 + 2 * number } as u16;
        let ring = PORT_RINGS + number * 2 * RING;
        Port {
            receive: Queue::new(first, ring, BUFFERS as u16, 1),
            transmit: Queue::new(first + 1, ring + RING, BUFFERS as u16, 1),
            present: false,
            host_open: false,
            owes_ready: false,
            owes_open: false,
            lost: [false; BUFFERS],
        }
    }

    fn forget(&mut self) {
        self.present = false;
        self.host_open = false;
        self.owes_ready = false;
        self.owes_open = false;
    }

    fn note_lost(&mut self) {
        for (slot, lost) in self.lost.iter_mut().enumerate() {
            *lost = self.transmit.is_owned(slot);
        }
    }
}

/// Received buffers not yet read, oldest first.
struct Received {
    entries: [(usize, usize); BUFFERS],
    first: usize,
    count: usize,
    /// Bytes already read from the oldest.
    consumed: usize,
}

impl Received {
    const EMPTY: Received = Received {
        entries: [(0, 0); BUFFERS],
        first: 0,
        count: 0,
        consumed: 0,
    };

    fn push(&mut self, slot: usize, len: usize) {
        // Each slot is here at most once, so there is always room.
        self.entries[(self.first + self.count) % BUFFERS] = (slot, len);
        self.count += 1;
    }

    fn oldest(&self) -> Option<(usize, usize)> {
        (self.count > 0).then(|| self.entries[self.first])
    }

    fn pop(&mut self) {
        self.first = (self.first + 1) % BUFFERS;
        self.count -= 1;
        self.consumed = 0;
    }
}

pub struct Serial<M, D, B> {
    pub(crate) core: Core<M, D, B>,
    control_receive: Queue<INCOMING>,
    control_send: Queue<OUTGOING>,
    ports: [Port; MAX_PORTS],
    /// Ports the device may use, from its configuration.
    port_limit: u32,
    /// Announced ports beyond [`MAX_PORTS`] that still need a refusal.
    refusals: u32,
    owes_device_ready: bool,
    modem: Option<usize>,
    received: Received,
    /// The last `write` could not take everything.
    wants_space: bool,
}

impl<M: Mmio, D: Dma, B: Barrier> Serial<M, D, B> {
    /// Starts the device. The link comes up later, through
    /// [`Self::handle_interrupt`].
    pub fn new(mmio: M, dma: D, barrier: B) -> Result<Self, Error> {
        let mut serial = Serial {
            core: Core::new(mmio, dma, barrier, DeviceType::Serial, DMA_BYTES)?,
            control_receive: Queue::new(CONTROL_RECEIVE, CONTROL_RECEIVE_RING, INCOMING as u16, 1),
            control_send: Queue::new(CONTROL_RECEIVE + 1, CONTROL_SEND_RING, OUTGOING as u16, 1),
            ports: core::array::from_fn(Port::new),
            port_limit: 0,
            refusals: 0,
            owes_device_ready: false,
            modem: None,
            received: Received::EMPTY,
            wants_space: false,
        };
        serial.restart()?;
        Ok(serial)
    }

    /// Resets the device and looks for the modem again. Unread and unsent
    /// bytes are lost.
    pub fn restart(&mut self) -> Result<(), Error> {
        self.core.reset()?;
        for port in &mut self.ports {
            port.forget();
            port.lost = [false; BUFFERS];
        }
        self.refusals = 0;
        self.modem = None;
        self.received = Received::EMPTY;
        self.wants_space = false;
        self.start().inspect_err(|_| self.core.fail())
    }

    fn start(&mut self) -> Result<(), Error> {
        if self.core.negotiate(FEATURE_MULTIPORT)? & FEATURE_MULTIPORT == 0 {
            return Err(Error::Unsupported);
        }
        self.port_limit = self.core.read_config(|m| m.read32(CONFIG + 4))?;
        if self.port_limit == 0 {
            return Err(Error::Unsupported);
        }
        self.core.configure(&mut self.control_receive)?;
        self.core.configure(&mut self.control_send)?;
        let usable = MAX_PORTS.min(self.port_limit as usize);
        for port in &mut self.ports[..usable] {
            self.core.configure(&mut port.receive)?;
            self.core.configure(&mut port.transmit)?;
        }
        for slot in 0..INCOMING {
            self.offer_control(slot)?;
        }
        self.core.start();
        self.core.notify(self.control_receive.index());
        self.owes_device_ready = true;
        self.send_owed()
    }

    /// True while the modem port exists and the host side has it open.
    pub fn link_up(&self) -> bool {
        !self.core.failed() && self.modem.is_some_and(|port| self.ports[port].host_open)
    }

    /// Transmit buffers the device kept when the host closed the port. QEMU
    /// never returns a half-sent one. Only a restart brings them back.
    pub fn lost_transmit_buffers(&self) -> usize {
        let lost = |port: &Port| port.lost.iter().filter(|lost| **lost).count();
        self.ports.iter().map(lost).sum()
    }

    /// True once [`Self::restart`] would bring back lost transmit buffers
    /// without losing anything: every received byte has been read, and the
    /// link is down or nothing can be sent any more. Ask after each
    /// `handle_interrupt` and `read`.
    pub fn needs_restart(&self) -> bool {
        let lost = self.lost_transmit_buffers();
        self.received.count == 0 && lost > 0 && (!self.link_up() || lost >= BUFFERS)
    }

    /// Acknowledges the interrupt, runs the port handshake and collects data.
    pub fn handle_interrupt(&mut self) -> Result<Events, Error> {
        self.core.interrupt()?;
        let result = self.collect();
        self.core.guard(result)
    }

    fn collect(&mut self) -> Result<Events, Error> {
        let mut events = Events::default();
        let mut returned = [0; INCOMING];
        let mut count = 0;
        // Buffers are offered again only afterwards, so this is bounded.
        while let Some((slot, written)) = self.control_receive.complete(&mut self.core)? {
            returned[count] = slot;
            count += 1;
            let mut bytes = [0; INCOMING_BYTES];
            let message = &mut bytes[..(written as usize).min(INCOMING_BYTES)];
            self.core
                .dma
                .read(INCOMING_BUFFERS + slot * INCOMING_BYTES, message)?;
            let before = self.link_up();
            self.control(message)?;
            events.changed |= self.link_up() != before;
        }
        for slot in &returned[..count] {
            self.offer_control(*slot)?;
        }
        if count > 0 {
            self.core.notify(self.control_receive.index());
        }
        while self.control_send.complete(&mut self.core)?.is_some() {}
        self.send_owed()?;

        if let Some(number) = self.modem {
            let port = &mut self.ports[number];
            let mut freed = false;
            while let Some((slot, _)) = port.transmit.complete(&mut self.core)? {
                port.lost[slot] = false;
                freed = true;
            }
            if freed && self.wants_space {
                self.wants_space = false;
                events.writable = true;
            }
            self.receive(number)?;
        }
        events.readable = self.received.count > 0;
        Ok(events)
    }

    /// Reads received bytes in order. Zero means there are none. Bytes that
    /// arrived before the host closed the port can still be read.
    pub fn read(&mut self, out: &mut [u8]) -> Result<usize, Error> {
        self.core.ready()?;
        let Some(number) = self.modem else {
            return Ok(0);
        };
        let result = self.read_port(number, out);
        self.core.guard(result)
    }

    fn read_port(&mut self, number: usize, out: &mut [u8]) -> Result<usize, Error> {
        self.receive(number)?;
        let mut copied = 0;
        let mut offered = false;
        while copied < out.len() {
            let Some((slot, len)) = self.received.oldest() else {
                break;
            };
            let start = self.received.consumed;
            let part = (len - start).min(out.len() - copied);
            let offset = receive_buffer(number, slot) + start;
            self.core
                .dma
                .read(offset, &mut out[copied..copied + part])?;
            copied += part;
            self.received.consumed += part;
            if self.received.consumed == len {
                self.received.pop();
                self.offer_receive(number, slot)?;
                offered = true;
            }
        }
        if offered {
            self.core.notify(self.ports[number].receive.index());
        }
        Ok(copied)
    }

    /// Queues bytes and returns how many were accepted, possibly fewer than
    /// offered. Accepts none while the link is down. Accepted bytes are lost
    /// if the host closes the port before reading them.
    pub fn write(&mut self, bytes: &[u8]) -> Result<usize, Error> {
        self.core.ready()?;
        let Some(number) = self.modem.filter(|_| self.link_up()) else {
            return Ok(0);
        };
        let result = self.write_port(number, bytes);
        let accepted = self.core.guard(result)?;
        self.wants_space = accepted < bytes.len();
        Ok(accepted)
    }

    fn write_port(&mut self, number: usize, bytes: &[u8]) -> Result<usize, Error> {
        let port = &mut self.ports[number];
        let mut accepted = 0;
        for chunk in bytes.chunks(BUFFER) {
            let Some(slot) = port.transmit.free_slot() else {
                break;
            };
            let offset = transmit_buffer(number, slot);
            self.core.dma.write(offset, chunk)?;
            let segment = Segment {
                offset,
                len: chunk.len() as u32,
                device_writes: false,
            };
            port.transmit.submit(&mut self.core, slot, &[segment])?;
            accepted += chunk.len();
        }
        if accepted > 0 {
            self.core.notify(port.transmit.index());
        }
        Ok(accepted)
    }

    /// Acts on one message from the device. Nonsense is ignored: it cannot
    /// harm the rings.
    fn control(&mut self, message: &[u8]) -> Result<(), Error> {
        let Some((header, extra)) = message.split_first_chunk::<MESSAGE>() else {
            return Ok(());
        };
        let [a, b, c, d, e0, e1, v0, v1] = *header;
        let id = u32::from_le_bytes([a, b, c, d]);
        let event = u16::from_le_bytes([e0, e1]);
        let value = u16::from_le_bytes([v0, v1]);
        if id >= self.port_limit {
            return Ok(());
        }
        let number = id as usize;
        let Some(port) = self.ports.get_mut(number) else {
            if event == PORT_ADD && id < u32::BITS {
                self.refusals |= 1 << id;
            }
            return Ok(());
        };
        if event == PORT_ADD && !port.present {
            port.present = true;
            port.owes_ready = true;
            return Ok(());
        }
        if !port.present {
            return Ok(());
        }
        match event {
            PORT_REMOVE => {
                port.forget();
                if self.modem == Some(number) {
                    port.note_lost();
                    self.modem = None;
                    self.received = Received::EMPTY;
                    self.wants_space = false;
                }
            }
            CONSOLE_PORT => port.owes_open = true,
            PORT_OPEN => {
                let was_open = port.host_open;
                port.host_open = value != 0;
                if was_open && !port.host_open && self.modem == Some(number) {
                    // Everything the device returned at close is already in
                    // the ring, because it sends this message afterwards.
                    while let Some((slot, _)) = port.transmit.complete(&mut self.core)? {
                        port.lost[slot] = false;
                    }
                    port.note_lost();
                }
            }
            PORT_NAMED if self.modem.is_none() => {
                // QEMU appends a NUL that the specification does not have.
                if extra.strip_suffix(&[0]).unwrap_or(extra) == PORT_NAME {
                    port.owes_open = true;
                    self.modem = Some(number);
                    self.prepare_receive(number)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Posts every receive buffer, dropping bytes from an earlier plug-in.
    fn prepare_receive(&mut self, number: usize) -> Result<(), Error> {
        while self.ports[number]
            .receive
            .complete(&mut self.core)?
            .is_some()
        {}
        for slot in 0..BUFFERS {
            if !self.ports[number].receive.is_owned(slot) {
                self.offer_receive(number, slot)?;
            }
        }
        self.core.notify(self.ports[number].receive.index());
        Ok(())
    }

    /// Collects received buffers. Empty ones go straight back.
    fn receive(&mut self, number: usize) -> Result<(), Error> {
        let mut empty = [false; BUFFERS];
        while let Some((slot, written)) = self.ports[number].receive.complete(&mut self.core)? {
            if written == 0 {
                empty[slot] = true;
            } else {
                self.received.push(slot, written as usize);
            }
        }
        if empty.contains(&true) {
            for slot in (0..BUFFERS).filter(|slot| empty[*slot]) {
                self.offer_receive(number, slot)?;
            }
            self.core.notify(self.ports[number].receive.index());
        }
        Ok(())
    }

    /// Sends as many outstanding control messages as there is room for. The
    /// rest go out when the device returns buffers.
    fn send_owed(&mut self) -> Result<(), Error> {
        let mut sent = false;
        while let Some(slot) = self.control_send.free_slot() {
            let Some((id, event, value)) = self.next_owed() else {
                break;
            };
            let mut message = [0; MESSAGE];
            message[..4].copy_from_slice(&id.to_le_bytes());
            message[4..6].copy_from_slice(&event.to_le_bytes());
            message[6..].copy_from_slice(&value.to_le_bytes());
            let offset = OUTGOING_BUFFERS + slot * MESSAGE;
            self.core.dma.write(offset, &message)?;
            let segment = Segment {
                offset,
                len: MESSAGE as u32,
                device_writes: false,
            };
            self.control_send.submit(&mut self.core, slot, &[segment])?;
            sent = true;
        }
        if sent {
            self.core.notify(self.control_send.index());
        }
        Ok(())
    }

    fn next_owed(&mut self) -> Option<(u32, u16, u16)> {
        if core::mem::take(&mut self.owes_device_ready) {
            return Some((0, DEVICE_READY, 1));
        }
        for (number, port) in self.ports.iter_mut().enumerate() {
            if core::mem::take(&mut port.owes_ready) {
                return Some((number as u32, PORT_READY, 1));
            }
            if core::mem::take(&mut port.owes_open) {
                return Some((number as u32, PORT_OPEN, 1));
            }
        }
        if self.refusals != 0 {
            let id = self.refusals.trailing_zeros();
            self.refusals &= self.refusals - 1;
            return Some((id, PORT_READY, 0));
        }
        None
    }

    fn offer_control(&mut self, slot: usize) -> Result<(), Error> {
        let buffer = Segment {
            offset: INCOMING_BUFFERS + slot * INCOMING_BYTES,
            len: INCOMING_BYTES as u32,
            device_writes: true,
        };
        self.control_receive.submit(&mut self.core, slot, &[buffer])
    }

    fn offer_receive(&mut self, number: usize, slot: usize) -> Result<(), Error> {
        let buffer = Segment {
            offset: receive_buffer(number, slot),
            len: BUFFER as u32,
            device_writes: true,
        };
        self.ports[number]
            .receive
            .submit(&mut self.core, slot, &[buffer])
    }
}

const fn receive_buffer(port: usize, slot: usize) -> usize {
    PORT_BUFFERS + (port * 2 * BUFFERS + slot) * BUFFER
}

const fn transmit_buffer(port: usize, slot: usize) -> usize {
    receive_buffer(port, BUFFERS + slot)
}
