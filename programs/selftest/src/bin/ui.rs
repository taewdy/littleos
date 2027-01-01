//! Runs one case per life, most of them fatal.
#![no_std]
#![no_main]

extern crate alloc;

use core::arch::asm;
use core::hint::black_box;
use rt::abi::{Syscall, manifest::manifest};
use rt::{Error, Event, FOREVER, MAX_MESSAGE, Program, millis, notify};
use selftest::*;

rt::program!(main, heap = UI_HEAP);

const KERNEL: u64 = 0x4020_0000;
const UART: u64 = 0x0900_0000;
/// First address past the stack, which ends the user half with an unmapped page.
const STACK_TOP: u64 = 0x80_0000_0000 - 4096;

static CONSTANT: u64 = 7;
static mut SCRATCH: [u8; 16384] = [0; 16384];

fn scratch() -> u64 {
    &raw mut SCRATCH as u64
}

/// Bad accesses are the point of these helpers: the process must die there.
fn read(at: u64) {
    // SAFETY: None. See above.
    black_box(unsafe { core::ptr::read_volatile(at as *const u32) });
}
fn write(at: u64) {
    // SAFETY: None. See above.
    unsafe { core::ptr::write_volatile(at as *mut u32, 0xd65f_03c0) };
}
fn execute(at: u64) {
    // SAFETY: None. See above.
    unsafe { asm!("blr {}", in(reg) at, clobber_abi("C")) };
}

/// Keeps the stack in use after the recursive call, so it cannot be a loop.
#[allow(unconditional_recursion)]
fn recurse(n: u64) -> u64 {
    let pad = black_box([n; 32]);
    recurse(n + 1) + pad[3]
}

fn main() -> i64 {
    let mut reply = [0; 4];
    expect!(rt::call(Program::Data, &[NEXT], &mut reply, FOREVER), Ok(4));
    let index = u32::from_le_bytes(reply) as usize;
    match UI_CASES.get(index).map_or("read-null", |case| case.0) {
        "read-null" => read(0),
        "read-kernel" => read(KERNEL),
        "write-kernel" => write(KERNEL),
        "read-device-registers" => read(UART),
        "read-past-user-space" => read(1 << 40),
        "write-code" => write(main as *const () as u64),
        "write-constants" => write(&raw const CONSTANT as u64),
        "execute-data" => {
            write(scratch());
            execute(scratch());
        }
        "execute-stack" => {
            let code = black_box([0xd65f_03c0_u32; 4]);
            execute(code.as_ptr() as u64);
        }
        "execute-kernel" => execute(KERNEL),
        "stack-overflow" => {
            black_box(recurse(0));
        }
        // SAFETY: Each of these must trap.
        "undefined-instruction" => unsafe { asm!("udf #0") },
        // SAFETY: As above.
        "privileged-register" => unsafe { asm!("msr ttbr0_el1, xzr") },
        // SAFETY: As above.
        "counter-register" => unsafe { asm!("mrs {}, cntvct_el0", out(reg) _) },
        // SAFETY: As above. Encoded by hand: this target has no FP registers.
        "floating-point" => unsafe { asm!(".inst 0x9e670000") }, // fmov d0, x0
        // SAFETY: As above.
        "other-svc-number" => unsafe { asm!("svc #1", in("x8") 2, lateout("x0") _) },
        "exit-code" => return -5,
        "panic" => panic!("deliberate"),
        "heap-exhausted" => {
            let mut all = alloc::vec::Vec::new();
            loop {
                all.push(alloc::vec![1_u8; 100_000]);
            }
        }
        "forbidden-calls" => forbidden_calls(),
        "bad-pointers" => bad_pointers(),
        "message-sizes" => message_sizes(),
        "timeouts" => timeouts(),
        "registers-preserved" => registers_preserved(),
        "receiver-death" => receiver_death(),
        "token-of-dead-instance" => token_of_dead_instance(),
        "notify-coalesced" => notify_coalesced(),
        "never-answered" => never_answered(),
        "slow-but-healthy" => slow_but_healthy(),
        "wall-clock" => wall_clock(),
        "wall-clock-kept" => wall_clock_kept(),
        _ => return 1,
    }
    0
}

