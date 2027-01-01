//! LOC-001: when a round goes out while the time is unknown, when it becomes known
//! and when it jumps. The rule is in docs/architecture/clock.md.
use littleos_abi::manifest::Program;
use littleos_proto::MessageState::{Failed, Sending, Sent};
use littleos_proto::*;
use littleos_telephony::Now;
use littleos_telephony::sharing::{Action, Sharer, message_text};

const SECOND: u64 = 1_000_000_000;
const MINUTE: u64 = 60;
/// Of every round here, unless it says otherwise.
const INTERVAL: u64 = 30 * MINUTE;
const WALL: Time = 1_798_167_900;

/// Everything around the sharer. Times are in seconds since the phone was started.
struct World {
    sharer: Sharer,
    stored: Sharing,
    contacts: Vec<Contact>,
    time: u64,
    /// What the clock says, if it was set.
    wall: Option<Time>,
    /// What the position says, if the receiver knows. `None` if there is no position.
    fix: Option<Time>,
    storage: bool,
    /// Who got a text, and when.
    sent: Vec<(u64, String)>,
    fates: Vec<MessageState>,
    outcomes: Vec<MessageState>,
    news: bool,
    replies: Vec<LocationReply>,
}

fn on(last_tried: Option<Time>, last_sent: Option<Time>) -> Sharing {
    Sharing {
        enabled: true,
        recipients: vec![1, 2],
        interval_minutes: 30,
        last_tried,
        last_sent,
    }
}

fn off() -> Sharing {
    Sharing {
        enabled: false,
        recipients: vec![],
        ..on(None, None)
    }
}

impl World {
    /// The phone has just been started.
    fn new(stored: Sharing, wall: Option<Time>) -> Self {
        let now = Now {
            monotonic: 0,
            wall: wall.unwrap_or(UNKNOWN_TIME),
        };
        let contact = |id| Contact {
            id,
            name: format!("Friend {id}"),
            number: format!("+6149157{id:04}"),
        };
        let mut world = World {
            sharer: Sharer::new(now),
            stored,
            contacts: (1..=4).map(contact).collect(),
            time: 0,
            wall,
            fix: Some(UNKNOWN_TIME),
            storage: true,
            sent: vec![],
            fates: vec![],
            outcomes: vec![],
            news: false,
            replies: vec![],
        };
        world.run();
        world
    }

    fn now(&self) -> Now {
        Now {
            monotonic: self.time * SECOND,
            wall: self.wall.unwrap_or(UNKNOWN_TIME),
        }
    }

    fn step(&mut self) -> bool {
        let Some(action) = self.sharer.next_action() else {
            return false;
        };
        match action {
            Action::Data(request) => {
                let reply = match request {
                    DataRequest::GetSharing => DataReply::Sharing(self.stored.clone()),
                    DataRequest::GetSettings => DataReply::Settings(settings(Language::English)),
                    DataRequest::GetContact { id } => {
                        let found = self.contacts.iter().find(|c| c.id == id);
                        found.map_or(DataReply::Fault(Fault::NotFound), |c| {
                            DataReply::Contact(c.clone())
                        })
                    }
                    DataRequest::SetSharing { .. } if !self.storage => {
                        DataReply::Fault(Fault::Storage)
                    }
                    DataRequest::SetSharing { sharing } => {
                        check::sharing(&sharing).unwrap();
                        self.stored = sharing;
                        DataReply::Done
                    }
                    _ => panic!(),
                };
                self.sharer.data_reply(reply, self.now());
            }
            Action::Phone(request) => {
                let reply = match request {
                    PhoneRequest::Position => match self.fix {
                        Some(time) => PhoneReply::Position(Fix {
                            latitude_e6: -33_856_800,
                            longitude_e6: 151_215_300,
                            accuracy_m: 12,
                            time,
                        }),
                        None => PhoneReply::Fault(Fault::NotFound),
                    },
                    PhoneRequest::SendSms { number, text } => {
                        assert!(!text.contains("1970"), "{text}");
                        self.sent.push((self.time, number));
                        let fate = self.fates.pop().unwrap_or(Sent);
                        self.outcomes.push(fate);
                        self.news |= fate != Sending;
                        PhoneReply::Queued(self.outcomes.len() as Id)
                    }
                    PhoneRequest::CancelQueued => {
                        self.settle(Failed);
                        PhoneReply::Cancelled { in_flight: 0 }
                    }
                    PhoneRequest::SendOutcome { id } => PhoneReply::Outcome {
                        state: self.outcomes[id as usize - 1],
                    },
                    _ => panic!(),
                };
                self.sharer.phone_reply(reply, self.now());
            }
            Action::Reply { reply, .. } => self.replies.push(reply),
            Action::Notify { .. } => {}
        }
        true
    }

