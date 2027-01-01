//! The board's interrupt controller: a GICv2, driven here, or a GICv3, whose
//! logic is in the library.

use crate::{board, timer};
use core::arch::asm;
use core::ops::Range;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};
use littleos_kernel::fdt::{Controller, Version};
use littleos_kernel::gicv3::{self, Frame, Problem, Registers, System};

/// 0 until [`find`], then 2 or 3. Only plain loads and stores before the MMU is on.
static VERSION: AtomicU32 = AtomicU32::new(0);
static DISTRIBUTOR: AtomicUsize = AtomicUsize::new(0);
/// The CPU interface of a GICv2, this CPU's redistributor of a GICv3.
static PRIVATE: AtomicUsize = AtomicUsize::new(0);

/// Choose the controller the device tree names, if the board knows it at these
/// addresses. Returns its registers. Called with the MMU off.
pub(crate) fn find(named: Option<Controller>) -> Result<[Range<u64>; 2], &'static str> {
    let named = named
        .filter(|named| board::CONTROLLERS.contains(named))
        .ok_or("unknown interrupt controller")?;
    let [distributor, second] = named.bases;
    let (version, private, sizes) = match named.version {
        Version::V2 => (2, second, [0x1000, 0x2000]),
        Version::V3 => {
            // SAFETY: GICR_TYPER of a frame inside the board's window. The search
            // ends at the frame marked as the last one.
            let kind = |at| unsafe { read_volatile((at + 8) as *const u64) };
            let window = second..second + board::REDISTRIBUTORS;
            let mine = gicv3::redistributor(window, affinity(), kind);
            let mine = mine.map_err(|_| "no redistributor for this CPU")?;
            (3, mine, [0x1_0000, gicv3::REDISTRIBUTOR])
        }
    };
    DISTRIBUTOR.store(distributor as usize, Relaxed);
    PRIVATE.store(private as usize, Relaxed);
    VERSION.store(version, Relaxed);
    Ok([
        distributor..distributor + sizes[0],
        private..private + sizes[1],
    ])
}

fn affinity() -> u64 {
    let value: u64;
    // SAFETY: Reads a constant register.
    unsafe { asm!("mrs {}, mpidr_el1", out(reg) value, options(nomem, nostack)) };
    value
}

fn distributor() -> usize {
    DISTRIBUTOR.load(Relaxed)
}

fn cpu_interface() -> usize {
    PRIVATE.load(Relaxed)
}

fn write(register: usize, value: u32) {
    // SAFETY: Callers pass aligned registers of the controller `find` accepted.
    unsafe { write_volatile(register as *mut u32, value) };
}

/// The registers of the GICv3 that [`find`] accepted.
struct Version3;

impl Version3 {
    fn at(frame: Frame, offset: usize) -> usize {
        assert!(offset < 0x1_0000);
        offset
            + match frame {
                Frame::Distributor => distributor(),
                Frame::Redistributor => PRIVATE.load(Relaxed),
                Frame::Private => PRIVATE.load(Relaxed) + 0x1_0000,
            }
    }
}

/// By number: assemblers need not know the names. Table 12.2 of the manual.
macro_rules! system {
    ($register:expr, $run:ident) => {
        match $register {
            System::Enable => $run!("S3_0_C12_C12_5"),
            System::Group1 => $run!("S3_0_C12_C12_7"),
            System::PriorityMask => $run!("S3_0_C4_C6_0"),
            System::BinaryPoint => $run!("S3_0_C12_C12_3"),
            System::Control => $run!("S3_0_C12_C12_4"),
            System::Active => $run!("S3_0_C12_C9_0"),
        }
    };
}

