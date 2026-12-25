//! Finds the phone's virtio devices and presents them to the kernel logic.
//!
//! An interrupt handler never resets a device: it silences the line, marks the
//! device as broken and leaves the reset to [`Devices::poll`], which the kernel
//! calls with no interrupt in progress. Resets do not wait for an answer.
//!
//! A driver that keeps failing is given up. Its shared memory is never reused,
//! because the device might still write to it.

use crate::hardware::{Device, Devices, Display, Events, Operation};
use crate::input::Queue;
use littleos_abi::{Error, InputEvent, SECTOR};
use littleos_virtio::block::{self, Block, Token};
use littleos_virtio::gpu::{self, Gpu, Rect, Ticket};
use littleos_virtio::input::{self, Input};
use littleos_virtio::serial::{self, Serial};
use littleos_virtio::{Barrier, DeviceType, Dma, Driver, Error as Fault, Mmio, probe};

/// Device slots of the board.
pub const SLOTS: usize = 32;
const INPUTS: usize = 4;
/// More resets than this in quick succession end a device for good.
const RESETS: u32 = 8;
/// Each such time without a fault makes up for one reset.
const FORGIVENESS: u64 = 60_000_000_000;
/// Interrupts without finished work, within this time, that mean a stuck line.
const STRIKES: u32 = 64;
const STRIKE_TIME: u64 = 100_000_000;

const EVERYTHING: Rect = Rect {
    x: 0,
    y: 0,
    width: gpu::WIDTH,
    height: gpu::HEIGHT,
};

/// The hardware behind the devices.
pub trait Board {
    type Registers: Mmio;
    type Shared: Dma;
    type Fence: Barrier;
    fn registers(&self, slot: usize) -> Self::Registers;
    fn fence(&self) -> Self::Fence;
    /// Let the interrupt of a slot through, or silence it.
    fn allow(&mut self, slot: usize, allow: bool);
    /// Nanoseconds since boot.
    fn now(&self) -> u64;
}

/// Decides whether a faulty device deserves another reset.
struct Health {
    resets: u32,
    last: u64,
}

impl Health {
    fn may_reset(&mut self, now: u64) -> bool {
        let forgiven = now.saturating_sub(self.last) / FORGIVENESS;
        let forgiven = u32::try_from(forgiven).unwrap_or(u32::MAX);
        self.resets = self.resets.saturating_sub(forgiven) + 1;
        self.last = now;
        self.resets <= RESETS
    }
}

/// Notices an interrupt line that fires although the device finished nothing.
struct Line {
    completions: u32,
    strikes: u32,
    since: u64,
}

impl Line {
    fn new(completions: u32) -> Self {
        Line {
            completions,
            strikes: 0,
            since: 0,
        }
    }

    /// Call after serving each interrupt.
    fn is_stuck(&mut self, completions: u32, now: u64) -> bool {
        if completions != self.completions || now.saturating_sub(self.since) > STRIKE_TIME {
            (self.completions, self.strikes, self.since) = (completions, 0, now);
        }
        self.strikes += 1;
        self.strikes > STRIKES
    }
}

/// A running driver and the slot it owns.
struct Unit<T> {
    device: T,
    slot: usize,
    /// Its line is silent, or soon will be, until the next reset.
    broken: bool,
    health: Health,
    line: Line,
}

impl<T: Driver> Unit<T> {
    /// Accept a new device, or make sure it stays quiet.
    fn start(
        board: &mut impl Board,
        slot: usize,
        device: Result<T, Fault>,
        check: impl FnOnce(&T) -> Result<(), Fault>,
    ) -> Option<Self> {
        let mut device = device.ok()?;
        if check(&device).is_err() {
            device.stop();
            return None;
        }
        board.allow(slot, true);
        Some(Unit {
            line: Line::new(device.completions()),
            device,
            slot,
            broken: false,
            health: Health { resets: 0, last: 0 },
        })
    }
}

/// The system call interface promises this transfer size.
fn is_usable<M: Mmio, D: Dma, B: Barrier>(disk: &Block<M, D, B>) -> Result<(), Fault> {
    if disk.max_transfer() == block::MAX_TRANSFER {
        Ok(())
    } else {
        Err(Fault::Unsupported)
    }
}