    fn steps(&mut self, count: usize) {
        for _ in 0..count {
            self.step();
        }
    }

    fn run(&mut self) {
        // Ends a mistake that sends for ever, before it fills the memory.
        let mut steps = 0;
        loop {
            while self.step() {
                steps += 1;
                assert!(steps < 1000, "never ends");
            }
            if !std::mem::take(&mut self.news) {
                break;
            }
            self.sharer.phone_changed(self.now());
        }
    }

    fn settle(&mut self, state: MessageState) {
        let waiting = self.outcomes.iter_mut().filter(|o| **o == Sending);
        waiting.for_each(|o| *o = state);
        self.news = true;
    }

    fn pass(&mut self, seconds: u64) {
        self.time += seconds;
        self.wall = self.wall.map(|wall| wall + seconds);
        // So does the time that the satellites tell.
        self.fix = self.fix.map(|t| if t == 0 { 0 } else { t + seconds });
    }

    /// Like the program: sleeps until the next deadline, and never past it.
    fn wait(&mut self, seconds: u64) {
        let end = self.time + seconds;
        while let Some(at) = self.sharer.next_deadline() {
            let at = at.div_ceil(SECOND);
            if at > end {
                break;
            }
            self.pass(at - self.time);
            self.sharer.tick(self.now());
            self.run();
            let next = self.sharer.next_deadline();
            assert!(next.is_none_or(|next| next > at * SECOND), "stuck");
        }
        self.pass(end - self.time);
    }

    /// The program ends and starts again. The phone keeps running.
    fn restart(&mut self) {
        self.sharer = Sharer::new(self.now());
        self.news = false;
        self.run();
    }

    fn set_clock(&mut self, wall: Time) {
        self.wall = Some(wall);
        self.sharer.clock_changed(self.now());
        self.run();
    }

    fn begin(&mut self, request: LocationRequest) {
        self.sharer.request(Program::Ui, 1, request, self.now());
    }

    fn ask(&mut self, request: LocationRequest) -> LocationReply {
        self.begin(request);
        self.run();
        self.replies.pop().unwrap()
    }

    fn configure(&mut self, recipients: Vec<Id>, interval_minutes: u64) {
        let reply = self.ask(LocationRequest::Configure {
            enabled: true,
            recipients,
            interval_minutes: interval_minutes as u16,
        });
        assert_eq!(reply, LocationReply::Done);
    }

    /// When the rounds went out. Each reached both.
    fn rounds(&self) -> Vec<u64> {
        let pairs = self.sent.chunks(2);
        pairs
            .map(|pair| {
                assert!(pair.len() == 2 && pair[0].0 == pair[1].0 && pair[0].1 != pair[1].1);
                pair[0].0
            })
            .collect()
    }

    fn times(&self) -> (Option<Time>, Option<Time>) {
        (self.stored.last_tried, self.stored.last_sent)
    }

    fn fault(&mut self) -> Option<Fault> {
        match self.ask(LocationRequest::Status) {
            LocationReply::Status { last_fault, .. } => last_fault,
            other => panic!("{other:?}"),
        }
    }
}

