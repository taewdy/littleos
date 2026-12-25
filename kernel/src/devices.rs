//! Finds the phone's virtio devices and presents them to the kernel logic.
//!
//! A driver that fails is reset a few times, then given up. Its shared memory
//! is never reused, because the device might still write to it.

use crate::dma::{Fence, Patience, Shared, Slot};
use crate::virt;
use littleos_abi::{Error, InputEvent, SECTOR};
use littleos_kernel::frames::Frames;
use littleos_kernel::hardware::{Device, Devices, Display, Events, Operation, Physical};
use littleos_kernel::input::Queue;
use littleos_virtio::block::{self, Block, Token};
use littleos_virtio::gpu::{self, Gpu, Rect, Ticket};
use littleos_virtio::input::{self, Input};
use littleos_virtio::serial::{self, Serial};
use littleos_virtio::{DeviceType, Error as Fault, probe};

const INPUTS: usize = 4;
const RESETS: u32 = 8;
/// Longest the kernel sleeps while the display starts.
const DISPLAY_START: u64 = 1_000_000_000;

const EVERYTHING: Rect = Rect {
    x: 0,
    y: 0,
    width: gpu::WIDTH,
    height: gpu::HEIGHT,
};

/// A running driver and the interrupt it owns.
struct Driver<T> {
    device: T,
    interrupt: u32,
    resets: u32,
}

impl<T> Driver<T> {
    fn start(slot: usize, device: Result<T, Fault>) -> Option<Self> {
        let interrupt = virt::VIRTIO_INTERRUPT + slot as u32;
        let device = device.ok()?;
        virt::allow_interrupt(interrupt, true);
        Some(Driver {
            device,
            interrupt,
            resets: 0,
        })
    }
}

/// Reset a driver, or drop it for good.
fn recover<T>(driver: &mut Option<Driver<T>>, reset: impl FnOnce(&mut T) -> Result<(), Fault>) {
    if let Some(live) = driver {
        live.resets += 1;
        if live.resets > RESETS || reset(&mut live.device).is_err() {
            virt::allow_interrupt(live.interrupt, false);
            *driver = None;
        }
    }
}

fn is_from<T>(driver: &Option<Driver<T>>, interrupt: u32) -> bool {
    driver.as_ref().is_some_and(|d| d.interrupt == interrupt)
}

fn error(fault: Fault) -> Error {
    match fault {
        Fault::Busy => Error::Busy,
        Fault::BadArgument | Fault::OutOfRange => Error::BadArgument,
        _ => Error::Io,
    }
}

pub(super) struct Hub {
    block: Option<Driver<Block<Slot, Shared, Fence>>>,
    /// In flight.
    transfer: Option<Token>,
    /// Completed read whose bytes are still wanted.
    finished: Option<Token>,
    gpu: Option<Driver<Gpu<Slot, Shared, Fence>>>,
    framebuffer: u64,
    present: Option<Ticket>,
    inputs: [Option<Driver<Input<Slot, Shared, Fence>>>; INPUTS],
    /// Emptied from the devices at each interrupt, because they drop events
    /// when their own buffers fill up.
    keys: Queue,
    port: Option<Driver<Serial<Slot, Shared, Fence>>>,
    events: Events,
}

