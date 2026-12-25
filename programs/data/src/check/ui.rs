//! Runs as Ui in the storage check: reads back everything after each start,
//! then lets Phone write.
#![no_std]
#![no_main]
#![forbid(unsafe_code)]

extern crate alloc;
mod common;

use alloc::format;
use common::{NUMBER, ask, fail, matches};
use rt::proto::{Contact, DataReply, DataRequest, Fault, Settings, Theme};
use rt::{FOREVER, Program};

rt::program!(main, heap = 256 * 1024);

fn main() -> i64 {
    let settings = match ask(DataRequest::GetSettings) {
        DataReply::Settings(settings) => settings,
        DataReply::Fault(fault) => {
            // The service must stay up and say the same again.
            if ask(DataRequest::Counts) != DataReply::Fault(fault) {
                fail(format!("changed its mind about {fault:?}"));
            }
            rt::log!("check fault {:?}", fault);
            park();
        }
        other => fail(format!("{other:?}")),
    };
    // Settings are changed on the first start, and a contact added on each.
    let DataReply::Contacts {
        total: starts,
        items,
    } = ask(DataRequest::ListContacts { offset: 0 })
    else {
        fail("no contacts".into());
    };
    let named = |n| format!("Start {:02}", n);
    if !items.iter().zip(0..).all(|(c, n)| c.name == named(n)) {
        fail("wrong contacts".into());
    }
    let chosen = Settings {
        theme: Theme::Terminal,
        utc_offset_minutes: 600,
        ..settings
    };
    if starts > 0 && settings != chosen {
        fail("settings lost".into());
    }
    let mut read = 0;
    let start = rt::monotonic();
    let total = loop {
        let number = NUMBER.into();
        let request = DataRequest::ListMessages {
            number,
            offset: read,
        };
        let DataReply::Messages { total, items } = ask(request) else {
            fail(format!("no messages at {read}"));
        };
        if items.is_empty() {
            break total;
        }
        for message in items {
            let n = total - 1 - read;
            if !matches(&message, n) {
                fail(format!("message {n} is wrong"));
            }
            read += 1;
        }
    };
    if read != total {
        fail(format!("{read} of {total}"));
    }
    let took = (rt::monotonic() - start) / 1000;
    if ask(DataRequest::SetSettings { settings: chosen }) != DataReply::Done {
        fail("settings refused".into());
    }
    let contact = Contact {
        id: 0,
        name: named(starts),
        number: "0491570110".into(),
    };
    match ask(DataRequest::SaveContact { contact }) {
        DataReply::Id(_) => {}
        DataReply::Fault(Fault::Full) => rt::log!("contact refused: full"),
        other => fail(format!("contact: {other:?}")),
    }
    let DataReply::Health { recovered, .. } = ask(DataRequest::GetHealth) else {
        fail("no health".into());
    };
    if recovered {
        rt::log!("check recovered");
    }
    rt::log!("check read {} starts {} in {} us", read, starts, took);
    let _ = rt::call(Program::Phone, b"go", &mut [0; 8], FOREVER);
    park();
}

fn park() -> ! {
    loop {
        let _ = rt::receive(&mut [], FOREVER);
    }
}
