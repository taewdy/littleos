//! Drives the whole kernel through register frames, as EL0 would.
//! Expected values come from the documentation in `littleos_abi`.

use super::*;
use crate::elf::tests::{R, W, X, build};
use crate::fake::{Machine, Phone, RAM, Random, frames};
use crate::hardware::{Display, Events};
use littleos_abi::InputEvent;
use std::vec::Vec;

const CODE: u64 = paging::USER_START;
/// Four writable pages, then nothing.
const DATA: u64 = CODE + 0x1000;
const DATA_END: u64 = DATA + 4 * FRAME;
const COUNT: usize = 2048;

type Test = Kernel<'static, Machine, Phone>;

struct Rig {
    k: Test,
    f: Frame,
}

use Program::*;

fn rig_with(phone: Phone) -> Rig {
    let image: &'static [u8] = build(
        CODE,
        &[
            (CODE, R | X, &[0x11; 64], 64),
            (DATA, R | W, &[0x22; 8], 4 * FRAME),
        ],
    )
    .leak();
    let mut machine = Machine::new(COUNT);
    let mut frames = frames(COUNT);
    let root = paging::create(&mut machine, &mut frames).unwrap();
    let mut k = Kernel::new(machine, phone, frames, root, [image; PROGRAMS]);
    k.boot().unwrap();
    let mut r = Rig {
        k,
        f: Frame::default(),
    };
    for p in [Data, Phone_, Location, Ui] {
        assert_eq!(r.call(Init, Syscall::Spawn, &[p as u64]), 0);
    }
    r
}

#[allow(non_upper_case_globals)]
const Phone_: Program = Program::Phone;

fn rig() -> Rig {
    rig_with(Phone::default())
}

fn err(e: Error) -> i64 {
    -(e as i64)
}

impl Rig {
    /// Run other programs' time slices until `p` is on the CPU.
    fn on(&mut self, p: Program) {
        for _ in 0..20 {
            self.k.resume(&mut self.f);
            if self.k.current() == Some(p) {
                return;
            }
            self.k.hardware.time += SLICE;
            if self.k.current().is_some() {
                let f = self.f;
                self.k.trap(&f, Trap::Interrupt);
            }
        }
        panic!("{p:?} never ran");
    }
    /// Issue a system call without waiting for its result.
    fn issue(&mut self, p: Program, call: Syscall, args: &[u64]) {
        self.on(p);
        let mut f = self.f;
        f.x[8] = call as u64;
        f.x[..args.len()].copy_from_slice(args);
        self.k.trap(&f, Trap::SystemCall);
    }
    fn result(&mut self, p: Program) -> i64 {
        self.on(p);
        self.f.x[0] as i64
    }
    fn call(&mut self, p: Program, call: Syscall, args: &[u64]) -> i64 {
        self.issue(p, call, args);
        self.result(p)
    }
    fn blocked(&mut self, p: Program) -> bool {
        // Without moving time: is it chosen in a full round?
        for _ in 0..PROGRAMS + 1 {
            self.k.resume(&mut self.f);
            if self.k.current() == Some(p) {
                return false;
            }
            if self.k.current().is_some() {
                let mut f = self.f;
                let saved = f.x;
                f.x[8] = Syscall::Yield as u64;
                self.k.trap(&f, Trap::SystemCall);
                // Yield writes x0. Put the program's view back.
                self.k.slots[self.k.last].frame.x = saved;
            }
        }
        true
    }
    fn poke(&mut self, p: Program, at: u64, bytes: &[u8]) {
        let root = self.k.slots[p as usize].root;
        for (i, b) in bytes.iter().enumerate() {
            let a = paging::user_address(&self.k.hardware, root, at + i as u64, true).unwrap();
            self.k.hardware.write(a, &[*b]);
        }
    }
    fn peek(&self, p: Program, at: u64, len: usize) -> Vec<u8> {
        let root = self.k.slots[p as usize].root;
        (0..len as u64)
            .map(|i| {
                let a = paging::user_address(&self.k.hardware, root, at + i, false).unwrap();
                let mut b = [0];
                self.k.hardware.read(a, &mut b);
                b[0]
            })
            .collect()
    }
    fn kill(&mut self, p: Program) {
        self.on(p);
        let f = self.f;
        self.k.trap(
            &f,
            Trap::Fault {
                syndrome: 0x9200_0046,
                address: 0,
            },
        );
    }
    fn reap(&mut self) -> Option<(u32, u32, i64)> {
        match self.call(Init, Syscall::ReapChild, &[DATA]) {
            0 => None,
            1 => {
                let b = self.peek(Init, DATA, 16);
                Some((
                    u32::from_le_bytes(b[0..4].try_into().unwrap()),
                    u32::from_le_bytes(b[4..8].try_into().unwrap()),
                    i64::from_le_bytes(b[8..16].try_into().unwrap()),
                ))
            }
            other => panic!("{other}"),
        }
    }
    /// Ui sends `len` bytes to Phone, which must already be receiving.
    fn rendezvous(&mut self, len: u64) -> u64 {
        self.issue(Phone_, Syscall::Receive, &[DATA, 8192, FOREVER]);
        self.issue(Ui, Syscall::Call, &[2, DATA, len, DATA, 64, FOREVER]);
        assert_eq!(self.result(Phone_), len as i64);
        assert_eq!(self.f.x[1], Ui as u64);
        self.f.x[2]
    }
}

#[test]
fn process_starts_with_clean_registers_and_zeroed_memory() {
    let mut r = rig();
    for p in Program::ALL {
        let mut r = rig();
        r.k.resume(&mut r.f);
        while r.k.current() != Some(p) {
            let f = r.f;
            r.k.hardware.time += SLICE;
            r.k.trap(&f, Trap::Interrupt);
            r.k.resume(&mut r.f);
        }
        if p != Init {
            let start = Frame {
                pc: CODE,
                sp: STACK_TOP,
                ..Frame::default()
            };
            assert_eq!(r.f, start);
        }
    }
    let data = r.peek(Data, DATA, 4 * FRAME as usize);
    assert_eq!(data[..8], [0x22; 8]);
    assert!(data[8..].iter().all(|b| *b == 0));
    let stack = r.peek(Data, STACK_TOP - STACK_SIZE, STACK_SIZE as usize);
    assert!(stack.iter().all(|b| *b == 0));
    let root = r.k.slots[1].root;
    for guard in [STACK_TOP, STACK_TOP - STACK_SIZE - 1, DATA_END] {
        assert_eq!(
            paging::user_address(&r.k.hardware, root, guard, false),
            None
        );
    }
    r.on(Data);
    assert_eq!(r.k.hardware.root, root);
}

#[test]
fn unknown_syscalls_fail_and_registers_survive() {
    let mut r = rig();
    for number in [21, 22, 255, 1 << 32, u64::MAX] {
        r.on(Ui);
        let mut f = r.f;
        f.x = core::array::from_fn(|i| 1000 + i as u64);
        f.x[8] = number;
        (f.pc, f.sp, f.tls, f.pstate) = (CODE + 8, DATA + 16, 77, 0x6000_0000);
        r.k.trap(&f, Trap::SystemCall);
        r.on(Ui);
        f.x[0] = err(Error::BadSyscall) as u64;
        assert_eq!(r.f, f);
    }
}

#[test]
fn interrupts_preserve_every_register() {
    let mut r = rig();
    r.on(Ui);
    let mut f = r.f;
    f.x = core::array::from_fn(|i| 0x100 + i as u64);
    f.tls = 5;
    r.k.hardware.time += SLICE;
    r.k.trap(&f, Trap::Interrupt);
    r.k.resume(&mut r.f);
    assert_ne!(r.k.current(), Some(Ui));
    r.on(Ui);
    assert_eq!(r.f, f);
}

#[test]
fn manifest_decides_every_call_and_notify() {
    for from in Program::ALL {
        for to in 0..7u64 {
            let mut r = rig();
            let target = Program::from_raw(to);
            let calls = target.map(|t| manifest(from).may_call.contains(&t));
            let got = r.call(from, Syscall::Call, &[to, DATA, 1, DATA, 8, 0]);
            let expected = match calls {
                None => Error::BadArgument,
                Some(false) => Error::Denied,
                Some(true) => Error::TimedOut,
            };
            assert_eq!(got, err(expected), "{from:?} calls {to}");
            let got = r.call(from, Syscall::Notify, &[to, notify::CALLS_CHANGED]);
            let expected = match target.map(|t| manifest(from).may_notify.contains(&t)) {
                None => err(Error::BadArgument),
                Some(false) => err(Error::Denied),
                Some(true) => 0,
            };
            assert_eq!(got, expected, "{from:?} notifies {to}");
        }
    }
}

