//! Every sentence the phone says, in both languages.
use alloc::format;
use alloc::string::String;

use littleos_proto::{EndReason, Fault, Language, Registration};

macro_rules! strings {
    ($($name:ident: $english:literal, $korean:literal;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum S { $($name),* }

        impl S {
            #[cfg(test)]
            pub const ALL: &'static [S] = &[$(S::$name),*];

            pub fn get(self, language: Language) -> &'static str {
                match (self, language) {
                    $((S::$name, Language::English) => $english,
                    (S::$name, Language::Korean) => $korean,)*
                }
            }
        }
    };
}

strings! {
    Phone: "Phone", "전화";
    Messages: "Messages", "메시지";
    Contacts: "Contacts", "연락처";
    Settings: "Settings", "설정";
    Back: "Back", "뒤로";
    Lock: "Lock", "잠금";
    Close: "Close", "닫기";
    Save: "Save", "저장";
    Cancel: "Cancel", "취소";
    Delete: "Delete", "삭제";
    New: "New", "새로 만들기";
    Options: "Options", "옵션";
    Loading: "Loading…", "불러오는 중…";
    LoadFailed: "This can't be shown right now. The phone keeps trying.", "지금은 표시할 수 없습니다. 계속 다시 시도합니다.";
    TryAgain: "Try again", "다시 시도";
    Stale: "This list may be out of date.", "최신 내용이 아닐 수 있습니다.";
    Unknown: "Unknown", "알 수 없음";

    HoldToUnlock: "Hold to unlock", "길게 눌러 잠금 해제";
    HoldToDial: "Hold to dial", "길게 눌러 전화 걸기";
    KeepHolding: "Keep holding…", "계속 누르세요…";

    DialNumber: "Dial a number", "번호 누르기";
    Dial: "Dial", "번호 누르기";
    NoCalls: "No calls yet.", "통화 기록이 없습니다.";
    EnterNumber: "Enter a number", "번호 입력";
    Call: "Call", "전화 걸기";
    NotDialable: "Enter a number to call.", "전화할 번호를 입력하세요.";
    NoService: "No service", "서비스 없음";
    NoSim: "No SIM", "SIM 없음";
    NoModem: "No modem", "모뎀 없음";
    Searching: "Searching", "찾는 중";
    Refused: "Not allowed", "사용 불가";
    PhoneDown: "Phone not ready", "전화 준비 안 됨";

    Calling: "Calling…", "거는 중…";
    Ringing: "Ringing…", "울리는 중…";
    IncomingCall: "Incoming call", "전화가 왔습니다";
    InCall: "In call", "통화 중";
    Answer: "Answer", "받기";
    Decline: "Decline", "거절";
    Answering: "Answering…", "받는 중…";
    EndCall: "End call", "통화 종료";
    Ending: "Ending…", "종료 중…";
    StillCalling: "Still trying. You can end the call at any time.", "계속 거는 중입니다. 언제든 통화를 종료할 수 있습니다.";
    StillEnding: "The phone is still trying to end the call.", "아직 통화를 끊는 중입니다.";
    NotEnded: "Couldn't end the call", "통화를 끊지 못했습니다";
    MayBeOn: "It may still be on. Try ending it again.", "아직 통화 중일 수 있습니다. 다시 종료해 보세요.";
    HoldButton: "Hold a button for a moment", "버튼을 잠시 누르고 있으세요";
    Keypad: "Keypad", "키패드";
    HideKeypad: "Hide keypad", "키패드 닫기";
    CallAgain: "Call again", "다시 걸기";
    CallFailed: "The call didn't go through", "전화를 걸지 못했습니다";
    CallAction: "That didn't work. Try again.", "처리하지 못했습니다. 다시 시도하세요.";
    CallLost: "The phone service isn't answering. The call may have ended.", "전화 서비스가 응답하지 않습니다. 통화가 끊겼을 수 있습니다.";

    NoRoom: "Little room for new texts", "새 메시지 공간 부족";
    MessagesFull: "New texts may not arrive until you delete some messages.", "메시지를 일부 삭제하지 않으면 새 메시지를 받지 못할 수 있습니다.";

    NewMessage: "New message", "새 메시지";
    NoMessages: "No messages yet.", "메시지가 없습니다.";
    NoTexts: "Nothing here yet.", "아직 주고받은 메시지가 없습니다.";
    WriteHere: "Write a message", "메시지 입력";
    Send: "Send", "보내기";
    Sending: "Sending…", "보내는 중…";
    Sent: "Sent", "보냄";
    Delivered: "Delivered", "전달됨";
    NotDelivered: "Not delivered. Select to try again.", "전달 안 됨. 선택하면 다시 보냅니다.";
    Retrying: "Trying again…", "다시 보내는 중…";
    SendFailed: "Not sent. Your text is still here.", "보내지 못했습니다. 쓴 내용은 그대로 있습니다.";
    SendUnsure: "No answer from the phone service. Check the conversation before sending again.", "전화 서비스가 응답하지 않습니다. 다시 보내기 전에 대화를 확인하세요.";
    EmptyText: "Write something first.", "내용을 먼저 입력하세요.";
    TextTooLong: "This message is too long.", "메시지가 너무 깁니다.";
    EmptyMessage: "(No text)", "(내용 없음)";
    CantReply: "This sender uses a name instead of a number, so you can't reply.", "번호가 아닌 이름으로 온 메시지라 답장할 수 없습니다.";
    CantReplyHidden: "The sender's number is hidden, so you can't reply.", "발신 번호가 숨겨져 있어 답장할 수 없습니다.";
    CantCall: "This caller has no number you can call or message.", "전화나 메시지를 보낼 수 있는 번호가 아닙니다.";
    CantCallHidden: "This caller's number is hidden.", "발신 번호가 숨겨진 전화입니다.";
    SendTo: "Send to", "받는 사람";
    Next: "Next", "다음";
    DeleteConversation: "Delete conversation", "대화 삭제";
    DeleteConversationAsk: "Delete this conversation?", "이 대화를 삭제할까요?";
    CannotUndo: "This can't be undone.", "되돌릴 수 없습니다.";
    Deleted: "Deleted.", "삭제했습니다.";
    DeleteFailed: "Couldn't delete. Try again.", "삭제하지 못했습니다. 다시 시도하세요.";

    NewContact: "New contact", "새 연락처";
    EditContact: "Edit contact", "연락처 편집";
    NoContacts: "No contacts yet.", "연락처가 없습니다.";
    AddContact: "Add to contacts", "연락처에 추가";
    Message: "Message", "메시지 보내기";
    Edit: "Edit", "편집";
    DeleteContact: "Delete contact", "연락처 삭제";
    ContactGone: "This contact no longer exists.", "이미 삭제된 연락처입니다.";
    Name: "Name", "이름";
    Number: "Number", "번호";
    BadName: "Enter a name.", "이름을 입력하세요.";
    BadNumber: "Use digits, with + only at the start.", "숫자를 입력하세요. +는 맨 앞에만 쓸 수 있습니다.";
    Saving: "Saving…", "저장하는 중…";
    Saved: "Saved.", "저장했습니다.";
    SaveFailed: "Couldn't save. Try again.", "저장하지 못했습니다. 다시 시도하세요.";
    SaveUnsure: "No answer. Check your contacts before saving again.", "응답이 없습니다. 다시 저장하기 전에 연락처를 확인하세요.";
    ContactsFull: "Your contacts are full. Delete one first.", "연락처가 가득 찼습니다. 먼저 하나를 삭제하세요.";
    DiscardAsk: "Leave without saving?", "저장하지 않고 나갈까요?";
    DiscardBody: "Your changes will be lost.", "바꾼 내용이 사라집니다.";
    Discard: "Leave", "나가기";
    KeepEditing: "Keep editing", "계속 편집";

    Language: "Language", "언어";
    TextSize: "Text size", "글자 크기";
    Large: "Large", "크게";
    Normal: "Normal", "보통";
    Appearance: "Appearance", "화면 모양";
    Light: "Light", "밝게";
    Dark: "Dark", "어둡게";
    Terminal: "Terminal", "터미널";
    InUse: "In use", "사용 중";
    Clock24: "24-hour clock", "24시간제";
    TimeUnknown: "Time unknown", "시간 모름";
    On: "On", "켬";
    Off: "Off", "끔";
    TimeZone: "Time zone", "시간대";
    TimeZoneHelp: "Set how far your local time is from UTC.", "현지 시각과 UTC의 차이를 맞추세요.";
    LocationSharing: "Location sharing", "위치 공유";
    SettingsFailed: "Couldn't change the setting.", "설정을 바꾸지 못했습니다.";

    SharingShort: "Sharing location", "위치 공유 중";
    SharingUnsure: "Sharing unknown", "공유 확인 불가";
    // For a full status bar.
    SharingBrief: "Sharing", "공유 중";
    SharingUnsureBrief: "Sharing?", "공유?";
    People: "People", "받는 사람";
    Nobody: "Nobody", "없음";
    HowOften: "How often", "보내는 간격";
    StartSharing: "Start sharing", "공유 시작";
    SaveChanges: "Save changes", "변경 저장";
    ShareNow: "Send now", "지금 보내기";
    StopSharing: "Stop sharing", "공유 중지";
    ChoosePeople: "Choose people", "받는 사람 선택";
    Done: "Done", "완료";
    PickSomeone: "Choose at least one person first.", "먼저 받는 사람을 선택하세요.";
    StartAsk: "Share your location?", "내 위치를 공유할까요?";
    NewNumberAsk: "Save the new number?", "새 번호를 저장할까요?";
    ChooseAgain: "Choose again", "다시 선택";
    NotNow: "Not now", "나중에";
    NotYetSent: "Nothing sent yet.", "아직 보낸 적이 없습니다.";
    SharingOn: "Sharing is on.", "공유가 켜져 있습니다.";
    SharingOff: "Sharing is off.", "공유가 꺼져 있습니다.";
    SharingStarted: "Sharing is on. You can stop at any time.", "공유를 시작했습니다. 언제든 중지할 수 있습니다.";
    SharingStopped: "Sharing stopped. A text already on its way may still arrive.", "공유를 중지했습니다. 이미 보내는 중인 문자는 도착할 수 있습니다.";
    SharingFailed: "Couldn't change sharing. Nothing was turned on.", "바꾸지 못했습니다. 새로 켜진 것은 없습니다.";
    SharingUnclear: "No answer. Check whether sharing is on.", "응답이 없습니다. 공유가 켜졌는지 확인하세요.";
    StopFailed: "Couldn't stop. Sharing may still be on. Try again.", "중지하지 못했습니다. 아직 공유 중일 수 있습니다. 다시 시도하세요.";
    SharedNow: "Your location is being sent.", "위치를 보내고 있습니다.";
    ShareNowFailed: "Couldn't send your location.", "위치를 보내지 못했습니다.";
    LastProblem: "The last try didn't go through. The phone will try again.", "마지막 위치를 보내지 못했습니다. 다시 시도합니다.";
    NotToAll: "The latest one didn't go to everyone.", "최근 위치가 모두에게 전송되지는 않았습니다.";
    MaybeNotToAll: "The latest one may not have gone to everyone.", "최근 위치가 모두에게 전송되지 않았을 수 있습니다.";
    NoFix: "The phone doesn't know where it is yet.", "아직 현재 위치를 알 수 없습니다.";
    Stopping: "Stopping…", "중지하는 중…";
    TooManyPeople: "You can choose up to 10 people.", "최대 10명까지 선택할 수 있습니다.";
    NoCodes: "Codes with * or # don't work on this phone.", "이 전화에서는 *나 #이 들어간 코드를 쓸 수 없습니다.";
    OlderHidden: "Older messages are kept but not shown here.", "이전 메시지는 보관되어 있지만 여기에 표시되지 않습니다.";
    OlderCalls: "Older entries are not shown.", "이전 항목은 표시되지 않습니다.";
    DamageTitle: "Some information was damaged", "일부 정보가 손상되었습니다";
    DamageBody: "The phone kept what it could read. Some contacts, messages, calls or settings may be missing, and deleted ones may be back. Location sharing was turned off.", "읽을 수 있는 정보는 그대로 두었습니다. 연락처, 메시지, 통화 기록, 설정 일부가 없거나, 삭제한 항목이 다시 보일 수 있습니다. 위치 공유는 꺼졌습니다.";
    Ok: "OK", "확인";
    Working: "One moment…", "잠시만요…";
}