/// Reset a broken device, or give it up for good.
fn revive<T: Driver>(
    board: &mut impl Board,
    unit: &mut Option<Unit<T>>,
    prepare: impl FnOnce(&mut T) -> Result<(), Fault>,
) {
    let Some(live) = unit else { return };
    let restarted = live.health.may_reset(board.now())
        && live
            .device
            .restart()
            .and_then(|()| prepare(&mut live.device))
            .is_ok();
    if restarted {
        live.broken = false;
        live.line = Line::new(live.device.completions());
        board.allow(live.slot, true);
    } else {
        live.device.stop();
        board.allow(live.slot, false);
        *unit = None;
    }
}

fn is_from<T>(unit: &Option<Unit<T>>, slot: usize) -> bool {
    unit.as_ref().is_some_and(|u| u.slot == slot)
}

fn is_broken<T>(unit: &Option<Unit<T>>) -> bool {
    unit.as_ref().is_some_and(|u| u.broken)
}

/// After an interrupt was served: may the next one come?
fn is_sound<T: Driver>(unit: &mut Option<Unit<T>>, now: u64) -> bool {
    unit.as_mut().is_some_and(|u| {
        u.broken |= u.line.is_stuck(u.device.completions(), now);
        !u.broken
    })
}

fn error(fault: Fault) -> Error {
    match fault {
        Fault::Busy => Error::Busy,
        Fault::BadArgument | Fault::OutOfRange => Error::BadArgument,
        _ => Error::Io,
    }
}

type Disk<B> =
    Option<Unit<Block<<B as Board>::Registers, <B as Board>::Shared, <B as Board>::Fence>>>;
type Screen<B> =
    Option<Unit<Gpu<<B as Board>::Registers, <B as Board>::Shared, <B as Board>::Fence>>>;
type Keys<B> =
    Option<Unit<Input<<B as Board>::Registers, <B as Board>::Shared, <B as Board>::Fence>>>;
type Port<B> =
    Option<Unit<Serial<<B as Board>::Registers, <B as Board>::Shared, <B as Board>::Fence>>>;

pub struct Hub<B: Board> {
    board: B,
    block: Disk<B>,
    /// In flight.
    transfer: Option<Token>,
    /// Completed read whose bytes are still wanted.
    finished: Option<Token>,
    gpu: Screen<B>,
    framebuffer: u64,
    present: Option<Ticket>,
    inputs: [Keys<B>; INPUTS],
    /// Emptied from the devices at each interrupt, because they drop events
    /// when their own buffers fill up.
    keys: Queue,
    port: Port<B>,
    events: Events,
}

impl<B: Board> Hub<B> {
    /// `shared` provides memory that is never freed. The display's setup goes
    /// on in its interrupts after this returns.
    pub fn discover(board: B, mut shared: impl FnMut(usize) -> Option<B::Shared>) -> Self {
        let mut hub = Hub {
            board,
            block: None,
            transfer: None,
            finished: None,
            gpu: None,
            framebuffer: 0,
            present: None,
            inputs: [const { None }; INPUTS],
            keys: Queue::new(),
            port: None,
            events: Events::default(),
        };
        for slot in 0..SLOTS {
            let registers = hub.board.registers(slot);
            let Ok(Some(kind)) = probe(&registers) else {
                continue;
            };
            let fence = hub.board.fence();
            match kind {
                DeviceType::Block if hub.block.is_none() => {
                    let Some(dma) = shared(block::DMA_BYTES) else {
                        continue;
                    };
                    let device = Block::new(registers, dma, fence);
                    hub.block = Unit::start(&mut hub.board, slot, device, is_usable);
                }
                DeviceType::Serial if hub.port.is_none() => {
                    let Some(dma) = shared(serial::DMA_BYTES) else {
                        continue;
                    };
                    let device = Serial::new(registers, dma, fence);
                    hub.port = Unit::start(&mut hub.board, slot, device, |_| Ok(()));
                }
                DeviceType::Gpu if hub.gpu.is_none() => {
                    let (Some(dma), Some(screen)) =
                        (shared(gpu::DMA_BYTES), shared(gpu::FRAMEBUFFER_BYTES))
                    else {
                        continue;
                    };
                    hub.framebuffer = screen.physical_address();
                    let device = Gpu::new(registers, dma, fence, hub.framebuffer);
                    hub.gpu = Unit::start(&mut hub.board, slot, device, |_| Ok(()));
                }
                DeviceType::Input => {
                    let free = hub.inputs.iter_mut().find(|input| input.is_none());
                    let (Some(free), Some(dma)) = (free, shared(input::DMA_BYTES)) else {
                        continue;
                    };
                    let device = Input::new(registers, dma, fence, gpu::WIDTH, gpu::HEIGHT);
                    *free = Unit::start(&mut hub.board, slot, device, |_| Ok(()));
                }
                _ => {}
            }
        }
        hub
    }