#[test]
fn only_owners_reach_devices_and_absent_ones_are_unavailable() {
    use Syscall::*;
    let cases: &[(Syscall, &[u64], Program)] = &[
        (DisplayMap, &[DATA], Ui),
        (DisplayFlush, &[0, 0, 1, 1], Ui),
        (InputRead, &[DATA, 4], Ui),
        (InputRead, &[DATA, 0], Ui),
        (PortRead, &[DATA, 0], Phone_),
        (PortWrite, &[DATA, 0], Phone_),
        (BlockSize, &[], Data),
        (BlockRead, &[0, DATA, 512], Data),
        (BlockWrite, &[0, DATA, 512], Data),
        (BlockFlush, &[], Data),
        (PortRead, &[DATA, 8], Phone_),
        (PortWrite, &[DATA, 8], Phone_),
    ];
    let mut r = rig();
    for (call, args, owner) in cases {
        for p in Program::ALL {
            let e = if p == *owner {
                Error::Unavailable
            } else {
                Error::Denied
            };
            assert_eq!(r.call(p, *call, args), err(e), "{p:?} {call:?}");
        }
    }
    for p in Program::ALL {
        if p != Init {
            assert_eq!(r.call(p, Spawn, &[1]), err(Error::Denied));
            assert_eq!(r.call(p, ReapChild, &[DATA]), err(Error::Denied));
        }
    }
}

#[test]
fn every_pointer_argument_is_checked() {
    let mut phone = Phone {
        display: Some(Display {
            address: RAM + 1024 * FRAME,
            width: 16,
            height: 16,
            stride: 64,
        }),
        disk: Some(std::vec![0; 8192]),
        input: Some(Default::default()),
        received: Some(Default::default()),
        ..Phone::default()
    };
    phone
        .input
        .as_mut()
        .unwrap()
        .push_back(InputEvent::default());
    phone.received.as_mut().unwrap().extend([1; 600]);
    let mut r = rig_with(phone);
    use Syscall::*;
    // Null, kernel RAM, device registers, just unmapped, straddling the end,
    // guard page, end of the address space, wrapping.
    let bad = |len: u64| {
        [
            0,
            RAM,
            0x0900_0000,
            DATA_END,
            DATA_END - len + 1,
            STACK_TOP,
            STACK_TOP - STACK_SIZE - 1,
            paging::USER_END,
            u64::MAX,
            u64::MAX - len + 1,
            1 << 63 | DATA,
        ]
    };
    for at in bad(8) {
        let p = err(Error::BadPointer);
        assert_eq!(r.call(Ui, Log, &[at, 8]), p, "{at:#x}");
        assert_eq!(r.call(Ui, Call, &[1, at, 8, DATA, 8, 0]), p, "{at:#x}");
        assert_eq!(r.call(Ui, Call, &[1, DATA, 8, at, 8, 0]), p, "{at:#x}");
        assert_eq!(r.call(Ui, Receive, &[at, 8, 0]), p, "{at:#x}");
        assert_eq!(r.call(Ui, InputRead, &[at, 1]), p, "{at:#x}");
        assert_eq!(r.call(Phone_, PortRead, &[at, 8]), p, "{at:#x}");
        assert_eq!(r.call(Phone_, PortWrite, &[at, 8]), p, "{at:#x}");
    }
    for at in bad(512) {
        let p = err(Error::BadPointer);
        assert_eq!(r.call(Data, BlockRead, &[0, at, 512]), p, "{at:#x}");
        assert_eq!(r.call(Data, BlockWrite, &[0, at, 512]), p, "{at:#x}");
    }
    for at in bad(24) {
        assert_eq!(r.call(Ui, DisplayMap, &[at]), err(Error::BadPointer));
    }
    // Code is readable but not writable.
    assert_eq!(r.call(Ui, Receive, &[CODE, 8, 0]), err(Error::BadPointer));
    assert_eq!(r.call(Phone_, PortWrite, &[CODE, 8]), 8);
    assert_eq!(
        r.call(Ui, InputRead, &[DATA, u64::MAX]),
        err(Error::BadPointer)
    );
    assert_eq!(
        r.call(Ui, InputRead, &[DATA, 1 << 61]),
        err(Error::BadPointer)
    );
    // A bad exit-record pointer must not lose the record.
    r.kill(Ui);
    for at in bad(16) {
        assert_eq!(r.call(Init, ReapChild, &[at]), err(Error::BadPointer));
    }
    assert_eq!(r.reap(), Some((4, 1, 0x9200_0046)));
}

#[test]
fn call_and_reply_carry_bytes_across_page_boundaries() {
    let mut r = rig();
    let mut rng = Random(5);
    for len in [0, 1, 7, 4095, 4096, 4097, 8191, 8192] {
        let message: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
        let (from, to) = (DATA + rng.below(4096), DATA + rng.below(4096));
        r.poke(Ui, from, &message);
        r.issue(Ui, Syscall::Call, &[1, from, len, from, 8192, FOREVER]);
        assert_eq!(
            r.call(Data, Syscall::Receive, &[to, 8192, FOREVER]),
            len as i64
        );
        let (sender, token) = (r.f.x[1], r.f.x[2]);
        assert_eq!(sender, Ui as u64);
        assert_eq!(r.peek(Data, to, len as usize), message);
        let reply: Vec<u8> = message.iter().map(|b| !b).collect();
        r.poke(Data, to, &reply);
        assert!(r.blocked(Ui));
        assert_eq!(r.call(Data, Syscall::Reply, &[token, to, len]), 0);
        assert_eq!(r.result(Ui), len as i64);
        assert_eq!(r.peek(Ui, from, len as usize), reply);
    }
}

#[test]
fn message_size_limits() {
    let mut r = rig();
    let big = MAX_MESSAGE as u64 + 1;
    let too = err(Error::TooLarge);
    assert_eq!(r.call(Ui, Syscall::Call, &[1, DATA, big, DATA, 8, 0]), too);
    assert_eq!(r.call(Ui, Syscall::Log, &[DATA, big]), too);
    // Larger than the receiver's buffer: the caller fails, the receiver waits on.
    r.issue(Data, Syscall::Receive, &[DATA, 4, FOREVER]);
    assert_eq!(
        r.call(Ui, Syscall::Call, &[1, DATA, 5, DATA, 8, FOREVER]),
        too
    );
    assert!(r.blocked(Data));
    r.issue(Ui, Syscall::Call, &[1, DATA, 4, DATA, 8, FOREVER]);
    assert_eq!(r.result(Data), 4);
    let token = r.f.x[2];
    // An impossible reply does not use up the token.
    assert_eq!(r.call(Data, Syscall::Reply, &[token, DATA, big]), too);
    assert_eq!(
        r.call(Data, Syscall::Reply, &[token, 0, 1]),
        err(Error::BadPointer)
    );
    assert!(r.blocked(Ui));
    // A reply larger than the caller's buffer ends the call for both.
    assert_eq!(r.call(Data, Syscall::Reply, &[token, DATA, 9]), too);
    assert_eq!(r.result(Ui), too);
    assert_eq!(
        r.call(Data, Syscall::Reply, &[token, DATA, 1]),
        err(Error::BadArgument)
    );
    // Same check when the oversized caller was queued first.
    r.issue(Ui, Syscall::Call, &[1, DATA, 5, DATA, 8, FOREVER]);
    r.issue(Location, Syscall::Call, &[1, DATA, 3, DATA, 8, FOREVER]);
    assert_eq!(r.call(Data, Syscall::Receive, &[DATA, 4, FOREVER]), 3);
    assert_eq!(r.f.x[1], Location as u64);
    assert_eq!(r.result(Ui), too);
}

#[test]
fn callers_are_served_in_order() {
    let mut r = rig();
    for order in [
        [Phone_, Location, Ui],
        [Ui, Phone_, Location],
        [Location, Ui, Phone_],
    ] {
        for p in order {
            r.issue(p, Syscall::Call, &[1, DATA, 1, DATA, 8, FOREVER]);
        }
        for p in order {
            r.call(Data, Syscall::Receive, &[DATA, 8, FOREVER]);
            assert_eq!(r.f.x[1], p as u64);
            let token = r.f.x[2];
            assert_eq!(r.call(Data, Syscall::Reply, &[token, DATA, 0]), 0);
            assert_eq!(r.result(p), 0);
        }
    }
}

#[test]
fn tokens_work_once_for_their_holder_only() {
    let mut r = rig();
    let token = r.rendezvous(1);
    let bad = err(Error::BadArgument);
    for wrong in [0, token.wrapping_add(1), token.wrapping_sub(1), u64::MAX] {
        assert_eq!(r.call(Phone_, Syscall::Reply, &[wrong, DATA, 0]), bad);
    }
    // Another process cannot answer with a stolen token.
    assert_eq!(r.call(Data, Syscall::Reply, &[token, DATA, 0]), bad);
    assert_eq!(r.call(Phone_, Syscall::Reply, &[token, DATA, 0]), 0);
    assert_eq!(r.call(Phone_, Syscall::Reply, &[token, DATA, 0]), bad);
    let second = r.rendezvous(1);
    assert_ne!(second, token);
    // A restarted receiver cannot use its predecessor's token.
    r.kill(Phone_);
    assert_eq!(r.result(Ui), err(Error::PeerGone));
    assert_eq!(r.reap().unwrap().0, 2);
    assert_eq!(r.call(Init, Syscall::Spawn, &[2]), 0);
    r.issue(Ui, Syscall::Call, &[2, DATA, 1, DATA, 8, FOREVER]);
    assert_eq!(r.call(Phone_, Syscall::Reply, &[second, DATA, 0]), bad);
    assert!(r.blocked(Ui));
}