fn settings(language: Language) -> Settings {
    Settings {
        language,
        large_text: false,
        theme: Theme::Light,
        clock_24h: true,
        utc_offset_minutes: 660,
    }
}

/// Stored by earlier runs: long ago, lately, in the future, and by rounds whose
/// time nobody knew.
fn pasts() -> Vec<Sharing> {
    let day = 86_400;
    vec![
        on(Some(WALL - day), None),
        on(Some(WALL - day), Some(WALL - day)),
        on(Some(WALL - 10), Some(WALL - 10)),
        on(Some(WALL + day), Some(WALL + day)),
        on(Some(WALL - day + 1), Some(WALL - day)),
        on(Some(0), None),
        on(Some(0), Some(0)),
        on(Some(1), Some(0)),
    ]
}

#[test]
fn without_a_clock_a_round_goes_out_every_interval() {
    for past in pasts() {
        let mut w = World::new(past.clone(), None);
        w.wait(4 * INTERVAL + 1);
        let expected: Vec<_> = (1..=4).map(|n| n * INTERVAL).collect();
        assert_eq!(w.rounds(), expected, "{past:?}");
    }
    // Turned on just now: at once, as with a clock.
    let mut w = World::new(off(), None);
    w.wait(100);
    w.configure(vec![1, 2], 30);
    w.wait(INTERVAL);
    assert_eq!(w.rounds(), [100, 100 + INTERVAL]);
}

/// A clock that was never set is not a date, even if it counts.
#[test]
fn a_clock_before_2020_is_unknown() {
    let mut w = World::new(on(Some(WALL), Some(WALL)), Some(1000));
    w.wait(INTERVAL);
    assert_eq!(w.rounds(), [INTERVAL]);
    assert_eq!(w.times(), (Some(0), Some(0)));
}

#[test]
fn a_change_while_waiting_does_not_start_the_wait_again() {
    for clock in [None, Some(WALL)] {
        // By the clock the last one is in the future, so it says nothing either.
        let mut w = World::new(on(Some(WALL + 86_400), None), clock);
        for n in 1..=29 {
            w.wait(MINUTE);
            w.contacts[3].name = format!("Renamed {n}");
            w.sharer.data_changed(w.now());
            w.run();
            w.configure(vec![1, 2], 30);
            w.sharer.phone_changed(w.now());
            w.run();
        }
        assert_eq!(w.rounds(), []);
        w.wait(MINUTE);
        assert_eq!(w.rounds(), [INTERVAL]);
        // And after a round in this run.
        for _ in 1..=29 {
            w.wait(MINUTE);
            w.sharer.data_changed(w.now());
            w.run();
        }
        w.wait(MINUTE);
        assert_eq!(w.rounds(), [INTERVAL, 2 * INTERVAL]);
    }
}

#[test]
fn another_interval_counts_from_the_same_moment() {
    let mut w = World::new(on(Some(WALL), None), None);
    w.wait(20 * MINUTE);
    w.configure(vec![1, 2], 60);
    w.wait(39 * MINUTE);
    assert_eq!(w.rounds(), []);
    w.wait(MINUTE);
    assert_eq!(w.rounds(), [60 * MINUTE]);
    w.wait(20 * MINUTE);
    w.configure(vec![1, 2], 15);
    assert_eq!(w.rounds(), [60 * MINUTE, 80 * MINUTE]);
}

#[test]
fn the_clock_becomes_known_before_the_round_is_due() {
    // The time since the last round, and when the next is due.
    for (since, due) in [
        (10 * MINUTE, 20 * MINUTE),
        (25 * MINUTE, 5 * MINUTE),
        (7 * 86_400, MINUTE),
        (INTERVAL, MINUTE),
    ] {
        let mut w = World::new(on(Some(WALL - since), Some(WALL - since)), None);
        w.wait(MINUTE);
        assert_eq!(w.rounds(), []);
        w.set_clock(WALL + MINUTE);
        // However often that is said again.
        w.set_clock(WALL + MINUTE);
        w.sharer.tick(w.now());
        w.run();
        w.wait(INTERVAL + due - MINUTE);
        assert_eq!(w.rounds(), [due, due + INTERVAL], "{since}");
    }
}

