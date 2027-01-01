//! State, input and the conversation with services.
use alloc::string::String;
use alloc::vec::Vec;

use littleos_abi::{InputEvent, notify};
use littleos_proto::{
    CallRecord, CallState, Contact, DataReply, DataRequest, Fault, Id, Language, LocationReply,
    LocationRequest, MAX_CONTACTS, MAX_NAME_CHARS, MAX_NUMBER_CHARS, MAX_TEXT_CHARS, Message,
    MessageState, Network, PhoneReply, PhoneRequest, Registration, Settings, Sharing, Theme,
    Thread, check, is_known, number::same as same_line,
};

use crate::canvas::Canvas;
use crate::editor::{Editor, Kind};
use crate::font::Cache;
use crate::geom::Rect;
use crate::keys;
use crate::link::{
    Entry, Feed, Link, Outcome, Outgoing, Paged, Purpose, Reply, Request, SECOND, Topic,
    Unreachable, outcome,
};
use crate::number;
use crate::scene::{Op, changes};
use crate::screens::{self, Item, View};
use crate::strings::{self, S};
use crate::time::{self, Moment};

const MS: u64 = 1_000_000;
/// How long a button on the lock screen has to be held.
const HOLD: u64 = 600 * MS;
/// A wish to end a call holds this long without a sign of success. That
/// leaves room for several hangs of the phone service in a row, with init's
/// growing pauses.
const WISH: u64 = 60 * SECOND;
/// "No call" for this long, with a modem, is no longer a service that has just
/// been started.
const SURE: u64 = 5 * SECOND;
/// Input ignored after a call takes or leaves the screen, so that a press
/// meant for what was there before does nothing.
const GUARD: u64 = 400 * MS;
const REPEAT_AFTER: u64 = 450 * MS;
const REPEAT_EVERY: u64 = 90 * MS;
/// A lost key-up must not scroll for ever.
const REPEAT_LIMIT: u64 = 8 * SECOND;
const NOTICE: u64 = 5 * SECOND;
const SLEEP: u64 = 60 * SECOND;
const SLEEP_LOCKED: u64 = 10 * SECOND;
const SLEEP_IN_CALL: u64 = 30 * SECOND;
const ENDED: u64 = 5 * SECOND;
/// How long dialling or ending goes on before the screen says so.
const PATIENCE: u64 = 5 * SECOND;
const POLL_IN_CALL: u64 = 5 * SECOND;
const POLL: u64 = 60 * SECOND;
/// Movement that turns a touch into scrolling.
const SLOP: i32 = 14;

const INTERVALS: [u16; 8] = [15, 30, 60, 120, 240, 480, 720, 1440];

/// The location service refuses more with `Full`.
const MAX_RECIPIENTS: usize = 10;

/// Both what a control does and which control it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    OpenPhone,
    OpenMessages,
    OpenContacts,
    OpenSettings,
    OpenDialler,
    OpenZone,
    OpenLocation,
    OpenRecipients,
    Lock,
    Unlock,
    LockDial,
    Back,
    Yes,
    Reload(Topic),
    /// An on-screen key standing for a physical one.
    Key(u16),
    Mode,
    Field(u8),
    Next,
    Dial(String),
    DialTyped,
    SaveTyped,
    Answer,
    HangUp,
    CloseCall,
    TonePad,
    Tone(u8),
    CallRow(Id),
    Thread(String),
    NewMessage,
    TypeNumber,
    Write(String),
    Bubble(Id),
    Send,
    Person(Who),
    NewContact,
    Add(String),
    Edit(Id),
    SaveContact,
    AskDelete(Id),
    AskDeleteThread(String),
    Tick(Id),
    SetLanguage,
    SetSize,
    OpenAppearance,
    SetTheme(Theme),
    Set24,
    Zone(i16),
    SaveZone,
    NextInterval,
    AskShare,
    ShareNow,
    StopSharing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Who {
    Contact(Id),
    Number(String),
    /// A number reached from its conversation.
    Thread(String),
}

#[derive(Clone, Debug)]
pub struct EditContact {
    pub id: Id,
    pub name: Editor,
    pub number: Editor,
    before: (String, String),
    pub bad_name: bool,
    pub bad_number: bool,
}

impl EditContact {
    fn new(id: Id, name: &str, number: &str, language: Language) -> Self {
        Self {
            id,
            name: Editor::new(Kind::Name, MAX_NAME_CHARS, name, language),
            number: Editor::new(Kind::Number, MAX_NUMBER_CHARS, number, language),
            before: (name.into(), number.into()),
            bad_name: false,
            bad_number: false,
        }
    }

    fn changed(&self) -> bool {
        (self.name.text(), self.number.text()) != self.before
    }
}

/// Sharing as chosen on the screen, not yet in force.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub recipients: Vec<Id>,
    pub interval: u16,
    pub changed: bool,
}

#[derive(Clone, Debug)]
pub enum Ask {
    DeleteContact(Id, String),
    DeleteThread(String),
    Discard {
        home: bool,
    },
    Share(Choice),
    /// Saving a new number for someone who receives the location.
    NewNumber(Contact),
    /// Afterwards: whom to share with again, and how it was before.
    ShareAgain(Id, Sharing),
    /// Not a question: news that stored data was damaged.
    Recovered,
}

#[derive(Clone, Debug)]
pub enum Screen {
    Home,
    Phone,
    Dialler(Editor),
    Messages,
    Conversation { number: String, editor: Editor },
    TypeNumber(Editor),
    Contacts { writing: bool },
    Person(Who),
    EditContact(EditContact),
    Confirm(Ask),
    Settings,
    Appearance,
    TimeZone(i16),
    Location(Choice),
    Recipients,
}

#[derive(Clone, Debug)]
pub struct Page {
    pub screen: Screen,
    focus: Option<Act>,
    /// Place of the focus in the list, for when its entry disappears.
    place: usize,
    /// Pixels from the top or, in a conversation, from the end.
    scroll: i32,
}

impl Page {
    fn new(screen: Screen) -> Self {
        Self {
            screen,
            focus: None,
            place: 0,
            scroll: 0,
        }
    }
}

#[derive(Debug)]
pub struct Notice {
    pub text: String,
    pub bad: bool,
    until: u64,
}

/// A call asked for but not yet reported by the phone service.
#[derive(Debug)]
pub struct Attempt {
    pub number: String,
    /// The reason, or `Some(None)` if nobody answered the request.
    pub failed: Option<Option<Fault>>,
    accepted: bool,
}

/// What the data service says about the stored data.
#[derive(Clone, Copy, Debug, Default)]
pub struct Health {
    recovered: bool,
    pub messages_full: bool,
    home_country: Option<u16>,
}

#[derive(Debug)]
struct Hold {
    act: Act,
    since: u64,
}

#[derive(Debug)]
struct Touch {
    start: (i32, i32),
    act: Option<Act>,
    /// Scroll position when the touch began, if it may scroll.
    scroll: Option<i32>,
    dragging: bool,
}

#[derive(Debug, Default)]
struct Pointer {
    x: i32,
    y: i32,
    /// Button change not yet applied; it waits for the position in its frame.
    change: Option<bool>,
}

impl Entry for Contact {
    fn same(&self, other: &Self) -> bool {
        self.id == other.id
    }
}
impl Entry for Message {
    fn same(&self, other: &Self) -> bool {
        self.id == other.id
    }
}
impl Entry for CallRecord {
    fn same(&self, other: &Self) -> bool {
        self.id == other.id
    }
}
impl Entry for Thread {
    fn same(&self, other: &Self) -> bool {
        self.number == other.number
    }
}

/// What is on the screen, for tests and tools.
#[derive(Clone, Debug)]
pub struct Description {
    pub screen: &'static str,
    pub focus: Option<Rect>,
    /// Everything that can be touched now: wording, the part in sight, and all
    /// of it.
    pub targets: Vec<(String, Rect, Rect)>,
    pub texts: Vec<String>,
    /// Fixed wording that was shortened to fit. Should always be empty.
    pub cut: Vec<String>,
    /// Everything that was shortened, in full.
    pub shortened: Vec<String>,
}

/// How a call that shall end began, or that it was answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Began {
    Dialled,
    Incoming,
    Answered,
}

/// The user pressed End or Decline, and the call is not known to be over.
#[derive(Clone, Debug)]
pub(crate) struct Wish {
    pub(crate) number: String,
    began: Began,
    /// Length of the call at the press.
    pub(crate) talked: Option<u64>,
    until: u64,
    /// The phone service did not take the press.
    pub(crate) held_up: bool,
    pub(crate) given_up: bool,
    /// Not asked again before this.
    again: u64,
    /// Look at the call again once `again` has come.
    look: bool,
}

/// The phone service reports no call, but not how the last one ended.
#[derive(Clone, Copy, Debug)]
struct Gone {
    since: u64,
    /// Without interruption, and with a modem to ask.
    sure_since: Option<u64>,
}

pub struct App {
    pub(crate) width: i32,
    pub(crate) height: i32,
    /// Monotonic nanoseconds.
    pub(crate) now: u64,
    /// Unix seconds.
    pub(crate) wall: u64,

    link: Link,
    feeds: [Feed; 9],
    settings: Option<Settings>,
    pub(crate) saved_settings: Option<Settings>,
    sent_settings: Option<Settings>,
    pub(crate) counts: Option<(u32, u32)>,
    pub(crate) network: Option<Network>,
    pub(crate) health: Health,
    /// The news of damaged data has been closed, whether or not the data
    /// service could be told.
    recovery_seen: bool,
    recovery_shown: u64,
    pub(crate) sharing: Option<Sharing>,
    pub(crate) sharing_fault: Option<Fault>,
    /// Someone whose new number is being saved, with sharing as it was. True
    /// once it is saved.
    renumbered: Option<(Id, Sharing, bool)>,
    pub(crate) contacts: Paged<Contact>,
    pub(crate) threads: Paged<Thread>,
    pub(crate) calls: Paged<CallRecord>,
    pub(crate) messages: Paged<Message>,
    messages_of: String,
    /// What was last marked as seen, and the earliest time to repeat it.
    marked: Option<(DataRequest, u64)>,

    stack: Vec<Page>,
    drafts: Vec<(String, String)>,
    pub(crate) notice: Option<Notice>,

    pub(crate) call: CallState,
    /// An ended call the user has closed, until the service reports another.
    closed: Option<CallState>,
    pub(crate) attempt: Option<Attempt>,
    pub(crate) tones: String,
    pub(crate) tone_pad: bool,
    call_since: u64,
    wish: Option<Wish>,
    gone: Option<Gone>,
    /// Seconds talked, while an ending call is not yet over.
    pub(crate) talked: Option<u64>,
    call_page: Page,
    phone_checked: u64,

    pub(crate) screen_on: bool,
    pub(crate) locked: bool,
    lock_page: Page,
    /// Whether the last input was a touch, which brings up on-screen keys.
    pub(crate) touching: bool,
    active_at: u64,
    guard: u64,
    /// The key pressed last, and until when pressing it again does nothing.
    last_key: u16,
    again: Option<(u16, u64)>,
    /// What could be touched before the call screen last changed, and until
    /// when a touch there may have been meant for it.
    before: (Vec<(Rect, Act)>, u64),
    dark_since: u64,
    held: Vec<u16>,
    shift: bool,
    repeat: Option<(u16, u64, u64)>,
    zero: Option<u64>,
    hold: Option<Hold>,
    pointer: Pointer,
    touch: Option<Touch>,
    /// Whether scrolling follows the focus or a finger.
    follow: bool,

    view: View,
    drawn: Option<Vec<Op>>,
    cache: Cache,
}

fn is_live(call: &CallState) -> bool {
    !matches!(call, CallState::Idle | CallState::Ended { .. })
}