#[test]
fn receiver_death_releases_queued_and_waiting_callers() {
    let mut r = rig();
    let _token = r.rendezvous(1);
    r.issue(Location, Syscall::Call, &[2, DATA, 1, DATA, 8, FOREVER]);
    r.kill(Phone_);
    for p in [Ui, Location] {
        let gone = err(Error::PeerGone);
        assert_eq!(r.result(p), gone);
        // And at once while it stays dead.
        assert_eq!(
            r.call(p, Syscall::Call, &[2, DATA, 1, DATA, 8, FOREVER]),
            gone
        );
    }
    assert_eq!(
        r.call(Data, Syscall::Notify, &[2, notify::CONTACTS_CHANGED]),
        err(Error::PeerGone)
    );
}

#[test]
fn dead_caller_leaves_nothing_behind() {
    let mut r = rig();
    r.issue(
        Location,
        Syscall::Call,
        &[2, DATA, 1, DATA, 8, 1_000_000_000],
    );
    // Queued, then timed out: the receiver must not see it.
    r.k.hardware.time += 1_000_000_000;
    assert_eq!(r.result(Location), err(Error::TimedOut));
    assert_eq!(
        r.call(Phone_, Syscall::Receive, &[DATA, 8, 0]),
        err(Error::TimedOut)
    );
}

#[test]
fn timeouts_fire_at_the_deadline_and_not_before() {
    let mut r = rig();
    for p in [Data, Phone_, Location, Init] {
        r.issue(p, Syscall::Receive, &[DATA, 8, FOREVER]);
    }
    r.on(Ui);
    let start = r.k.hardware.time;
    r.issue(Ui, Syscall::Receive, &[DATA, 8, 50_000_000]);
    let deadline = start + 50_000_000;
    // Nothing runs until then: the CPU may sleep.
    assert_eq!(
        r.k.resume(&mut r.f),
        Next::Idle {
            until: Some(deadline)
        }
    );
    r.k.hardware.time = deadline - 1;
    assert!(matches!(r.k.resume(&mut r.f), Next::Idle { .. }));
    r.k.hardware.time = deadline;
    assert!(matches!(r.k.resume(&mut r.f), Next::Run { .. }));
    assert_eq!(r.f.x[0] as i64, err(Error::TimedOut));
    // A call past its deadline makes its token useless.
    r.issue(Ui, Syscall::Call, &[2, DATA, 1, DATA, 8, 1000]);
    r.k.resume(&mut r.f);
    let token = r.f.x[2];
    assert_eq!(r.k.current(), Some(Phone_));
    r.k.hardware.time += 1000;
    assert_eq!(r.result(Ui), err(Error::TimedOut));
    assert_eq!(
        r.call(Phone_, Syscall::Reply, &[token, DATA, 1]),
        err(Error::BadArgument)
    );
    // Near-infinite timeouts must not wrap round to the past.
    r.issue(Ui, Syscall::Receive, &[DATA, 8, FOREVER - 1]);
    assert!(r.blocked(Ui));
}

#[test]
fn notifications_coalesce_and_come_first() {
    let mut r = rig();
    for bit in 0..64 {
        let want = if bit < 16 { err(Error::Denied) } else { 0 };
        assert_eq!(
            r.call(Data, Syscall::Notify, &[4, 1 << bit]),
            want,
            "bit {bit}"
        );
    }
    assert_eq!(r.call(Ui, Syscall::Receive, &[DATA, 8, 0]), 0);
    assert_eq!((r.f.x[1], r.f.x[2]), (KERNEL_SENDER, !0xffff));
    assert_eq!(
        r.call(Ui, Syscall::Receive, &[DATA, 8, 0]),
        err(Error::TimedOut)
    );
    // Location hears from Data and is called by Ui: the notification wins.
    r.issue(Ui, Syscall::Call, &[3, DATA, 2, DATA, 8, FOREVER]);
    assert_eq!(r.call(Data, Syscall::Notify, &[3, 1 << 20]), 0);
    assert_eq!(r.call(Data, Syscall::Notify, &[3, 1 << 21]), 0);
    assert_eq!(r.call(Location, Syscall::Receive, &[0, 0, FOREVER]), 0);
    assert_eq!((r.f.x[1], r.f.x[2]), (KERNEL_SENDER, 3 << 20));
    assert_eq!(r.call(Location, Syscall::Receive, &[DATA, 8, FOREVER]), 2);
    assert_eq!(r.f.x[1], Ui as u64);
    // Wakes a blocked receiver.
    r.issue(Phone_, Syscall::Receive, &[DATA, 8, FOREVER]);
    assert!(r.blocked(Phone_));
    assert_eq!(r.call(Data, Syscall::Notify, &[2, 1 << 16]), 0);
    assert_eq!(r.result(Phone_), 0);
    assert_eq!(r.f.x[2], 1 << 16);
}

#[test]
fn exits_are_reported_once_each() {
    let mut r = rig();
    assert_eq!(r.reap(), None);
    r.issue(Init, Syscall::Receive, &[DATA, 8, FOREVER]);
    r.issue(Location, Syscall::Exit, &[-7i64 as u64]);
    assert_eq!(r.result(Init), 0);
    assert_eq!((r.f.x[1], r.f.x[2]), (KERNEL_SENDER, notify::CHILD_EXITED));
    // Unreaped children keep their slot, so no record is lost.
    assert_eq!(r.call(Init, Syscall::Spawn, &[3]), err(Error::Busy));
    r.kill(Ui);
    let mut got = [r.reap().unwrap(), r.reap().unwrap()];
    got.sort();
    assert_eq!(got, [(3, 0, -7), (4, 1, 0x9200_0046)]);
    assert_eq!(r.reap(), None);
    assert_eq!(r.call(Init, Syscall::Spawn, &[3]), 0);
    assert_eq!(r.call(Init, Syscall::Spawn, &[3]), err(Error::Busy));
    assert_eq!(r.call(Init, Syscall::Spawn, &[0]), err(Error::Busy));
    assert_eq!(r.call(Init, Syscall::Spawn, &[5]), err(Error::BadArgument));
}

#[test]
fn restarts_return_every_frame() {
    let phone = Phone {
        display: Some(Display {
            address: RAM + 1500 * FRAME,
            width: 480,
            height: 800,
            stride: 1920,
        }),
        ..Phone::default()
    };
    let mut r = rig_with(phone);
    // The framebuffer lies outside what the allocator may hand out.
    r.k.frames.reserve(RAM + 1500 * FRAME, RAM + 1875 * FRAME);
    let before = r.k.free_frames();
    for i in 0..200 {
        for p in [Data, Phone_, Location, Ui] {
            if p == Ui {
                assert_eq!(r.call(Ui, Syscall::DisplayMap, &[DATA]), 0);
            }
            r.kill(p);
            assert!(r.reap().is_some());
            assert_eq!(r.call(Init, Syscall::Spawn, &[p as u64]), 0);
        }
        assert_eq!(r.k.free_frames(), before, "round {i}");
        // Init has to come back now and then.
        r.call(Init, Syscall::Receive, &[DATA, 8, 1]);
    }
}

#[test]
fn spawn_without_memory_fails_cleanly() {
    let mut r = rig();
    r.kill(Ui);
    r.reap();
    let mut held = Vec::new();
    while let Some(f) = r.k.frames.alloc() {
        held.push(f);
    }
    for free in 0..80 {
        let n = r.call(Init, Syscall::Spawn, &[4]);
        if n == 0 {
            assert!(free >= 70);
            return;
        }
        assert_eq!(n, err(Error::NoMemory));
        assert_eq!(r.k.free_frames(), free);
        r.k.frames.free(held.pop().unwrap());
    }
    panic!("never fitted");
}

#[test]
fn init_comes_back_after_a_pause() {
    let mut r = rig();
    r.kill(Ui);
    r.kill(Init);
    r.k.resume(&mut r.f);
    let died = r.k.hardware.time;
    r.k.hardware.time = died + INIT_RESTART - 1;
    r.k.resume(&mut r.f);
    assert!(r.k.slots[0].state == State::Free);
    r.k.hardware.time = died + INIT_RESTART;
    // It learns about the child that ended before, and the rest still run.
    assert_eq!(r.call(Init, Syscall::Receive, &[DATA, 8, 0]), 0);
    assert_eq!(r.f.x[2], notify::CHILD_EXITED);
    assert_eq!(r.reap().unwrap().0, 4);
    assert_eq!(r.call(Init, Syscall::Spawn, &[1]), err(Error::Busy));
}