#[test]
fn the_clock_becomes_known_after_a_round() {
    for past in pasts() {
        for restart in [false, true] {
            for fix in [0, WALL] {
                let mut w = World::new(past.clone(), None);
                w.fix = Some(fix);
                w.wait(INTERVAL + MINUTE);
                assert_eq!(w.rounds(), [INTERVAL]);
                if restart {
                    w.restart();
                }
                w.set_clock(WALL + w.time);
                w.wait(INTERVAL - MINUTE - 1);
                assert_eq!(w.rounds(), [INTERVAL], "{past:?} {restart} {fix}");
                w.wait(1 + MINUTE);
                // Only if nothing at all tells when the last one was does it wait
                // an interval from the restart.
                let late = if restart && fix == 0 { MINUTE } else { 0 };
                let expected = [INTERVAL, 2 * INTERVAL + late];
                assert_eq!(w.rounds(), expected, "{past:?} {restart} {fix}");
            }
        }
    }
}

#[test]
fn a_jump_after_a_round_changes_nothing() {
    for jump in [-400 * 86_400, -3600, -1, 1, 3600, 400 * 86_400_i64] {
        let mut w = World::new(on(Some(WALL - 86_400), None), Some(WALL));
        assert_eq!(w.rounds(), [0]);
        w.wait(10 * MINUTE);
        w.set_clock(w.wall.unwrap().saturating_add_signed(jump));
        w.sharer.data_changed(w.now());
        w.run();
        w.wait(2 * INTERVAL);
        assert_eq!(w.rounds(), [0, INTERVAL, 2 * INTERVAL], "{jump}");
    }
}

#[test]
fn a_jump_before_the_first_round_costs_or_saves_one_wait_at_most() {
    let past = on(Some(WALL - 10 * MINUTE), Some(WALL - 10 * MINUTE));
    // Forward: one early, then as usual, even if it goes on jumping.
    let mut w = World::new(past.clone(), Some(WALL));
    w.wait(MINUTE);
    for _ in 0..5 {
        w.set_clock(w.wall.unwrap() + 86_400);
    }
    w.wait(INTERVAL);
    assert_eq!(w.rounds(), [MINUTE, MINUTE + INTERVAL]);
    // Back: an interval after the start, however often it jumps.
    let mut w = World::new(past, Some(WALL));
    for _ in 0..15 {
        w.wait(MINUTE);
        w.set_clock(w.wall.unwrap() - 86_400);
    }
    assert_eq!(w.rounds(), []);
    w.wait(INTERVAL);
    assert_eq!(w.rounds(), [INTERVAL]);
}

/// The clock is set, or jumps, after each number of steps of a round.
#[test]
fn the_clock_changes_during_a_round() {
    for clock in [None, Some(WALL)] {
        for new in [WALL - 86_400, WALL, WALL + 86_400] {
            for fate in [Sent, Failed] {
                for steps in 0..25 {
                    let mut w = World::new(on(Some(0), None), clock);
                    w.pass(INTERVAL);
                    w.fates = vec![fate, fate];
                    w.sharer.tick(w.now());
                    w.steps(steps);
                    w.wall = Some(new);
                    w.sharer.clock_changed(w.now());
                    w.run();
                    assert_eq!(w.rounds(), [INTERVAL]);
                    let (tried, sent) = w.times();
                    assert_eq!(sent >= tried, fate == Sent, "{tried:?} {sent:?}");
                    w.wait(INTERVAL - 1);
                    assert_eq!(w.rounds(), [INTERVAL]);
                    w.wait(1);
                    assert_eq!(w.rounds(), [INTERVAL, 2 * INTERVAL]);
                }
            }
        }
    }
}

