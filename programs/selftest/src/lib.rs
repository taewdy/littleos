//! Shared by the programs of the negative-test image. They report over the
//! Log system call, one `test <name> ok` or `test <name> FAILED` line each.
//!
//! Ui runs one case per process lifetime and asks Data which one is next. Init
//! restarts it and compares how it ended with `UI_CASES`.
#![no_std]

use rt::{Error, abi::Syscall};

pub enum Ending {
    /// Exception class of the fault that must kill it.
    Fault(i64),
    Exit(i64),
}
use Ending::{Exit, Fault};

/// Exception classes from Arm ARM DDI 0487, ESR_EL1.
const UNKNOWN: i64 = 0x00;
const FLOATING_POINT: i64 = 0x07;
const SYSTEM_REGISTER: i64 = 0x18;
const INSTRUCTION_ABORT: i64 = 0x20;
const DATA_ABORT: i64 = 0x24;
const SVC: i64 = 0x15;

pub const UI_CASES: &[(&str, Ending)] = &[
    ("read-null", Fault(DATA_ABORT)),
    ("read-kernel", Fault(DATA_ABORT)),
    ("write-kernel", Fault(DATA_ABORT)),
    ("read-device-registers", Fault(DATA_ABORT)),
    ("read-past-user-space", Fault(DATA_ABORT)),
    ("write-code", Fault(DATA_ABORT)),
    ("write-constants", Fault(DATA_ABORT)),
    ("execute-data", Fault(INSTRUCTION_ABORT)),
    ("execute-stack", Fault(INSTRUCTION_ABORT)),
    ("execute-kernel", Fault(INSTRUCTION_ABORT)),
    ("stack-overflow", Fault(DATA_ABORT)),
    ("undefined-instruction", Fault(UNKNOWN)),
    ("privileged-register", Fault(UNKNOWN)),
    ("counter-register", Fault(SYSTEM_REGISTER)),
    ("floating-point", Fault(FLOATING_POINT)),
    ("other-svc-number", Fault(SVC)),
    ("exit-code", Exit(-5)),
    ("panic", Exit(rt::PANICKED)),
    ("heap-exhausted", Exit(rt::PANICKED)),
    ("forbidden-calls", Exit(0)),
    ("bad-pointers", Exit(0)),
    ("message-sizes", Exit(0)),
    ("timeouts", Exit(0)),
    ("wall-clock", Exit(0)),
    ("registers-preserved", Exit(0)),
    ("receiver-death", Exit(0)),
    ("token-of-dead-instance", Exit(0)),
    ("notify-coalesced", Exit(0)),
    ("never-answered", Exit(0)),
    ("slow-but-healthy", Exit(0)),
    ("wall-clock-kept", Exit(0)),
];

/// After the table Ui crashes this often, each time holding 4 MiB. A leak of
/// its memory would exhaust the 128 MiB machine long before the end.
pub const CHURN: usize = 100;
/// Then Location loops forever and Ui must still get this many turns.
pub const DURING_RUNAWAY: usize = 5;
/// How often Ui has ended when Location, started again, is told to loop again.
pub const SECOND_RUNAWAY: usize = UI_CASES.len() + CHURN + DURING_RUNAWAY;

pub const UI_HEAP: usize = 4 << 20;

// First byte of a call to Data.
/// Which case is next? The reply is a u32.
pub const NEXT: u8 = 1;
/// Echo everything back.
pub const ECHO: u8 = 2;
/// Remember the 8 bytes that follow.
pub const STORE: u8 = 3;
/// Return the remembered bytes and forget them.
pub const LOAD: u8 = 4;
/// Send Location these bits.
pub const POKE: u8 = 5;
/// Answer after `SLOW_ANSWER`, coming back to Receive meanwhile.
pub const SLOW: u8 = 6;
pub const SLOW_ANSWER: u64 = rt::millis(3000);

// First byte of a call to Phone.
/// Crash before replying, after giving the reply token to Data.
pub const DIE: u8 = 1;
/// How did using the old token go? The reply is an i64.
pub const VERDICT: u8 = 2;
/// Go on receiving, but never answer anything again.
pub const DEAF: u8 = 3;
/// Make this many slow calls to Data before answering.
pub const CHAIN: u8 = 4;
pub const SLOW_CALLS: u64 = 3;
/// Set the wall clock to the u64 that follows. The reply is the raw result, an i64.
pub const SET_CLOCK: u8 = 5;
/// What does the wall clock say to Phone? The reply is a u64, 0 if unknown.
pub const TELL_CLOCK: u8 = 6;
/// "wall-clock" leaves this time behind, in 2033.
pub const SET_TIME: u64 = 2_000_000_000;

/// Tells Location to loop forever.
pub const SPIN: u64 = 1 << 30;

/// The raw x0 of a system call with arguments that must be refused.
pub fn refused(call: Syscall, arguments: &[u64]) -> i64 {
    let mut all = [0; 6];
    all[..arguments.len()].copy_from_slice(arguments);
    // SAFETY: The tests pass pointers the kernel has to reject, or ones into
    // `static` scratch space that nothing else uses.
    unsafe { rt::system_call(call as u64, all) }.0
}

pub fn failure(error: Error) -> i64 {
    -(error as i64)
}

/// Checks one result, reporting the source line of a mismatch.
#[macro_export]
macro_rules! expect {
    ($got:expr, $want:expr) => {{
        let (got, want) = ($got, $want);
        if got != want {
            rt::log!("  line {}: got {:?}, want {:?}", line!(), got, want);
            rt::exit(line!() as i64);
        }
    }};
}