#[test]
fn round_robin_shares_the_cpu_and_stops_ticking_when_alone() {
    let mut r = rig();
    let mut turns = [0; PROGRAMS];
    r.k.resume(&mut r.f);
    for _ in 0..500 {
        let p = r.k.current().unwrap();
        turns[p as usize] += 1;
        // Mid-slice interrupts do not end a turn.
        let f = r.f;
        r.k.hardware.time += SLICE / 2;
        r.k.trap(&f, Trap::Interrupt);
        let next = r.k.resume(&mut r.f);
        assert_eq!(r.k.current(), Some(p));
        let end = r.k.hardware.time + SLICE / 2;
        assert_eq!(next, Next::Run { until: Some(end) });
        r.k.hardware.time = end;
        let f = r.f;
        r.k.trap(&f, Trap::Interrupt);
        r.k.resume(&mut r.f);
        assert_ne!(r.k.current(), Some(p));
    }
    assert_eq!(turns, [100; PROGRAMS]);
    for p in [Data, Phone_, Location, Init] {
        r.issue(p, Syscall::Receive, &[DATA, 8, FOREVER]);
    }
    // No slices for one program, only a look now and then whether it is stuck.
    let lap = r.k.hardware.time + LAP;
    assert_eq!(r.k.resume(&mut r.f), Next::Run { until: Some(lap) });
    assert_eq!(r.k.current(), Some(Ui));
}

// Programs that stop answering

fn turn(p: Program) -> u64 {
    manifest(p).turn_limit
}
fn hold(p: Program) -> u64 {
    manifest(p).hold_limit
}

impl Rig {
    /// Everyone but these sleeps in `Receive`.
    fn asleep_except(&mut self, awake: &[Program]) {
        for p in Program::ALL {
            if !awake.contains(&p) {
                self.issue(p, Syscall::Receive, &[DATA, 64, FOREVER]);
            }
        }
    }
    /// Lets this much time pass, with the alarms the kernel asked for.
    fn pass(&mut self, time: u64) {
        let end = self.k.hardware.time + time;
        loop {
            let next = self.k.resume(&mut self.f);
            let (Next::Run { until } | Next::Idle { until }) = next;
            let now = self.k.hardware.time;
            let at = until.unwrap_or(end).clamp(now, end);
            self.k.hardware.time = at;
            if matches!(next, Next::Run { .. }) {
                let f = self.f;
                self.k.trap(&f, Trap::Interrupt);
            }
            if at == end {
                self.k.resume(&mut self.f);
                return;
            }
        }
    }
    fn alive(&self, p: Program) -> bool {
        self.k.slots[p as usize].state != State::Free
    }
}

#[test]
fn a_loop_is_ended_at_its_limit_and_reported() {
    for p in [Data, Phone_, Location, Ui] {
        let mut r = rig();
        r.asleep_except(&[p]);
        assert_eq!(
            r.call(p, Syscall::Receive, &[DATA, 8, 1]),
            err(Error::TimedOut)
        );
        r.pass(turn(p) - 1_000_000);
        assert!(r.alive(p), "{p:?}");
        let before = r.k.free_frames();
        r.pass(1_000_000);
        assert!(!r.alive(p), "{p:?}");
        assert!(r.k.free_frames() > before);
        // Init sleeps in `Receive` and is told.
        assert_eq!(r.result(Init), 0);
        assert_eq!(r.f.x[2], notify::CHILD_EXITED);
        assert_eq!(r.reap(), Some((p as u32, ended::STUCK, ended::TURN)));
        assert_eq!(r.call(Init, Syscall::Spawn, &[p as u64]), 0);
        r.issue(Init, Syscall::Receive, &[DATA, 8, FOREVER]);
        // The next one has a clean record.
        r.pass(turn(p) - 1_000_000);
        assert!(r.alive(p), "{p:?}");
    }
}

#[test]
fn an_init_that_loops_is_replaced() {
    let mut r = rig();
    r.asleep_except(&[Init]);
    r.pass(turn(Init));
    assert!(!r.alive(Init));
    r.pass(INIT_RESTART);
    assert!(r.alive(Init));
}

#[test]
fn looking_without_waiting_is_not_coming_back() {
    let mut r = rig();
    r.asleep_except(&[Phone_]);
    // It has already had turns while the others went to sleep.
    r.call(Phone_, Syscall::Receive, &[DATA, 8, 1]);
    let polls = turn(Phone_) / SLICE;
    for i in 0..polls {
        assert!(r.alive(Phone_), "{i}");
        let poll = r.call(Phone_, Syscall::Receive, &[DATA, 8, 0]);
        assert_eq!(poll, err(Error::TimedOut));
        r.pass(SLICE);
    }
    assert!(!r.alive(Phone_));
    // One that is handed something each time goes on for ever.
    let mut r = rig();
    r.asleep_except(&[Phone_, Data]);
    for _ in 0..3 * polls {
        r.call(Data, Syscall::Notify, &[2, 1 << 16]);
        assert_eq!(r.call(Phone_, Syscall::Receive, &[DATA, 8, 0]), 0);
        r.call(Data, Syscall::Receive, &[DATA, 8, 1]);
        r.pass(SLICE);
    }
    assert!(r.alive(Phone_) && r.alive(Data));
}

#[test]
fn other_programs_and_devices_do_not_use_up_a_turn() {
    let mut r = rig_with(Phone {
        disk: Some(std::vec![0; 512]),
        ..Phone::default()
    });
    r.asleep_except(&[Data, Location, Phone_]);
    // Location waits for Phone, and Data for the disk, longer than their limits.
    // Phone comes back in time, but does not answer yet.
    r.issue(Location, Syscall::Call, &[2, DATA, 1, DATA, 8, FOREVER]);
    let slow = hold(Phone_).min(OPERATION_TIMEOUT) - 100_000_000;
    let mut waited = 0;
    while waited < 3 * turn(Location).max(hold(Location)) {
        r.issue(Phone_, Syscall::Receive, &[DATA, 8, FOREVER]);
        assert_eq!(r.result(Phone_), 1);
        let token = r.f.x[2];
        r.issue(Phone_, Syscall::Receive, &[DATA, 8, slow]);
        r.issue(Data, Syscall::BlockFlush, &[]);
        r.pass(slow);
        r.k.devices.complete(Device::Block, Ok(()));
        assert_eq!(r.result(Data), 0);
        assert_eq!(r.result(Phone_), err(Error::TimedOut));
        assert_eq!(r.call(Phone_, Syscall::Reply, &[token, DATA, 1]), 0);
        assert_eq!(r.result(Location), 1);
        r.issue(Location, Syscall::Call, &[2, DATA, 1, DATA, 8, FOREVER]);
        waited += slow;
    }
    for p in Program::ALL {
        assert!(r.alive(p), "{p:?}");
    }
}

#[test]
fn a_slow_disk_is_not_blamed_on_the_program_that_holds_a_call() {
    let mut r = rig_with(Phone {
        disk: Some(std::vec![0; 512]),
        ..Phone::default()
    });
    r.asleep_except(&[Data, Ui]);
    r.issue(Data, Syscall::Receive, &[DATA, 8, FOREVER]);
    r.issue(Ui, Syscall::Call, &[1, DATA, 1, DATA, 8, FOREVER]);
    assert_eq!(r.result(Data), 1);
    let token = r.f.x[2];
    for _ in 0..3 {
        r.issue(Data, Syscall::BlockFlush, &[]);
        r.pass(OPERATION_TIMEOUT - SLICE);
        assert!(r.alive(Data));
        r.k.devices.complete(Device::Block, Ok(()));
        assert_eq!(r.result(Data), 0);
    }
    assert_eq!(r.call(Data, Syscall::Reply, &[token, DATA, 1]), 0);
    assert_eq!(r.result(Ui), 1);
}

#[test]
fn a_call_that_is_never_answered_ends_its_holder_only() {
    let mut r = rig();
    // Ui waits for Location, which waits for Phone, which sleeps.
    r.asleep_except(&[Ui, Location, Phone_]);
    r.issue(Location, Syscall::Receive, &[DATA, 8, FOREVER]);
    r.issue(Phone_, Syscall::Receive, &[DATA, 8, FOREVER]);
    r.issue(Ui, Syscall::Call, &[3, DATA, 1, DATA, 8, FOREVER]);
    assert_eq!(r.result(Location), 1);
    r.issue(Location, Syscall::Call, &[2, DATA, 1, DATA, 8, FOREVER]);
    assert_eq!(r.result(Phone_), 1);
    r.issue(Phone_, Syscall::Receive, &[DATA, 8, FOREVER]);
    let start = r.k.hardware.time;
    // The CPU sleeps through to the limit: no polling.
    let latest = start + hold(Phone_);
    let Next::Idle { until: Some(until) } = r.k.resume(&mut r.f) else {
        panic!("not asleep");
    };
    assert!(until <= latest && until + SLICE > latest);
    r.pass(hold(Phone_) - SLICE);
    assert!(r.alive(Phone_));
    r.pass(SLICE);
    assert!(!r.alive(Phone_));
    assert_eq!(r.result(Location), err(Error::PeerGone));
    assert_eq!(r.result(Init), 0);
    assert_eq!(r.reap(), Some((2, ended::STUCK, ended::HOLD)));
    assert!(r.alive(Location) && r.alive(Ui));
}

