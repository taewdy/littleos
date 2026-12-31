//! A board without any of the phone's devices.

use crate::hardware::{Device, Devices, Display, Events, Operation};
use littleos_abi::{Error, InputEvent};

pub struct Absent;

const NOTHING: Error = Error::Unavailable;

impl Devices for Absent {
    fn poll(&mut self) -> Events {
        Events::default()
    }
    fn start(&mut self, _: Operation, _: &mut dyn FnMut(usize, &mut [u8])) -> Result<(), Error> {
        Err(NOTHING)
    }
    fn read_data(&mut self, _: usize, _: &mut [u8]) -> Result<(), Error> {
        Err(NOTHING)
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
        Err(NOTHING)
    }
    fn port_read(&mut self, _: &mut [u8]) -> Result<usize, Error> {
        Err(NOTHING)
    }
    fn port_write(&mut self, _: &[u8]) -> Result<usize, Error> {
        Err(NOTHING)
    }
}
