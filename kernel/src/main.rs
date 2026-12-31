#![no_std]
#![no_main]

mod board;
mod console;
#[cfg(feature = "crash-test")]
mod crash;
mod entry;
mod gic;
mod machine;
mod timer;

use core::cell::UnsafeCell;
use core::fmt::{Display, Write};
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
    // SAFETY: The loader says a device tree is here, or the board does. Nothing
    // writes it: it stays out of use for good. If there is no memory, the read
    // faults, which is reported. The header is checked before more is read.
    let header = unsafe { core::slice::from_raw_parts(address as *const u8, 8) };
    let size = fdt::total_size(header).ok_or(Problem::NotATree)?;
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
    assert!(level == 1, "started at EL{level}, not EL1");
    let blob = device_tree(board::device_tree(passed)).unwrap_or_else(|problem| stop(problem));
    let tree = fdt::read(blob).unwrap_or_else(|problem| stop(problem));
    let controller = gic::find(tree.controller).unwrap_or_else(|problem| stop(problem));
    let mut map = tree.memory;
    let at = blob.as_ptr() as u64;
    let start = map
        .claim(entry::image(), at..at + blob.len() as u64)
        .and_then(|()| map.start())
        .unwrap_or_else(|problem| stop(problem));
    let early = start.bitmap.start..start.tables.end;
    entry::discard(early.clone());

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
            serve(system, interrupt.number());
            // Dropping `interrupt` ends it. Until then no other one, not even
            // the timer, would end a sleep, so nothing in `serve` may wait.
        }
        match system.resume(frame) {
            Next::Run { until } => return timer::set_alarm(until),
            Next::Idle { until } => {
                timer::set_alarm(until);
                timer::wait();
            }
        }
    }
}

fn serve(system: &mut System, number: u32) {
    board::interrupt(&mut system.devices, number);
    #[cfg(any(feature = "crash-test", feature = "fault-devices"))]
    if number == board::UART_INTERRUPT {
        while let Some(byte) = console::read_byte() {
            #[cfg(feature = "crash-test")]
            crash::byte(system, byte);
            #[cfg(feature = "fault-devices")]
            board::faults::byte(byte);
        }
    }
}

struct Console;

impl Write for Console {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        console::write(text.as_bytes());
        Ok(())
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
    let _ = writeln!(
        Console,
        "Kernel fault: {} from {} esr={esr:#010x} elr={elr:#x} far={far:#x}",
        KINDS[vector % 4],
        ORIGINS[vector / 4 % 4],
    );
    halt()
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    stopping();
    let _ = write!(Console, "Kernel panic: {}", info.message());
    if let Some(place) = info.location() {
        let _ = write!(Console, " at {}:{}", place.file(), place.line());
    }
    console::write(b"\n");
    halt()
}

const _: () = assert!(size_of::<Frame>() == 288 && kernel::STACK_TOP.is_multiple_of(16));