#[test]
fn a_caller_that_gives_up_does_not_excuse_the_holder() {
    let mut r = rig();
    r.asleep_except(&[Ui, Phone_]);
    r.issue(Phone_, Syscall::Receive, &[DATA, 8, FOREVER]);
    r.issue(Ui, Syscall::Call, &[2, DATA, 1, DATA, 8, 1000]);
    assert_eq!(r.result(Phone_), 1);
    r.issue(Phone_, Syscall::Receive, &[DATA, 8, FOREVER]);
    r.pass(1000);
    assert_eq!(r.result(Ui), err(Error::TimedOut));
    r.issue(Ui, Syscall::Receive, &[DATA, 8, FOREVER]);
    r.pass(hold(Phone_));
    assert!(!r.alive(Phone_));
    // Answering late is still answering.
    let mut r = rig();
    r.asleep_except(&[Ui, Phone_]);
    r.issue(Phone_, Syscall::Receive, &[DATA, 8, FOREVER]);
    r.issue(Ui, Syscall::Call, &[2, DATA, 1, DATA, 8, 1000]);
    assert_eq!(r.result(Phone_), 1);
    let token = r.f.x[2];
    r.pass(1000);
    assert_eq!(
        r.call(Phone_, Syscall::Reply, &[token, DATA, 1]),
        err(Error::BadArgument)
    );
    r.issue(Phone_, Syscall::Receive, &[DATA, 8, FOREVER]);
    r.issue(Ui, Syscall::Receive, &[DATA, 8, FOREVER]);
    r.pass(2 * hold(Phone_));
    assert!(r.alive(Phone_));
}

#[test]
fn queued_callers_learn_that_a_stuck_program_is_gone() {
    let mut r = rig();
    r.asleep_except(&[Ui, Location, Phone_]);
    r.issue(Phone_, Syscall::Receive, &[DATA, 8, FOREVER]);
    r.issue(Location, Syscall::Call, &[2, DATA, 1, DATA, 8, FOREVER]);
    r.issue(Ui, Syscall::Call, &[2, DATA, 1, DATA, 8, FOREVER]);
    assert_eq!(r.result(Phone_), 1);
    r.k.hang(Phone_);
    r.pass(turn(Phone_) + SLICE);
    assert!(!r.alive(Phone_));
    assert_eq!(r.result(Location), err(Error::PeerGone));
    assert_eq!(r.result(Ui), err(Error::PeerGone));
}

#[test]
fn a_program_that_hangs_during_a_disk_request_leaves_the_disk_usable() {
    let mut r = rig_with(Phone {
        disk: Some(std::vec![0; 512]),
        ..Phone::default()
    });
    r.asleep_except(&[Data]);
    r.issue(Data, Syscall::BlockFlush, &[]);
    r.k.hang(Data);
    // Never ended while the disk may still use its memory.
    r.pass(OPERATION_TIMEOUT - SLICE);
    assert!(r.alive(Data));
    r.k.devices.complete(Device::Block, Ok(()));
    r.on(Data);
    assert_eq!(r.f.pc, LOOP_ADDRESS);
    r.pass(turn(Data));
    assert!(!r.alive(Data));
    assert_eq!(r.k.devices.abandoned, []);
    assert_eq!(r.result(Init), 0);
    assert_eq!(r.reap(), Some((1, ended::STUCK, ended::TURN)));
    assert_eq!(r.call(Init, Syscall::Spawn, &[1]), 0);
    r.issue(Data, Syscall::BlockFlush, &[]);
    r.k.devices.complete(Device::Block, Ok(()));
    assert_eq!(r.result(Data), 0);
}

#[test]
fn a_held_up_machine_is_not_blamed_on_the_program() {
    let mut r = rig();
    r.asleep_except(&[Ui]);
    r.on(Ui);
    // The host stops the whole machine for a minute, twice.
    for _ in 0..2 {
        r.k.hardware.time += 60_000_000_000;
        let f = r.f;
        r.k.trap(&f, Trap::Interrupt);
        r.k.resume(&mut r.f);
        assert!(r.alive(Ui));
    }
    assert_eq!(r.k.slots[4].watch.turn(), 2 * LAP);
}

#[test]
fn sharing_the_cpu_with_a_loop_costs_no_turn() {
    let mut r = rig();
    r.asleep_except(&[Data, Ui]);
    // Both loop. Each is charged only for its own half.
    r.pass(turn(Ui) + turn(Ui) / 2);
    assert!(r.alive(Ui) && r.alive(Data));
}

#[test]
fn clocks_and_log() {
    let mut r = rig();
    r.on(Ui);
    let now = r.k.hardware.time;
    assert_eq!(r.call(Ui, Syscall::Monotonic, &[]) as u64, now);
    assert_eq!(r.call(Ui, Syscall::WallClock, &[]), 1_800_000_000);
    r.poke(Ui, DATA, b"hi");
    assert_eq!(r.call(Ui, Syscall::Log, &[DATA, 2]), 0);
    assert_eq!(r.k.hardware.log, b"hi");
}

const FIRST: u64 = 1_577_836_800;
const LAST: u64 = 4_102_444_799;
const SECOND: u64 = 1_000_000_000;

impl Rig {
    /// What the next `Receive` finds pending.
    fn pending(&mut self, p: Program) -> Option<u64> {
        let got = self.call(p, Syscall::Receive, &[DATA, 8, 0]);
        if got == err(Error::TimedOut) {
            return None;
        }
        assert_eq!((got, self.f.x[1]), (0, KERNEL_SENDER));
        Some(self.f.x[2])
    }
    /// For a board with a clock of its own, and one without.
    fn with_clock(own: Option<u64>) -> Rig {
        let mut r = rig();
        r.k.hardware.wall = own;
        r
    }
}

#[test]
fn only_phone_sets_the_clock_and_only_to_a_possible_time() {
    for own in [None, Some(1_800_000_000)] {
        let mut r = Rig::with_clock(own);
        let before = own.map_or(err(Error::Unavailable), |time| time as i64);
        for p in Program::ALL {
            // Nobody else learns whether the time would have been good.
            for time in [0, FIRST - 1, FIRST, 1_900_000_000, LAST, LAST + 1, u64::MAX] {
                let want = if p != Phone_ {
                    Error::Denied
                } else if (FIRST..=LAST).contains(&time) {
                    continue;
                } else {
                    Error::BadArgument
                };
                let got = r.call(p, Syscall::SetWallClock, &[time]);
                assert_eq!(got, err(want), "{p:?} {time}");
            }
        }
        for p in Program::ALL {
            assert_eq!(r.call(p, Syscall::WallClock, &[]), before);
            assert_eq!(r.pending(p), None, "{p:?}");
        }
        for time in [FIRST, LAST, 1_900_000_000, FIRST] {
            assert_eq!(r.call(Phone_, Syscall::SetWallClock, &[time]), 0);
            assert_eq!(r.call(Phone_, Syscall::WallClock, &[]), time as i64);
        }
    }
}

#[test]
fn whoever_shows_or_uses_the_time_hears_that_it_was_set() {
    let mut r = rig();
    // One sleeps, one is ready, and one waits for an answer of the caller's.
    r.issue(Location, Syscall::Receive, &[DATA, 8, FOREVER]);
    let token = r.rendezvous(1);
    assert!(r.blocked(Location));
    assert_eq!(r.call(Phone_, Syscall::SetWallClock, &[1_900_000_000]), 0);
    assert_eq!(r.result(Location), 0);
    assert_eq!((r.f.x[1], r.f.x[2]), (KERNEL_SENDER, notify::CLOCK_CHANGED));
    assert!(r.blocked(Ui));
    assert_eq!(r.call(Phone_, Syscall::Reply, &[token, DATA, 0]), 0);
    for (p, hears) in [(Init, false), (Data, false), (Phone_, true), (Ui, true)] {
        let want = hears.then_some(notify::CLOCK_CHANGED);
        assert_eq!(r.pending(p), want, "{p:?}");
        assert_eq!(r.pending(p), None, "{p:?}");
    }
    // Also if the time is the same, and without somebody who should hear it.
    r.kill(Ui);
    assert_eq!(r.reap().unwrap().0, Ui as u32);
    let same = r.call(Phone_, Syscall::WallClock, &[]) as u64;
    assert_eq!(r.call(Phone_, Syscall::SetWallClock, &[same]), 0);
    assert_eq!(r.pending(Location), Some(notify::CLOCK_CHANGED));
    assert_eq!(r.call(Init, Syscall::Spawn, &[Ui as u64]), 0);
    assert_eq!(r.pending(Ui), None);
}