/// The number of a live call, empty if it is withheld.
fn party(call: &CallState) -> Option<&str> {
    match call {
        CallState::Idle | CallState::Ended { .. } => None,
        CallState::Dialing { number }
        | CallState::Ringing { number }
        | CallState::Incoming { number }
        | CallState::Active { number, .. }
        | CallState::Ending { number } => Some(number),
    }
}

fn new_editor(kind: Kind, text: &str, language: Language) -> Editor {
    let max = match kind {
        Kind::Number => MAX_NUMBER_CHARS,
        Kind::Name => MAX_NAME_CHARS,
        Kind::Text => MAX_TEXT_CHARS,
    };
    Editor::new(kind, max, text, language)
}

impl App {
    /// `width` and `height` are the display's size in pixels.
    pub fn new(width: u32, height: u32) -> Self {
        let mut app = Self {
            width: width.clamp(1, 8192) as i32,
            height: height.clamp(1, 8192) as i32,
            now: 0,
            wall: 0,
            link: Link::default(),
            feeds: [Feed::default(); 9],
            settings: None,
            saved_settings: None,
            sent_settings: None,
            counts: None,
            network: None,
            health: Health::default(),
            recovery_seen: false,
            recovery_shown: 0,
            sharing: None,
            sharing_fault: None,
            renumbered: None,
            contacts: Paged::default(),
            threads: Paged::default(),
            calls: Paged::default(),
            messages: Paged::default(),
            messages_of: String::new(),
            marked: None,
            stack: alloc::vec![Page::new(Screen::Home)],
            drafts: Vec::new(),
            notice: None,
            call: CallState::Idle,
            closed: None,
            attempt: None,
            tones: String::new(),
            tone_pad: false,
            call_since: 0,
            wish: None,
            gone: None,
            talked: None,
            call_page: Page::new(Screen::Home),
            phone_checked: 0,
            screen_on: true,
            locked: false,
            lock_page: Page::new(Screen::Home),
            touching: false,
            active_at: 0,
            guard: 0,
            last_key: 0,
            again: None,
            before: (Vec::new(), 0),
            dark_since: 0,
            held: Vec::new(),
            shift: false,
            repeat: None,
            zero: None,
            hold: None,
            pointer: Pointer::default(),
            touch: None,
            follow: true,
            view: View::default(),
            drawn: None,
            cache: Cache::default(),
        };
        for topic in [
            Topic::Phone,
            Topic::Settings,
            Topic::Counts,
            Topic::Sharing,
            Topic::Contacts,
            Topic::Health,
        ] {
            app.feeds[topic as usize].refresh();
        }
        app.settle();
        app
    }

    // What the program around the interface calls

    /// Tells the time: monotonic nanoseconds and Unix seconds, or
    /// `UNKNOWN_TIME`. Call this before anything else after each wake-up, and `input` next.
    pub fn advance(&mut self, monotonic: u64, wall: u64) {
        // Three centuries is enough, and leaves room to add any delay.
        self.now = self.now.max(monotonic.min(u64::MAX / 2));
        self.wall = wall;
        while let Some(ticket) = self.link.overdue(self.now) {
            self.answer(ticket, Err(None));
        }
        self.run_timers();
        self.settle();
    }

    /// Monotonic time by which `advance` should next be called.
    pub fn deadline(&self) -> Option<u64> {
        // Lists nobody is looking at wait until they are opened.
        let shown = Topic::ALL.into_iter().filter(|t| self.is_shown(*t));
        let feeds = shown.filter_map(|t| self.feed(t).deadline());
        let field = self.page_field().and_then(Editor::deadline);
        let mut next: Vec<u64> = feeds.chain(field).chain(self.link.deadline()).collect();
        next.extend(self.notice.as_ref().map(|n| n.until));
        next.extend(self.repeat.map(|r| r.1));
        next.extend(self.zero);
        if let Some(wish) = self.wish.as_ref().filter(|w| !w.given_up) {
            next.push(wish.until);
            next.extend(wish.look.then_some(wish.again));
        }
        next.extend(self.gone_check());
        // The hold shows its progress in tenths.
        next.extend(self.hold.as_ref().map(|_| self.now + HOLD / 10));
        next.extend([self.phone_checked + self.poll_interval()]);
        next.extend(self.to_mark().and_then(|r| self.mark_wait(&r)));
        if self.screen_on {
            // Without a clock on the screen nothing changes with the minute.
            next.extend(is_known(self.wall).then(|| self.now + (60 - self.wall % 60) * SECOND));
            next.extend(self.sleep_after().map(|s| self.active_at + s));
            if self.closes_itself() {
                next.push(self.call_since + ENDED);
            }
            if self.takes_time() && !self.is_slow() {
                next.push(self.call_since + PATIENCE);
            }
            if let (true, CallState::Active { since, .. }) = (self.in_call_screen(), &self.call)
                && self.wish_shown().is_none()
            {
                next.push(self.now + SECOND - self.now.saturating_sub(*since) % SECOND);
            }
        }
        next.into_iter().map(|t| t.max(self.now)).min()
    }

    /// Handles events in the order they came from the kernel.
    /// Call it after every `advance`, with nothing if nothing happened.
    pub fn input(&mut self, events: &[InputEvent]) {
        for event in events {
            match (event.kind, event.code) {
                (0, _) => self.apply_pointer(),
                (1, keys::TOUCH | 330) => {
                    // Two changes in one frame would otherwise lose a tap.
                    if self.pointer.change.is_some_and(|c| c != (event.value != 0)) {
                        self.apply_pointer();
                    }
                    self.pointer.change = Some(event.value != 0);
                }
                (1, code) => match event.value {
                    0 => self.key_up(code),
                    // Repeats are timed here, the same for every keyboard.
                    // A lost release must not keep a call going.
                    1 if !self.held.contains(&code)
                        || (code == keys::END && self.in_call_screen()) =>
                    {
                        self.key_down(code);
                    }
                    _ => {}
                },
                (3, 0) => self.pointer.x = event.value,
                (3, 1) => self.pointer.y = event.value,
                _ => {}
            }
        }
        self.run_press_timers();
        self.settle();
    }

    /// Handles `abi::notify` bits from services.
    pub fn notified(&mut self, bits: u64) {
        for (bit, topics) in [
            (
                notify::CALLS_CHANGED,
                &[Topic::Phone, Topic::Counts, Topic::Calls][..],
            ),
            (
                notify::MESSAGES_CHANGED,
                &[Topic::Counts, Topic::Messages, Topic::Threads],
            ),
            (notify::NETWORK_CHANGED, &[Topic::Phone]),
            (notify::CONTACTS_CHANGED, &[Topic::Contacts, Topic::Sharing]),
            (notify::SETTINGS_CHANGED, &[Topic::Settings]),
            (notify::SHARING_CHANGED, &[Topic::Sharing]),
            (notify::HEALTH_CHANGED, &[Topic::Health]),
        ] {
            if bits & bit != 0 {
                topics.iter().for_each(|t| self.refresh(*t));
            }
        }
        self.settle();
    }

    /// Takes the next request to carry to a service. Take them all.
    pub fn next_request(&mut self) -> Option<Outgoing> {
        // The call may have changed while this waited, so look first.
        if self.link.drop_stale(self.now) {
            self.hold_up_wish();
            self.refresh(Topic::Phone);
            self.settle();
        }
        self.link.take(self.now)
    }

    /// Hands back the answer to a request, or that there was none.
    pub fn reply(&mut self, ticket: u32, reply: Result<Reply, Unreachable>) {
        self.answer(ticket, outcome(reply));
        self.settle();
    }

    /// Draws what changed since the last call and returns where. `stride` is
    /// pixels per row. The buffer must keep its contents between calls.
    pub fn render(&mut self, pixels: &mut [u32], stride: usize) -> Vec<Rect> {
        let bounds = Rect::new(0, 0, self.width, self.height);
        if stride < self.width as usize {
            return Vec::new();
        }
        let dirty = match &self.drawn {
            Some(old) => changes(old, &self.view.ops),
            None => alloc::vec![bounds],
        };
        let mut canvas = Canvas {
            pixels,
            stride,
            bounds,
        };
        for &region in &dirty {
            for op in &self.view.ops {
                canvas.draw(op, region, &mut self.cache);
            }
        }
        if !dirty.is_empty() || self.drawn.is_none() {
            self.drawn = Some(self.view.ops.clone());
        }
        dirty
    }

    /// Makes the next `render` draw everything, as after losing the buffer.
    pub fn invalidate(&mut self) {
        self.drawn = None;
    }

    /// False when the display could be switched off.
    pub fn is_screen_on(&self) -> bool {
        self.screen_on
    }

    pub fn describe(&self) -> Description {
        let screen = if !self.screen_on {
            "off"
        } else if self.in_call_screen() {
            match (&self.attempt, &self.call) {
                _ if self.wish_failed() => "not-ended",
                _ if self.wish_shown().is_some() => "ending",
                (Some(a), _) if a.failed.is_some() => "call-failed",
                (Some(_), _) | (_, CallState::Dialing { .. }) => "dialing",
                (_, CallState::Ringing { .. }) => "ringing",
                (_, CallState::Incoming { .. }) => "incoming",
                (_, CallState::Active { .. }) => "active",
                (_, CallState::Ending { .. }) => "ending",
                _ => "ended",
            }
        } else if self.locked {
            "lock"
        } else {
            match &self.top().screen {
                Screen::Home => "home",
                Screen::Phone => "phone",
                Screen::Dialler(_) => "dialler",
                Screen::Messages => "messages",
                Screen::Conversation { .. } => "conversation",
                Screen::TypeNumber(_) => "type-number",
                Screen::Contacts { writing: false } => "contacts",
                Screen::Contacts { writing: true } => "pick-contact",
                Screen::Person(_) => "person",
                Screen::EditContact(_) => "edit-contact",
                Screen::Confirm(_) => "confirm",
                Screen::Settings => "settings",
                Screen::Appearance => "appearance",
                Screen::TimeZone(_) => "time-zone",
                Screen::Location(_) => "location",
                Screen::Recipients => "recipients",
            }
        };
        let focus = self.active_page().focus.as_ref();
        Description {
            screen,
            focus: self
                .view
                .items
                .iter()
                .find(|i| i.focusable && Some(&i.act) == focus)
                .map(|i| self.seen(i)),
            targets: self
                .view
                .items
                .iter()
                .map(|i| (i.label.clone(), self.seen(i), i.rect))
                .filter(|t| !t.1.is_empty())
                .collect(),
            texts: self.view.said.clone(),
            cut: self.view.cut.clone(),
            shortened: self.view.shortened.clone(),
        }
    }

    // Facts the screens read

    pub(crate) fn settings(&self) -> Settings {
        self.settings.unwrap_or(Settings {
            language: Language::English,
            large_text: true,
            theme: Theme::Light,
            clock_24h: true,
            utc_offset_minutes: 0,
        })
    }