/// Plain words for why a call ended, and whether it needs reading.
pub fn ended(reason: EndReason) -> (S2, bool) {
    match reason {
        EndReason::Local | EndReason::Remote => (("Call ended", "통화가 끝났습니다"), false),
        EndReason::Rejected => (("Call declined", "통화가 거절되었습니다"), false),
        EndReason::Busy => (("They're on another call", "상대방이 통화 중입니다"), true),
        EndReason::NoAnswer => (("No answer", "응답이 없습니다"), true),
        EndReason::NetworkLost => (("The connection was lost", "연결이 끊어졌습니다"), true),
        EndReason::Failed => (
            ("The call didn't go through", "전화를 걸지 못했습니다"),
            true,
        ),
    }
}

/// A pair for text that is looked up from another type.
pub type S2 = (&'static str, &'static str);

/// A title and the text below it.
pub type S2String = (String, String);

pub fn pick(pair: S2, language: Language) -> &'static str {
    match language {
        Language::English => pair.0,
        Language::Korean => pair.1,
    }
}

/// Why something failed. `None` stands for no answer at all.
pub fn why(fault: Option<Fault>) -> S2 {
    match fault {
        None => (
            "The phone service isn't answering.",
            "전화 서비스가 응답하지 않습니다.",
        ),
        Some(Fault::NoNetwork) => (
            "There's no network here.",
            "네트워크에 연결되어 있지 않습니다.",
        ),
        Some(Fault::Unavailable) => (
            "The phone isn't ready yet.",
            "전화가 아직 준비되지 않았습니다.",
        ),
        Some(Fault::WrongState) => ("Another call is in progress.", "다른 통화가 진행 중입니다."),
        Some(Fault::Invalid | Fault::Malformed) => ("Check the number.", "번호를 확인하세요."),
        Some(Fault::Full) => ("The phone's storage is full.", "저장 공간이 가득 찼습니다."),
        Some(Fault::Storage) => ("The phone couldn't save it.", "저장하지 못했습니다."),
        Some(Fault::NotFound) => ("It's no longer there.", "더 이상 존재하지 않습니다."),
        Some(Fault::Denied) => ("This isn't allowed.", "허용되지 않은 작업입니다."),
    }
}