#[test]
fn a_clock_that_was_set_keeps_running_whoever_restarts() {
    for own in [None, Some(1_800_000_000)] {
        let mut r = Rig::with_clock(own);
        r.on(Phone_);
        // Not at the start of a second.
        r.k.hardware.time = 3 * SECOND + 400_000_000;
        assert_eq!(r.call(Phone_, Syscall::SetWallClock, &[LAST]), 0);
        r.k.hardware.time += SECOND - 1;
        assert_eq!(r.k.wall_clock(), Some(LAST));
        r.k.hardware.time += 1;
        // What nobody can set can still come to pass.
        assert_eq!(r.k.wall_clock(), Some(LAST + 1));
        assert_eq!(r.call(Phone_, Syscall::SetWallClock, &[1_900_000_000]), 0);
        let set = r.k.hardware.time;
        for p in [Phone_, Ui, Location, Data] {
            r.kill(p);
            assert_eq!(r.reap().unwrap().0, p as u32);
            assert_eq!(r.call(Init, Syscall::Spawn, &[p as u64]), 0);
        }
        r.kill(Init);
        r.k.hardware.time += 3600 * SECOND;
        r.on(Phone_);
        let passed = (r.k.hardware.time - set) / SECOND;
        assert!(passed >= 3600);
        let want = 1_900_000_000 + passed;
        assert_eq!(r.call(Phone_, Syscall::WallClock, &[]) as u64, want);
    }
}

/// The same work with and without somebody moving the clock: every alarm the kernel
/// asks for, every end and every result must be the same at the same moment.
#[test]
fn no_timeout_or_limit_uses_the_wall_clock() {
    let history = |own: Option<u64>, times: &[u64]| {
        let mut r = rig_with(Phone {
            disk: Some(std::vec![0; 4096]),
            ..Phone::default()
        });
        r.k.hardware.wall = own;
        let mut times = times.iter().cycle();
        let mut seen = Vec::new();
        let mut step = |r: &mut Rig| {
            // Between any two looks, without a system call, which takes its turn.
            if let Some(time) = times.next() {
                r.k.set_wall_clock(*time).unwrap();
                for slot in &mut r.k.slots {
                    slot.pending = 0;
                }
            }
            let next = r.k.resume(&mut r.f);
            seen.push((r.k.hardware.time, next, r.k.current(), r.f));
            next
        };
        // Ready or waiting for a device, a notification cannot wake them.
        r.issue(Data, Syscall::BlockRead, &[0, DATA, 512]);
        r.issue(Ui, Syscall::Call, &[1, DATA, 1, DATA, 8, 7 * SECOND]);
        r.issue(Location, Syscall::Call, &[2, DATA, 1, DATA, 8, 90 * SECOND]);
        r.issue(Init, Syscall::Receive, &[DATA, 8, 2 * SECOND]);
        // Phone loops until its limit. The others run into their time limits, and
        // init ends, to come back after its pause.
        for _ in 0..3000 {
            let (Next::Run { until } | Next::Idle { until }) = step(&mut r);
            let Some(until) = until else { break };
            r.k.hardware.time = until.max(r.k.hardware.time);
            let f = r.f;
            match r.k.current() {
                Some(Init) if f.x[0] as i64 == err(Error::TimedOut) => {
                    let mut f = f;
                    f.x[8] = Syscall::Exit as u64;
                    r.k.trap(&f, Trap::SystemCall);
                }
                Some(_) => r.k.trap(&f, Trap::Interrupt),
                None => {}
            }
        }
        (seen, r.k.hardware.log, r.k.devices.abandoned)
    };
    let plain = history(Some(1_800_000_000), &[]);
    let log = std::string::String::from_utf8(plain.1.clone()).unwrap();
    assert!(log.contains("program=2 cause=Turn"), "{log}");
    assert_eq!(plain.2, [Device::Block]);
    assert!(plain.0.len() > 100, "{}", plain.0.len());
    for times in [&[FIRST][..], &[LAST], &[LAST, FIRST, 1_900_000_000]] {
        assert!(history(None, times) == plain, "{times:?}");
        assert!(history(Some(5), times) == plain, "{times:?}");
    }
    assert!(history(None, &[]) == plain);
}

/// Remove this together with the check in `Syscall::BlockWrite` when clock.md is
/// built, not before.
#[test]
fn a_board_that_does_not_know_the_time_stores_nothing() {
    let mut r = rig_with(Phone {
        disk: Some(std::vec![7; 2 * 512]),
        ..Phone::default()
    });
    r.k.hardware.wall = None;
    let unknown = err(Error::Unavailable);
    assert_eq!(r.call(Data, Syscall::WallClock, &[]), unknown);
    assert_eq!(r.call(Data, Syscall::BlockWrite, &[0, DATA, 512]), unknown);
    assert!(r.k.devices.started.is_empty());
    // Reading does no harm.
    r.issue(Data, Syscall::BlockRead, &[1, DATA, 512]);
    r.k.devices.complete(Device::Block, Ok(()));
    assert_eq!(r.result(Data), 0);
    // A refused time changes nothing. A known one does, whoever it came from.
    let refused = r.call(Phone_, Syscall::SetWallClock, &[FIRST - 1]);
    assert_eq!(refused, err(Error::BadArgument));
    assert_eq!(r.call(Data, Syscall::BlockWrite, &[0, DATA, 512]), unknown);
    assert_eq!(r.call(Phone_, Syscall::SetWallClock, &[FIRST]), 0);
    r.issue(Data, Syscall::BlockWrite, &[0, DATA, 512]);
    assert!(r.blocked(Data));
    r.k.devices.complete(Device::Block, Ok(()));
    assert_eq!(r.result(Data), 0);

    let mut r = rig_with(Phone {
        disk: Some(std::vec![7; 2 * 512]),
        ..Phone::default()
    });
    r.issue(Data, Syscall::BlockWrite, &[0, DATA, 512]);
    assert!(r.blocked(Data));
}

#[test]
fn disk_transfers_block_only_the_caller() {
    let mut r = rig_with(Phone {
        disk: Some((0..100 * 512).map(|i| (i / 512) as u8).collect()),
        ..Phone::default()
    });
    assert_eq!(r.call(Data, Syscall::BlockSize, &[]), 100);
    let bad = err(Error::BadArgument);
    for (sector, len, want) in [
        (0, 0, bad),
        (0, 511, bad),
        (100, 512, bad),
        (99, 1024, bad),
        (u64::MAX, 512, bad),
        (u64::MAX / 512, 512, bad),
        (0, MAX_TRANSFER + 512, err(Error::TooLarge)),
    ] {
        for call in [Syscall::BlockRead, Syscall::BlockWrite] {
            assert_eq!(
                r.call(Data, call, &[sector, DATA, len]),
                want,
                "{sector} {len}"
            );
        }
    }
    assert!(r.k.devices.started.is_empty());
    let buffer = DATA + 100;
    r.issue(Data, Syscall::BlockRead, &[98, buffer, 1024]);
    assert!(r.blocked(Data));
    r.k.devices.complete(Device::Block, Ok(()));
    assert_eq!(r.result(Data), 0);
    let got = r.peek(Data, buffer, 1024);
    assert!(got[..512].iter().all(|b| *b == 98) && got[512..].iter().all(|b| *b == 99));

    r.poke(Data, buffer, &[0xee; 9 * 512]);
    r.issue(Data, Syscall::BlockWrite, &[3, buffer, 9 * 512]);
    r.k.devices.complete(Device::Block, Ok(()));
    assert_eq!(r.result(Data), 0);
    let disk = r.k.devices.disk.as_ref().unwrap();
    assert!(disk[3 * 512..12 * 512].iter().all(|b| *b == 0xee));
    assert_eq!((disk[3 * 512 - 1], disk[12 * 512]), (2, 12));

    r.issue(Data, Syscall::BlockFlush, &[]);
    r.k.devices.complete(Device::Block, Err(Error::Io));
    assert_eq!(r.result(Data), err(Error::Io));
}

#[test]
fn stuck_device_is_given_up() {
    let mut r = rig_with(Phone {
        disk: Some(std::vec![0; 512]),
        ..Phone::default()
    });
    r.issue(Data, Syscall::BlockFlush, &[]);
    assert!(r.blocked(Data));
    r.k.hardware.time += OPERATION_TIMEOUT;
    assert_eq!(r.result(Data), err(Error::Io));
    assert_eq!(r.k.devices.abandoned, [Device::Block]);
    assert_eq!(
        r.call(Data, Syscall::BlockFlush, &[]),
        err(Error::Unavailable)
    );
}