// `at` gives an aligned register inside the frames that `find` accepted, which
// the kernel maps as device memory. They are not Rust objects.
impl Registers for Version3 {
    fn read(&self, frame: Frame, offset: usize) -> u32 {
        // SAFETY: See above.
        unsafe { read_volatile(Self::at(frame, offset) as *const u32) }
    }
    fn write(&mut self, frame: Frame, offset: usize, value: u32) {
        write(Self::at(frame, offset), value);
    }
    fn write_byte(&mut self, frame: Frame, offset: usize, value: u8) {
        // SAFETY: See above. The priority registers are byte accessible.
        unsafe { write_volatile(Self::at(frame, offset) as *mut u8, value) };
    }
    fn write_wide(&mut self, frame: Frame, offset: usize, value: u64) {
        // SAFETY: See above. GICD_IROUTER is 64 bits wide.
        unsafe { write_volatile(Self::at(frame, offset) as *mut u64, value) };
    }
    fn read_system(&self, register: System) -> u64 {
        let value: u64;
        macro_rules! read {
            ($name:literal) => {
                // SAFETY: Reading these registers changes nothing.
                unsafe {
                    asm!(concat!("mrs {}, ", $name), out(reg) value,
                        options(nomem, nostack, preserves_flags))
                }
            };
        }
        system!(register, read);
        value
    }
    fn write_system(&mut self, register: System, value: u64) {
        macro_rules! write {
            ($name:literal) => {
                // SAFETY: Only changes which interrupts are signalled, and all
                // are masked in the kernel. The first barrier orders it after
                // earlier register writes. The others make it visible to the
                // controller (section 12.1.6).
                unsafe {
                    asm!("dsb sy", concat!("msr ", $name, ", {}"), "isb", "dsb sy",
                        in(reg) value, options(nostack, preserves_flags))
                }
            };
        }
        system!(register, write);
    }
    fn now(&self) -> u64 {
        timer::now()
    }
}

fn checked(result: Result<(), Problem>) {
    if let Err(problem) = result {
        panic!("interrupt controller: {problem}");
    }
}

/// Let an interrupt reach this CPU, or stop it. All have the same priority, and
/// every one stays level-triggered.
pub(crate) fn allow(id: u32, allow: bool) {
    if VERSION.load(Relaxed) == 3 {
        return checked(gicv3::allow(&mut Version3, affinity(), id, allow));
    }
    if id >= 32 {
        // SAFETY: GICD_ITARGETSR is byte accessible.
        unsafe { write_volatile((distributor() + 0x800 + id as usize) as *mut u8, 1) };
    }
    let bank = distributor() + if allow { 0x100 } else { 0x180 };
    write(bank + id as usize / 32 * 4, 1 << (id % 32));
}

/// Start the interrupt controller with only the timer allowed.
pub(crate) fn init() {
    if VERSION.load(Relaxed) == 3 {
        return checked(gicv3::init(
            &mut Version3,
            affinity(),
            board::TIMER_INTERRUPT,
        ));
    }
    let priority_mask = cpu_interface() + 4;
    allow(board::TIMER_INTERRUPT, true);
    write(distributor(), 1);
    write(priority_mask, 0xff);
    write(cpu_interface(), 1);
}

/// An acknowledged interrupt. Dropping it lets the next one in.
pub(crate) struct Interrupt(u32);

impl Interrupt {
    pub(crate) fn number(&self) -> u32 {
        // A GICv2 also has the number of a CPU above these bits.
        match VERSION.load(Relaxed) {
            3 => self.0,
            _ => self.0 & 0x3ff,
        }
    }
}

impl Drop for Interrupt {
    fn drop(&mut self) {
        if VERSION.load(Relaxed) == 3 {
            // SAFETY: Ends the interrupt that ICC_IAR1_EL1 gave, once, with
            // ICC_EOIR1_EL1. What was done for it comes first.
            unsafe {
                asm!("dsb sy", "msr S3_0_C12_C12_1, {}", "isb",
                    in(reg) u64::from(self.0), options(nostack, preserves_flags));
            }
        } else {
            write(cpu_interface() + 0x10, self.0);
        }
    }
}

pub(crate) fn next() -> Option<Interrupt> {
    let interrupt = if VERSION.load(Relaxed) == 3 {
        let id: u64;
        // SAFETY: Reading ICC_IAR1_EL1 acknowledges the interrupt, ended on
        // drop. The barriers make that visible before the device is touched.
        unsafe {
            asm!("mrs {}, S3_0_C12_C12_0", "isb", "dsb sy", out(reg) id,
                options(nostack, preserves_flags));
        }
        gicv3::acknowledged(id).map(Interrupt)
    } else {
        // SAFETY: Reading GICC_IAR acknowledges the interrupt, ended on drop.
        let id = unsafe { read_volatile((cpu_interface() + 0xc) as *const u32) };
        // 1020 and above mean nothing is pending.
        (id & 0x3ff < 1020).then_some(Interrupt(id))
    }?;
    if interrupt.number() == board::TIMER_INTERRUPT {
        // Level triggered: quiet it before ending it.
        timer::set_alarm(None);
    }
    Some(interrupt)
}

/// Stop signalling interrupts to this CPU. Also if none was ever set up.
pub(crate) fn stop() {
    match VERSION.load(Relaxed) {
        2 => write(cpu_interface(), 0),
        3 if Version3.read_system(System::Enable) & 1 != 0 => {
            Version3.write_system(System::Group1, 0);
        }
        _ => {}
    }
}
