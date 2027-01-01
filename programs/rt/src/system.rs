//! Safe wrappers over `svc #0`.

use core::fmt::{Arguments, Write};
use littleos_abi::manifest::Program;
use littleos_abi::{
    DisplayInfo, Error, ExitInfo, InputEvent, KERNEL_SENDER, MAX_MESSAGE, SECTOR, Syscall,
};

/// One system call, returning x0, x1 and x2.
///
/// # Safety
/// Pointer arguments that the kernel writes through must be valid for that
/// write, and not alias live references.
#[cfg(target_os = "none")]
pub unsafe fn system_call(number: u64, arguments: [u64; 6]) -> (i64, u64, u64) {
    let (x0, x1, x2);
    let [a, b, c, d, e, f] = arguments;
    // SAFETY: The caller vouches for the pointers. The kernel preserves every
    // register except x0 to x2.
    unsafe {
        core::arch::asm!("svc #0",
            in("x8") number,
            inlateout("x0") a => x0,
            inlateout("x1") b => x1,
            inlateout("x2") c => x2,
            in("x3") d,
            in("x4") e,
            in("x5") f,
            options(nostack));
    }
    (x0, x1, x2)
}

/// Host builds exist only for unit tests of other code.
///
/// # Safety
/// Always safe: there is no kernel.
#[cfg(not(target_os = "none"))]
pub unsafe fn system_call(_: u64, _: [u64; 6]) -> (i64, u64, u64) {
    (-(Error::Unavailable as i64), 0, 0)
}

fn check(x0: i64) -> Result<u64, Error> {
    if x0 >= 0 {
        return Ok(x0 as u64);
    }
    Err(match -x0 {
        2 => Error::BadPointer,
        3 => Error::BadArgument,
        4 => Error::Denied,
        5 => Error::TimedOut,
        6 => Error::PeerGone,
        7 => Error::TooLarge,
        8 => Error::Busy,
        9 => Error::Unavailable,
        10 => Error::Io,
        11 => Error::NoMemory,
        _ => Error::BadSyscall,
    })
}

fn invoke(call: Syscall, arguments: [u64; 6]) -> Result<u64, Error> {
    // SAFETY: Every caller below passes plain numbers, or a pointer and length
    // from a live slice or value: exclusively borrowed where the kernel writes.
    check(unsafe { system_call(call as u64, arguments) }.0)
}

fn address<T>(data: &[T]) -> u64 {
    data.as_ptr() as u64
}

fn address_mut<T>(data: &mut [T]) -> u64 {
    data.as_mut_ptr() as u64
}

pub fn exit(code: i64) -> ! {
    let _ = invoke(Syscall::Exit, [code as u64, 0, 0, 0, 0, 0]);
    // The kernel does not return from Exit.
    loop {
        core::hint::spin_loop();
    }
}

pub fn yield_now() {
    let _ = invoke(Syscall::Yield, [0; 6]);
}

/// Nanoseconds since boot.
pub fn monotonic() -> u64 {
    invoke(Syscall::Monotonic, [0; 6]).unwrap_or(0)
}

/// Unix seconds, UTC, if the time is known. It can jump either way, so measure and
/// wait with [`monotonic`].
pub fn wall_clock() -> Option<u64> {
    invoke(Syscall::WallClock, [0; 6]).ok()
}

/// Sets the wall clock, as Unix seconds, UTC. Only phone may. `BadArgument` if the
/// time is outside `abi::CLOCK_RANGE`. This program gets `notify::CLOCK_CHANGED` too.
pub fn set_wall_clock(seconds: u64) -> Result<(), Error> {
    invoke(Syscall::SetWallClock, [seconds, 0, 0, 0, 0, 0]).map(drop)
}

/// Sends a request and waits for the reply, which lands at the start of
/// `reply`. The timeout covers the whole exchange, in nanoseconds.
pub fn call(to: Program, request: &[u8], reply: &mut [u8], timeout: u64) -> Result<usize, Error> {
    let arguments = [
        to as u64,
        address(request),
        request.len() as u64,
        address_mut(reply),
        reply.len() as u64,
        timeout,
    ];
    invoke(Syscall::Call, arguments).map(|n| n as usize)
}

/// The right to answer one call. Dropping it leaves the caller waiting until
/// its timeout, so always reply.
#[derive(Debug, PartialEq, Eq)]
#[must_use = "the caller waits until it gets a reply"]
pub struct Token(u64);

impl Token {
    /// For tests that forge or reuse tokens.
    pub fn number(&self) -> u64 {
        self.0
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Event<'a> {
    /// Bits from `notify`, merged since the last receive.
    Notified(u64),
    /// `from` is vouched for by the kernel.
    Call {
        from: Program,
        token: Token,
        body: &'a [u8],
    },
}

/// Waits for the next notification or call. Use a [`MAX_MESSAGE`] buffer:
/// calls that do not fit fail at the caller without waking this program.
pub fn receive(buffer: &mut [u8], timeout: u64) -> Result<Event<'_>, Error> {
    let arguments = [address_mut(buffer), buffer.len() as u64, timeout, 0, 0, 0];
    // SAFETY: The kernel writes only inside `buffer`, borrowed exclusively.
    let (x0, sender, extra) = unsafe { system_call(Syscall::Receive as u64, arguments) };
    let len = check(x0)? as usize;
    if sender == KERNEL_SENDER {
        return Ok(Event::Notified(extra));
    }
    Ok(Event::Call {
        from: Program::from_raw(sender).ok_or(Error::BadArgument)?,
        token: Token(extra),
        body: buffer.get(..len).ok_or(Error::BadArgument)?,
    })
}