pub fn registration(value: Registration) -> Option<S> {
    match value {
        Registration::NoModem => Some(S::NoModem),
        Registration::NoSim => Some(S::NoSim),
        Registration::Searching => Some(S::Searching),
        Registration::Denied => Some(S::Refused),
        Registration::Home | Registration::Roaming => None,
    }
}

pub fn unread(count: u32, language: Language) -> String {
    match language {
        Language::English => format!("{count} unread"),
        Language::Korean => format!("안 읽음 {count}"),
    }
}

pub fn missed(count: u32, language: Language) -> String {
    match language {
        Language::English => format!("{count} missed"),
        Language::Korean => format!("부재중 {count}"),
    }
}

pub fn up_to_99(count: u32) -> String {
    if count > 99 {
        "99+".into()
    } else {
        format!("{count}")
    }
}

/// Unread texts and missed calls for a narrow place.
pub fn waiting(unread: u32, missed: u32, language: Language) -> String {
    let (new, calls) = (up_to_99(unread), up_to_99(missed));
    match (language, unread, missed) {
        (_, 0, 0) => String::new(),
        (Language::English, _, 0) => format!("{new} new"),
        (Language::English, 0, _) => format!("{calls} missed"),
        (Language::English, ..) => format!("{new} new {calls} missed"),
        (Language::Korean, _, 0) => format!("문자 {new}"),
        (Language::Korean, 0, _) => format!("부재중 {calls}"),
        (Language::Korean, ..) => format!("문자 {new} 부재중 {calls}"),
    }
}