fn forbidden_calls() {
    let denied = failure(Error::Denied);
    let at = scratch();
    for (call, arguments) in [
        (Syscall::Spawn, &[1][..]),
        (Syscall::ReapChild, &[at]),
        (Syscall::BlockSize, &[]),
        (Syscall::BlockRead, &[0, at, 512]),
        (Syscall::BlockWrite, &[0, at, 512]),
        (Syscall::BlockFlush, &[]),
        (Syscall::PortRead, &[at, 8]),
        (Syscall::PortWrite, &[at, 8]),
        (Syscall::Call, &[0, at, 0, at, 0, 0]),
        (Syscall::Call, &[4, at, 0, at, 0, 0]),
        (Syscall::Notify, &[1, 1 << 16]),
        (Syscall::Notify, &[2, 1 << 16]),
        (Syscall::Notify, &[3, 1 << 16]),
        (Syscall::Notify, &[4, 1 << 16]),
        (Syscall::SetWallClock, &[SET_TIME]),
        (Syscall::SetWallClock, &[0]),
    ] {
        expect!(refused(call, arguments), denied);
    }
    expect!(refused(Syscall::Call, &[5]), failure(Error::BadArgument));
    for number in [21, 1000, u64::MAX] {
        // SAFETY: No such calls exist.
        let got = unsafe { rt::system_call(number, [0; 6]) }.0;
        expect!(got, failure(Error::BadSyscall));
    }
    expect!(
        refused(Syscall::Reply, &[1, 0, 0]),
        failure(Error::BadArgument)
    );
}

fn bad_pointers() {
    let good = scratch();
    let bad = failure(Error::BadPointer);
    let code = main as *const () as u64;
    for at in [
        0,
        KERNEL,
        UART,
        STACK_TOP,
        STACK_TOP - 4,
        STACK_TOP - (256 << 10) - 4,
        u64::MAX,
        u64::MAX - 7,
        1 << 63 | good,
        1 << 39 | good,
    ] {
        expect!(refused(Syscall::Log, &[at, 8]), bad);
        expect!(refused(Syscall::Receive, &[at, 8, 0]), bad);
        expect!(refused(Syscall::Call, &[1, at, 8, good, 8, 0]), bad);
        expect!(refused(Syscall::Call, &[1, good, 8, at, 8, 0]), bad);
        expect!(refused(Syscall::InputRead, &[at, 1]), bad);
        expect!(refused(Syscall::DisplayMap, &[at]), bad);
    }
    // Readable, but not a place the kernel may write for us.
    expect!(refused(Syscall::Receive, &[code, 8, 0]), bad);
    expect!(
        refused(Syscall::Receive, &[&raw const CONSTANT as u64, 8, 0]),
        bad
    );
    // Lengths that wrap.
    expect!(refused(Syscall::Receive, &[good, u64::MAX, 0]), bad);
    expect!(refused(Syscall::InputRead, &[good, 1 << 61]), bad);
}

fn message_sizes() {
    let at = scratch();
    let max = MAX_MESSAGE as u64;
    let too_large = failure(Error::TooLarge);
    let call = |to, len, capacity| refused(Syscall::Call, &[to, at, len, at, capacity, FOREVER]);
    expect!(call(1, max + 1, 8), too_large);
    // The echo server copies everything both ways.
    for (i, len) in [0_u64, 1, 4095, 4096, 4097, max].into_iter().enumerate() {
        // SAFETY: Only this function uses the scratch area in this life.
        let bytes = unsafe { core::slice::from_raw_parts_mut(at as *mut u8, len as usize) };
        for (j, b) in bytes.iter_mut().enumerate() {
            *b = (i + j * 7) as u8 | 0x80;
        }
        expect!(call(1, len, max), len as i64);
        // SAFETY: As above.
        let bytes = unsafe { core::slice::from_raw_parts(at as *const u8, len as usize) };
        let same = bytes
            .iter()
            .enumerate()
            .all(|(j, b)| *b == (i + j * 7) as u8 | 0x80);
        expect!(same, true);
    }
    // A reply that does not fit here, and a request that does not fit there.
    expect!(call(1, 10, 9), too_large);
    expect!(call(3, 1, 8), too_large);
}