/// Answers a call. `BadArgument` means the caller gave up or died, which a
/// service normally ignores.
pub fn reply(token: Token, data: &[u8]) -> Result<(), Error> {
    let arguments = [token.0, address(data), data.len() as u64, 0, 0, 0];
    invoke(Syscall::Reply, arguments).map(drop)
}

pub fn notify(to: Program, bits: u64) -> Result<(), Error> {
    invoke(Syscall::Notify, [to as u64, bits, 0, 0, 0, 0]).map(drop)
}

/// The mapped screen. Only one exists per process.
pub struct Display {
    pub info: DisplayInfo,
    /// Rows of `info.stride / 4` pixels, 0x00RRGGBB.
    pub pixels: &'static mut [u32],
}

/// Maps the screen, all black. Fails with `Busy` after the first success.
pub fn display() -> Result<Display, Error> {
    use core::sync::atomic::{AtomicBool, Ordering};
    static TAKEN: AtomicBool = AtomicBool::new(false);
    if TAKEN.load(Ordering::Relaxed) {
        return Err(Error::Busy);
    }
    let mut info = DisplayInfo::default();
    invoke(Syscall::DisplayMap, [&raw mut info as u64, 0, 0, 0, 0, 0])?;
    TAKEN.store(true, Ordering::Relaxed);
    let count = info.stride as usize / 4 * info.height as usize;
    // SAFETY: The kernel mapped `stride * height` bytes, page aligned, readable
    // and writable for the life of the process. `TAKEN` makes this the only
    // reference: programs have one thread.
    let pixels = unsafe { core::slice::from_raw_parts_mut(info.address as *mut u32, count) };
    Ok(Display { info, pixels })
}

impl Display {
    /// Shows a rectangle and waits until the device has taken it.
    pub fn flush(&mut self, x: u32, y: u32, width: u32, height: u32) -> Result<(), Error> {
        let arguments = [x.into(), y.into(), width.into(), height.into(), 0, 0];
        invoke(Syscall::DisplayFlush, arguments).map(drop)
    }
}

/// Takes waiting input events without blocking.
pub fn input_read(events: &mut [InputEvent]) -> Result<usize, Error> {
    let arguments = [address_mut(events), events.len() as u64, 0, 0, 0, 0];
    invoke(Syscall::InputRead, arguments).map(|n| n as usize)
}

/// Sectors on the data disk.
pub fn block_size() -> Result<u64, Error> {
    invoke(Syscall::BlockSize, [0; 6])
}

/// Reads whole sectors, at most 64 KiB.
pub fn block_read(sector: u64, data: &mut [u8]) -> Result<(), Error> {
    debug_assert!(data.len().is_multiple_of(SECTOR));
    let arguments = [sector, address_mut(data), data.len() as u64, 0, 0, 0];
    invoke(Syscall::BlockRead, arguments).map(drop)
}

/// Writes whole sectors, at most 64 KiB. Not durable until [`block_flush`].
pub fn block_write(sector: u64, data: &[u8]) -> Result<(), Error> {
    let arguments = [sector, address(data), data.len() as u64, 0, 0, 0];
    invoke(Syscall::BlockWrite, arguments).map(drop)
}

pub fn block_flush() -> Result<(), Error> {
    invoke(Syscall::BlockFlush, [0; 6]).map(drop)
}

/// Takes waiting modem bytes without blocking. `Unavailable` while the link is down.
pub fn port_read(data: &mut [u8]) -> Result<usize, Error> {
    let arguments = [address_mut(data), data.len() as u64, 0, 0, 0, 0];
    invoke(Syscall::PortRead, arguments).map(|n| n as usize)
}

/// Queues modem bytes and returns how many fitted. After a short count, wait
/// for `notify::PORT_WRITABLE`.
pub fn port_write(data: &[u8]) -> Result<usize, Error> {
    let arguments = [address(data), data.len() as u64, 0, 0, 0, 0];
    invoke(Syscall::PortWrite, arguments).map(|n| n as usize)
}

/// `Busy` while it runs, or has ended and was not reaped.
pub fn spawn(program: Program) -> Result<(), Error> {
    invoke(Syscall::Spawn, [program as u64, 0, 0, 0, 0, 0]).map(drop)
}

/// Collects one ended child, if any.
pub fn reap_child() -> Result<Option<ExitInfo>, Error> {
    let mut info = ExitInfo::default();
    let found = invoke(Syscall::ReapChild, [&raw mut info as u64, 0, 0, 0, 0, 0])?;
    Ok((found == 1).then_some(info))
}

/// See the `log!` macro. Lines over 256 bytes are cut.
pub fn log_line(text: Arguments) {
    struct Line {
        bytes: [u8; 256],
        len: usize,
    }
    impl Write for Line {
        fn write_str(&mut self, text: &str) -> core::fmt::Result {
            let free = self.bytes.len() - 1 - self.len;
            let n = text.len().min(free);
            self.bytes[self.len..self.len + n].copy_from_slice(&text.as_bytes()[..n]);
            self.len += n;
            Ok(())
        }
    }
    let mut line = Line {
        bytes: [0; 256],
        len: 0,
    };
    let _ = line.write_fmt(text);
    line.bytes[line.len] = b'\n';
    const { assert!(256 <= MAX_MESSAGE) };
    let _ = invoke(
        Syscall::Log,
        [address(&line.bytes), line.len as u64 + 1, 0, 0, 0, 0],
    );
}