impl Hub {
    pub(super) fn discover(memory: &mut impl Physical, frames: &mut Frames) -> Self {
        let mut hub = Hub {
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
        for index in 0..virt::VIRTIO_SLOTS {
            let slot = Slot::new(index);
            let Ok(Some(kind)) = probe(&slot) else {
                continue;
            };
            let mut shared = |size| Shared::new(memory, frames, size);
            match kind {
                DeviceType::Block if hub.block.is_none() => {
                    let Some(dma) = shared(block::DMA_BYTES) else {
                        continue;
                    };
                    hub.block = Driver::start(index, Block::new(slot, dma, Fence))
                        // The system call interface promises this transfer size.
                        .filter(|d| d.device.max_transfer() == block::MAX_TRANSFER);
                }
                DeviceType::Serial if hub.port.is_none() => {
                    let Some(dma) = shared(serial::DMA_BYTES) else {
                        continue;
                    };
                    hub.port = Driver::start(index, Serial::new(slot, dma, Fence));
                }
                DeviceType::Gpu if hub.gpu.is_none() => {
                    let (Some(dma), Some(screen)) =
                        (shared(gpu::DMA_BYTES), shared(gpu::FRAMEBUFFER_BYTES))
                    else {
                        continue;
                    };
                    let interrupt = virt::VIRTIO_INTERRUPT + index as u32;
                    // Its setup commands are answered by interrupt.
                    virt::allow_interrupt(interrupt, true);
                    let mut patience = Patience::new(DISPLAY_START);
                    let device = Gpu::new(slot, dma, Fence, screen.address(), &mut patience);
                    hub.gpu = Driver::start(index, device);
                    hub.framebuffer = screen.address();
                    if hub.gpu.is_none() {
                        virt::allow_interrupt(interrupt, false);
                    }
                }
                DeviceType::Input => {
                    let free = hub.inputs.iter_mut().find(|input| input.is_none());
                    let (Some(free), Some(dma)) = (free, shared(input::DMA_BYTES)) else {
                        continue;
                    };
                    let device = Input::new(slot, dma, Fence, gpu::WIDTH, gpu::HEIGHT);
                    *free = Driver::start(index, device);
                }
                _ => {}
            }
        }
        hub
    }

    /// Serve the device behind this interrupt, if it is one of ours.
    pub(super) fn interrupt(&mut self, number: u32) {
        if is_from(&self.block, number) {
            self.serve_block();
        } else if is_from(&self.gpu, number) {
            self.serve_gpu();
        } else if is_from(&self.port, number) {
            self.serve_port();
        }
        for input in &mut self.inputs {
            if !is_from(input, number) {
                continue;
            }
            if let Some(driver) = input
                && drain(&mut driver.device, &mut self.keys).is_err()
            {
                recover(input, |device| device.restart());
            }
        }
        self.events.input |= !self.keys.is_empty();
    }

    fn serve_block(&mut self) {
        let Some(driver) = &mut self.block else {
            return;
        };
        let served = driver.device.handle_interrupt();
        // A failed driver reports every request as failed.
        if let Some(token) = self.transfer
            && let Some(result) = driver.device.poll(token)
        {
            self.transfer = None;
            self.finished = Some(token);
            self.events.block = Some(result.map_err(|_| Error::Io));
        }
        if served.is_err() {
            self.finished = None;
            recover(&mut self.block, |device| device.restart());
        }
    }

    fn serve_gpu(&mut self) {
        let Some(driver) = &mut self.gpu else {
            return;
        };
        let served = driver.device.handle_interrupt();
        if let Some(ticket) = self.present
            && let Some(result) = driver.device.poll_flush(ticket)
        {
            self.present = None;
            self.events.display = Some(result.map_err(|_| Error::Io));
        }
        match served {
            Ok(events) => {
                if events.display_changed {
                    // Best effort: a resized window needs the picture again.
                    let _ = driver.device.request_flush(EVERYTHING);
                }
            }
            Err(_) => self.reset_gpu(),
        }
    }

    fn reset_gpu(&mut self) {
        self.present = None;
        recover(&mut self.gpu, |device| {
            device.restart(&mut Patience::new(DISPLAY_START))?;
            // The device lost the picture.
            device.request_flush(EVERYTHING).map(drop)
        });
    }

    fn serve_port(&mut self) {
        let Some(driver) = &mut self.port else {
            return;
        };
        match driver.device.handle_interrupt() {
            Ok(events) => {
                self.events.port_readable |= events.readable;
                self.events.port_writable |= events.writable;
                self.events.port_changed |= events.changed;
                // Buffers the host kept when it closed the port come back
                // only through a reset.
                if events.changed
                    && !driver.device.link_up()
                    && driver.device.lost_transmit_buffers() > 0
                    && driver.device.restart().is_err()
                {
                    self.reset_port();
                }
            }
            Err(_) => self.reset_port(),
        }
    }

    fn reset_port(&mut self) {
        self.events.port_changed = true;
        recover(&mut self.port, |device| device.restart());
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
            let driver = self.gpu.as_mut().ok_or(Fault::NotFound)?;
            let rect = Rect {
                x,
                y,
                width,
                height,
            };
            self.present = Some(driver.device.request_flush(rect)?);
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
fn drain(device: &mut Input<Slot, Shared, Fence>, keys: &mut Queue) -> Result<(), Fault> {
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

impl Devices for Hub {
    fn poll(&mut self) -> Events {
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
        let (Some(driver), Some(token)) = (&self.block, self.finished) else {
            return Err(Error::Io);
        };
        driver
            .device
            .copy_out(token, offset, out)
            .map_err(|_| Error::Io)
    }

    fn abandon(&mut self, device: Device) {
        match device {
            Device::Block => {
                (self.transfer, self.finished) = (None, None);
                recover(&mut self.block, |device| device.restart());
            }
            Device::Display => self.reset_gpu(),
        }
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
        let driver = self.port.as_mut().ok_or(Error::Unavailable)?;
        match driver.device.read(out) {
            // Bytes that arrived before the host hung up can still be read.
            Ok(0) if !driver.device.link_up() => Err(Error::Unavailable),
            Ok(count) => Ok(count),
            Err(_) => {
                self.reset_port();
                Err(Error::Unavailable)
            }
        }
    }

    fn port_write(&mut self, data: &[u8]) -> Result<usize, Error> {
        let driver = self.port.as_mut().ok_or(Error::Unavailable)?;
        if !driver.device.link_up() {
            return Err(Error::Unavailable);
        }
        if data.is_empty() {
            return Ok(0);
        }
        match driver.device.write(data) {
            Ok(count) => Ok(count),
            Err(_) => {
                self.reset_port();
                Err(Error::Unavailable)
            }
        }
    }
}