    fn s(&self, s: S) -> &'static str {
        s.get(self.settings().language)
    }

    /// `None` while the time is not known.
    pub(crate) fn local_now(&self) -> Option<Moment> {
        is_known(self.wall).then(|| time::local(self.wall, self.settings().utc_offset_minutes))
    }

    pub(crate) fn feed(&self, topic: Topic) -> &Feed {
        &self.feeds[topic as usize]
    }

    pub(crate) fn waiting(&self, test: impl Fn(&Purpose) -> bool) -> bool {
        self.link.is_waiting(test)
    }

    pub(crate) fn top(&self) -> &Page {
        // The home page is never removed.
        &self.stack[self.stack.len() - 1]
    }

    fn top_mut(&mut self) -> &mut Page {
        let last = self.stack.len() - 1;
        &mut self.stack[last]
    }

    pub(crate) fn contact(&self, id: Id) -> Option<&Contact> {
        self.contacts.items.iter().find(|c| c.id == id)
    }

    pub(crate) fn contact_for(&self, number: &str) -> Option<&Contact> {
        if check::number(number).is_err() {
            return None;
        }
        let (all, home) = (&self.contacts.items, self.health.home_country);
        all.iter()
            .find(|c| c.number == number)
            .or_else(|| all.iter().find(|c| same_line(&c.number, number, home)))
    }

    pub(crate) fn contact_of(&self, who: &Who) -> Option<&Contact> {
        match who {
            Who::Contact(id) => self.contact(*id),
            Who::Number(n) | Who::Thread(n) => self.contact_for(n),
        }
    }

    /// A contact's name, a sender's own name, a number, or "Unknown".
    pub(crate) fn name_of(&self, number: &str) -> String {
        if number.is_empty() {
            return self.s(S::Unknown).into();
        }
        self.contact_for(number)
            .map_or_else(|| number::pretty(number), |c| c.name.clone())
    }

    /// What stands in the way of calls, as last known. Only ever shown:
    /// nothing may refuse to dial because of it.
    pub(crate) fn trouble(&self) -> Option<S> {
        if self.feed(Topic::Phone).failed {
            return Some(S::PhoneDown);
        }
        let network = self.network?;
        strings::registration(network.registration)
            .or_else(|| (network.bars == 0).then_some(S::NoService))
    }

    pub(crate) fn sharing_unsure(&self) -> bool {
        self.feed(Topic::Sharing).is_down() && self.sharing.is_none()
    }

    pub(crate) fn chosen_recipients(&self) -> &[Id] {
        self.stack
            .iter()
            .rev()
            .find_map(|p| match &p.screen {
                Screen::Location(c) => Some(&c.recipients[..]),
                _ => None,
            })
            .unwrap_or(&[])
    }

    pub(crate) fn pressed(&self, act: &Act) -> bool {
        self.touch
            .as_ref()
            .is_some_and(|t| !t.dragging && t.act.as_ref() == Some(act))
    }

    /// Percentage of a hold that has passed.
    pub(crate) fn hold_part(&self, act: &Act) -> Option<i32> {
        let hold = self.hold.as_ref().filter(|h| h.act == *act)?;
        let tenths = (self.now - hold.since) * 10 / HOLD;
        Some((tenths * 10).min(100) as i32)
    }

    pub(crate) fn in_call_screen(&self) -> bool {
        self.attempt.is_some()
            || self.wish_failed()
            || (self.call != CallState::Idle && self.closed.as_ref() != Some(&self.call))
    }

    /// On a locked phone, call buttons have to be held.
    pub(crate) fn call_guarded(&self) -> bool {
        self.locked
            && matches!(self.call, CallState::Incoming { .. })
            && self.attempt.is_none()
            && self.wish_shown().is_none()
    }

    /// A wish that the call screen shows instead of the last known call.
    pub(crate) fn wish_shown(&self) -> Option<&Wish> {
        self.wish.as_ref().filter(|w| w.held_up)
    }

    pub(crate) fn wish_failed(&self) -> bool {
        self.wish.as_ref().is_some_and(|w| w.given_up)
    }

    /// The call screen can be left without knowing that the call is over.
    pub(crate) fn can_leave_call(&self) -> bool {
        self.call_unsure() || self.wish_failed()
    }

    pub(crate) fn call_unsure(&self) -> bool {
        self.feed(Topic::Phone).failed && self.attempt.is_none()
    }

    pub(crate) fn call_focus(&self) -> Option<Act> {
        Some(match (&self.attempt, &self.call) {
            _ if self.wish_shown().is_some() => Act::HangUp,
            (Some(a), _) if a.failed.is_some() => Act::CloseCall,
            (None, CallState::Incoming { .. }) => Act::Answer,
            (None, CallState::Ended { .. }) => Act::CloseCall,
            _ => Act::HangUp,
        })
    }

    // Time

    fn sleep_after(&self) -> Option<u64> {
        if !self.in_call_screen() {
            return Some(if self.locked { SLEEP_LOCKED } else { SLEEP });
        }
        match (&self.attempt, &self.call) {
            _ if self.wish_failed() => Some(SLEEP),
            _ if self.wish_shown().is_some() => None,
            (None, CallState::Active { .. }) => Some(SLEEP_IN_CALL),
            (None, CallState::Ended { .. }) => Some(SLEEP),
            (Some(a), _) if a.failed.is_some() => Some(SLEEP),
            _ => None,
        }
    }

    fn poll_interval(&self) -> u64 {
        // In case the phone service died without a word during a call.
        if self.in_call_screen() {
            POLL_IN_CALL
        } else {
            POLL
        }
    }

    /// Waiting for the network to start or end a call.
    fn takes_time(&self) -> bool {
        match (&self.attempt, &self.call) {
            _ if self.wish_failed() => false,
            _ if self.wish_shown().is_some() => true,
            (Some(a), _) => a.failed.is_none(),
            (None, call) => matches!(call, CallState::Dialing { .. } | CallState::Ending { .. }),
        }
    }

    pub(crate) fn is_slow(&self) -> bool {
        self.takes_time() && self.call_since + PATIENCE <= self.now
    }

    /// An ordinary end needs no reading, so it leaves by itself.
    fn closes_itself(&self) -> bool {
        match &self.call {
            CallState::Ended { reason, .. } => {
                self.attempt.is_none() && self.in_call_screen() && !strings::ended(*reason).1
            }
            _ => false,
        }
    }

    fn run_timers(&mut self) {
        let now = self.now;
        if let Some(editor) = self.page_field_mut() {
            editor.advance(now);
        }
        if self.notice.as_ref().is_some_and(|n| n.until <= now) {
            self.notice = None;
        }
        if self.phone_checked + self.poll_interval() <= now {
            self.phone_checked = now;
            self.refresh(Topic::Phone);
        }
        self.run_wish();
        if self.screen_on && self.closes_itself() && self.call_since + ENDED <= now {
            self.close_call();
        }
        if self.screen_on
            && self
                .sleep_after()
                .is_some_and(|s| self.active_at + s <= now)
        {
            self.sleep();
        }
    }

    /// What happens because something is still held down. Only sound once
    /// every release so far has been handled.
    fn run_press_timers(&mut self) {
        let now = self.now;
        if self.zero.is_some_and(|at| at <= now) {
            self.zero = None;
            if let Some(editor) = self.page_field_mut() {
                editor.hold_zero();
            }
        }
        if self.hold.as_ref().is_some_and(|h| h.since + HOLD <= now)
            && let Some(hold) = self.hold.take()
        {
            self.touch = None;
            self.active_at = now;
            self.act(hold.act);
        }
        if let Some((code, at, end)) = self.repeat
            && at <= now
        {
            self.repeat = (at < end).then_some((code, now + REPEAT_EVERY, end));
            self.active_at = now;
            self.press(code);
        }
    }

    fn sleep(&mut self) {
        self.release_all();
        self.screen_on = false;
        self.dark_since = self.now;
        if self.in_call_screen() {
            let active = matches!(self.call, CallState::Active { .. }) && self.attempt.is_none();
            // A call that may still be on must not be forgotten either.
            if active || self.wish_failed() {
                return;
            }
            self.close_call();
        }
        self.locked = true;
        self.lock_page = Page::new(Screen::Home);
        if let Some(editor) = self.page_field_mut() {
            editor.settle();
        }
    }

    fn wake(&mut self) {
        self.screen_on = true;
        self.active_at = self.now;
    }

    fn release_all(&mut self) {
        self.repeat = None;
        self.zero = None;
        self.hold = None;
        self.touch = None;
    }

    fn tell(&mut self, s: S, bad: bool) {
        self.tell_text(self.s(s).into(), bad);
    }

    fn tell_text(&mut self, text: String, bad: bool) {
        self.notice = Some(Notice {
            text,
            bad,
            until: self.now + NOTICE,
        });
    }

    // Requests and replies

    fn refresh(&mut self, topic: Topic) {
        self.feeds[topic as usize].refresh();
    }

    fn refresh_messages(&mut self) {
        for topic in [Topic::Counts, Topic::Messages, Topic::Threads] {
            self.refresh(topic);
        }
    }

    fn open_number(&self) -> Option<&str> {
        self.stack.iter().rev().find_map(|p| match &p.screen {
            Screen::Conversation { number, .. } => Some(number.as_str()),
            _ => None,
        })
    }

    /// Lists are only fetched while a screen that shows them is open.
    fn is_shown(&self, topic: Topic) -> bool {
        match topic {
            Topic::Messages => self.open_number().is_some(),
            Topic::Threads => self.has(|s| matches!(s, Screen::Messages)),
            Topic::Calls => self.has(|s| matches!(s, Screen::Phone)),
            _ => true,
        }
    }

    fn has(&self, test: impl Fn(&Screen) -> bool) -> bool {
        self.stack.iter().any(|p| test(&p.screen))
    }

    fn send(&mut self, request: Request, purpose: Purpose) -> u32 {
        self.link.send(request, purpose, self.now)
    }

    fn data(&mut self, request: DataRequest, purpose: Purpose) {
        self.send(Request::Data(request), purpose);
    }

    fn phone(&mut self, request: PhoneRequest, purpose: Purpose) {
        self.send(Request::Phone(request), purpose);
    }

    fn pump(&mut self) {
        let number: String = self.open_number().unwrap_or_default().into();
        if number != self.messages_of {
            self.messages_of = number;
            self.messages = Paged::default();
            self.feeds[Topic::Messages as usize] = Feed::default();
            self.refresh(Topic::Messages);
        }
        for topic in Topic::ALL {
            let shown = self.is_shown(topic);
            let feed = &mut self.feeds[topic as usize];
            if !shown || !feed.due(self.now) {
                continue;
            }
            if feed.stale && !feed.partial {
                feed.stale = false;
                match topic {
                    Topic::Contacts => self.contacts.restart(MAX_CONTACTS),
                    Topic::Threads => self.threads.restart(0),
                    Topic::Calls => self.calls.restart(0),
                    Topic::Messages => self.messages.restart(0),
                    _ => {}
                }
            }
            let request = match topic {
                Topic::Phone => Request::Phone(PhoneRequest::Status),
                Topic::Settings => Request::Data(DataRequest::GetSettings),
                Topic::Counts => Request::Data(DataRequest::Counts),
                Topic::Health => Request::Data(DataRequest::GetHealth),
                // The data service also knows whether sharing is on, so a dead
                // location service cannot hide it.
                Topic::Sharing if feed.failed && self.sharing.is_none() => {
                    Request::Data(DataRequest::GetSharing)
                }
                Topic::Sharing => Request::Location(LocationRequest::Status),
                Topic::Contacts => Request::Data(DataRequest::ListContacts {
                    offset: self.contacts.offset(),
                }),
                Topic::Threads => Request::Data(DataRequest::ListThreads {
                    offset: self.threads.offset(),
                }),
                Topic::Calls => Request::Data(DataRequest::ListCalls {
                    offset: self.calls.offset(),
                }),
                Topic::Messages => Request::Data(DataRequest::ListMessages {
                    number: self.messages_of.clone(),
                    offset: self.messages.offset(),
                }),
            };
            let ticket = self.send(request, Purpose::Load(topic));
            self.feeds[topic as usize].ticket = Some(ticket);
        }
        if let Some(request) = self.to_mark()
            && self.mark_wait(&request).is_none()
        {
            // Not again at once, even if the service keeps saying otherwise.
            self.marked = Some((request.clone(), self.now + 5 * SECOND));
            let purpose = match &request {
                DataRequest::MarkRead { number } => Purpose::MarkRead(number.clone()),
                _ => Purpose::MarkSeen,
            };
            self.data(request, purpose);
        }
    }

    /// What tells the service that the user is looking at something still
    /// marked as new.
    fn to_mark(&self) -> Option<DataRequest> {
        if !self.screen_on || self.locked || self.in_call_screen() {
            return None;
        }
        match &self.top().screen {
            Screen::Conversation { number, .. } => {
                let unread = |m: &Message| m.state == MessageState::ReceivedUnread;
                let any = *number == self.messages_of && self.messages.items.iter().any(unread);
                any.then(|| DataRequest::MarkRead {
                    number: number.clone(),
                })
            }
            Screen::Phone => (self.feed(Topic::Calls).loaded
                && self.calls.items.iter().any(|c| c.unseen))
            .then_some(DataRequest::MarkCallsSeen),
            _ => None,
        }
    }

    /// When to repeat a request that was just made. Others need not wait.
    fn mark_wait(&self, request: &DataRequest) -> Option<u64> {
        let (last, again) = self.marked.as_ref()?;
        (last == request && *again > self.now).then_some(*again)
    }

    fn answer(&mut self, ticket: u32, outcome: Outcome) {
        let Some(purpose) = self.link.settle(ticket) else {
            return;
        };
        let to_phone = matches!(
            purpose,
            Purpose::Load(Topic::Phone)
                | Purpose::Dial
                | Purpose::Answer
                | Purpose::HangUp
                | Purpose::Tone
                | Purpose::Dismiss
        );
        // It may have been restarted, and then "no call" means nothing yet.
        if to_phone
            && outcome == Err(None)
            && let Some(gone) = &mut self.gone
        {
            gone.sure_since = None;
        }
        match purpose {
            Purpose::Load(topic) => self.loaded(topic, ticket, outcome),
            Purpose::SetSettings => self.settings_answered(outcome),
            Purpose::MarkRead(number) => {
                if outcome.is_ok() {
                    // Another conversation may be open by now.
                    if number == self.messages_of {
                        for m in &mut self.messages.items {
                            if m.state == MessageState::ReceivedUnread {
                                m.state = MessageState::ReceivedRead;
                            }
                        }
                    }
                    self.marked = None;
                    self.refresh_messages();
                }
            }
            Purpose::MarkSeen => {
                if outcome.is_ok() {
                    self.refresh(Topic::Counts);
                    // Seen now; the list itself has not changed.
                    self.calls.items.iter_mut().for_each(|c| c.unseen = false);
                }
            }
            Purpose::SaveContact => {
                self.refresh(Topic::Sharing);
                match (&outcome, &mut self.renumbered) {
                    (Ok(_), Some((.., saved))) => *saved = true,
                    _ => self.renumbered = None,
                }
                self.contact_saved(outcome);
            }
            Purpose::DeleteContact => {
                self.refresh(Topic::Contacts);
                self.refresh(Topic::Sharing);
                self.deleted(outcome.is_ok(), |s| {
                    matches!(s, Screen::Person(Who::Contact(_)))
                });
            }
            Purpose::DeleteThread(number) => {
                self.refresh_messages();
                self.deleted(outcome.is_ok(), |s| match s {
                    Screen::Person(Who::Thread(n)) | Screen::Conversation { number: n, .. } => {
                        *n == number
                    }
                    _ => false,
                });
            }
            Purpose::Dial => {
                self.refresh(Topic::Phone);
                if let Some(attempt) = &mut self.attempt {
                    match outcome {
                        Ok(_) => attempt.accepted = true,
                        Err(fault) => {
                            attempt.failed = Some(fault);
                            self.new_call_phase();
                        }
                    }
                } else if matches!(outcome, Err(Some(_))) {
                    // Cancelled meanwhile, and there never was a call.
                    self.drop_wish();
                }
            }
            Purpose::HangUp => {
                self.refresh(Topic::Phone);
                match outcome {
                    Ok(_) => {}
                    // It went away, or is new and does not know the call yet.
                    Err(None | Some(Fault::WrongState)) => self.hold_up_wish(),
                    Err(Some(_)) => {
                        self.drop_wish();
                        if self.in_call_screen() {
                            self.tell(S::CallAction, true);
                        }
                    }
                }
            }
            Purpose::Answer | Purpose::Tone => {
                self.refresh(Topic::Phone);
                // Too late is no failure: the call has already moved on.
                if !matches!(outcome, Ok(_) | Err(Some(Fault::WrongState))) && self.in_call_screen()
                {
                    self.tell(S::CallAction, true);
                }
            }
            Purpose::Acknowledge => self.refresh(Topic::Health),
            Purpose::Dismiss => {}
            Purpose::Send { number, text } => self.sent(number, text, outcome),
            Purpose::Retry(_) => {
                self.refresh(Topic::Messages);
                self.refresh(Topic::Threads);
                if let Err(fault) = outcome {
                    self.tell_why(fault);
                }
            }
            Purpose::Configure => {
                self.refresh(Topic::Sharing);
                if matches!(self.top().screen, Screen::Confirm(Ask::Share(_))) {
                    self.pop();
                }
                match outcome {
                    Ok(_) => {
                        for page in &mut self.stack {
                            if let Screen::Location(c) = &mut page.screen {
                                c.changed = false;
                            }
                        }
                        self.tell(S::SharingStarted, false);
                    }
                    Err(None) => self.tell(S::SharingUnclear, true),
                    Err(Some(Fault::Full)) => self.tell(S::TooManyPeople, true),
                    Err(_) => self.tell(S::SharingFailed, true),
                }
            }
            Purpose::Revoke => {
                self.refresh(Topic::Sharing);
                match outcome {
                    Ok(_) => {
                        for page in &mut self.stack {
                            if let Screen::Location(c) = &mut page.screen {
                                c.changed = false;
                            }
                        }
                        self.tell(S::SharingStopped, false);
                    }
                    Err(_) => self.tell(S::StopFailed, true),
                }
            }
            Purpose::ShareNow => {
                self.refresh(Topic::Sharing);
                match outcome {
                    Ok(_) => self.tell(S::SharedNow, false),
                    Err(Some(Fault::NotFound)) => self.tell(S::NoFix, true),
                    Err(_) => self.tell(S::ShareNowFailed, true),
                }
            }
        }
    }

    fn contact_saved(&mut self, outcome: Outcome) {
        match outcome {
            Ok(_) => {
                if matches!(self.top().screen, Screen::EditContact(_)) {
                    self.pop();
                }
                self.refresh(Topic::Contacts);
                self.tell(S::Saved, false);
            }
            Err(None) => {
                self.refresh(Topic::Contacts);
                self.tell(S::SaveUnsure, true);
            }
            Err(Some(Fault::Full)) => self.tell(S::ContactsFull, true),
            Err(_) => self.tell(S::SaveFailed, true),
        }
    }

    fn tell_why(&mut self, fault: Option<Fault>) {
        let why = strings::pick(strings::why(fault), self.settings().language);
        self.tell_text(why.into(), true);
    }

    /// Closes the question and, on success, what it was about.
    fn deleted(&mut self, ok: bool, about: impl Fn(&Screen) -> bool) {
        let asking = matches!(
            self.top().screen,
            Screen::Confirm(Ask::DeleteContact(..) | Ask::DeleteThread(_))
        );
        if asking {
            self.pop();
        }
        if ok {
            while asking && self.stack.len() > 1 && about(&self.top().screen) {
                self.stack.pop();
            }
            self.tell(S::Deleted, false);
        } else {
            self.tell(S::DeleteFailed, true);
        }
    }

    fn sent(&mut self, number: String, text: String, outcome: Outcome) {
        self.refresh(Topic::Messages);
        self.refresh(Topic::Threads);
        match outcome {
            Ok(_) => {
                let language = self.settings().language;
                let home = self.health.home_country;
                self.drafts
                    .retain(|d| !same_line(&d.0, &number, home) || d.1 != text);
                for page in &mut self.stack {
                    if let Screen::Conversation { number: n, editor } = &mut page.screen
                        && same_line(n, &number, home)
                        && editor.text() == text
                    {
                        *editor = new_editor(Kind::Text, "", language);
                        page.scroll = 0;
                    }
                }
            }
            Err(None) => self.tell(S::SendUnsure, true),
            Err(Some(fault)) => {
                let language = self.settings().language;
                let why = strings::pick(strings::why(Some(fault)), language);
                let kept = self.s(S::SendFailed);
                self.tell_text(alloc::format!("{why} {kept}"), true);
            }
        }
    }

    fn settings_answered(&mut self, outcome: Outcome) {
        if outcome.is_ok() {
            self.saved_settings = self.sent_settings.take();
            if self.settings != self.saved_settings {
                self.store_settings();
            }
        } else {
            self.settings = self.saved_settings;
            self.refresh(Topic::Settings);
            self.tell(S::SettingsFailed, true);
        }
    }

    fn store_settings(&mut self) {
        if let Some(settings) = self.settings
            && !self.waiting(|p| *p == Purpose::SetSettings)
        {
            self.sent_settings = Some(settings);
            self.data(DataRequest::SetSettings { settings }, Purpose::SetSettings);
        }
    }

    fn change_settings(&mut self, change: impl FnOnce(&mut Settings)) {
        // Unknown settings would be overwritten with guesses.
        if self.saved_settings.is_some()
            && let Some(settings) = &mut self.settings
        {
            change(settings);
            self.store_settings();
        }
    }

    fn loaded(&mut self, topic: Topic, ticket: u32, outcome: Outcome) {
        let at = topic as usize;
        if self.feeds[at].ticket != Some(ticket) {
            return;
        }
        self.feeds[at].ticket = None;
        if topic == Topic::Phone {
            self.phone_checked = self.now;
        }
        let mut done = true;
        let mut second_hand = false;
        match (topic, outcome) {
            (Topic::Settings, Ok(Reply::Data(DataReply::Settings(s))))
                if check::settings(&s).is_ok() =>
            {
                if !self.waiting(|p| *p == Purpose::SetSettings) {
                    self.settings = Some(s);
                    self.saved_settings = Some(s);
                }
            }
            (Topic::Counts, Ok(Reply::Data(DataReply::Counts { unread, missed }))) => {
                self.counts = Some((unread, missed));
            }
            (
                Topic::Health,
                Ok(Reply::Data(DataReply::Health {
                    recovered,
                    messages_full,
                    home_country,
                })),
            ) => {
                self.recovery_seen &= recovered;
                self.health = Health {
                    recovered,
                    messages_full,
                    home_country,
                };
            }
            (Topic::Phone, Ok(Reply::Phone(PhoneReply::Status { call, network }))) => {
                self.network = Some(network);
                self.call_is(call);
            }
            (
                Topic::Sharing,
                Ok(Reply::Location(LocationReply::Status {
                    sharing,
                    last_fault,
                })),
            ) => {
                self.sharing_fault = last_fault;
                self.sharing_is(sharing);
            }
            (Topic::Sharing, Ok(Reply::Data(DataReply::Sharing(sharing)))) => {
                self.sharing_is(sharing);
                second_hand = true;
            }
            (Topic::Contacts, Ok(Reply::Data(DataReply::Contacts { total, items }))) => {
                done = self.contacts.add(total, items);
            }
            (Topic::Threads, Ok(Reply::Data(DataReply::Threads { total, items }))) => {
                done = self.threads.add(total, items);
            }
            (Topic::Calls, Ok(Reply::Data(DataReply::Calls { total, items }))) => {
                done = self.calls.add(total, items);
            }
            (Topic::Messages, Ok(Reply::Data(DataReply::Messages { total, items }))) => {
                done = self.messages.add(total, items);
            }
            _ => {
                self.feeds[at].fail(self.now);
                return;
            }
        }
        let feed = &mut self.feeds[at];
        if second_hand {
            // Keep asking the location service itself.
            feed.loaded = true;
            feed.fail(self.now);
        } else if done {
            feed.succeed();
            if topic == Topic::Sharing {
                self.offer_sharing_again();
            }
        } else {
            feed.partial = true;
        }
    }

    /// Once a new number is known to have ended sharing with someone.
    fn offer_sharing_again(&mut self) {
        // An answer from before the change proves nothing.
        if self.feeds[Topic::Sharing as usize].wanted {
            return;
        }
        if let Some((id, before, _)) = self.renumbered.take_if(|r| r.2)
            && let Some(now) = &self.sharing
            && !now.recipients.contains(&id)
            && matches!(
                self.top().screen,
                Screen::Person(_) | Screen::Contacts { .. }
            )
        {
            self.push(Screen::Confirm(Ask::ShareAgain(id, before)));
        }
    }

    fn sharing_is(&mut self, sharing: Sharing) {
        for page in &mut self.stack {
            if let Screen::Location(choice) = &mut page.screen
                && !choice.changed
            {
                choice.recipients.clone_from(&sharing.recipients);
                choice.interval = sharing.interval_minutes;
            }
        }
        self.sharing = Some(sharing);
    }

    // Calls

    fn call_is(&mut self, call: CallState) {
        if call == CallState::Idle && !self.surely_over() {
            return;
        }
        self.gone = None;
        let shown = self.in_call_screen();
        let wished = self.wish_shown().is_some();
        self.compare_wish(&call);
        // A live call is only closed for want of an answer, and here is one.
        if is_live(&call) || self.closed.as_ref().is_some_and(|c| *c != call) {
            self.closed = None;
        }
        let kind = core::mem::discriminant::<CallState>;
        // After a restart one call can follow another directly.
        let other = match (party(&self.call), party(&call)) {
            // The network may send the number a moment after the first ring.
            (Some(a), Some(b)) => !a.is_empty() && !self.is_same_party(a, b),
            _ => false,
        };
        let new = kind(&call) != kind(&self.call) || other || wished != self.wish_shown().is_some();
        self.talked = match (&self.call, &call) {
            (_, CallState::Ending { .. }) if self.wish.is_some() => {
                self.wish.as_ref().and_then(|w| w.talked)
            }
            (CallState::Active { since, .. }, CallState::Ending { .. }) => {
                Some(self.now.saturating_sub(*since) / SECOND)
            }
            (CallState::Ending { .. }, CallState::Ending { .. }) => self.talked,
            _ => None,
        };
        self.call = call;
        let live = self.call != CallState::Idle && self.closed.is_none();
        let mut replaced = false;
        if live || self.attempt.as_ref().is_some_and(|a| a.accepted) {
            replaced = self.attempt.take().is_some();
        }
        if new || replaced || shown != self.in_call_screen() {
            self.new_call_phase();
        }
    }

    /// Whether "no call" can be believed. The service says how a call ended
    /// before it says that there is none, except after it was restarted: then
    /// it first has to ask the modem.
    fn surely_over(&mut self) -> bool {
        if !is_live(&self.call) && self.wish.is_none() {
            return true;
        }
        let now = self.now;
        let modem = |n: &Network| n.registration != Registration::NoModem;
        let gone = self.gone.get_or_insert(Gone {
            since: now,
            sure_since: None,
        });
        if self.network.as_ref().is_some_and(modem) {
            let since = *gone.sure_since.get_or_insert(now);
            since + SURE <= now
        } else {
            gone.sure_since = None;
            self.wish.is_none() && gone.since + WISH <= now
        }
    }

    /// When to ask whether there is still no call.
    fn gone_check(&self) -> Option<u64> {
        let feed = self.feed(Topic::Phone);
        if feed.wanted || feed.ticket.is_some() {
            return None;
        }
        Some(self.gone?.sure_since? + SURE)
    }

    fn is_same_party(&self, a: &str, b: &str) -> bool {
        a == b || (!a.is_empty() && !b.is_empty() && same_line(a, b, self.health.home_country))
    }

    /// Keeps, repeats or drops the wish to end a call, now that the service
    /// reports `call`. It may only ever end the call it was made for.
    fn compare_wish(&mut self, call: &CallState) {
        let Some(mut wish) = self.wish.take() else {
            return;
        };
        // This is still the news from before the call was asked for.
        if self.waiting(|p| *p == Purpose::Dial) && !matches!(call, CallState::Incoming { .. }) {
            self.wish = Some(wish);
            return;
        }
        let (number, fits) = match call {
            CallState::Idle | CallState::Ended { .. } => (None, false),
            CallState::Dialing { number } | CallState::Ringing { number } => {
                (Some(number), wish.began == Began::Dialled)
            }
            CallState::Incoming { number } => {
                // The network sends it a moment after the first ring.
                if wish.number.is_empty() && !wish.held_up {
                    wish.number.clone_from(number);
                }
                (Some(number), wish.began == Began::Incoming)
            }
            CallState::Active { number, .. } | CallState::Ending { number } => (Some(number), true),
        };
        if !fits || !number.is_some_and(|n| self.is_same_party(n, &wish.number)) {
            self.drop_wish();
            return;
        }
        // Once given up, it takes another press.
        if wish.given_up {
            return;
        }
        if matches!(call, CallState::Active { .. }) {
            wish.began = Began::Answered;
        }
        if matches!(call, CallState::Ending { .. }) {
            wish.until = self.now + WISH;
            wish.held_up = false;
        } else if !self.waiting(|p| *p == Purpose::HangUp) {
            if self.now < wish.again {
                wish.look = true;
            } else {
                wish.again = self.now + SECOND;
                self.phone(PhoneRequest::HangUp, Purpose::HangUp);
            }
        }
        self.wish = Some(wish);
    }

    fn drop_wish(&mut self) {
        self.wish = None;
        self.link.withdraw(&Purpose::HangUp);
    }

    fn hold_up_wish(&mut self) {
        if let Some(wish) = self.wish.as_mut().filter(|w| !w.held_up) {
            wish.held_up = true;
            if self.in_call_screen() {
                self.new_call_phase();
            }
        }
    }

    fn run_wish(&mut self) {
        if self.gone_check().is_some_and(|at| at <= self.now) {
            self.refresh(Topic::Phone);
        }
        let Some(wish) = self.wish.as_mut().filter(|w| !w.given_up) else {
            return;
        };
        if wish.until <= self.now {
            (wish.given_up, wish.held_up) = (true, true);
            self.link.withdraw(&Purpose::HangUp);
            self.new_call_phase();
        } else if wish.look && wish.again <= self.now {
            wish.look = false;
            self.refresh(Topic::Phone);
        }
    }

    /// The call screen appeared, changed or went away.
    ///
    /// Only an incoming call that takes over the screen holds back all input.
    /// Otherwise a second press of the same key or place does nothing for a
    /// moment if its meaning changed. Ending a call is never held back.
    fn new_call_phase(&mut self) {
        let until = self.now + GUARD;
        let in_call = self.in_call_screen();
        let incoming = matches!(self.call, CallState::Incoming { .. });
        // A finger on End call stays there: the button does not move.
        let ending = self.touch.take().filter(|t| {
            in_call && t.act == Some(Act::HangUp) && !(incoming && self.attempt.is_none())
        });
        self.release_all();
        self.touch = ending;
        self.call_page = Page::new(Screen::Home);
        self.call_since = self.now;
        let taken_over = in_call && incoming && self.attempt.is_none();
        self.guard = if taken_over { until } else { 0 };
        // The view is still the one from before.
        let items = &self.view.items;
        let answering = items.iter().any(|i| i.act == Act::Answer);
        let dialling = self.attempt.as_ref().is_some_and(|a| a.failed.is_none());
        if answering || dialling || !in_call {
            self.again = Some((self.last_key, until));
        }
        let seen = items.iter().map(|i| (self.seen(i), i.act.clone()));
        self.before = (seen.collect(), until);
        if !matches!(self.call, CallState::Active { .. }) {
            self.tones.clear();
            self.tone_pad = false;
        }
        if self.in_call_screen() {
            self.wake();
            if let Some(editor) = self.page_field_mut() {
                editor.settle();
            }
        }
        self.active_at = self.now;
    }

    /// Asks for a call. Whether there seems to be a network is not
    /// considered: an emergency call must never be stopped by stale news.
    fn dial(&mut self, number: String) {
        if check::number(&number).is_err() {
            return self.tell(S::NotDialable, true);
        }
        if matches!(self.call, CallState::Ended { .. }) {
            self.closed = Some(self.call.clone());
        }
        self.notice = None;
        self.wish = None;
        self.attempt = Some(Attempt {
            number: number.clone(),
            failed: None,
            accepted: false,
        });
        self.new_call_phase();
        self.phone(PhoneRequest::Dial { number }, Purpose::Dial);
    }

    fn hang_up(&mut self) {
        let unsure = self.call_unsure();
        let cancelled = self.attempt.take().map(|a| a.number);
        let dialled = cancelled.is_some();
        self.wish_to_end(cancelled);
        if dialled {
            self.new_call_phase();
        } else if unsure {
            // Ask what there is before ending it.
            self.hold_up_wish();
            self.refresh(Topic::Phone);
            return;
        } else if self.waiting(|p| *p == Purpose::HangUp) {
            return;
        }
        self.phone(PhoneRequest::HangUp, Purpose::HangUp);
    }

    /// Remembers which call shall end: the one just dialled, or the one that
    /// the screen shows.
    fn wish_to_end(&mut self, dialled: Option<String>) {
        let mut talked = None;
        let (number, began) = match (dialled, self.wish.take(), &self.call) {
            (Some(number), ..) => (number, Began::Dialled),
            (None, Some(wish), _) => {
                talked = wish.talked;
                (wish.number, wish.began)
            }
            (None, None, CallState::Active { number, since }) => {
                talked = Some(self.now.saturating_sub(*since) / SECOND);
                (number.clone(), Began::Answered)
            }
            (None, None, CallState::Incoming { number }) => (number.clone(), Began::Incoming),
            (None, None, CallState::Ending { number }) => {
                talked = self.talked;
                let began = talked.map_or(Began::Dialled, |_| Began::Answered);
                (number.clone(), began)
            }
            (None, None, CallState::Dialing { number } | CallState::Ringing { number }) => {
                (number.clone(), Began::Dialled)
            }
            (None, None, CallState::Idle | CallState::Ended { .. }) => return,
        };
        self.wish = Some(Wish {
            number,
            began,
            talked,
            until: self.now + WISH,
            held_up: false,
            given_up: false,
            again: self.now + SECOND,
            look: false,
        });
    }

    /// The user closed the call screen.
    fn leave_call(&mut self) {
        // The modem may have dialled although nobody said so.
        let unknown = self.attempt.take_if(|a| a.failed == Some(None));
        if let Some(attempt) = unknown {
            self.wish_to_end(Some(attempt.number));
            self.hold_up_wish();
            self.refresh(Topic::Phone);
            self.notice = None;
            self.new_call_phase();
            return;
        }
        if self.wish_failed() {
            self.wish = None;
        }
        self.close_call();
    }

    fn close_call(&mut self) {
        if self.attempt.take().is_none() {
            if matches!(self.call, CallState::Ended { .. }) {
                self.phone(PhoneRequest::DismissEnded, Purpose::Dismiss);
            }
            self.closed = Some(self.call.clone());
        }
        self.notice = None;
        self.new_call_phase();
    }

    // Moving between screens

    fn push(&mut self, screen: Screen) {
        self.notice = None;
        self.stack.push(Page::new(screen));
        for (topic, shown) in [
            (Topic::Calls, matches!(self.top().screen, Screen::Phone)),
            (
                Topic::Threads,
                matches!(self.top().screen, Screen::Messages),
            ),
        ] {
            if shown {
                self.refresh(topic);
            }
        }
    }

    /// Removes the top page, keeping what was typed in a conversation.
    fn pop(&mut self) {
        if self.stack.len() < 2 {
            return;
        }
        if let Some(Page {
            screen: Screen::Conversation { number, editor },
            ..
        }) = self.stack.pop()
        {
            let text = editor.text();
            if !text.is_empty() {
                self.drafts.push((number, text));
            }
        }
    }

    fn cut_to(&mut self, len: usize) {
        while self.stack.len() > len.max(1) {
            self.pop();
        }
    }

    /// Tells that stored data was damaged, once home is all there is to see.
    fn offer_news(&mut self) {
        let quiet = self.screen_on && !self.locked && !self.in_call_screen();
        if self.health.recovered && !self.recovery_seen && quiet && self.stack.len() == 1 {
            self.push(Screen::Confirm(Ask::Recovered));
            self.recovery_shown = self.now;
        }
    }

    fn reading_news(&self) -> bool {
        matches!(self.top().screen, Screen::Confirm(Ask::Recovered))
    }

    /// Closes the news, unless the press was meant for the screen before it.
    fn close_news(&mut self) {
        if self.recovery_shown + GUARD <= self.now {
            self.recovery_seen = true;
            self.pop();
            self.data(DataRequest::AcknowledgeRecovery, Purpose::Acknowledge);
        }
    }

    fn back(&mut self) {
        if self.reading_news() {
            return self.close_news();
        }
        if let Screen::EditContact(edit) = &self.top().screen
            && edit.changed()
        {
            return self.push(Screen::Confirm(Ask::Discard { home: false }));
        }
        self.notice = None;
        self.pop();
    }

    fn go_home(&mut self) {
        if self.stack.len() == 1 {
            return self.lock();
        }
        if self.reading_news() {
            return self.close_news();
        }
        let unsaved = self.has(|s| matches!(s, Screen::EditContact(e) if e.changed()));
        if unsaved {
            if !matches!(self.top().screen, Screen::Confirm(Ask::Discard { .. })) {
                self.push(Screen::Confirm(Ask::Discard { home: true }));
            }
            return;
        }
        self.notice = None;
        self.cut_to(1);
    }

    fn lock(&mut self) {
        self.sleep();
    }

    fn open_conversation(&mut self, number: String) {
        let home = self.health.home_country;
        let same = |p: &Page| match &p.screen {
            Screen::Conversation { number: n, .. } => same_line(n, &number, home),
            _ => false,
        };
        if let Some(at) = self.stack.iter().position(same) {
            return self.cut_to(at + 1);
        }
        // Choosing someone is finished once their conversation opens.
        while matches!(
            self.top().screen,
            Screen::TypeNumber(_) | Screen::Contacts { writing: true }
        ) {
            self.pop();
        }
        // One line may have been written to under two forms of its number. The
        // draft is taken out, so that closing cannot drop the other one.
        let drafts = &self.drafts;
        let draft = drafts
            .iter()
            .position(|d| d.0 == number)
            .or_else(|| drafts.iter().position(|d| same_line(&d.0, &number, home)));
        let text = draft.map_or_else(String::new, |at| self.drafts.remove(at).1);
        let editor = new_editor(Kind::Text, &text, self.settings().language);
        self.push(Screen::Conversation { number, editor });
    }

    fn open_person(&mut self, who: Who) {
        let same = |p: &Page| matches!(&p.screen, Screen::Person(w) if *w == who);
        match self.stack.iter().position(same) {
            Some(at) => self.cut_to(at + 1),
            None => self.push(Screen::Person(who)),
        }
    }

    fn open_dialler(&mut self, first: Option<u16>) {
        if !matches!(self.top().screen, Screen::Dialler(_)) {
            let editor = new_editor(Kind::Number, "", self.settings().language);
            self.push(Screen::Dialler(editor));
        }
        if let Some(code) = first {
            self.type_key(code);
        }
    }

    fn edit_contact(&mut self, id: Id, name: &str, number: &str) {
        let edit = EditContact::new(id, name, number, self.settings().language);
        self.push(Screen::EditContact(edit));
    }

    // Editors

    /// The editor that typing goes to on the current page.
    fn page_field(&self) -> Option<&Editor> {
        let page = self.top();
        match &page.screen {
            Screen::Dialler(e) | Screen::TypeNumber(e) => Some(e),
            Screen::Conversation { number, editor } if check::number(number).is_ok() => {
                Some(editor)
            }
            Screen::EditContact(edit) => match page.focus {
                Some(Act::Field(1)) => Some(&edit.number),
                _ => Some(&edit.name),
            },
            _ => None,
        }
    }

    fn page_field_mut(&mut self) -> Option<&mut Editor> {
        let page = self.top_mut();
        match &mut page.screen {
            Screen::Dialler(e) | Screen::TypeNumber(e) => Some(e),
            Screen::Conversation { number, editor } if check::number(number).is_ok() => {
                Some(editor)
            }
            Screen::EditContact(edit) => match page.focus {
                Some(Act::Field(1)) => Some(&mut edit.number),
                _ => Some(&mut edit.name),
            },
            _ => None,
        }
    }

    fn sending_here(&self) -> bool {
        match &self.top().screen {
            Screen::Conversation { number, .. } => {
                let home = self.health.home_country;
                self.waiting(|p| match p {
                    Purpose::Send { number: n, .. } => same_line(n, number, home),
                    _ => false,
                })
            }
            Screen::EditContact(_) => self.waiting(|p| *p == Purpose::SaveContact),
            _ => false,
        }
    }

    /// Types into the current page's field, moving the focus there.
    fn type_key(&mut self, code: u16) -> bool {
        if self.sending_here() {
            // What is on its way must not change under it.
            return true;
        }
        let (now, shift) = (self.now, self.shift);
        let Some(editor) = self.page_field_mut() else {
            return false;
        };
        if !editor.press(code, shift, now) {
            return false;
        }
        self.zero = (code == 11 && editor.kind() == Kind::Number).then_some(now + HOLD);
        self.notice = None;
        self.follow = true;
        if !matches!(self.top().focus, Some(Act::Field(_))) {
            self.top_mut().focus = Some(Act::Field(0));
        }
        if let Screen::EditContact(edit) = &mut self.top_mut().screen {
            edit.bad_name = false;
            edit.bad_number = false;
        }
        true
    }

    // Keys

    fn key_down(&mut self, code: u16) {
        if self.held.len() < 16 {
            self.held.push(code);
        }
        if matches!(code, 42 | 54) {
            self.shift = true;
        }
        let was_on = self.screen_on;
        if !was_on {
            // Ending a call works even when the screen has gone dark.
            let seen = self.just_went_dark() || (code == keys::END && self.in_call_screen());
            self.wake();
            if !seen {
                return;
            }
        }
        self.active_at = self.now;
        if self.now < self.guard {
            return;
        }
        self.last_key = code;
        let again = self.again.is_some_and(|(k, t)| k == code && self.now < t);
        if again && !(code == keys::END && self.in_call_screen()) {
            return;
        }
        if matches!(
            code,
            keys::UP | keys::DOWN | keys::LEFT | keys::RIGHT | keys::DELETE
        ) {
            self.repeat = Some((code, self.now + REPEAT_AFTER, self.now + REPEAT_LIMIT));
        } else {
            self.repeat = None;
        }
        self.touching = false;
        self.press(code);
    }

    fn key_up(&mut self, code: u16) {
        self.held.retain(|h| *h != code);
        if matches!(code, 42 | 54) {
            self.shift = self.held.contains(&42) || self.held.contains(&54);
        }
        if self.repeat.is_some_and(|r| r.0 == code) {
            self.repeat = None;
        }
        if code == 11 {
            self.zero = None;
        }
        if matches!(code, keys::SELECT | keys::CALL) && self.touch.is_none() {
            self.hold = None;
        }
    }

    fn press(&mut self, code: u16) {
        self.follow = true;
        self.settle_view();
        if self.in_call_screen() {
            self.press_in_call(code);
        } else if self.locked {
            match code {
                keys::CALL => {
                    self.lock_page.focus = Some(Act::LockDial);
                    self.start_hold(Act::LockDial);
                }
                _ => self.press_common(code),
            }
        } else {
            self.press_on_page(code);
        }
        self.settle_view();
    }

    /// Arrows and select, which mean the same everywhere.
    fn press_common(&mut self, code: u16) {
        match code {
            keys::UP => self.move_focus(0, -1),
            keys::DOWN => self.move_focus(0, 1),
            keys::LEFT => self.move_focus(-1, 0),
            keys::RIGHT => self.move_focus(1, 0),
            keys::SELECT => {
                let Some(act) = self.active_page().focus.clone() else {
                    return;
                };
                if self.must_hold(&act) {
                    self.start_hold(act);
                } else {
                    self.act(act);
                }
            }
            _ => {}
        }
    }

    fn must_hold(&self, act: &Act) -> bool {
        matches!(act, Act::Unlock | Act::LockDial)
            || (self.call_guarded() && matches!(act, Act::Answer | Act::HangUp))
    }

    fn start_hold(&mut self, act: Act) {
        self.hold = Some(Hold {
            act,
            since: self.now,
        });
    }

    fn press_in_call(&mut self, code: u16) {
        let over = matches!(self.call_focus(), Some(Act::CloseCall));
        let active = self.attempt.is_none()
            && self.wish_shown().is_none()
            && matches!(self.call, CallState::Active { .. });
        let toned = keys::digit(code).is_some() || matches!(code, keys::STAR | keys::HASH);
        match code {
            keys::CALL if matches!(self.call, CallState::Incoming { .. }) => self.act(Act::Answer),
            keys::END | keys::BACK if over => self.act(Act::CloseCall),
            keys::END => self.act(Act::HangUp),
            keys::BACK | keys::RIGHT_SOFT if self.can_leave_call() => self.act(Act::CloseCall),
            _ if active && toned => self.act(Act::Tone(screens::tone(code))),
            _ => self.press_common(code),
        }
    }

    fn press_on_page(&mut self, code: u16) {
        let in_field = matches!(self.top().focus, Some(Act::Field(_)));
        match code {
            keys::END => return self.go_home(),
            keys::CALL => return self.call_from_page(),
            keys::BACK | keys::RIGHT_SOFT => {
                if self.stack.len() > 1 {
                    self.back();
                }
                return;
            }
            keys::LEFT_SOFT => {
                if let Some(act) = self.view.left_soft.clone() {
                    self.act(act);
                }
                return;
            }
            keys::SELECT if in_field => {
                return match self.top().screen {
                    Screen::Dialler(_) => self.act(Act::DialTyped),
                    _ => self.focus_next(),
                };
            }
            keys::UP | keys::DOWN | keys::SELECT => return self.press_common(code),
            keys::LEFT | keys::RIGHT if !in_field => return self.press_common(code),
            _ => {}
        }
        if self.type_key(code) {
            return;
        }
        let digit = keys::digit(code).is_some();
        match self.top().screen {
            Screen::Home | Screen::Phone | Screen::Confirm(Ask::Recovered)
                if digit || matches!(code, keys::STAR | keys::HASH) =>
            {
                self.open_dialler(Some(code));
            }
            Screen::Contacts { .. } | Screen::Recipients if digit => self.jump(code),
            _ => {}
        }
    }

    /// Goes to the next contact whose name begins with one of the key's letters.
    fn jump(&mut self, code: u16) {
        let all = &self.contacts.items;
        let id = match &self.top().focus {
            Some(Act::Tick(id) | Act::Person(Who::Contact(id))) => Some(*id),
            Some(Act::Write(n)) => all.iter().find(|c| c.number == *n).map(|c| c.id),
            _ => None,
        };
        let from = all
            .iter()
            .position(|c| Some(c.id) == id)
            .map_or(0, |i| i + 1);
        let found = (0..all.len())
            .map(|i| &all[(from + i) % all.len()])
            .find(|c| screens::begins(&c.name, code));
        let Some(c) = found else {
            return;
        };
        let act = match self.top().screen {
            Screen::Recipients => Act::Tick(c.id),
            Screen::Contacts { writing: true } => Act::Write(c.number.clone()),
            _ => Act::Person(Who::Contact(c.id)),
        };
        self.top_mut().focus = Some(act);
    }

    /// The green key: call whoever is on the screen, or open the phone.
    fn call_from_page(&mut self) {
        let page = self.top();
        let number = match (&page.screen, &page.focus) {
            (Screen::Dialler(_), _) => return self.act(Act::DialTyped),
            (Screen::Conversation { number, .. }, _) => Some(number.clone()),
            (Screen::Person(who), _) => match (self.contact_of(who), who) {
                (Some(c), _) => Some(c.number.clone()),
                (None, Who::Number(n) | Who::Thread(n)) => Some(n.clone()),
                (None, Who::Contact(_)) => None,
            },
            (_, Some(Act::CallRow(id))) => self
                .calls
                .items
                .iter()
                .find(|c| c.id == *id)
                .map(|c| c.number.clone()),
            (_, Some(Act::Thread(n) | Act::Write(n))) => Some(n.clone()),
            (_, Some(Act::Person(Who::Contact(id)))) => self.contact(*id).map(|c| c.number.clone()),
            (Screen::Phone, _) => return self.open_dialler(None),
            (Screen::Confirm(Ask::Recovered), _) => return self.act(Act::OpenPhone),
            (Screen::EditContact(_) | Screen::Confirm(_), _) => return,
            _ => return self.act(Act::OpenPhone),
        };
        match number {
            Some(n) if check::number(&n).is_ok() => self.dial(n),
            Some(n) if n.is_empty() => self.tell(S::CantCallHidden, true),
            _ => self.tell(S::CantCall, true),
        }
    }

    // Touch

    /// The part of an item that shows.
    fn seen(&self, item: &Item) -> Rect {
        let screen = Rect::new(0, 0, self.width, self.height);
        item.rect.intersect(if item.scrolls {
            self.view.window
        } else {
            screen
        })
    }

    fn under(&self, x: i32, y: i32) -> Option<&Item> {
        self.view
            .items
            .iter()
            .rev()
            .find(|i| self.seen(i).contains(x, y))
    }

    fn apply_pointer(&mut self) {
        let (x, y) = (self.pointer.x, self.pointer.y);
        match self.pointer.change.take() {
            Some(true) => self.touch_down(x, y),
            Some(false) => self.touch_up(x, y),
            None => self.touch_move(x, y),
        }
    }

    /// Whether another button was here until just now. End call and Close
    /// always do what they say.
    fn meant_for_before(&self, x: i32, y: i32) -> bool {
        let (items, until) = &self.before;
        let now = self.under(x, y).map(|i| &i.act);
        if self.now >= *until || matches!(now, None | Some(Act::HangUp | Act::CloseCall)) {
            return false;
        }
        let was = items.iter().rev().find(|(r, _)| r.contains(x, y));
        was.is_some_and(|(_, act)| Some(act) != now)
    }

    /// During a call the screen goes dark by itself, perhaps under a finger
    /// that was already on its way.
    fn just_went_dark(&self) -> bool {
        self.in_call_screen() && self.now < self.dark_since + SECOND
    }

    fn touch_down(&mut self, x: i32, y: i32) {
        if !self.screen_on {
            let seen = self.just_went_dark();
            self.wake();
            if !seen {
                return;
            }
        }
        self.active_at = self.now;
        self.repeat = None;
        if self.now < self.guard || self.touch.is_some() {
            return;
        }
        self.settle_view();
        if self.meant_for_before(x, y) {
            return;
        }
        let act = self.under(x, y).map(|i| i.act.clone());
        let scrolls = self.view.window.contains(x, y) && self.view.content > self.view.window.h;
        self.touch = Some(Touch {
            start: (x, y),
            act: act.clone(),
            scroll: scrolls.then_some(self.active_page().scroll),
            dragging: false,
        });
        // The focus moves on release: moving it now could change the layout
        // under the finger.
        let Some(act) = act else {
            return;
        };
        if self.must_hold(&act) {
            self.start_hold(act);
        } else if let Act::Key(_) | Act::Tone(_) = act {
            // Typing answers to the press itself.
            self.act(act);
        }
    }

    fn touch_move(&mut self, x: i32, y: i32) {
        let (view, screen) = (self.view.window.h, self.view.content);
        let from_end = self.counts_from_end();
        let Some(touch) = &mut self.touch else {
            return;
        };
        let (dx, dy) = (x - touch.start.0, y - touch.start.1);
        if dx.abs() > SLOP * 3 || dy.abs() > SLOP * 3 {
            // A hold is meant to be still.
            self.hold = None;
        }
        let Some(start) = touch.scroll else {
            return;
        };
        if dy.abs() > SLOP {
            touch.dragging = true;
        }
        if touch.dragging {
            let most = (screen - view).max(0);
            let moved = if from_end { start + dy } else { start - dy };
            self.active_at = self.now;
            self.follow = false;
            self.active_page_mut().scroll = moved.clamp(0, most);
            self.settle_view();
        }
    }

    fn touch_up(&mut self, x: i32, y: i32) {
        self.hold = None;
        self.zero = None;
        self.repeat = None;
        let Some(touch) = self.touch.take() else {
            return;
        };
        self.active_at = self.now;
        let on = self.under(x, y).map(|i| i.act.clone());
        let focusable = self.under(x, y).is_some_and(|i| i.focusable);
        // If the call ended under the finger, all that is left is to close it.
        let act = match (touch.act, &on) {
            (Some(Act::HangUp), Some(Act::CloseCall)) => Some(Act::CloseCall),
            (act, _) => act,
        };
        if let (false, Some(act)) = (touch.dragging, act)
            && on.as_ref() == Some(&act)
            && !self.must_hold(&act)
            && !matches!(act, Act::Key(_) | Act::Tone(_))
        {
            self.follow = true;
            if focusable {
                self.active_page_mut().focus = Some(act.clone());
            }
            self.act(act);
        }
        // Only now, or the on-screen keys would move things under the finger.
        self.touching = true;
        self.settle_view();
    }

    // Actions

    fn act(&mut self, act: Act) {
        match act {
            Act::OpenPhone => self.push(Screen::Phone),
            Act::OpenMessages => self.push(Screen::Messages),
            Act::OpenContacts => self.push(Screen::Contacts { writing: false }),
            Act::OpenSettings => self.push(Screen::Settings),
            Act::OpenDialler => self.open_dialler(None),
            Act::OpenZone => {
                let minutes = self.settings().utc_offset_minutes;
                self.push(Screen::TimeZone(minutes));
            }
            Act::OpenLocation => {
                let (recipients, interval) = match &self.sharing {
                    Some(s) => (s.recipients.clone(), s.interval_minutes),
                    None => (Vec::new(), 60),
                };
                self.refresh(Topic::Sharing);
                self.push(Screen::Location(Choice {
                    recipients,
                    interval,
                    changed: false,
                }));
            }
            Act::OpenRecipients => self.push(Screen::Recipients),
            Act::Lock => self.lock(),
            Act::Unlock => self.locked = false,
            Act::LockDial => {
                self.locked = false;
                self.open_dialler(None);
            }
            Act::Back => self.back(),
            Act::Yes => self.confirmed(),
            Act::Reload(topic) => self.refresh(topic),
            Act::Key(code) => {
                self.type_key(code);
                if code == keys::DELETE && self.touch.is_some() {
                    self.repeat = Some((code, self.now + REPEAT_AFTER, self.now + REPEAT_LIMIT));
                }
            }
            Act::Mode => {
                if let Some(editor) = self.page_field_mut() {
                    editor.next_mode();
                }
            }
            Act::Field(_) | Act::Bubble(_) => self.retry_bubble(&act),
            Act::Next => {
                let number = self.page_field().map(Editor::text).unwrap_or_default();
                if check::number(&number).is_ok() {
                    self.open_conversation(number);
                } else {
                    self.tell(S::BadNumber, true);
                }
            }
            Act::Dial(number) => self.dial(number),
            Act::DialTyped => {
                let number = self.page_field().map(Editor::text).unwrap_or_default();
                self.dial(number);
            }
            Act::SaveTyped => {
                let number = self.page_field().map(Editor::text).unwrap_or_default();
                self.edit_contact(0, "", &number);
            }
            Act::Answer => {
                let ending = self.wish_shown().is_some();
                self.drop_wish();
                if ending {
                    self.new_call_phase();
                }
                if !self.waiting(|p| *p == Purpose::Answer) {
                    self.phone(PhoneRequest::Answer, Purpose::Answer);
                }
            }
            Act::HangUp => self.hang_up(),
            Act::CloseCall => self.leave_call(),
            Act::TonePad => self.tone_pad = !self.tone_pad,
            Act::Tone(digit) => {
                self.tones.push(char::from(digit));
                // Only the last few show; card numbers should not linger.
                if self.tones.len() > 12 {
                    self.tones.remove(0);
                }
                self.phone(PhoneRequest::Tone { digit }, Purpose::Tone);
            }
            Act::CallRow(id) => {
                if let Some(call) = self.calls.items.iter().find(|c| c.id == id) {
                    let who = Who::Number(call.number.clone());
                    self.open_person(who);
                }
            }
            Act::Thread(number) | Act::Write(number) => self.open_conversation(number),
            Act::NewMessage => self.push(Screen::Contacts { writing: true }),
            Act::TypeNumber => {
                let editor = new_editor(Kind::Number, "", self.settings().language);
                self.push(Screen::TypeNumber(editor));
            }
            Act::Send => self.send_text(),
            Act::Person(who) => self.open_person(who),
            Act::NewContact => self.edit_contact(0, "", ""),
            Act::Add(number) => self.edit_contact(0, "", &number),
            Act::Edit(id) => {
                if let Some(c) = self.contact(id).cloned() {
                    self.edit_contact(id, &c.name, &c.number);
                }
            }
            Act::SaveContact => self.save_contact(),
            Act::AskDelete(id) => {
                let name = self.contact(id).map(|c| c.name.clone()).unwrap_or_default();
                self.push(Screen::Confirm(Ask::DeleteContact(id, name)));
            }
            Act::AskDeleteThread(number) => self.push(Screen::Confirm(Ask::DeleteThread(number))),
            Act::Tick(id) => {
                let chosen = self.chosen_recipients();
                if chosen.len() >= MAX_RECIPIENTS && !chosen.contains(&id) {
                    return self.tell(S::TooManyPeople, true);
                }
                for page in &mut self.stack {
                    if let Screen::Location(choice) = &mut page.screen {
                        choice.changed = true;
                        if let Some(at) = choice.recipients.iter().position(|r| *r == id) {
                            choice.recipients.remove(at);
                        } else {
                            choice.recipients.push(id);
                        }
                    }
                }
            }
            Act::SetLanguage => self.change_settings(|s| {
                s.language = match s.language {
                    Language::English => Language::Korean,
                    Language::Korean => Language::English,
                }
            }),
            Act::SetSize => self.change_settings(|s| s.large_text = !s.large_text),
            Act::OpenAppearance => self.push(Screen::Appearance),
            Act::SetTheme(theme) => self.change_settings(|s| s.theme = theme),
            Act::Set24 => self.change_settings(|s| s.clock_24h = !s.clock_24h),
            Act::Zone(step) => {
                if let Screen::TimeZone(minutes) = &mut self.top_mut().screen {
                    *minutes = (*minutes + step).clamp(-720, 840);
                }
            }
            Act::SaveZone => {
                if let Screen::TimeZone(minutes) = self.top().screen {
                    self.change_settings(|s| s.utc_offset_minutes = minutes);
                    self.pop();
                }
            }
            Act::NextInterval => {
                if let Screen::Location(choice) = &mut self.top_mut().screen {
                    let next = INTERVALS.iter().find(|i| **i > choice.interval);
                    choice.interval = *next.unwrap_or(&INTERVALS[0]);
                    choice.changed = true;
                }
            }
            Act::AskShare => {
                if let Screen::Location(choice) = &self.top().screen {
                    let mut choice = choice.clone();
                    // Someone deleted meanwhile cannot be sent anything.
                    choice.recipients.retain(|id| self.contact(*id).is_some());
                    if choice.recipients.is_empty() {
                        self.tell(S::PickSomeone, true);
                    } else {
                        self.push(Screen::Confirm(Ask::Share(choice)));
                    }
                }
            }
            Act::ShareNow => {
                if !self.waiting(|p| *p == Purpose::ShareNow) {
                    self.send(
                        Request::Location(LocationRequest::ShareNow),
                        Purpose::ShareNow,
                    );
                }
            }
            Act::StopSharing => {
                if !self.waiting(|p| *p == Purpose::Revoke) {
                    self.send(Request::Location(LocationRequest::Revoke), Purpose::Revoke);
                }
            }
        }
        self.follow = true;
    }

    /// Selecting a message that failed sends it again.
    fn retry_bubble(&mut self, act: &Act) {
        let Act::Bubble(id) = act else {
            return;
        };
        let failed = self
            .messages
            .items
            .iter()
            .any(|m| m.id == *id && m.state == MessageState::Failed);
        if failed && !self.waiting(|p| *p == Purpose::Retry(*id)) {
            self.phone(PhoneRequest::RetrySms { id: *id }, Purpose::Retry(*id));
        }
    }

    fn send_text(&mut self) {
        let Screen::Conversation { number, editor } = &self.top().screen else {
            return;
        };
        let (number, text) = (number.clone(), editor.text());
        if self.sending_here() || check::number(&number).is_err() {
            return;
        }
        if text.trim().is_empty() {
            return self.tell(S::EmptyText, true);
        }
        if check::text(&text).is_err() {
            return self.tell(S::TextTooLong, true);
        }
        self.notice = None;
        self.top_mut().focus = Some(Act::Field(0));
        if let Some(editor) = self.page_field_mut() {
            editor.settle();
        }
        let purpose = Purpose::Send {
            number: number.clone(),
            text: text.clone(),
        };
        self.phone(PhoneRequest::SendSms { number, text }, purpose);
    }

    /// The data service then takes them out of sharing, because consent was
    /// given for the old number.
    fn is_new_number_of_recipient(&self, new: &Contact) -> bool {
        let sharing = self.sharing.as_ref().filter(|s| s.enabled);
        sharing.is_some_and(|s| s.recipients.contains(&new.id))
            && self.contact(new.id).is_some_and(|c| c.number != new.number)
    }

    fn save_contact(&mut self) {
        if self.waiting(|p| *p == Purpose::SaveContact) {
            return;
        }
        let page = self.top_mut();
        let Screen::EditContact(edit) = &mut page.screen else {
            return;
        };
        let contact = Contact {
            id: edit.id,
            name: edit.name.text().trim().into(),
            number: edit.number.text(),
        };
        edit.bad_name = check::name(&contact.name).is_err();
        edit.bad_number = check::number(&contact.number).is_err();
        if edit.bad_name {
            page.focus = Some(Act::Field(0));
        } else if edit.bad_number {
            page.focus = Some(Act::Field(1));
        } else if self.is_new_number_of_recipient(&contact) {
            self.push(Screen::Confirm(Ask::NewNumber(contact)));
        } else {
            self.renumbered = None;
            self.data(DataRequest::SaveContact { contact }, Purpose::SaveContact);
        }
    }

    fn confirmed(&mut self) {
        let Screen::Confirm(ask) = &self.top().screen else {
            return;
        };
        match ask.clone() {
            Ask::Recovered => self.close_news(),
            Ask::NewNumber(contact) => {
                self.pop();
                let sharing = self.sharing.clone();
                self.renumbered = sharing.map(|s| (contact.id, s, false));
                self.data(DataRequest::SaveContact { contact }, Purpose::SaveContact);
            }
            Ask::ShareAgain(_, before) => {
                self.pop();
                // Only chosen here. Starting still asks as usual.
                self.push(Screen::Location(Choice {
                    recipients: before.recipients,
                    interval: before.interval_minutes,
                    changed: true,
                }));
            }
            Ask::DeleteContact(id, _) => {
                if !self.waiting(|p| *p == Purpose::DeleteContact) {
                    self.data(DataRequest::DeleteContact { id }, Purpose::DeleteContact);
                }
            }
            Ask::DeleteThread(number) => {
                if !self.waiting(|p| matches!(p, Purpose::DeleteThread(_))) {
                    let purpose = Purpose::DeleteThread(number.clone());
                    self.data(DataRequest::DeleteThread { number }, purpose);
                }
            }
            Ask::Discard { home } => {
                self.pop();
                self.stack
                    .retain(|p| !matches!(p.screen, Screen::EditContact(_)));
                if home {
                    self.cut_to(1);
                }
            }
            Ask::Share(choice) => {
                if !self.waiting(|p| *p == Purpose::Configure) {
                    let request = LocationRequest::Configure {
                        enabled: true,
                        recipients: choice.recipients,
                        interval_minutes: choice.interval,
                    };
                    self.send(Request::Location(request), Purpose::Configure);
                }
            }
        }
    }

    // Focus and layout

    fn active_page(&self) -> &Page {
        if self.in_call_screen() {
            &self.call_page
        } else if self.locked {
            &self.lock_page
        } else {
            self.top()
        }
    }

    fn active_page_mut(&mut self) -> &mut Page {
        if self.in_call_screen() {
            &mut self.call_page
        } else if self.locked {
            &mut self.lock_page
        } else {
            self.top_mut()
        }
    }

    /// Conversations keep their place from the newest message.
    fn counts_from_end(&self) -> bool {
        matches!(self.active_page().screen, Screen::Conversation { .. })
    }

    fn move_focus(&mut self, dx: i32, dy: i32) {
        let page = self.active_page();
        let items: Vec<&Item> = self.view.items.iter().filter(|i| i.focusable).collect();
        let Some(at) = items
            .iter()
            .position(|i| Some(&i.act) == page.focus.as_ref())
        else {
            return;
        };
        let here = items[at].rect;
        let beside = |r: Rect| r.y < here.bottom() && here.y < r.bottom();
        let middle = |r: Rect| r.x + r.w / 2;
        let next = if dx != 0 {
            items
                .iter()
                .filter(|i| beside(i.rect) && (middle(i.rect) - middle(here)) * dx > 0)
                .min_by_key(|i| (middle(i.rect) - middle(here)).abs())
        } else {
            let ahead: Vec<&&Item> = if dy > 0 {
                items[at + 1..]
                    .iter()
                    .filter(|i| !beside(i.rect) || i.scrolls != items[at].scrolls)
                    .collect()
            } else {
                items[..at]
                    .iter()
                    .rev()
                    .filter(|i| !beside(i.rect) || i.scrolls != items[at].scrolls)
                    .collect()
            };
            let first = ahead.first().map(|i| i.rect);
            ahead
                .into_iter()
                .take_while(|i| {
                    first.is_some_and(|f| f.y < i.rect.bottom() && i.rect.y < f.bottom())
                })
                .min_by_key(|i| (middle(i.rect) - middle(here)).abs())
        };
        // Read to the end of something taller than the window before leaving it.
        let window = self.view.window;
        let hidden = if dy > 0 {
            here.bottom() - window.bottom()
        } else {
            window.y - here.y
        };
        let last = next.is_none_or(|n| !n.scrolls);
        let rest = if dy > 0 {
            self.view.content - window.h - self.real_scroll()
        } else {
            self.real_scroll()
        };
        let more = if items[at].scrolls && here.h > window.h {
            hidden
        } else if items[at].scrolls && last && dy != 0 {
            // Words above the first or below the last entry.
            rest
        } else {
            0
        };
        if dy != 0 && more > 0 {
            let step = more.min(window.h * 2 / 3) * dy;
            let from_end = self.counts_from_end();
            let page = self.active_page_mut();
            page.scroll += if from_end { -step } else { step };
            self.follow = false;
            self.settle_view();
            return;
        }
        if let Some(next) = next {
            let act = next.act.clone();
            self.active_page_mut().focus = Some(act);
        } else if dy > 0 && matches!(items[at].act, Act::Field(_)) {
            self.focus_next();
        }
    }

    /// From a field, on to whatever comes after it: another field or its button.
    fn focus_next(&mut self) {
        let focus = self.active_page().focus.clone();
        let mut items = self.view.items.iter().filter(|i| i.focusable);
        items.find(|i| Some(&i.act) == focus.as_ref());
        if let Some(next) = items.next() {
            let act = next.act.clone();
            self.active_page_mut().focus = Some(act);
        }
    }

    fn real_scroll(&self) -> i32 {
        let scroll = self.active_page().scroll;
        if self.counts_from_end() {
            (self.view.content - self.view.window.h).max(0) - scroll
        } else {
            scroll
        }
    }

    fn settle(&mut self) {
        self.offer_news();
        self.pump();
        self.settle_view();
        self.load_more();
    }

    /// Lays the screen out until focus and scrolling agree with it.
    fn settle_view(&mut self) {
        let from_end = self.counts_from_end();
        let mut scroll = self.real_scroll();
        for _ in 0..6 {
            let focus = self.active_page().focus.clone();
            let view = screens::build(self, focus.as_ref(), scroll);
            let most = (view.content - view.window.h).max(0);
            let items: Vec<&Item> = view.items.iter().filter(|i| i.focusable).collect();
            let at = items.iter().position(|i| Some(&i.act) == focus.as_ref());
            let mut next = focus.clone();
            let mut place = at.unwrap_or(self.active_page().place);
            if at.is_none() {
                // First visit, or the focused entry has gone.
                let start = view
                    .start
                    .clone()
                    .filter(|s| focus.is_none() && items.iter().any(|i| i.act == *s));
                next = start.or_else(|| {
                    items
                        .get(place.min(items.len().saturating_sub(1)))
                        .map(|i| i.act.clone())
                });
            }
            // In a conversation the stored distance decides, not the last layout.
            let mut to = if from_end {
                most - self.active_page().scroll.clamp(0, most)
            } else {
                scroll.clamp(0, most)
            };
            if let Some(item) = at.map(|a| items[a]).filter(|i| i.scrolls) {
                let window = view.window;
                // Where it would be after scrolling to `to`.
                let rect = item.rect.down(scroll - to);
                let fits = rect.h <= window.h;
                let shown = rect.intersect(window);
                let enough = if fits {
                    shown.h == rect.h
                } else {
                    shown.h * 2 >= window.h
                };
                if !enough && self.follow {
                    let up = rect.y < window.y;
                    let shift = if up == fits {
                        rect.y - window.y - 4
                    } else {
                        rect.bottom() - window.bottom() + 4
                    };
                    to = (to + shift).clamp(0, most);
                } else if !enough {
                    // A finger scrolled it away: focus what is in sight.
                    let best = items
                        .iter()
                        .enumerate()
                        .filter(|(_, i)| i.scrolls)
                        .max_by_key(|(_, i)| {
                            let r = i.rect.down(scroll - to).intersect(window);
                            (r.h, -(i.rect.down(scroll - to).y - rect.y).abs())
                        });
                    if let Some((p, item)) = best {
                        next = Some(item.act.clone());
                        place = p;
                    }
                }
            }
            let done = next == focus && to == scroll;
            let page = self.active_page_mut();
            page.focus = next;
            page.place = place;
            page.scroll = if from_end { most - to } else { to };
            scroll = to;
            self.view = view;
            if done {
                break;
            }
        }
    }

    /// Fetches the next page when the end of a list comes into sight.
    fn load_more(&mut self) {
        if self.locked || self.in_call_screen() || !self.screen_on {
            return;
        }
        let topic = match self.top().screen {
            Screen::Phone => Topic::Calls,
            Screen::Messages => Topic::Threads,
            Screen::Conversation { .. } => Topic::Messages,
            _ => return,
        };
        let scroll = self.real_scroll();
        let near = if topic == Topic::Messages {
            scroll < self.view.window.h
        } else {
            scroll + 2 * self.view.window.h > self.view.content
        };
        let feed = self.feed(topic);
        if !near || feed.wanted || feed.ticket.is_some() || feed.failed || !feed.loaded {
            return;
        }
        let more = match topic {
            Topic::Calls => self.calls.has_more().then(|| self.calls.extend()),
            Topic::Threads => self.threads.has_more().then(|| self.threads.extend()),
            _ => self.messages.has_more().then(|| self.messages.extend()),
        };
        if more.is_some() {
            let feed = &mut self.feeds[topic as usize];
            feed.wanted = true;
            feed.partial = true;
            self.pump();
        }
    }
}
