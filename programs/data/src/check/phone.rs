//! Runs as Phone in the storage check: saves numbered messages until the disk
//! is full or the power goes, and says which ones were acknowledged.
#![no_std]
#![no_main]
#![forbid(unsafe_code)]

extern crate alloc;
mod common;

use alloc::format;
use common::{ask, fail, matches, message};
use rt::proto::{DataReply, DataRequest, Fault, Message};
use rt::{Event, FOREVER};

rt::program!(main, heap = 256 * 1024);

fn main() -> i64 {
    // Ui reads everything first, then calls to say so.
    let mut buffer = [0; 64];
    loop {
        if let Ok(Event::Call { token, .. }) = rt::receive(&mut buffer, FOREVER) {
            let _ = rt::reply(token, b"go");
            break;
        }
    }
    let first = match ask(DataRequest::ListSending) {
        DataReply::Messages { total, items } => {
            // Oldest first, so these are the first ones ever saved.
            if !items.iter().zip(0..).all(|(m, n)| matches(m, n)) {
                fail("wrong messages waiting".into());
            }
            total
        }
        other => fail(format!("{other:?}")),
    };
    let mut slowest = 0;
    for n in first.. {
        // Ends the turn: the kernel ends programs that never come back here.
        let _ = rt::receive(&mut buffer, 1);
        let start = rt::monotonic();
        let reply = ask(DataRequest::SaveMessage {
            message: message(n),
        });
        slowest = slowest.max(rt::monotonic() - start);
        match reply {
            DataReply::Id(id) => {
                rt::log!("saved {} slowest {} us", n + 1, slowest / 1000);
                // Rewriting fills the journal without adding messages.
                for marks in ["!", "!!", ""] {
                    let mut again = Message { id, ..message(n) };
                    again.text.push_str(marks);
                    match ask(DataRequest::SaveMessage { message: again }) {
                        DataReply::Id(same) if same == id => {}
                        DataReply::Fault(Fault::Full) => {}
                        other => fail(format!("rewrite of {n}: {other:?}")),
                    }
                }
            }
            DataReply::Fault(Fault::Full) => {
                rt::log!("full {} slowest {} us", n, slowest / 1000);
                break;
            }
            other => fail(format!("{other:?}")),
        }
    }
    loop {
        let _ = rt::receive(&mut buffer, FOREVER);
    }
}