/// No notification, and no wake-up before its time, leads to a round.
#[test]
fn waking_up_is_no_reason_to_send() {
    for clock in [None, Some(WALL)] {
        let mut w = World::new(on(Some(WALL), Some(WALL)), clock);
        for _ in 0..INTERVAL - 1 {
            w.pass(1);
            w.sharer.tick(w.now());
            w.sharer.phone_changed(w.now());
            w.sharer.clock_changed(w.now());
            w.run();
        }
        assert_eq!(w.rounds(), []);
    }
}

/// Without a clock nobody knows after a restart when the last round was, so the
/// whole interval has to pass again. Rather late than twice.
#[test]
fn restarting_without_a_clock_never_sends_early() {
    for past in pasts() {
        for fix in [None, Some(0), Some(WALL)] {
            let mut w = World::new(past.clone(), None);
            w.fix = fix;
            w.wait(5 * INTERVAL);
            let before = w.sent.len();
            assert_eq!(before, if fix.is_some() { 10 } else { 0 });
            // Much longer than an interval after the start of the phone.
            for _ in 0..200 {
                w.restart();
                w.wait(INTERVAL - 1);
            }
            assert_eq!(w.sent.len(), before, "{past:?}");
            w.fix = Some(0);
            w.wait(1);
            assert_eq!(w.sent.len(), before + 2);
        }
    }
}

/// The program ends after each number of steps of a round, and again and again.
#[test]
fn a_restart_at_any_step_of_a_round_sends_nothing_twice() {
    let mut cut_short = 0;
    for becomes_known in [false, true] {
        for steps in 0..30 {
            let mut w = World::new(on(Some(WALL - 86_400), Some(WALL - 86_400)), None);
            w.pass(INTERVAL);
            w.sharer.tick(w.now());
            w.steps(steps);
            let before = w.sent.len();
            cut_short += usize::from(before == 1);
            for _ in 0..5 {
                w.restart();
            }
            assert_eq!(w.sent.len(), before);
            if becomes_known && before > 0 {
                w.set_clock(WALL + w.time);
            }
            w.wait(INTERVAL - 1);
            assert_eq!(w.sent.len(), before, "{steps} {becomes_known}");
            w.wait(1);
            assert_eq!(w.sent.len(), before + 2, "{steps} {becomes_known}");
        }
    }
    assert!(cut_short > 0);
}

#[test]
fn revoking_at_any_step_without_a_clock_ends_it() {
    for becomes_known in [false, true] {
        for steps in 0..30 {
            let mut w = World::new(on(Some(WALL), None), None);
            w.pass(INTERVAL);
            w.sharer.tick(w.now());
            w.steps(steps);
            if becomes_known {
                w.wall = Some(WALL + 86_400);
                w.sharer.clock_changed(w.now());
            }
            let before = w.sent.len();
            assert_eq!(w.ask(LocationRequest::Revoke), LocationReply::Done);
            w.set_clock(WALL + 2 * 86_400);
            w.restart();
            w.wait(100 * INTERVAL);
            assert_eq!(w.sent.len(), before, "{steps}");
            assert_eq!(w.stored.recipients, []);
        }
    }
}

/// What is stored is a time that something told, or says that nobody knew it.
#[test]
fn no_time_is_invented() {
    let old = WALL - 86_400;
    // Nobody had one before, or somebody did.
    for (past, failed) in [(on(Some(0), None), 0), (on(Some(old), Some(old)), old + 1)] {
        // No position, or one without a time. One second after the last success
        // says that this one failed, and is not when.
        for fix in [None, Some(0)] {
            let mut w = World::new(past.clone(), None);
            w.fix = fix;
            w.fates = vec![Failed, Failed];
            w.wait(INTERVAL);
            assert_eq!(w.times(), (Some(failed), past.last_sent));
            assert!(w.fault().is_some());
        }
        // It tells the time of the round, whatever becomes of that.
        let mut w = World::new(past.clone(), None);
        w.fix = Some(WALL);
        w.fates = vec![Failed, Failed];
        w.wait(INTERVAL);
        assert_eq!(w.times(), (Some(WALL + INTERVAL), past.last_sent));
        let mut w = World::new(past.clone(), None);
        w.fix = Some(WALL);
        w.wait(INTERVAL);
        assert_eq!(w.times(), (Some(WALL + INTERVAL), Some(WALL + INTERVAL)));
        assert_eq!(w.fault(), None);
        // Somebody got it, and nobody knows when.
        let mut w = World::new(past.clone(), None);
        w.wait(INTERVAL);
        assert_eq!(w.times(), (Some(0), Some(0)));
        assert_eq!(w.fault(), None);
        // The next one fails, and that shows.
        w.fates = vec![Failed, Failed];
        w.wait(INTERVAL);
        assert_eq!(w.times(), (Some(1), Some(0)));
        assert!(w.fault().is_some());
        w.restart();
        assert!(w.fault().is_some());
    }
}