fn timeouts() {
    let mut buffer = [0; 8];
    for wait in [0, 1, millis(1), millis(30)] {
        let start = rt::monotonic();
        expect!(rt::receive(&mut buffer, wait), Err(Error::TimedOut));
        let took = rt::monotonic() - start;
        // Generous above, exact below: never early.
        expect!(took >= wait && took < wait + millis(500), true);
        let start = rt::monotonic();
        // Location takes the empty call and never answers.
        expect!(
            rt::call(Program::Location, &[], &mut buffer, wait),
            Err(Error::TimedOut)
        );
        let took = rt::monotonic() - start;
        expect!(took >= wait && took < wait + millis(500), true);
    }
    // 2025 to 2100: the wall clock is set and in UTC seconds. A board without one
    // says so. tests/kernel_boot.py checks which boards do.
    match rt::wall_clock() {
        Some(time) => expect!((1_735_689_600..4_102_444_800).contains(&time), true),
        None => rt::log!("no clock"),
    }
}

/// Asks Phone to set the clock. Returns the raw result.
fn set_clock(time: u64) -> i64 {
    let mut request = [SET_CLOCK; 9];
    request[1..].copy_from_slice(&time.to_le_bytes());
    let mut reply = [0; 8];
    expect!(
        rt::call(Program::Phone, &request, &mut reply, FOREVER),
        Ok(8)
    );
    i64::from_le_bytes(reply)
}

/// Generous above, for a slow machine.
fn is_since(time: u64, now: Option<u64>) -> bool {
    now.is_some_and(|now| (time..time + 600).contains(&now))
}

fn wall_clock() {
    // 1 January 2020, 00:00:00, to 31 December 2099, 23:59:59.
    const FIRST: u64 = 1_577_836_800;
    const LAST: u64 = 4_102_444_799;
    let mut buffer = [0; 8];
    let before = rt::wall_clock();
    for bad in [0, FIRST - 1, LAST + 1, u64::MAX] {
        expect!(set_clock(bad), failure(Error::BadArgument));
    }
    expect!(rt::receive(&mut buffer, 0), Err(Error::TimedOut));
    match before {
        Some(time) => expect!(is_since(time, rt::wall_clock()), true),
        None => expect!(rt::wall_clock(), None),
    }
    let start = rt::monotonic();
    for good in [FIRST, LAST, SET_TIME] {
        expect!(set_clock(good), 0);
        expect!(is_since(good, rt::wall_clock()), true);
        expect!(
            rt::receive(&mut buffer, 0),
            Ok(Event::Notified(notify::CLOCK_CHANGED))
        );
        expect!(rt::receive(&mut buffer, 0), Err(Error::TimedOut));
    }
    // 80 years there and back have moved no other clock.
    expect!(rt::monotonic() - start < 60 * millis(1000), true);
    expect!(rt::receive(&mut buffer, millis(30)), Err(Error::TimedOut));
}

/// Phone and Ui have ended several times since "wall-clock".
fn wall_clock_kept() {
    let mut reply = [0; 8];
    expect!(
        rt::call(Program::Phone, &[TELL_CLOCK], &mut reply, FOREVER),
        Ok(8)
    );
    expect!(is_since(SET_TIME, Some(u64::from_le_bytes(reply))), true);
    expect!(is_since(SET_TIME, rt::wall_clock()), true);
}

