//! Contract between the kernel and EL0 programs. No allocation, no unsafe.
//!
//! Syscall convention: `svc #0`, number in x8, arguments in x0..x5. x0 returns
//! a non-negative result or a negated [`Error`]. x1 and x2 carry extra results
//! where stated. All other registers are preserved. Every pointer is checked
//! against the caller's own mappings before use.
#![no_std]
#![forbid(unsafe_code)]

pub mod manifest;

/// Largest IPC message in bytes.
pub const MAX_MESSAGE: usize = 8192;
/// Timeout value meaning wait forever. Timeouts are in nanoseconds.
pub const FOREVER: u64 = u64::MAX;
pub const SECTOR: usize = 512;

#[repr(u64)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Syscall {
    /// (code) Ends the process.
    Exit = 0,
    /// () Gives up the time slice.
    Yield = 1,
    /// () -> monotonic nanoseconds since boot.
    Monotonic = 2,
    /// () -> Unix seconds, UTC. `Unavailable` while the time is not known. It can
    /// jump either way, so never measure or wait with it: use `Monotonic`.
    WallClock = 3,
    /// (ptr, len) Debug text to serial. No output unless the kernel is built
    /// with the `trace` feature.
    Log = 4,
    /// (program, send_ptr, send_len, recv_ptr, recv_cap, timeout) -> reply length.
    /// Fails with `PeerGone` if the receiver ends before it replies, also when
    /// the kernel ends it because it had stopped answering.
    Call = 5,
    /// (ptr, cap, timeout) -> message length, x1 = [`Received`] sender, x2 = reply
    /// token or notification bits. Pending notifications are delivered first,
    /// coalesced, with length 0 and sender `KERNEL_SENDER`. Every program must
    /// come back here within the limits of its [`manifest::Manifest`]. Finding
    /// nothing with a timeout of 0 does not count.
    Receive = 6,
    /// (token, ptr, len) Answers one call. A token works once.
    Reply = 7,
    /// (program, bits) ORs bits into the target's pending notifications.
    Notify = 8,
    /// (ptr) Writes a [`DisplayInfo`] and maps the framebuffer read-write.
    /// Repeated calls return the same mapping.
    DisplayMap = 9,
    /// (x, y, width, height) Presents a rectangle.
    DisplayFlush = 10,
    /// (ptr, max_events) -> count of [`InputEvent`] copied. Never blocks.
    InputRead = 11,
    /// () -> number of sectors.
    BlockSize = 12,
    /// (sector, ptr, len) len is a multiple of 512, at most 64 KiB.
    BlockRead = 13,
    /// (sector, ptr, len) As above. Durable only after `BlockFlush`.
    /// `Unavailable` while the time is not known, see `WallClock`: records are
    /// not yet ordered correctly without one.
    BlockWrite = 14,
    BlockFlush = 15,
    /// (ptr, cap) -> bytes read, 0 if none. Never blocks.
    PortRead = 16,
    /// (ptr, len) -> bytes accepted, possibly fewer than len.
    PortWrite = 17,
    /// (program) Starts one instance. `Busy` if it is already running.
    Spawn = 18,
    /// (ptr) -> 1 and writes an [`ExitInfo`] if a child has ended, else 0.
    ReapChild = 19,
    /// (seconds) Sets what `WallClock` returns, as Unix seconds, UTC, until the
    /// machine restarts. `BadArgument` outside [`CLOCK_RANGE`]. Each success sends
    /// `CLOCK_CHANGED` to phone, location and ui.
    SetWallClock = 20,
}

/// Times `SetWallClock` takes: from 1 January 2020, 00:00:00 UTC, up to and
/// including 31 December 2099, 23:59:59 UTC. Anything else is no real answer.
pub const CLOCK_RANGE: core::ops::RangeInclusive<u64> = 1_577_836_800..=4_102_444_799;

/// Returned negated in x0. Values are stable.
#[repr(i64)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    BadSyscall = 1,
    BadPointer = 2,
    BadArgument = 3,
    Denied = 4,
    TimedOut = 5,
    PeerGone = 6,
    TooLarge = 7,
    Busy = 8,
    Unavailable = 9,
    Io = 10,
    NoMemory = 11,
}

