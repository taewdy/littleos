#![no_std]
#![no_main]

mod board;
mod console;
#[cfg(feature = "crash-test")]
mod crash;
mod entry;
mod gic;
#[cfg(feature = "first-light")]
mod light;
mod machine;
#[cfg(feature = "screen")]
mod picture;
#[cfg(not(feature = "pixel3a"))]
mod pl011;
mod timer;

use console::report;
use core::cell::UnsafeCell;
use core::fmt::Display;
use core::mem::MaybeUninit;
use core::panic::PanicInfo;
use core::sync::atomic::{AtomicBool, Ordering};
use littleos_kernel::fdt;
use littleos_kernel::frames::{FRAME, Frames, words};
use littleos_kernel::kernel::{self, Frame, Kernel, Next, PROGRAMS, Trap};
use littleos_kernel::memory::{self, Problem};
use littleos_kernel::paging::USER_START;
use machine::Machine;

macro_rules! program {
    ($name:literal) => {
        include_bytes!(concat!(env!("LITTLEOS_PROGRAMS"), "/", $name))
    };
}

/// In `Program` order.
static IMAGES: [&[u8]; PROGRAMS] = [
    program!("init"),
    program!("data"),
    program!("phone"),
    program!("location"),
    program!("ui"),
];

type System = Kernel<'static, Machine, board::Devices>;

struct Global(UnsafeCell<MaybeUninit<System>>);

// SAFETY: One CPU runs the kernel with interrupts masked throughout, and the
// only code that can interrupt it is the fatal fault path, which never looks here.
unsafe impl Sync for Global {}

static SYSTEM: Global = Global(UnsafeCell::new(MaybeUninit::uninit()));

const TABLE_FRAMES: usize = (memory::TABLES / FRAME) as usize;

/// The blob at this address, if it can be one.
fn device_tree(address: Option<u64>) -> Result<&'static [u8], Problem> {
    let address = address
        .filter(|at| at.is_multiple_of(8) && *at < USER_START)
        .ok_or(Problem::NotATree)?;
    // We read it past the caches, and the boot protocol does not promise that a
    // loader wrote it back.
    entry::write_back(address..address + 8);
    // SAFETY: The loader says a device tree is here, or the board does. Nothing
    // writes it: it stays out of use for good. If there is no memory, the read
    // faults, which is reported. The header is checked before more is read.
    let header = unsafe { core::slice::from_raw_parts(address as *const u8, 8) };
    let size = fdt::total_size(header).ok_or(Problem::NotATree)?;
    entry::write_back(address..address + size as u64);
    // SAFETY: As above. The size is at most 2 MiB.
    Ok(unsafe { core::slice::from_raw_parts(address as *const u8, size) })
}

/// The board is not what this kernel needs.
fn stop(problem: impl Display) -> ! {
    panic!("cannot start: {problem}")
}

/// First Rust code, on the kernel stack with the MMU off. `passed` is what the
/// loader says about the device tree, `level` the exception level it left us at.
extern "C" fn kernel_main(passed: u64, level: u64) {
    console::init();
    // From here on a fault left by the loader, or by us, is reported where it
    // happens and not only when the first program runs.
    entry::allow_system_errors();
    report(format_args!(
        "EL{level}, kernel at {:#x}",
        entry::image().start
    ));
    // After the first text, so that it is seen if there is nothing to look at.
    match board::find_watchdog() {
        Some(limit) => report(format_args!("watchdog runs, limit {limit} ms")),
        None => report(format_args!("no watchdog runs")),
    }
    assert!(level == 1, "started at EL{level}, not EL1");
    let blob = device_tree(board::device_tree(passed)).unwrap_or_else(|problem| stop(problem));
    report(format_args!(
        "device tree at {:#x}, {} bytes",
        blob.as_ptr() as u64,
        blob.len()
    ));
    let tree = fdt::read(blob).unwrap_or_else(|problem| stop(problem));
    let controller = gic::find(tree.controller).unwrap_or_else(|problem| stop(problem));
    report(format_args!(
        "GIC registers at {:#x} and {:#x}",
        controller[0].start, controller[1].start
    ));
    #[cfg(feature = "screen")]
    picture::check(tree.picture);
    let mut map = tree.memory;
    for bank in map.banks() {
        report(format_args!("RAM {:#x} to {:#x}", bank.start, bank.end));
    }
    for (base, size) in board::RESERVED {
        map.reserve(base, size)
            .unwrap_or_else(|problem| stop(problem));
    }
    let at = blob.as_ptr() as u64;
    let start = map
        .claim(entry::image(), at..at + blob.len() as u64)
        .and_then(|()| map.start())
        .unwrap_or_else(|problem| stop(problem));
    let early = start.bitmap.start..start.tables.end;
    entry::discard(early.clone());

    let usable: u64 = map.usable().map(|range| range.end - range.start).sum();
    report(format_args!("RAM usable: {} MiB", usable >> 20));

    // SAFETY: This range lies inside usable RAM, away from the kernel and the
    // device tree, and is reserved in the allocator below. It is page aligned,
    // and zero is a valid value for every element, which `Frames::none` writes
    // before reading.
    let bitmap = unsafe {
        core::slice::from_raw_parts_mut(start.bitmap.start as *mut u64, words(start.frames))
    };
    let mut frames = Frames::none(start.base, start.frames, bitmap);
    map.usable()
        .for_each(|range| frames.add(range.start, range.end));
    frames.reserve(early.start, early.end);

    let mut machine = Machine::new();
    // The kernel's own tables live for ever, so they need no place in `frames`.
    let mut used = [0; words(TABLE_FRAMES)];
    let mut tables = Frames::new(start.tables.start, TABLE_FRAMES, &mut used);
    let root =
        entry::map_kernel(&mut machine, &mut tables, &map, &controller).expect("kernel mappings");
    entry::discard(early);
    entry::discard(entry::image());
    entry::enable_mmu(root);
    gic::init();
    report(format_args!("timer at {} Hz", timer::frequency()));
    let devices = board::discover(&mut machine, &mut frames);

    let mut system = Kernel::new(machine, devices, frames, root, IMAGES);
    system.boot().expect("init did not start");
    // SAFETY: Runs once, before any trap can come from user code.
    unsafe { (*SYSTEM.0.get()).write(system) };
    // Before the greeting, so that a tester may write as soon as it appears.
    #[cfg(feature = "crash-test")]
    crash::enable();
    #[cfg(feature = "fault-devices")]
    board::faults::enable();
    console::write(b"Hello, LittleOS kernel!\n");
    #[cfg(feature = "first-light")]
    light::start(tree.firmware);
    #[cfg(any(feature = "probe-stack", feature = "probe-text"))]
    entry::probe();
}

