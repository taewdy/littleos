//! Restarts everything at once and judges how Ui ends.
#![no_std]
#![no_main]

use rt::abi::{Syscall, ended};
use rt::{Error, FOREVER, Program, notify};
use selftest::{CHURN, Ending, SECOND_RUNAWAY, UI_CASES, expect, failure, refused};

rt::program!(main, heap = 4096);

fn main() -> i64 {
    // A second init finds the services still there.
    if rt::spawn(Program::Data) == Err(Error::Busy) {
        rt::log!("test init-restarted ok");
        rt::log!("tests done");
        loop {
            let _ = rt::receive(&mut [], FOREVER);
        }
    }
    for p in [Program::Phone, Program::Location] {
        expect!(rt::spawn(p), Ok(()));
    }
    own_limits();
    rt::log!("test init-limits ok");

    let mut ends = 0;
    let mut phone_ends = 0;
    let mut runaways = 0;
    expect!(rt::spawn(Program::Ui), Ok(()));
    loop {
        expect!(
            rt::receive(&mut [], FOREVER),
            Ok(rt::Event::Notified(notify::CHILD_EXITED))
        );
        while let Ok(Some(info)) = rt::reap_child() {
            if info.program == Program::Ui as u32 {
                judge(ends, info);
                ends += 1;
                if ends < SECOND_RUNAWAY {
                    expect!(rt::spawn(Program::Ui), Ok(()));
                } else if ends == SECOND_RUNAWAY {
                    // All this happened while Location was looping.
                    expect!(runaways, 0);
                    rt::log!("test runaway-preempted ok");
                }
            } else if info.program == Program::Phone as u32 {
                // Twice in `DIE`, and once because it stopped answering.
                phone_ends += 1;
                let stuck = (info.reason, info.code) == (ended::STUCK, ended::HOLD);
                expect!(stuck, phone_ends == 3);
                expect!(phone_ends <= 3, true);
                expect!(rt::spawn(Program::Phone), Ok(()));
            } else if (info.program, info.reason, info.code)
                == (Program::Location as u32, ended::STUCK, ended::TURN)
            {
                runaways += 1;
                rt::log!("test runaway-{runaways}-ended ok");
                expect!(phone_ends, 3);
                expect!(rt::spawn(Program::Location), Ok(()));
                if runaways == 2 {
                    // Now crash init itself. The kernel must bring it back.
                    panic!("deliberate");
                }
                // Data makes it loop again when Ui next asks.
                expect!(rt::spawn(Program::Ui), Ok(()));
            } else {
                rt::log!("test unexpected-end FAILED {info:?}");
            }
        }
    }
}

fn judge(index: usize, info: rt::ExitInfo) {
    let Some((name, ending)) = UI_CASES.get(index) else {
        if (info.reason, info.code >> 26) != (1, 0x24) {
            rt::log!("test churn FAILED {info:?}");
        } else if index + 1 == UI_CASES.len() + CHURN {
            rt::log!("test churn ok");
        }
        return;
    };
    let good = match ending {
        Ending::Fault(class) => info.reason == 1 && info.code >> 26 == *class,
        Ending::Exit(code) => info.reason == 0 && info.code == *code,
    };
    if good {
        rt::log!("test {name} ok");
    } else {
        rt::log!("test {name} FAILED {info:?}");
    }
}

/// Init may only spawn and reap.
fn own_limits() {
    let mut byte = [0];
    for p in Program::ALL {
        expect!(rt::call(p, &[], &mut byte, 0), Err(Error::Denied));
        expect!(rt::notify(p, 1 << 20), Err(Error::Denied));
    }
    expect!(rt::spawn(Program::Init), Err(Error::Busy));
    expect!(rt::spawn(Program::Data), Err(Error::Busy));
    expect!(refused(Syscall::Spawn, &[5]), failure(Error::BadArgument));
    expect!(rt::set_wall_clock(1_900_000_000), Err(Error::Denied));
    expect!(rt::block_size(), Err(Error::Denied));
    expect!(rt::port_read(&mut byte), Err(Error::Denied));
    expect!(rt::reap_child(), Ok(None));
}
