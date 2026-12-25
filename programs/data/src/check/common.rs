//! What both checking clients expect message `n` to be.
use alloc::format;
use alloc::string::String;
use rt::proto::{DataReply, DataRequest, Message, MessageState};
use rt::{Program, millis};

pub const NUMBER: &str = "+61491570006";

pub fn message(n: u32) -> Message {
    // Lengths vary, so records end at every offset within a sector.
    let filler = "소소한 일상 ".repeat((n * 7 % 23) as usize);
    Message {
        id: 0,
        number: NUMBER.into(),
        text: format!("{n}: {filler}"),
        time: n.into(),
        state: MessageState::Sending,
    }
}

/// Everything a message holds except its ID. A cut may leave the marks that
/// Phone adds while it rewrites a message.
pub fn matches(message: &Message, n: u32) -> bool {
    let expected = self::message(n);
    message.number == expected.number
        && message.text.trim_end_matches('!') == expected.text
        && message.time == expected.time
        && message.state == expected.state
}

pub fn ask(request: DataRequest) -> DataReply {
    match rt::request(Program::Data, &request, millis(60_000)) {
        Ok(reply) => reply,
        Err(failure) => fail(format!("no answer: {failure:?}")),
    }
}

pub fn fail(what: String) -> ! {
    rt::log!("check FAILED: {}", what);
    rt::exit(1)
}
