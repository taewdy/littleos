//! Phone devices. None are driven yet, so every operation is `Unavailable`.

use littleos_abi::{Error, InputEvent};
use littleos_kernel::frames::Frames;
use littleos_kernel::hardware::{Device, Devices, Display, Events, Operation};

pub(super) struct Hub;

impl Hub {
    pub(super) fn discover(_frames: &mut Frames) -> Self {
        Hub
    }
    pub(super) fn interrupt(&mut self, _number: u32) {}
}

impl Devices for Hub {
    fn poll(&mut self) -> Events {
        Events::default()
    }
    fn start(&mut self, _: Operation, _: &mut dyn FnMut(usize, &mut [u8])) -> Result<(), Error> {
        Err(Error::Unavailable)
    }
    fn read_data(&mut self, _: usize, _: &mut [u8]) -> Result<(), Error> {
        Err(Error::Unavailable)
    }
    fn abandon(&mut self, _: Device) {}
    fn waiting(&self) -> Events {
        Events::default()
    }
    fn display(&self) -> Option<Display> {
        None
    }
    fn sectors(&self) -> Option<u64> {
        None
    }
    fn has_input(&self) -> bool {
        false
    }
    fn input_read(&mut self) -> Result<Option<InputEvent>, Error> {
        Err(Error::Unavailable)
    }
    fn port_read(&mut self, _: &mut [u8]) -> Result<usize, Error> {
        Err(Error::Unavailable)
    }
    fn port_write(&mut self, _: &[u8]) -> Result<usize, Error> {
        Err(Error::Unavailable)
    }
}
