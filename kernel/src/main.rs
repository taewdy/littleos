#![no_std]
#![no_main]

#[cfg(feature = "crash-test")]
mod crash;
mod dma;
mod entry;
#[cfg(feature = "fault-devices")]
mod faults;
mod machine;
mod virt;

use core::cell::UnsafeCell;
use core::fmt::Write;
use core::mem::MaybeUninit;
use core::panic::PanicInfo;
use littleos_kernel::devices::{Hub, SLOTS};
use littleos_kernel::frames::{self, FRAME, Frames, words};
use littleos_kernel::kernel::{Frame, Kernel, Next, PROGRAMS, Trap};
use littleos_kernel::paging::USER_START;
use littleos_kernel::{fdt, kernel};
use machine::Virt;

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

type System = Kernel<'static, Virt, Hub<dma::Slots>>;

struct Global(UnsafeCell<MaybeUninit<System>>);

// SAFETY: One CPU runs the kernel with interrupts masked throughout, and the
// only code that can interrupt it is the fatal fault path, which never looks here.
unsafe impl Sync for Global {}

static SYSTEM: Global = Global(UnsafeCell::new(MaybeUninit::uninit()));

/// First Rust code, on the kernel stack with the MMU off.
extern "C" fn kernel_main() {
    virt::init_console();
    let ram_end = ram_end();
    let start = entry::image_end();
    let layout = frames::layout(start, ram_end).expect("not enough memory");
    // SAFETY: This range follows the kernel image and lies inside the RAM bank.
    // Nothing else uses it: it is reserved in the allocator below. It is
    // page aligned, and zero is a valid value for every element, which
    // `Frames::new` writes before reading.
    let bitmap =
        unsafe { core::slice::from_raw_parts_mut(start as *mut u64, words(layout.frames)) };
    let mut frames = Frames::new(start, layout.frames, bitmap);
    frames.reserve(start, start + layout.bitmap);

    let mut machine = Virt::new();
    let root = entry::map_kernel(&mut machine, &mut frames, ram_end).expect("kernel mappings");
    entry::enable_mmu(root);
    virt::init_interrupts();
    let devices = Hub::discover(dma::Slots, |size| {
        dma::Shared::new(&mut machine, &mut frames, size)
    });

    let mut system = Kernel::new(machine, devices, frames, root, IMAGES);
    system.boot().expect("init did not start");
    // SAFETY: Runs once, before any trap can come from user code.
    unsafe { (*SYSTEM.0.get()).write(system) };
    // Before the greeting, so that a tester may write as soon as it appears.
    #[cfg(feature = "crash-test")]
    crash::enable();
    #[cfg(feature = "fault-devices")]
    faults::enable();
    virt::write(b"Hello, LittleOS kernel!\n");
    #[cfg(any(feature = "probe-stack", feature = "probe-text"))]
    entry::probe();
}

/// End of usable RAM, from the device tree QEMU leaves at the start of RAM.
fn ram_end() -> u64 {
    const RAM: u64 = 0x4000_0000;
    // SAFETY: The board has at least the 2 MiB below the kernel image, or the
    // loader could not have placed the kernel. Nothing writes there after reset.
    let area = unsafe { core::slice::from_raw_parts(RAM as *const u8, fdt::MAX_SIZE) };
    let bank = fdt::bank_containing(area, RAM).expect("no memory bank in the device tree");
    // The identity map must stay below the user half.
    let end = (bank.base + bank.size).min(USER_START);
    end - end % FRAME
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
            let Some(interrupt) = virt::next_interrupt() else {
                break;
            };
            serve(system, interrupt.number());
            // Dropping `interrupt` ends it. Until then no other one, not even
            // the timer, would end a sleep, so nothing in `serve` may wait.
        }
        match system.resume(frame) {
            Next::Run { until } => return virt::set_alarm(until),
            Next::Idle { until } => {
                virt::set_alarm(until);
                virt::wait();
            }
        }
    }
}

fn serve(system: &mut System, number: u32) {
    if let Some(slot) = number.checked_sub(virt::VIRTIO_INTERRUPT)
        && (slot as usize) < SLOTS
    {
        system.devices.interrupt(slot as usize);
    }
    #[cfg(any(feature = "crash-test", feature = "fault-devices"))]
    if number == virt::UART_INTERRUPT {
        while let Some(byte) = virt::read_byte() {
            #[cfg(feature = "crash-test")]
            crash::byte(system, byte);
            #[cfg(feature = "fault-devices")]
            faults::byte(byte);
        }
    }
}

struct Console;

impl Write for Console {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        virt::write(text.as_bytes());
        Ok(())
    }
}

/// An exception the kernel cannot recover from.
extern "C" fn fatal(vector: usize, esr: u64, elr: u64, far: u64) -> ! {
    const KINDS: [&str; 4] = ["synchronous", "IRQ", "FIQ", "SError"];
    const ORIGINS: [&str; 4] = ["EL1 SP0", "EL1", "EL0", "EL0 AArch32"];
    let _ = writeln!(
        Console,
        "Kernel fault: {} from {} esr={esr:#010x} elr={elr:#x} far={far:#x}",
        KINDS[vector % 4],
        ORIGINS[vector / 4 % 4],
    );
    virt::halt()
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    let _ = write!(Console, "Kernel panic: {}", info.message());
    if let Some(place) = info.location() {
        let _ = write!(Console, " at {}:{}", place.file(), place.line());
    }
    virt::write(b"\n");
    virt::halt()
}

const _: () = assert!(size_of::<Frame>() == 288 && kernel::STACK_TOP.is_multiple_of(16));
