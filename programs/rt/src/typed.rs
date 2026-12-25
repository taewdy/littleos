//! Calls that carry `littleos_proto` messages.

use crate::{Error, MAX_MESSAGE, Program, Token, call, reply};
use alloc::vec;
use littleos_proto::{Fault, Wire};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The kernel could not complete the exchange.
    Kernel(Error),
    /// A message could not be encoded or understood.
    Message(Fault),
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Failure::Kernel(error)
    }
}

impl From<Fault> for Failure {
    fn from(fault: Fault) -> Self {
        Failure::Message(fault)
    }
}

/// Sends a request and decodes the reply. The timeout is in nanoseconds.
pub fn request<Q: Wire, R: Wire>(to: Program, query: &Q, timeout: u64) -> Result<R, Failure> {
    let mut buffer = vec![0; MAX_MESSAGE];
    let len = call(to, &query.encode()?, &mut buffer, timeout)?;
    Ok(R::decode(&buffer[..len])?)
}

/// Encodes and sends a reply. If it cannot be encoded the caller gets an empty
/// message, which never decodes, rather than waiting for its timeout.
pub fn respond<R: Wire>(token: Token, answer: &R) -> Result<(), Failure> {
    match answer.encode() {
        Ok(bytes) => Ok(reply(token, &bytes)?),
        Err(fault) => {
            let _ = reply(token, &[]);
            Err(fault.into())
        }
    }
}