/// The same added up, for where even that is too long.
pub fn waiting_brief(count: u32, language: Language) -> String {
    let count = up_to_99(count);
    match language {
        Language::English => format!("{count} new"),
        Language::Korean => format!("새 소식 {count}"),
    }
}

pub fn every(minutes: u16, language: Language) -> String {
    match (language, minutes % 60, minutes / 60) {
        (Language::English, 0, 1) => "Every hour".into(),
        (Language::English, 0, 24) => "Once a day".into(),
        (Language::English, 0, hours) => format!("Every {hours} hours"),
        (Language::English, _, _) => format!("Every {minutes} min"),
        (Language::Korean, 0, 24) => "하루에 한 번".into(),
        (Language::Korean, 0, hours) => format!("{hours}시간마다"),
        (Language::Korean, _, _) => format!("{minutes}분마다"),
    }
}

pub fn people(count: usize, language: Language) -> String {
    match (language, count) {
        (_, 0) => S::Nobody.get(language).into(),
        (Language::English, 1) => "1 person".into(),
        (Language::English, _) => format!("{count} people"),
        (Language::Korean, _) => format!("{count}명"),
    }
}

pub fn sharing_help(language: Language) -> &'static str {
    match language {
        Language::English => {
            "Your phone texts your location to the people you choose, first as soon as you start. Each text may cost as much as a normal message."
        }
        Language::Korean => {
            "선택한 사람에게 내 위치를 문자로 보냅니다. 시작하면 바로 한 번 보냅니다. 문자마다 일반 요금이 들 수 있습니다."
        }
    }
}