    /// Serve the device in this slot. Its line is silenced if nobody owns it or
    /// it needs a reset, which the next [`Devices::poll`] does.
    pub fn interrupt(&mut self, slot: usize) {
        let now = self.board.now();
        let sound = if is_from(&self.block, slot) {
            self.serve_block();
            is_sound(&mut self.block, now)
        } else if is_from(&self.gpu, slot) {
            self.serve_gpu();
            is_sound(&mut self.gpu, now)
        } else if is_from(&self.port, slot) {
            self.serve_port();
            is_sound(&mut self.port, now)
        } else if let Some(input) = self.inputs.iter_mut().find(|i| is_from(i, slot)) {
            if let Some(unit) = input {
                unit.broken |= drain(&mut unit.device, &mut self.keys).is_err();
            }
            is_sound(input, now)
        } else {
            false
        };
        // Any interrupt repeats this until the events are read, so an owner that
        // missed it still catches up.
        self.events.input |= !self.keys.is_empty();
        if !sound {
            self.board.allow(slot, false);
        }
    }

    fn serve_block(&mut self) {
        let Some(unit) = &mut self.block else {
            return;
        };
        unit.broken |= unit.device.handle_interrupt().is_err();
        // A failed driver reports every request as failed.
        if let Some(token) = self.transfer
            && let Some(result) = unit.device.poll(token)
        {
            self.transfer = None;
            self.finished = Some(token);
            self.events.block = Some(result.map_err(|_| Error::Io));
        }
    }

    fn serve_gpu(&mut self) {
        let Some(unit) = &mut self.gpu else {
            return;
        };
        let served = unit.device.handle_interrupt();
        if let Some(ticket) = self.present
            && let Some(result) = unit.device.poll_flush(ticket)
        {
            self.present = None;
            self.events.display = Some(result.map_err(|_| Error::Io));
        }
        match served {
            Ok(events) => {
                if events.display_changed {
                    // Best effort: a resized window needs the picture again.
                    let _ = unit.device.request_flush(EVERYTHING);
                }
            }
            Err(_) => unit.broken = true,
        }
    }

    fn serve_port(&mut self) {
        let Some(unit) = &mut self.port else {
            return;
        };
        match unit.device.handle_interrupt() {
            Ok(events) => {
                self.events.port_readable |= events.readable;
                self.events.port_writable |= events.writable;
                self.events.port_changed |= events.changed;
            }
            Err(_) => unit.broken = true,
        }
    }

    /// Reset whatever is broken. Its owner is told that its request failed.
    fn recover(&mut self) {
        if is_broken(&self.block) {
            self.finished = None;
            if self.transfer.take().is_some() {
                self.events.block = Some(Err(Error::Io));
            }
            revive(&mut self.board, &mut self.block, |disk| is_usable(disk));
        }
        if is_broken(&self.gpu) {
            if self.present.take().is_some() {
                self.events.display = Some(Err(Error::Io));
            }
            // The device lost the picture.
            let repaint = |gpu: &mut Gpu<_, _, _>| gpu.request_flush(EVERYTHING).map(drop);
            revive(&mut self.board, &mut self.gpu, repaint);
        }
        for input in &mut self.inputs {
            if is_broken(input) {
                revive(&mut self.board, input, |_| Ok(()));
            }
        }
        if let Some(unit) = &mut self.port
            && !unit.broken
            && unit.device.needs_restart()
        {
            // Buffers the host kept when it closed the port come back only
            // through a reset. That is no fault of the device.
            self.events.port_changed |= unit.device.link_up();
            unit.broken = unit.device.restart().is_err();
        }
        if is_broken(&self.port) {
            self.events.port_changed = true;
            revive(&mut self.board, &mut self.port, |_| Ok(()));
        }
    }

    fn begin(
        &mut self,
        operation: Operation,
        fill: &mut dyn FnMut(usize, &mut [u8]),
    ) -> Result<(), Fault> {
        if let Operation::Present {
            x,
            y,
            width,
            height,
        } = operation
        {
            let unit = self.gpu.as_mut().ok_or(Fault::NotFound)?;
            let rect = Rect {
                x,
                y,
                width,
                height,
            };
            self.present = Some(unit.device.request_flush(rect)?);
            return Ok(());
        }
        let device = &mut self.block.as_mut().ok_or(Fault::NotFound)?.device;
        if let Some(old) = self.finished.take() {
            device.release(old);
        }
        self.transfer = Some(match operation {
            Operation::Read { sector, len } => device.submit_read(sector, len)?,
            Operation::Write { sector, len } => {
                let token = device.begin_write(sector, len)?;
                let mut chunk = [0; SECTOR];
                let filled = (0..len).step_by(SECTOR).try_for_each(|offset| {
                    fill(offset, &mut chunk);
                    device.append(token, &chunk)
                });
                if let Err(fault) = filled.and_then(|()| device.commit(token)) {
                    device.release(token);
                    return Err(fault);
                }
                token
            }
            _ => device.submit_flush()?,
        });
        Ok(())
    }
}

