use super::*;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::string::String;
use std::vec::Vec;

const TIMER: u32 = 27;

/// A GICv3 that checks the manual's rules on every write. Writes that turn
/// something off take some reads of RWP to finish.
struct Fake {
    /// The non-secure view of a GIC with a secure side.
    secure_side: bool,
    control: u32,
    /// Reads until a write has settled, by GICD and GICR.
    unsettled: [Cell<u32>; 2],
    /// The routing was changed, and nobody has waited for it.
    switching: Cell<bool>,
    /// How many reads that takes. `u32::MAX` is for ever.
    slow: u32,
    waker: Cell<u32>,
    /// Reads until ChildrenAsleep follows ProcessorSleep.
    waking: Cell<u32>,
    enabled: BTreeMap<u32, bool>,
    group: BTreeMap<u32, u32>,
    priority: BTreeMap<u32, u8>,
    route: BTreeMap<u32, u64>,
    cleared: Vec<(Frame, usize)>,
    system: BTreeMap<String, u64>,
    /// Whoever is above us refuses.
    refuses: bool,
    /// What the priority mask reads, whatever is written.
    mask: Option<u64>,
    time: Cell<u64>,
    log: RefCell<Vec<String>>,
}

impl Fake {
    fn new(secure_side: bool) -> Self {
        let mut system = BTreeMap::new();
        // As a bootloader may leave them.
        for (name, value) in [("Enable", 0), ("Group1", 1), ("Control", 2), ("Active", 8)] {
            system.insert(name.into(), value);
        }
        Fake {
            secure_side,
            control: if secure_side { ROUTING | 3 } else { 3 },
            unsettled: [Cell::new(0), Cell::new(0)],
            switching: Cell::new(false),
            slow: 3,
            waker: Cell::new(if secure_side { 0 } else { 6 }),
            waking: Cell::new(0),
            enabled: (0..96).map(|id| (id, true)).collect(),
            group: BTreeMap::new(),
            priority: BTreeMap::new(),
            route: BTreeMap::new(),
            cleared: Vec::new(),
            system,
            refuses: false,
            mask: None,
            time: Cell::new(0),
            log: RefCell::default(),
        }
    }
    fn is_on(&self) -> bool {
        self.control & GROUP1 != 0
    }
}

fn count_down(cell: &Cell<u32>) -> bool {
    match cell.get() {
        0 => true,
        u32::MAX => false,
        n => {
            cell.set(n - 1);
            false
        }
    }
}