/// Handle a trap from EL0. `frame` holds the registers and receives the next ones.
extern "C" fn user_trap(frame: &mut Frame, interrupt: bool) {
    let trap = if interrupt {
        Trap::Interrupt
    } else {
        entry::classify()
    };
    // SAFETY: `kernel_main` initialised this. Traps from EL0 never nest, so
    // this is the only reference.
    let system = unsafe { (*SYSTEM.0.get()).assume_init_mut() };
    system.trap(frame, trap);
    run(system, frame);
}

/// Choose the first process after boot.
extern "C" fn first(frame: &mut Frame) {
    // SAFETY: As in `user_trap`.
    run(unsafe { (*SYSTEM.0.get()).assume_init_mut() }, frame);
}

/// Interrupts served before programs and recovery get a turn, so that a device
/// that never stops interrupting cannot keep the kernel to itself.
const TURN: usize = 64;

/// Sleep until some process can run and load its registers.
fn run(system: &mut System, frame: &mut Frame) {
    loop {
        for _ in 0..TURN {
            let Some(interrupt) = gic::next() else {
                break;
            };
            timer_seen(interrupt.number());
            serve(system, interrupt.number());
            #[cfg(feature = "first-light")]
            let by_timer = interrupt.number() == board::TIMER_INTERRUPT;
            // Dropping `interrupt` ends it. Until then no other one, not even
            // the timer, would end a sleep, so nothing in `serve` may wait.
            drop(interrupt);
            #[cfg(feature = "first-light")]
            light::interrupted(by_timer);
        }
        #[cfg(feature = "first-light")]
        let ours = earliest(board::tend(), light::due());
        #[cfg(not(feature = "first-light"))]
        let ours = board::tend();
        match system.resume(frame) {
            Next::Run { until } => return timer::set_alarm(earliest(until, ours)),
            Next::Idle { until } => {
                timer::set_alarm(earliest(until, ours));
                timer::wait();
            }
        }
    }
}

fn earliest(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        _ => a.or(b),
    }
}

/// Say once that the timer's interrupt comes, and by which number.
fn timer_seen(number: u32) {
    static SEEN: AtomicBool = AtomicBool::new(false);
    if cfg!(feature = "screen") && number == board::TIMER_INTERRUPT && !SEEN.load(Ordering::Relaxed)
    {
        SEEN.store(true, Ordering::Relaxed);
        report(format_args!("timer interrupt {number} came"));
    }
}

fn serve(system: &mut System, number: u32) {
    board::interrupt(&mut system.devices, number);
    #[cfg(any(feature = "crash-test", feature = "fault-devices"))]
    if number == board::UART_INTERRUPT {
        while let Some(byte) = pl011::read_byte() {
            #[cfg(feature = "crash-test")]
            crash::byte(system, byte);
            #[cfg(feature = "fault-devices")]
            board::faults::byte(byte);
        }
    }
}

/// The kernel is reporting why it stops. Plain loads and stores only: before the
/// MMU is on, others need not work.
static STOPPING: AtomicBool = AtomicBool::new(false);

/// Before the report. A fault while reporting or stopping goes straight to the
/// end, without touching again what may have caused it.
fn stopping() {
    if STOPPING.load(Ordering::Relaxed) {
        timer::set_alarm(None);
        board::stopped()
    }
    STOPPING.store(true, Ordering::Relaxed);
}

/// Stop for good. No interrupt source is left.
fn halt() -> ! {
    timer::set_alarm(None);
    #[cfg(feature = "probe-halt")]
    entry::fault();
    gic::stop();
    board::stopped()
}

/// An exception the kernel cannot recover from.
extern "C" fn fatal(vector: usize, esr: u64, elr: u64, far: u64) -> ! {
    const KINDS: [&str; 4] = ["synchronous", "IRQ", "FIQ", "SError"];
    const ORIGINS: [&str; 4] = ["EL1 SP0", "EL1", "EL0", "EL0 AArch32"];
    stopping();
    console::print(format_args!(
        "Kernel fault: {} from {} esr={esr:#010x} elr={elr:#x} far={far:#x}\n",
        KINDS[vector % 4],
        ORIGINS[vector / 4 % 4],
    ));
    halt()
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    stopping();
    console::print(format_args!("Kernel panic: {}", info.message()));
    if let Some(place) = info.location() {
        console::print(format_args!(" at {}:{}", place.file(), place.line()));
    }
    console::write(b"\n");
    halt()
}

const _: () = assert!(size_of::<Frame>() == 288 && kernel::STACK_TOP.is_multiple_of(16));