/// Every register the ABI promises to keep, across a call that blocks.
fn registers_preserved() {
    let (mut sum, mut tls): (u64, u64);
    // SAFETY: A one-millisecond Receive with an empty buffer. All registers
    // used are declared, and the frame pointer and x19 are restored.
    unsafe {
        asm!(
            "stp x19, x29, [sp, #-16]!",
            "mov x9, #0x1234",
            "msr tpidr_el0, x9",
            "mov x3, #3", "mov x4, #4", "mov x5, #5", "mov x6, #6", "mov x7, #7",
            "mov x9, #9", "mov x10, #10", "mov x11, #11", "mov x12, #12",
            "mov x13, #13", "mov x14, #14", "mov x15, #15", "mov x16, #16",
            "mov x17, #17", "mov x19, #19", "mov x20, #20", "mov x21, #21",
            "mov x22, #22", "mov x23, #23", "mov x24, #24", "mov x25, #25",
            "mov x26, #26", "mov x27, #27", "mov x28, #28", "mov x29, #29",
            "mov x30, #30",
            "mov x0, #0", "mov x1, #0", "movz x2, #0xf, lsl #16", "mov x8, #6",
            "svc #0",
            "add x3, x3, x4", "add x3, x3, x5", "add x3, x3, x6", "add x3, x3, x7",
            "add x3, x3, x8", "add x3, x3, x9", "add x3, x3, x10", "add x3, x3, x11",
            "add x3, x3, x12", "add x3, x3, x13", "add x3, x3, x14", "add x3, x3, x15",
            "add x3, x3, x16", "add x3, x3, x17", "add x3, x3, x19", "add x3, x3, x20",
            "add x3, x3, x21", "add x3, x3, x22", "add x3, x3, x23", "add x3, x3, x24",
            "add x3, x3, x25", "add x3, x3, x26", "add x3, x3, x27", "add x3, x3, x28",
            "add x3, x3, x29", "add x3, x3, x30",
            "mrs x4, tpidr_el0",
            "ldp x19, x29, [sp], #16",
            out("x3") sum, out("x4") tls,
            out("x20") _, out("x21") _, out("x22") _, out("x23") _, out("x24") _,
            out("x25") _, out("x26") _, out("x27") _, out("x28") _,
            clobber_abi("C"),
        );
    }
    // 3 to 30 without 18, which this target reserves, and with x8 = 6.
    expect!(sum, (3..=30).sum::<u64>() - 18 - 8 + 6);
    expect!(tls, 0x1234);
}

fn receiver_death() {
    let mut buffer = [0; 8];
    // Phone dies holding the call.
    expect!(
        rt::call(Program::Phone, &[DIE], &mut buffer, FOREVER),
        Err(Error::PeerGone)
    );
}

fn token_of_dead_instance() {
    let mut buffer = [0; 8];
    // The previous case left a dead or restarting Phone that knows its old token.
    let verdict = loop {
        match rt::call(Program::Phone, &[VERDICT], &mut buffer, FOREVER) {
            Err(Error::PeerGone) => rt::yield_now(),
            other => break other,
        }
    };
    expect!(verdict, Ok(8));
    expect!(i64::from_le_bytes(buffer), failure(Error::BadArgument));
    // Once more, so that a fresh token is outstanding in a third life.
    expect!(
        rt::call(Program::Phone, &[DIE], &mut buffer, FOREVER),
        Err(Error::PeerGone)
    );
}

fn notify_coalesced() {
    let mut buffer = [0; 8];
    expect!(
        rt::call(Program::Data, &[POKE], &mut buffer, FOREVER),
        Ok(1)
    );
    expect!(buffer[0], 1);
    let both = notify::CALLS_CHANGED | notify::NETWORK_CHANGED;
    expect!(rt::receive(&mut buffer, 0), Ok(Event::Notified(both)));
    expect!(rt::receive(&mut buffer, 0), Err(Error::TimedOut));
    // The absent devices of this machine say so.
    expect!(rt::input_read(&mut []), Err(Error::Unavailable));
    expect!(rt::display().is_err(), true);
}

/// The kernel ends a program that takes a call and never answers.
fn never_answered() {
    let start = rt::monotonic();
    expect!(
        rt::call(Program::Phone, &[DEAF], &mut [], FOREVER),
        Err(Error::PeerGone)
    );
    let limit = manifest(Program::Phone).hold_limit;
    let took = rt::monotonic() - start;
    expect!(took >= limit && took < limit + millis(2000), true);
}

/// Phone holds this call for longer than its limit, but only because Data takes
/// its time. Neither of them may be ended, and init would report it.
fn slow_but_healthy() {
    const { assert!(SLOW_CALLS * SLOW_ANSWER > manifest(Program::Phone).hold_limit) };
    let start = rt::monotonic();
    let answer = loop {
        // Init may still be about to start Phone after the last test.
        match rt::call(Program::Phone, &[CHAIN], &mut [], FOREVER) {
            Err(Error::PeerGone) => rt::yield_now(),
            other => break other,
        }
        expect!(rt::monotonic() - start < millis(1000), true);
    };
    expect!(answer, Ok(0));
    expect!(rt::monotonic() - start >= SLOW_CALLS * SLOW_ANSWER, true);
}