#[test]
fn framebuffer_is_shared_and_cleared_between_owners() {
    let screen = RAM + 1500 * FRAME;
    let mut r = rig_with(Phone {
        display: Some(Display {
            address: screen,
            width: 480,
            height: 800,
            stride: 1920,
        }),
        ..Phone::default()
    });
    for _ in 0..2 {
        for _ in 0..2 {
            assert_eq!(r.call(Ui, Syscall::DisplayMap, &[DATA]), 0);
        }
        let info = r.peek(Ui, DATA, 24);
        assert_eq!(info[..8], DISPLAY_ADDRESS.to_le_bytes());
        assert_eq!(info[8..12], 480u32.to_le_bytes());
        assert_eq!(info[12..16], 800u32.to_le_bytes());
        assert_eq!(info[16..20], 1920u32.to_le_bytes());
        let last = DISPLAY_ADDRESS + 1920 * 800 - 1;
        assert_eq!(r.peek(Ui, last, 1), [0]);
        r.poke(Ui, last, &[0x5a]);
        // Mapping again keeps the picture.
        assert_eq!(r.call(Ui, Syscall::DisplayMap, &[DATA]), 0);
        let mut b = [0];
        r.k.hardware.read(screen + 1920 * 800 - 1, &mut b);
        assert_eq!(b, [0x5a]);
        let root = r.k.slots[4].root;
        assert_eq!(
            paging::user_address(&r.k.hardware, root, last + 1, false),
            None
        );
        r.kill(Ui);
        r.reap();
        assert_eq!(r.call(Init, Syscall::Spawn, &[4]), 0);
    }
    for (x, y, w, h, ok) in [
        (0, 0, 480, 800, true),
        (479, 799, 1, 1, true),
        (0, 0, 0, 1, false),
        (0, 0, 1, 0, false),
        (480, 0, 1, 1, false),
        (1, 0, 480, 1, false),
        (0, 1, 1, 800, false),
        (u64::MAX, 0, 2, 1, false),
        (1 << 32, 0, 1, 1, false),
    ] {
        r.issue(Ui, Syscall::DisplayFlush, &[x, y, w, h]);
        if ok {
            assert!(r.blocked(Ui));
            r.k.devices.complete(Device::Display, Ok(()));
        }
        let want = if ok { 0 } else { err(Error::BadArgument) };
        assert_eq!(r.result(Ui), want, "{x} {y} {w} {h}");
    }
}

#[test]
fn input_and_port_never_block() {
    let events: Vec<InputEvent> = (0..5)
        .map(|i| InputEvent {
            kind: 1,
            code: i,
            value: -1,
        })
        .collect();
    let mut r = rig_with(Phone {
        input: Some(events.into()),
        received: Some((0..700).map(|i| i as u8).collect()),
        ..Phone::default()
    });
    assert_eq!(r.call(Ui, Syscall::InputRead, &[DATA, 3]), 3);
    assert_eq!(r.peek(Ui, DATA + 16, 8), [1, 0, 2, 0, 255, 255, 255, 255]);
    assert_eq!(r.call(Ui, Syscall::InputRead, &[DATA, 100]), 2);
    assert_eq!(r.call(Ui, Syscall::InputRead, &[DATA, 100]), 0);
    assert_eq!(r.call(Phone_, Syscall::PortRead, &[DATA + 4000, 600]), 600);
    let want: Vec<u8> = (0..600).map(|i| i as u8).collect();
    assert_eq!(r.peek(Phone_, DATA + 4000, 600), want);
    assert_eq!(r.call(Phone_, Syscall::PortRead, &[DATA, 600]), 100);
    assert_eq!(r.call(Phone_, Syscall::PortRead, &[DATA, 600]), 0);
    r.poke(Phone_, DATA, &want);
    assert_eq!(r.call(Phone_, Syscall::PortWrite, &[DATA, 600]), 600);
    assert_eq!(r.call(Phone_, Syscall::PortWrite, &[DATA, 600]), 400);
    assert_eq!(r.call(Phone_, Syscall::PortWrite, &[DATA, 600]), 0);
    assert_eq!(r.k.devices.sent[..600], want);
}

#[test]
fn device_events_notify_their_owner_only() {
    let all = [
        (
            Events {
                input: true,
                ..Events::default()
            },
            Ui,
            notify::INPUT,
        ),
        (
            Events {
                port_readable: true,
                ..Events::default()
            },
            Phone_,
            notify::PORT_READABLE,
        ),
        (
            Events {
                port_writable: true,
                ..Events::default()
            },
            Phone_,
            notify::PORT_WRITABLE,
        ),
        (
            Events {
                port_changed: true,
                ..Events::default()
            },
            Phone_,
            notify::PORT_CHANGED,
        ),
    ];
    let mut r = rig();
    for (event, owner, bit) in all {
        r.k.devices.events = event;
        for p in Program::ALL {
            let got = r.call(p, Syscall::Receive, &[DATA, 8, 0]);
            if p == owner {
                assert_eq!((got, r.f.x[2]), (0, bit));
            } else {
                assert_eq!(got, err(Error::TimedOut), "{p:?}");
            }
        }
    }
    // A fresh instance is told to look at devices that are already up.
    let mut r = rig_with(Phone {
        input: Some(Default::default()),
        received: Some(Default::default()),
        ..Phone::default()
    });
    assert_eq!(r.call(Ui, Syscall::Receive, &[DATA, 8, 0]), 0);
    assert_eq!(r.f.x[2], notify::INPUT);
    assert_eq!(r.call(Phone_, Syscall::Receive, &[DATA, 8, 0]), 0);
    assert_eq!(r.f.x[2], notify::PORT_CHANGED);
}

#[test]
fn crash_hook_resumes_at_an_unmapped_address() {
    let mut r = rig_with(Phone {
        disk: Some(std::vec![0; 512]),
        ..Phone::default()
    });
    let resumes_at_null = |r: &mut Rig, p| {
        r.on(p);
        assert_eq!(r.f.pc, 0, "{p:?}");
        let root = r.k.slots[p as usize].root;
        assert_eq!(paging::user_address(&r.k.hardware, root, 0, false), None);
        r.kill(p);
        assert_eq!(r.reap().unwrap().0, p as u32);
        assert_eq!(r.call(Init, Syscall::Spawn, &[p as u64]), 0);
        r.on(p);
        assert_eq!(r.f.pc, CODE, "the next instance is unharmed");
    };
    // Ready, receiving, queued behind a deaf receiver, and holding up a caller.
    r.k.crash(Location);
    resumes_at_null(&mut r, Location);
    r.issue(Location, Syscall::Receive, &[DATA, 8, FOREVER]);
    r.k.crash(Location);
    resumes_at_null(&mut r, Location);
    r.issue(Ui, Syscall::Call, &[3, DATA, 1, DATA, 8, FOREVER]);
    r.k.crash(Ui);
    resumes_at_null(&mut r, Ui);
    let _token = r.rendezvous(1);
    r.k.crash(Phone_);
    resumes_at_null(&mut r, Phone_);
    assert_eq!(r.result(Ui), err(Error::PeerGone));
    // The device finishes with the caller's buffer before the crash.
    r.issue(Data, Syscall::BlockFlush, &[]);
    r.k.crash(Data);
    assert!(r.blocked(Data));
    r.k.devices.complete(Device::Block, Ok(()));
    resumes_at_null(&mut r, Data);
    // Requests for a program that is not running wait, as one, for its next life.
    r.kill(Ui);
    r.k.crash(Ui);
    r.k.crash(Ui);
    assert_eq!(r.reap().unwrap().0, Ui as u32);
    assert_eq!(r.call(Init, Syscall::Spawn, &[Ui as u64]), 0);
    resumes_at_null(&mut r, Ui);
}

/// Random calls with hostile arguments: no panic, no escaped frame.
#[test]
fn random_system_calls_never_break_the_kernel() {
    let mut rng = Random(99);
    let mut r = rig_with(Phone {
        disk: Some(std::vec![0; 64 * 512]),
        input: Some(Default::default()),
        received: Some(Default::default()),
        ..Phone::default()
    });
    let picks = [
        0,
        1,
        2,
        4,
        8,
        512,
        8192,
        8193,
        CODE,
        DATA,
        DATA_END - 8,
        RAM,
        STACK_TOP - 64,
        1_600_000_000,
    ];
    let mut idle = 0;
    for _ in 0..200_000 {
        if let Some(d) = [Device::Block, Device::Display]
            .into_iter()
            .find(|d| r.k.devices.in_flight[*d as usize].is_some())
            && rng.below(2) == 0
        {
            r.k.devices.complete(d, Ok(()));
        }
        if matches!(r.k.resume(&mut r.f), Next::Idle { .. }) {
            idle += 1;
            r.k.hardware.time += 1 + rng.below(1 << 31);
            continue;
        }
        let mut f = r.f;
        for x in &mut f.x[..6] {
            *x = match rng.below(8) {
                0 => rng.next(),
                1 => FOREVER,
                _ => picks[rng.below(picks.len() as u64) as usize],
            };
        }
        f.x[8] = 1 + rng.below(21);
        if r.k.current() == Some(Init) && rng.below(2) == 0 {
            f.x[0] = rng.below(5);
            f.x[8] = Syscall::Spawn as u64;
        }
        let trap = match rng.below(50) {
            0 => Trap::Fault {
                syndrome: 0,
                address: 0,
            },
            1..10 => Trap::Interrupt,
            _ => Trap::SystemCall,
        };
        r.k.trap(&f, trap);
    }
    assert!(idle > 0);
}