/// The kernel still refuses to write without a clock. Then nothing goes out.
#[test]
fn nothing_is_sent_that_cannot_be_recorded() {
    let mut w = World::new(on(Some(WALL), None), None);
    w.storage = false;
    w.wait(5 * INTERVAL);
    assert_eq!(w.rounds(), []);
    w.storage = true;
    w.set_clock(WALL + w.time);
    w.wait(INTERVAL);
    assert!(w.rounds().len() <= 2 && !w.rounds().is_empty());
}

#[test]
fn a_failed_round_is_tried_again_calmly_without_a_clock() {
    let mut w = World::new(on(Some(0), None), None);
    w.fix = None;
    w.wait(INTERVAL + 4 * MINUTE);
    w.fix = Some(0);
    w.sharer.data_changed(w.now());
    w.sharer.clock_changed(w.now());
    w.run();
    assert_eq!(w.rounds(), []);
    w.wait(MINUTE);
    // One, and the next an interval later.
    w.wait(INTERVAL);
    let first = INTERVAL + 5 * MINUTE;
    assert_eq!(w.rounds(), [first, first + INTERVAL]);
}

#[test]
fn a_position_without_a_time_is_sent_without_one() {
    let fix = |time| Fix {
        latitude_e6: -33_856_800,
        longitude_e6: 151_215_300,
        accuracy_m: 12,
        time,
    };
    let limit = 1_577_836_800;
    for time in [0, 1, limit - 1] {
        assert_eq!(
            message_text(&settings(Language::English), &fix(time)),
            "My location: -33.856800, 151.215300 (within 12 m)"
        );
        assert_eq!(
            message_text(&settings(Language::Korean), &fix(time)),
            "내 위치: -33.856800, 151.215300 (오차 12m)"
        );
    }
    let text = message_text(&settings(Language::English), &fix(limit));
    assert!(text.ends_with("\nAt 2020-01-01 11:00 UTC+11:00"), "{text}");
}

struct Rng(u64);
impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 32) % n
    }
}