impl Registers for Fake {
    fn read(&self, frame: Frame, offset: usize) -> u32 {
        match (frame, offset) {
            (Frame::Distributor, 0) => {
                let settled = count_down(&self.unsettled[0]);
                self.switching.set(self.switching.get() && !settled);
                self.control | (!settled as u32) << 31
            }
            // Interrupts up to 95.
            (Frame::Distributor, 4) => 0xffff_ffe2,
            (Frame::Redistributor, 0) => ((!count_down(&self.unsettled[1])) as u32) << 3,
            (Frame::Redistributor, 0x14) => {
                if count_down(&self.waking) {
                    let sleep = self.waker.get() & 2;
                    self.waker.set(sleep | sleep << 1);
                }
                self.waker.get()
            }
            other => panic!("unexpected read {other:?}"),
        }
    }
    fn write(&mut self, frame: Frame, offset: usize, value: u32) {
        self.log
            .borrow_mut()
            .push(std::format!("{frame:?}+{offset:#x}"));
        let index = (frame != Frame::Distributor) as usize;
        if (frame, offset) == (Frame::Distributor, 0) {
            assert_eq!(self.unsettled[0].get(), 0, "earlier write still going on");
            assert_eq!(value & !(ROUTING | GROUP1), 0, "group 0 or reserved bits");
            if (value ^ self.control) & ROUTING != 0 {
                assert!(value & ROUTING != 0, "routing may not be turned off");
                self.switching.set(true);
                assert_eq!(self.control & 3, 0, "routing changed with a group on");
            }
            if self.control & 3 & !value != 0 || (value ^ self.control) & ROUTING != 0 {
                self.unsettled[0].set(self.slow);
            }
            self.control = value;
            return;
        }
        if (frame, offset) == (Frame::Redistributor, 0x14) {
            if self.secure_side {
                return;
            }
            if self.waker.get() & 2 != 0 && value & 2 == 0 {
                assert!(self.waker.get() & 4 != 0, "woken before it was asleep");
            }
            self.waker.set(self.waker.get() & 4 | value & 2);
            self.waking.set(self.slow);
            return;
        }
        assert_ne!(frame, Frame::Redistributor);
        let bank = (offset % 0x80 / 4) as u32;
        assert_eq!(
            frame == Frame::Private,
            bank == 0,
            "bank {bank} of {frame:?}"
        );
        assert!(bank < 3, "interrupts that do not exist");
        if frame == Frame::Private {
            assert_eq!(self.waker.get() & 6, 0, "redistributor asleep");
        }
        assert!(self.control & ROUTING != 0 && !self.switching.get());
        for bit in (0..32).filter(|bit| value >> bit & 1 != 0) {
            let id = bank * 32 + bit;
            match offset & !0x7f {
                0x80 => {
                    self.group.insert(id, 1);
                }
                0x100 => {
                    assert_eq!(self.unsettled[index].get(), 0);
                    self.enabled.insert(id, true);
                }
                0x180 => {
                    self.enabled.insert(id, false);
                    self.unsettled[index].set(self.slow);
                }
                0x280 | 0x380 => {
                    assert!(!self.enabled[&id], "cleared while it may come again");
                }
                _ => panic!("unexpected write {offset:#x}"),
            }
        }
        if value == u32::MAX {
            self.cleared.push((frame, offset));
        }
    }
    fn write_byte(&mut self, frame: Frame, offset: usize, value: u8) {
        let id = (offset - 0x400) as u32;
        assert_eq!(frame == Frame::Private, id < 32);
        self.priority.insert(id, value);
    }
    fn write_wide(&mut self, frame: Frame, offset: usize, value: u64) {
        assert_eq!(frame, Frame::Distributor);
        assert!(offset.is_multiple_of(8) && offset >= 0x6000 + 32 * 8);
        self.route.insert((offset as u32 - 0x6000) / 8, value);
    }
    fn read_system(&self, register: System) -> u64 {
        self.system[&std::format!("{register:?}")]
    }
    fn write_system(&mut self, register: System, value: u64) {
        let name = std::format!("{register:?}");
        if register == System::Enable {
            assert!(self.system["Group1"] == 1 || !self.is_on() || value & 7 == 7);
            if !self.refuses {
                self.system.insert(name, value);
            }
            return;
        }
        assert_eq!(self.system["Enable"] & 1, 1, "{name} is not there yet");
        if register == System::Active {
            assert_eq!(self.system["Group1"], 0);
        }
        if (register, value) == (System::Group1, 1) {
            assert!(self.is_on() && self.unsettled.iter().all(|left| left.get() == 0));
        }
        self.log.borrow_mut().push(name.clone());
        let kept = self.mask.filter(|_| register == System::PriorityMask);
        self.system.insert(name, kept.unwrap_or(value));
    }
    fn now(&self) -> u64 {
        self.time.set(self.time.get() + 1_000_000);
        self.time.get()
    }
}

/// Levels 3 to 0 as in MPIDR_EL1, with the bits between them that are not affinity.
const CPU: u64 = 0x12 << 32 | 0xc100_0000 | 0x03_0201;
/// The same as in GICR_TYPER.
const CPU_TYPE: u64 = 0x1203_0201 << 32;

#[test]
fn both_views_end_with_only_the_timer() {
    for secure_side in [false, true] {
        let mut io = Fake::new(secure_side);
        assert_eq!(init(&mut io, CPU, TIMER), Ok(()));
        let on: Vec<u32> = io.enabled.iter().filter(|e| *e.1).map(|e| *e.0).collect();
        assert_eq!(on, [TIMER]);
        assert_eq!(io.control, 0x12);
        assert_eq!(io.group.len(), 96);
        assert_eq!(io.priority[&TIMER], NORMAL);
        let wanted = [
            ("Active", 0),
            ("BinaryPoint", 0),
            ("Control", 0),
            ("Enable", 7),
            ("Group1", 1),
            ("PriorityMask", 0xff),
        ];
        assert!(io.system.iter().map(|(k, v)| (k.as_str(), *v)).eq(wanted));
        // Enable, pending, active and group, for 32 to 95 and for those below.
        assert_eq!(io.cleared.len(), 12);
        // The last step lets interrupts through.
        assert_eq!(io.log.borrow().last().unwrap(), "Group1");
    }
}

#[test]
fn a_shared_interrupt_comes_to_this_cpu() {
    let mut io = Fake::new(true);
    init(&mut io, CPU, TIMER).unwrap();
    allow(&mut io, CPU, 48, true).unwrap();
    assert!(io.enabled[&48]);
    assert_eq!(io.route[&48], 0x12_0003_0201);
    assert_eq!(io.priority[&48], NORMAL);
    // The first shared one, and the last that is not.
    allow(&mut io, CPU, 32, true).unwrap();
    allow(&mut io, CPU, 31, true).unwrap();
    assert!(io.route.contains_key(&32) && !io.route.contains_key(&31));
    allow(&mut io, CPU, 48, false).unwrap();
    assert!(!io.enabled[&48] && io.enabled[&TIMER]);
    assert_eq!(io.unsettled[0].get(), 0, "off means off when it returns");
}