/// Names as they are said in a sentence.
pub fn list(names: &[&str], language: Language) -> String {
    match (language, names) {
        (Language::English, [most @ .., last]) if !most.is_empty() => {
            format!("{} and {last}", most.join(", "))
        }
        _ => names.join(", "),
    }
}

pub fn sharing_ask(names: &str, minutes: u16, language: Language) -> String {
    let often = every(minutes, language);
    match language {
        Language::English => {
            format!(
                "{names} will get a text with your location now, then {} until you stop.",
                often.to_lowercase()
            )
        }
        Language::Korean => {
            format!("{names}에게 지금 내 위치를 문자로 보내고, 중지할 때까지 {often} 보냅니다.")
        }
    }
}

pub fn new_number(name: &str, language: Language) -> String {
    match language {
        Language::English => format!(
            "{name} gets your location. Sharing with {name} stops when the number changes. You can choose them again afterwards."
        ),
        Language::Korean => format!(
            "{name}에게 내 위치를 보내고 있습니다. 번호를 바꾸면 이 사람과의 위치 공유가 중지됩니다. 저장한 뒤 다시 선택할 수 있습니다."
        ),
    }
}

pub fn share_again(name: &str, language: Language) -> S2String {
    match language {
        Language::English => (
            format!("Share with {name} again?"),
            format!("The new number is saved, and {name} no longer gets your location."),
        ),
        Language::Korean => (
            format!("{name}에게 다시 공유할까요?"),
            "새 번호를 저장했습니다. 이제 이 사람에게 위치를 보내지 않습니다.".into(),
        ),
    }
}

pub fn last_sent(when: &str, language: Language) -> String {
    match language {
        Language::English => format!("Last sent: {when}"),
        Language::Korean => format!("마지막으로 보냄: {when}"),
    }
}

/// `known` is false if it may have gone out after all. `when` is `None` if
/// nobody knows the time of the try.
pub fn last_try_failed(when: Option<&str>, known: bool, language: Language) -> String {
    match language {
        Language::English => {
            let what = if known {
                "didn't go"
            } else {
                "may not have gone"
            };
            match when {
                Some(when) => {
                    format!("Last try: {when}. It {what} through. The phone will try again.")
                }
                None => format!("The last try {what} through. The phone will try again."),
            }
        }
        Language::Korean => {
            let what = if known {
                "보내지 못했습니다"
            } else {
                "보내지 못했을 수 있습니다"
            };
            match when {
                Some(when) => format!("마지막 시도: {when}. {what}. 다시 시도합니다."),
                None => format!("마지막 시도에서 {what}. 다시 시도합니다."),
            }
        }
    }
}

pub fn delete_contact(name: &str, language: Language) -> String {
    match language {
        Language::English => format!("Delete {name}?"),
        Language::Korean => format!("{name} 연락처를 삭제할까요?"),
    }
}

pub fn local_time(time: &str, language: Language) -> String {
    match language {
        Language::English => format!("It is now {time}"),
        Language::Korean => format!("지금 시각: {time}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font::Face;

    #[test]
    fn every_string_can_be_drawn_and_is_translated() {
        for s in S::ALL {
            for language in [Language::English, Language::Korean] {
                let text = s.get(language);
                assert!(!text.is_empty());
                for ch in text.chars() {
                    assert!(Face::Regular.glyph(ch).is_some(), "{ch} in {text}");
                }
            }
            assert!(s.get(Language::Korean).chars().any(|c| c >= '가'), "{s:?}");
            assert!(s.get(Language::English).is_ascii() || s.get(Language::English).contains('…'));
        }
    }
}