impl Rig {
    /// Phone takes a call that Ui waits for without a limit. Returns the token.
    fn phone_holds_a_call(&mut self) -> u64 {
        self.asleep_except(&[Ui, Phone_]);
        self.issue(Phone_, Syscall::Receive, &[DATA, 8, FOREVER]);
        self.issue(Ui, Syscall::Call, &[2, DATA, 1, DATA, 8, FOREVER]);
        assert_eq!(self.result(Phone_), 1);
        self.f.x[2]
    }
    /// Data gets the CPU until this instant uses up its turn.
    fn data_reaches_its_limit(&mut self) {
        self.asleep_except(&[Data]);
        self.pass(turn(Data) - self.k.slots[1].watch.turn() - SLICE);
        self.on(Data);
        self.k.hardware.time += SLICE;
    }
}

#[test]
fn a_reply_that_fails_is_no_answer() {
    for (address, len) in [(0, 1), (DATA, MAX_MESSAGE as u64 + 1)] {
        let mut r = rig();
        let token = r.phone_holds_a_call();
        assert!(r.call(Phone_, Syscall::Reply, &[token, address, len]) < 0);
        assert!(matches!(r.k.slots[4].state, State::Waiting { .. }));
        r.issue(Phone_, Syscall::Receive, &[DATA, 8, FOREVER]);
        r.pass(hold(Phone_));
        assert!(!r.alive(Phone_), "len {len}");
        assert_eq!(r.result(Ui), err(Error::PeerGone));
    }
}

#[test]
fn a_reply_the_caller_has_no_room_for_is_an_answer() {
    let mut r = rig();
    let token = r.phone_holds_a_call();
    let got = r.call(Phone_, Syscall::Reply, &[token, DATA, 9]);
    assert_eq!(got, err(Error::TooLarge));
    assert_eq!(r.result(Ui), err(Error::TooLarge));
    r.issue(Ui, Syscall::Receive, &[DATA, 8, FOREVER]);
    r.issue(Phone_, Syscall::Receive, &[DATA, 8, FOREVER]);
    r.pass(2 * hold(Phone_));
    assert!(r.alive(Phone_));
}

#[test]
fn only_a_token_it_was_given_and_only_once_counts_as_an_answer() {
    // A number nobody was given, and one that was already used.
    for replay in [false, true] {
        let mut r = rig();
        let mut wrong = u64::MAX;
        let token = r.phone_holds_a_call();
        if replay {
            wrong = token;
            assert_eq!(r.call(Phone_, Syscall::Reply, &[wrong, DATA, 1]), 0);
            assert_eq!(r.result(Ui), 1);
            r.issue(Phone_, Syscall::Receive, &[DATA, 8, FOREVER]);
            r.issue(Ui, Syscall::Call, &[2, DATA, 1, DATA, 8, FOREVER]);
            assert_eq!(r.result(Phone_), 1);
        }
        for _ in 0..4 {
            if !r.alive(Phone_) {
                break;
            }
            let got = r.call(Phone_, Syscall::Reply, &[wrong, DATA, 1]);
            assert_eq!(got, err(Error::BadArgument));
            r.issue(Phone_, Syscall::Receive, &[DATA, 8, hold(Phone_) / 2]);
            r.pass(hold(Phone_) / 2);
        }
        assert!(!r.alive(Phone_), "replay {replay}");
    }
}

#[test]
fn late_answers_count_even_if_the_same_caller_has_called_again() {
    let mut r = rig();
    r.asleep_except(&[Ui, Phone_]);
    let mut late = Vec::new();
    for _ in 0..6 {
        r.issue(Phone_, Syscall::Receive, &[DATA, 8, FOREVER]);
        r.issue(Ui, Syscall::Call, &[2, DATA, 1, DATA, 8, hold(Phone_) / 3]);
        assert_eq!(r.result(Phone_), 1);
        late.push(r.f.x[2]);
        if late.len() > 1 {
            let got = r.call(Phone_, Syscall::Reply, &[late.remove(0), DATA, 1]);
            assert_eq!(got, err(Error::BadArgument));
        }
        r.issue(Phone_, Syscall::Receive, &[DATA, 8, hold(Phone_) / 3]);
        r.pass(hold(Phone_) / 3);
        assert_eq!(r.result(Ui), err(Error::TimedOut));
        assert!(r.alive(Phone_));
    }
}

#[test]
fn answering_one_caller_does_not_excuse_keeping_another() {
    let mut r = rig();
    r.asleep_except(&[Ui, Location, Phone_]);
    r.issue(Location, Syscall::Call, &[2, DATA, 1, DATA, 8, FOREVER]);
    r.issue(Ui, Syscall::Call, &[2, DATA, 1, DATA, 8, FOREVER]);
    assert_eq!(r.call(Phone_, Syscall::Receive, &[DATA, 8, FOREVER]), 1);
    let first = r.f.x[2];
    assert_eq!(r.call(Phone_, Syscall::Receive, &[DATA, 8, FOREVER]), 1);
    assert_eq!(r.call(Phone_, Syscall::Reply, &[first, DATA, 1]), 0);
    for p in [Location, Phone_] {
        r.issue(p, Syscall::Receive, &[DATA, 8, FOREVER]);
    }
    // Going to sleep took some turns.
    r.pass(hold(Phone_) - 5 * SLICE);
    assert!(r.alive(Phone_), "the time starts again with each answer");
    r.pass(5 * SLICE);
    assert!(!r.alive(Phone_));
}

#[test]
fn whoever_has_answered_everyone_may_sleep() {
    let mut r = rig();
    let token = r.phone_holds_a_call();
    assert_eq!(r.call(Phone_, Syscall::Reply, &[token, DATA, 1]), 0);
    for p in [Ui, Phone_] {
        r.issue(p, Syscall::Receive, &[DATA, 8, FOREVER]);
    }
    assert_eq!(r.k.resume(&mut r.f), Next::Idle { until: None });
    r.pass(3 * hold(Phone_));
    assert!(r.alive(Phone_));
}

#[test]
fn a_pause_of_the_machine_while_all_sleep_counts_a_lap() {
    let mut r = rig();
    r.phone_holds_a_call();
    r.issue(Phone_, Syscall::Receive, &[DATA, 8, FOREVER]);
    let before = r.k.slots[2].watch.hold().unwrap();
    for _ in 0..3 {
        assert!(matches!(r.k.resume(&mut r.f), Next::Idle { .. }));
        r.k.hardware.time += 60_000_000_000;
    }
    r.k.resume(&mut r.f);
    assert!(r.alive(Phone_));
    assert!(r.k.slots[2].watch.hold().unwrap() <= before + 3 * LAP + SLICE);
    // Without more pauses it is still found.
    r.pass(hold(Phone_));
    assert!(!r.alive(Phone_));
}

/// The limit passes in the very trap that starts a disk request.
#[test]
fn nobody_is_ended_while_a_device_uses_their_memory() {
    let disk = || Phone {
        disk: Some(std::vec![0; 512]),
        ..Phone::default()
    };
    let mut r = rig_with(disk());
    r.data_reaches_its_limit();
    let mut f = r.f;
    f.x[8] = Syscall::BlockRead as u64;
    f.x[..3].copy_from_slice(&[0, DATA, 512]);
    r.k.trap(&f, Trap::SystemCall);
    r.k.resume(&mut r.f);
    assert!(r.k.devices.in_flight[Device::Block as usize].is_some());
    assert!(r.alive(Data), "the disk still writes to its memory");
    r.k.devices.complete(Device::Block, Ok(()));
    r.k.resume(&mut r.f);
    assert!(!r.alive(Data));

    // The same if the disk never answers: first give it up, then end Data,
    // before it runs again.
    let mut r = rig_with(disk());
    r.data_reaches_its_limit();
    let mut f = r.f;
    f.x[8] = Syscall::BlockFlush as u64;
    r.k.trap(&f, Trap::SystemCall);
    r.k.resume(&mut r.f);
    assert!(r.alive(Data));
    r.k.hardware.time += OPERATION_TIMEOUT;
    r.k.resume(&mut r.f);
    assert_eq!(r.k.devices.abandoned, [Device::Block]);
    assert!(!r.alive(Data), "it got to run again");
}

#[test]
fn time_the_kernel_spends_on_a_system_call_belongs_to_the_caller() {
    let mut r = rig();
    r.asleep_except(&[Ui]);
    r.on(Ui);
    let before = r.k.slots[4].watch.turn();
    let mut f = r.f;
    f.x[8] = Syscall::Monotonic as u64;
    r.k.trap(&f, Trap::SystemCall);
    r.k.hardware.time += 3_000_000;
    r.k.resume(&mut r.f);
    assert_eq!(r.k.slots[4].watch.turn(), before + 3_000_000);
    // A pause of the machine there is no more its doing than elsewhere.
    let f = r.f;
    r.k.trap(&f, Trap::SystemCall);
    r.k.hardware.time += 60_000_000_000;
    r.k.resume(&mut r.f);
    assert!(r.alive(Ui));
    assert!(r.k.slots[4].watch.turn() <= before + 3_000_000 + LAP);
    // Interrupts are not its doing either.
    let before = r.k.slots[4].watch.turn();
    let f = r.f;
    r.k.trap(&f, Trap::Interrupt);
    r.k.hardware.time += 3_000_000;
    r.k.resume(&mut r.f);
    assert_eq!(r.k.slots[4].watch.turn(), before);
}
