# Unknown time

**Status: Proposed.** A first part is built, because the Pixel 3a build needs it:

| Part | Built |
| --- | --- |
| `WallClock` answers `Unavailable` while the time is not known | Yes |
| `ui` shows an unknown time as unknown, never as 1970 | Yes. Pictures approved on 1 January 2027. The owner may still prefer other Korean words |
| `phone` stores time 0 for what it cannot date, and keeps the service centre's time | Yes, as before |
| **The kernel refuses `BlockWrite` while the time is not known** | Yes, for now. It goes away when the parts below are built |
| Order of items without a time in `data` | Yes, as recommended, so that it can be tried. See "Order" in [storage-format.md](storage-format.md#order), also for when such an item can move |
| `SetWallClock` and `CLOCK_CHANGED` in the kernel | Yes. Nobody calls it yet, and only `location` acts on the notification. Proposed for a board with its own clock, such as `virt`: the time that was set counts from then on, the board's clock is never written, and it counts again after a restart of the phone |
| The time from the network | No. `phone` keeps what it could not store, with time 0, and stores it as soon as the time is known. The order of items without a time, which that needs, is built |
| `location` by the monotonic clock, and no time in the text of a position that came without one | Yes, as proposed below. But while the kernel refuses `BlockWrite`, no round goes out without a clock, because it cannot be recorded first |

It changes `crates/abi`, the kernel, `phone`, `location`, `data`, `ui` and the simulator. Related: [Pixel plan](pixel.md), [data format](storage-format.md), MSG-001, TEL-001, LOC-001.

**Problem.** LittleOS has no driver for a clock on the Pixel 3a, and nobody has checked whether that phone's own clock keeps the date. Until the network tells it, the phone does not know the time. That may take minutes, or never happen without a SIM. A guessed time would put messages in the wrong place for good.

**Rule: an unknown time is never written down or shown as a time.** Calls, texts and location sharing keep working without it.

## Decisions needed

1. Is it right that items stored without a time are kept in the order they arrived and shown with "Time unknown", also later when the time is known? (Recommended.)
2. Without a known time, may a location round go out after one interval at the latest, although it may then come sooner than the family expects? (Recommended.)
3. May `phone` alone decide when a new network time is good enough? (Recommended.)

## Kernel and ABI

- `WallClock` returns `Unavailable` until the time is set.
- `SetWallClock(seconds)` is new. The manifest allows it for `phone` only; everyone else gets `Denied`. The kernel refuses times before 1 January 2020 or after 31 December 2099.
- The kernel keeps the difference between that time and its own monotonic clock. A restart of `phone` therefore loses nothing; a restart of the phone does.
- Each successful call sends a new kernel notification, `CLOCK_CHANGED`, to `phone`, `location` and `ui`.
- No timer, time-out or limit in the kernel uses this clock.
- On `virt` the PL031 gives the time, so nothing changes there. The test build with the feature `screen` ignores it.

## Where the time comes from

`phone` asks the modem for the network's time after registration and then once an hour. On the Pixel that is a QMI request, which has not been looked up yet. Step 6 of the [plan](pixel.md) comes first.

- A modem that has not heard from the network may report a made-up date. Only an answer in the allowed range counts, and only while registered.
- A difference of up to 5 seconds changes nothing.
- The first time is taken at once. Any later change needs the same answer twice, one minute apart, so that one bad reading does not move the clock.
- The time stamp of a text never sets the clock.
- The network is not authenticated for this. A false base station can set a wrong time. Nothing that protects the person may depend on this clock alone.

The UTC offset stays the person's own setting.

## What each program does

| Program | While the time is unknown | When it becomes known |
| --- | --- | --- |
| `phone` | Works as usual; its waits use the monotonic clock. A received text keeps the service centre's time, as it does today. A sent text, a call, and a text without a time stamp are stored with time 0 | Stamps new items. Leaves the old ones alone |
| `data` | Takes 0 and any other time before 2020 as "unknown" and orders by arrival, see below | Nothing |
| `location` | Schedules by monotonic time, see below | Works out once more when the next round is due |
| `ui` | Shows no clock and no date, only "Time unknown" on the home and lock screens. In Korean: "시간 모름". The time-zone screen shows no example. The length of a call is right | Draws the clock |

## Stored messages and calls

- **Unknown is any time before 1 January 2020**, and 0 is what LittleOS itself writes for it. `is_known` in `crates/proto` decides this for `data` and `ui` alike, so a text that the service centre stamped with an impossible date is treated as one without a time. The number stays on the disk as it came. The format keeps version 1, because every number is already allowed there.
- **Order.** An item without a time counts as being as late as the latest known time among the items with a smaller ID, and lists use that. Inside a conversation only its own messages count, so deleting another conversation never reorders it. The list of conversations looks at all messages, and the call list at all calls. IDs only grow, so a new text goes to the end of its conversation and to the top of the lists. With today's order, by plain time, it would sink below everything else, and an unread text could be missed.
- **The time stamp of a received text** can lie before an earlier reply without a time. The reply then stays above it. That is accepted. A wrong but plausible stamp, for example from 2021, is believed: the text sorts by it, below newer ones.
- **No later correction.** `phone` could work out the true time once the clock is set. This would rewrite records, race with a person deleting them, and work only until a restart. Not proposed now.
- A text shows "Time unknown" instead of a time. A day heading is shown only above items with a time.

## Location sharing

**A round that comes late is better than one that is sent twice.** When the next one is due depends on what is known:

| Since `location` started | Time | The next round is due |
| --- | --- | --- |
| A round was tried | Does not matter | One interval after it, by the monotonic clock |
| None yet | Known, and so is the time of the last round | One interval after that time, but at most one interval after `location` started |
| None yet | Unknown, or that of the last round is | One interval after `location` started |

- When the time becomes known, this is worked out again, once per `CLOCK_CHANGED`. An overdue round goes out at once, and only one, however many were missed.
- Nothing else starts the wait again: not a change of contacts, of the interval or of settings, and not a notification. Another interval counts from the same moment as the old one.
- Turning sharing on and "share now" send at once, as before. A failed round of which nothing could be queued is tried again after 5 minutes.
- Since both the network and the time come from the modem, the time is normally known before a round could be sent anyway.

**A restart of `location` without a clock starts the wait again.** An earlier version of this page counted from the start of the phone instead, so that a program that restarts again and again still sends. But once the phone has run for longer than an interval, every such restart would find a round due, and nothing stored says that one has just gone out. The price: if `location` restarts more often than once per interval and the time stays unknown, nothing is sent until one of the two ends. Once the time of the last round and the time now are both known, restarts make no difference.

**Text.** A round carries the time of the position itself, which comes from the satellites, not from this clock. If the position came without a time (`is_known` decides), the text has none either, in both languages.

**Stored times.** No time is made up. The time of a round is that of the clock, or else that of its position, or else unknown.

| Round | `last_tried` | `last_sent` |
| --- | --- | --- |
| Tried, time known | That time, but later than `last_sent` | Not changed |
| Tried, time unknown | One second after `last_sent`, or 0 if there is none | Not changed |
| Somebody got it, clock known by then | When it was tried, worked out by the monotonic clock | Now |
| Somebody got it, clock unknown | Not later than `last_sent` | The time of its position, or 0 |

"One second after the last success" says that a round failed, **not when it was tried**. After a restart `location` therefore takes it as unknown. Otherwise a round that had just gone out would look overdue as soon as the clock is set. A try that really was one second later looks the same. It then waits a little longer, which does no harm. For the same reason `ui` then says that the last try failed, without a time. `Sharing::tried_at` in `crates/proto` decides this for both. Without an earlier success the time is 0, and `ui` says that the last try failed, without a time.

Two limits:

- The time of a position is believed. If it is old, a restart followed by a known clock can lead to one round that is early by as much.
- If the time is unknown and somebody got the round, a known time of an earlier success is replaced by 0. It is no longer the last one.

## When the clock jumps

| Jump | Effect |
| --- | --- |
| From unknown to known | As above |
| Forward | At most one location round comes early, and only if none was tried since `location` started. Nothing expires: no stored item has a time limit |
| Back, to correct a time that was wrong | A location round waits at most one interval from the last one, or from the start of `location`. Messages stored with a time that is now in the future stay on top until the time catches up. New items are stored with the correct time |
| Back or forward by the hour (daylight saving) | None: the clock is UTC |

To keep a conversation readable after a correction, a **sent** text is never stamped earlier than the newest text in the same conversation, if that one is less than an hour ahead. Beyond an hour the correct time wins.

## Tests first

- **Kernel:** unknown at start, only `phone` may set it, range limits, notification, the clock keeps running, a restarted `phone` finds it set.
- **`store`:** every mix of known and unknown times in up to five items, compared with a simple model of the order; a disk written today reads the same.
- **`phone`:** made-up modem dates, one bad reading, two equal ones, no registration.
- **`location`:** unknown throughout, unknown then known before and after the due time, jumps both ways, restarts and a `Revoke` at every step. Never two rounds for one wait, also in long random lives.
- **`ui`:** every screen that shows a time, in both languages, without one.
- **Whole phone, simulated:** power cut with no network, one text in and one out, a call; then the network appears. The unread text must be on top throughout.