/// Long random lives of a phone. A simple model knows the true time and counts.
///
/// - Between two rounds lies the interval, unless the person asked for one. The only
///   exception: the clock jumped since the last round and the program restarted. Then
///   one may come early. With a clock that is right or unknown there is none.
/// - Nobody waits longer than an interval from the last round or the start.
/// - Only those who were chosen get anything, and nobody after a `Revoke`.
#[test]
fn rounds_per_interval_in_random_lives() {
    let (mut rounds, mut early, mut restarts, mut unknown) = (0, 0, 0, 0);
    for seed in 1..=2000 {
        let mut rng = Rng(seed * 0x9E37_79B9);
        let jumps = seed % 2 == 0;
        let mut w = World::new(off(), None);
        // The true time is `WALL` and the time the phone has been on.
        let (mut chosen, mut interval) = (vec![], 30 * MINUTE);
        // The shortest since the last round. One that was due by it and failed is
        // still owed when the person chooses a longer one.
        let mut shortest = interval;
        let (mut last, mut waits_from) = (None::<u64>, 0);
        // Since the last round: a jump, and a restart.
        let (mut asked, mut jumped, mut restarted) = (false, false, false);
        for step in 0..150 {
            let seen = w.sent.len();
            let what = rng.below(20);
            match what {
                0..=6 => w.wait(rng.below(20 * MINUTE)),
                7 => w.wait(rng.below(3 * 60 * MINUTE)),
                8 | 9 => {
                    // In the middle of whatever it does.
                    w.sharer.tick(w.now());
                    w.steps(rng.below(12) as usize);
                    w.restart();
                    waits_from = w.time;
                    restarts += 1;
                    restarted = true;
                }
                10 => {
                    chosen = [vec![1], vec![1, 2], vec![2, 3]][rng.below(3) as usize].clone();
                    interval = [15, 30, 60][rng.below(3) as usize] * MINUTE;
                    shortest = shortest.min(interval);
                    asked |= !w.stored.enabled;
                    if !w.stored.enabled {
                        waits_from = w.time;
                    }
                    w.configure(chosen.clone(), interval / MINUTE);
                }
                11 => {
                    asked |= w.stored.enabled;
                    w.begin(LocationRequest::ShareNow);
                    w.steps(rng.below(12) as usize);
                    w.sharer.data_changed(w.now());
                    w.run();
                    w.replies.clear();
                }
                12 if rng.below(3) == 0 => {
                    w.begin(LocationRequest::ShareNow);
                    w.steps(rng.below(12) as usize);
                    let handed_over = w.sent.len();
                    assert_eq!(w.ask(LocationRequest::Revoke), LocationReply::Done);
                    assert_eq!(w.sent.len(), handed_over);
                    chosen = vec![];
                    // What had gone out before counts as asked for.
                    if handed_over > seen {
                        last = Some(w.time);
                    }
                    asked = false;
                    continue;
                }
                13 | 14 => {
                    let truth = WALL + w.time;
                    let clock = if jumps && rng.below(2) == 0 {
                        jumped = true;
                        truth - 86_400 + rng.below(2 * 86_400)
                    } else {
                        // Setting it right is a jump, too, if it was wrong.
                        jumped |= w.wall.is_some_and(|wall| wall != truth);
                        truth
                    };
                    w.set_clock(clock);
                }
                15 => {
                    // Without a position it could not send. It can from here on.
                    if w.fix.is_none() {
                        waits_from = w.time;
                    }
                    w.fix = [None, Some(0), Some(WALL + w.time)][rng.below(3) as usize];
                }
                16 => w.fates = vec![[Sent, Failed][rng.below(2) as usize]; 2],
                _ => {
                    w.sharer.data_changed(w.now());
                    w.sharer.phone_changed(w.now());
                    w.run();
                }
            }
            unknown += usize::from(w.wall.is_none());
            for (at, number) in &w.sent[seen..] {
                let id = number[number.len() - 4..].parse().unwrap();
                assert!(chosen.contains(&id), "seed {seed} {step}");
                if last == Some(*at) {
                    continue; // Of the same round.
                }
                if !asked && last.is_some_and(|last| at - last < shortest) {
                    let excused = jumped && restarted;
                    assert!(excused, "seed {seed} step {step} {what}: {last:?} {at}");
                    early += 1;
                }
                (asked, jumped, restarted) = (false, false, false);
                last = Some(*at);
                shortest = interval;
                rounds += 1;
            }
            if w.stored.enabled && w.fix.is_some() && w.sent.len() == seen {
                let limit = last.unwrap_or(0).max(waits_from) + interval;
                assert!(w.time <= limit, "seed {seed} step {step} {what}: late");
            }
            let all = w.sent[seen..].iter();
            let now: Vec<_> = all.filter(|(at, _)| *at == w.time).collect();
            assert!(now.len() <= chosen.len() * 2);
        }
    }
    println!("{rounds} rounds, {early} early, {restarts} restarts");
    assert!(rounds > 5000 && early > 20, "{rounds} {early}");
    assert!(restarts > 5000 && unknown > 3000, "{restarts} {unknown}");
}