/// Move everything the device has into the queue. Devices hand over whole
/// reports, so reports from two of them do not mix.
fn drain<M: Mmio, D: Dma, B: Barrier>(
    device: &mut Input<M, D, B>,
    keys: &mut Queue,
) -> Result<(), Fault> {
    device.handle_interrupt()?;
    let mut events = [input::Event::default(); 32];
    // A flooding device gets another turn at its next interrupt.
    for _ in 0..16 {
        let count = device.read(&mut events)?;
        for event in &events[..count] {
            keys.push(InputEvent {
                kind: event.kind,
                code: event.code,
                value: event.value,
            });
        }
        if count < events.len() {
            break;
        }
    }
    Ok(())
}

impl<B: Board> Devices for Hub<B> {
    fn poll(&mut self) -> Events {
        self.recover();
        core::mem::take(&mut self.events)
    }

    fn start(
        &mut self,
        operation: Operation,
        fill: &mut dyn FnMut(usize, &mut [u8]),
    ) -> Result<(), Error> {
        let busy = match operation.device() {
            Device::Block => self.transfer.is_some(),
            Device::Display => self.present.is_some(),
        };
        if busy {
            return Err(Error::Busy);
        }
        self.begin(operation, fill).map_err(|fault| match fault {
            Fault::NotFound => Error::Unavailable,
            other => error(other),
        })
    }

    fn read_data(&mut self, offset: usize, out: &mut [u8]) -> Result<(), Error> {
        let (Some(unit), Some(token)) = (&self.block, self.finished) else {
            return Err(Error::Io);
        };
        unit.device
            .copy_out(token, offset, out)
            .map_err(|_| Error::Io)
    }

    fn abandon(&mut self, device: Device) {
        match device {
            Device::Block => {
                (self.transfer, self.finished) = (None, None);
                self.block.iter_mut().for_each(|unit| unit.broken = true);
            }
            Device::Display => {
                self.present = None;
                self.gpu.iter_mut().for_each(|unit| unit.broken = true);
            }
        }
        self.recover();
    }

    fn waiting(&self) -> Events {
        let link = self.port.as_ref().is_some_and(|d| d.device.link_up());
        Events {
            input: self.has_input(),
            port_readable: link,
            port_writable: link,
            port_changed: link,
            ..Events::default()
        }
    }

    fn display(&self) -> Option<Display> {
        self.gpu.as_ref().map(|_| Display {
            address: self.framebuffer,
            width: gpu::WIDTH,
            height: gpu::HEIGHT,
            stride: gpu::STRIDE,
        })
    }

    fn sectors(&self) -> Option<u64> {
        self.block.as_ref().map(|d| d.device.capacity_sectors())
    }

    fn has_input(&self) -> bool {
        self.inputs.iter().any(Option::is_some)
    }

    fn input_read(&mut self) -> Result<Option<InputEvent>, Error> {
        if !self.has_input() {
            return Err(Error::Unavailable);
        }
        Ok(self.keys.pop())
    }

    fn port_read(&mut self, out: &mut [u8]) -> Result<usize, Error> {
        let unit = self.port.as_mut().ok_or(Error::Unavailable)?;
        match unit.device.read(out) {
            // Bytes that arrived before the host hung up can still be read.
            Ok(0) if !unit.device.link_up() => Err(Error::Unavailable),
            Ok(count) => Ok(count),
            Err(_) => {
                unit.broken = true;
                Err(Error::Unavailable)
            }
        }
    }

    fn port_write(&mut self, data: &[u8]) -> Result<usize, Error> {
        let unit = self.port.as_mut().ok_or(Error::Unavailable)?;
        if !unit.device.link_up() {
            return Err(Error::Unavailable);
        }
        if data.is_empty() {
            return Ok(0);
        }
        match unit.device.write(data) {
            Ok(count) => Ok(count),
            Err(_) => {
                unit.broken = true;
                Err(Error::Unavailable)
            }
        }
    }
}

#[cfg(test)]
mod tests;