/// Sender value in x1 when `Receive` delivers notifications.
pub const KERNEL_SENDER: u64 = u64::MAX;

/// Notification bits. The kernel sets the first group, services the second.
/// Only the kernel may set bits below 16.
pub mod notify {
    pub const CHILD_EXITED: u64 = 1 << 0;
    pub const INPUT: u64 = 1 << 1;
    pub const PORT_READABLE: u64 = 1 << 2;
    pub const PORT_WRITABLE: u64 = 1 << 3;
    /// The modem link came up or went away.
    pub const PORT_CHANGED: u64 = 1 << 4;
    /// The time was set, perhaps to the same value. Read `WallClock`. A program
    /// that starts later is not told, because it reads the clock anyway.
    pub const CLOCK_CHANGED: u64 = 1 << 5;

    pub const CALLS_CHANGED: u64 = 1 << 16;
    pub const MESSAGES_CHANGED: u64 = 1 << 17;
    pub const NETWORK_CHANGED: u64 = 1 << 18;
    pub const CONTACTS_CHANGED: u64 = 1 << 19;
    pub const SETTINGS_CHANGED: u64 = 1 << 20;
    pub const SHARING_CHANGED: u64 = 1 << 21;
    pub const HEALTH_CHANGED: u64 = 1 << 22;
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisplayInfo {
    pub address: u64,
    pub width: u32,
    pub height: u32,
    /// Bytes per row. Pixels are little-endian 0x00RRGGBB.
    pub stride: u32,
    pub reserved: u32,
}

/// Evdev-shaped event. Absolute axes are scaled to display pixels.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InputEvent {
    /// 0 = sync, 1 = key, 3 = absolute axis.
    pub kind: u16,
    /// Evdev code. For kind 3, 0 = x and 1 = y.
    pub code: u16,
    /// Key: 0 up, 1 down, 2 repeat.
    pub value: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExitInfo {
    pub program: u32,
    /// One of [`ended`].
    pub reason: u32,
    pub code: i64,
}

/// Why a program ended, in [`ExitInfo::reason`].
pub mod ended {
    /// It called `Exit` with this code.
    pub const EXIT: u32 = 0;
    /// Killed by a fault. The code is the exception syndrome.
    pub const FAULT: u32 = 1;
    /// Killed because it had stopped answering. The code says how:
    /// [`TURN`] or [`HOLD`].
    pub const STUCK: u32 = 2;

    /// It used up its `turn_limit` without coming back to `Receive`.
    pub const TURN: i64 = 1;
    /// It held a call for its `hold_limit` without answering any.
    pub const HOLD: i64 = 2;
}

#[cfg(test)]
mod tests {
    use super::{CLOCK_RANGE, notify::*};

    /// Days since 1970, counted year by year.
    fn start_of(year: u64) -> u64 {
        let leap =
            |y: &u64| y.is_multiple_of(4) && (!y.is_multiple_of(100) || y.is_multiple_of(400));
        let days: u64 = (1970..year).map(|y| 365 + u64::from(leap(&y))).sum();
        days * 86_400
    }

    #[test]
    fn the_clock_takes_2020_to_2099() {
        assert_eq!(*CLOCK_RANGE.start(), start_of(2020));
        assert_eq!(*CLOCK_RANGE.end(), start_of(2100) - 1);
    }

    #[test]
    fn no_two_notifications_share_a_bit() {
        let kernel = [
            CHILD_EXITED,
            INPUT,
            PORT_READABLE,
            PORT_WRITABLE,
            PORT_CHANGED,
            CLOCK_CHANGED,
        ];
        let services = [
            CALLS_CHANGED,
            MESSAGES_CHANGED,
            NETWORK_CHANGED,
            CONTACTS_CHANGED,
            SETTINGS_CHANGED,
            SHARING_CHANGED,
            HEALTH_CHANGED,
        ];
        let mut seen = 0;
        for bit in kernel.into_iter().chain(services) {
            assert!(bit.is_power_of_two() && seen & bit == 0, "{bit:#x}");
            seen |= bit;
        }
        // Programs cannot send the kernel's.
        assert!(kernel.iter().all(|bit| bit & 0xffff != 0));
        assert!(services.iter().all(|bit| bit & 0xffff == 0));
    }
}