#[test]
fn nothing_is_waited_for_without_end() {
    let mut io = Fake::new(true);
    io.slow = u32::MAX;
    assert_eq!(
        init(&mut io, CPU, TIMER),
        Err(Problem::Silent(Frame::Distributor))
    );
    assert!(io.time.get() < 2 * PATIENCE);
    // Never asleep, although it says that it wants to be.
    let mut io = Fake::new(false);
    io.waker.set(2);
    io.waking.set(u32::MAX);
    assert_eq!(
        init(&mut io, CPU, TIMER),
        Err(Problem::Silent(Frame::Redistributor))
    );
    // Never awake, although we are told nothing of sleep.
    let mut io = Fake::new(true);
    io.waker.set(4);
    io.waking.set(u32::MAX);
    assert_eq!(
        init(&mut io, CPU, TIMER),
        Err(Problem::Silent(Frame::Redistributor))
    );
}

#[test]
fn a_hypervisor_that_keeps_the_registers_is_noticed() {
    let mut io = Fake::new(true);
    io.refuses = true;
    assert_eq!(init(&mut io, CPU, TIMER), Err(Problem::NoSystemRegisters));
    assert!(io.log.borrow().is_empty(), "nothing else was touched");
}

#[test]
fn a_priority_mask_that_hides_the_timer_is_noticed() {
    for (mask, seen) in [(0, false), (0x80, false), (0x88, true), (0xf0, true)] {
        let mut io = Fake::new(true);
        io.mask = Some(mask);
        let wanted = if seen {
            Ok(())
        } else {
            Err(Problem::Masked(mask))
        };
        assert_eq!(init(&mut io, CPU, TIMER), wanted, "{mask:#x}");
        assert_eq!(io.is_on(), seen);
    }
}

#[test]
fn a_late_answer_still_counts_if_we_were_held_up() {
    struct Late(Cell<u64>);
    impl Registers for Late {
        fn read(&self, _: Frame, _: usize) -> u32 {
            // The answer comes while somebody holds this CPU for a second.
            0
        }
        fn write(&mut self, _: Frame, _: usize, _: u32) {}
        fn write_byte(&mut self, _: Frame, _: usize, _: u8) {}
        fn write_wide(&mut self, _: Frame, _: usize, _: u64) {}
        fn read_system(&self, _: System) -> u64 {
            0xff
        }
        fn write_system(&mut self, _: System, _: u64) {}
        fn now(&self) -> u64 {
            self.0.set(self.0.get() + 1_000_000_000);
            self.0.get()
        }
    }
    assert_eq!(init(&mut Late(Cell::new(0)), 0, TIMER), Ok(()));
}

#[test]
fn the_redistributor_is_found_by_affinity() {
    const BASE: u64 = 0x17a6_0000;
    let window = BASE..BASE + 0x10_0000;
    // Eight CPUs. Any may be the one that starts.
    for mine in 0..8 {
        let mut asked = Vec::new();
        let found = redistributor(window.clone(), 0x8000_0000 | mine << 8, |at| {
            asked.push(at);
            let n = (at - BASE) / REDISTRIBUTOR;
            n << 40 | n << 8 | ((n == 7) as u64) << 4
        });
        assert_eq!(found, Ok(BASE + mine * REDISTRIBUTOR));
        assert_eq!(asked.len() as u64, mine + 1);
    }
    // All four levels count.
    assert_eq!(redistributor(window.clone(), CPU, |_| CPU_TYPE), Ok(BASE));
    for level in 0..4 {
        let other = CPU_TYPE ^ 1 << (32 + 8 * level);
        assert!(redistributor(window.clone(), CPU, |_| other).is_err());
    }
    // Twice the size with virtual interrupts.
    let found = redistributor(window.clone(), 1, |at| match at - BASE {
        0 => 2,
        0x4_0000 => 1 << 32,
        other => panic!("{other:#x}"),
    });
    assert_eq!(found, Ok(BASE + 0x4_0000));
}

#[test]
fn the_search_stays_in_the_window() {
    let mut asked = Vec::new();
    // A window that ends inside a redistributor.
    let found = redistributor(0x1000_0000..0x1005_0000, 1, |at| {
        asked.push(at);
        0
    });
    assert_eq!(found, Err(Problem::NoRedistributor));
    assert_eq!(asked, [0x1000_0000, 0x1002_0000]);
    let mut count = 0;
    let last = redistributor(0x1000_0000..0x1100_0000, 1, |_| {
        count += 1;
        1 << 4
    });
    assert_eq!((last, count), (Err(Problem::NoRedistributor), 1));
    assert!(redistributor(5..5, 0, |_| panic!()).is_err());
}

#[test]
fn special_numbers_are_no_interrupts() {
    for id in [0, 27, 48, 1019, 1024, 8192] {
        assert_eq!(acknowledged(id), Some(id as u32));
    }
    for id in 1020..1024 {
        assert_eq!(acknowledged(id), None);
    }
    // Bits above the number are not part of it.
    assert_eq!(acknowledged(0xff00_0000 | 1023), None);
}
