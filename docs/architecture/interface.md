# Interface (proposed)

Covers UI-001 and APP-001 for the [virtual phone](virtual-phone.md). `crates/ui` holds every screen as one `no_std` state machine; `programs/ui` connects it to the kernel and the services. All evidence here comes from host tests and emulation, not from a handset or from people using it.

## Shape

`App` never blocks and calls nobody. The program around it repeats these steps:

1. `advance(monotonic, unix)` tells it the time.
2. `input(events)` gives it all waiting input, even if there is none. Holding and key repeat are judged only here, so a release that waited while the program was busy is never mistaken for a hold. `notified(bits)` and `reply(ticket, result)` tell it what else happened.
3. `next_request()` gives requests to carry. Each has a ticket, and its answer goes back through `reply`. `Err(Unreachable)` means the service was gone or too slow.
4. `render(pixels, stride)` draws only what changed and returns the rectangles. `stride` is in pixels, while `DisplayInfo::stride` is in bytes.
5. `deadline()` is when to call `advance` next.

A screen is a flat list of drawing steps. Comparing the new list with the last one gives the changed regions, so no screen tracks its own damage.

## Services that fail

- State that is only read (settings, counts, status, lists) is asked for again after 1/4, 1/2, 1, 2, 4, 8 and then every 15 seconds. Old lists stay on the screen and say that they may be out of date.
- Each request says how long to wait: 1.5 seconds for reads, 8 for actions and 12 for stopping location sharing. Actions (dial, send, save, delete, sharing) are never repeated by themselves. The one exception is ending a call, see "Locking and calls". If the action may have happened, the message says to check first.
- A failed text says "Not delivered. Select to try again.", because `Failed` covers both a refusal by the network and a text that it accepted but could not deliver. "Not sent. Your text is still here." is only for a text that the phone service itself did not take.
- A text stays in its field until the phone service has accepted it. Drafts survive calls, locking and leaving the conversation, but not a restart of the interface.
- Settings cannot be changed until they have been read, because one change saves all of them.
- "Last sent" is only what the network accepted. If the latest try is newer and a fault is reported, the screen says when it was, that it did not go through and that the phone will try again. It does not say when, because that depends on how far the try got. If a fault is reported but the latest try is not newer, some people got it and the screen says that it did not go to everyone. `Fault::Unavailable` is also reported when nobody knows any more, as after a restart, so both sentences then say only that it may not have gone. A try without a fault is not judged.
- Stop sharing comes before the other buttons, so that no notice covers it, not even one saying that stopping failed.
- Sharing shows as on until the service confirms that it stopped. The confirmation also says that a text already on its way may still arrive, because the service does not report whether there was one.
- Saving a new number for someone who receives the location ends sharing with them. The form says so before saving. Once the service confirms it, the phone offers to choose them again, which still goes through the usual question.
- If the location service is down, the data service is asked whether sharing is on. If neither answers three times in a row, the status bar says "Sharing unknown".

- If the data service found damaged data, home says once that some information may be missing, that deleted items may be back and that location sharing was turned off. It waits until home is showing. Digits and the green key work through it, and calls cover it. Closing it sends `AcknowledgeRecovery`. If that fails it stays closed until the interface restarts.
- If the longest text would no longer fit, home and Messages say that new texts may not arrive until some are deleted. Shorter ones may still fit.
- Different forms of one number share a draft and count as one conversation while a text is being sent, because the data service may regroup conversations when the home country becomes known.

**Dialling is never blocked by what the phone believes about its network, SIM or modem.** Any valid number is sent to the phone service, and the result is shown. This keeps emergency numbers reachable when that belief is wrong. Tests cover every `Registration` with every signal level.

## Keys

| Key | Does |
| --- | --- |
| Arrows | Move the focus; left and right move the cursor in a field |
| Enter | Select. In a field, go on to the next field or button; in the dialler, call |
| F1 green | Call the person shown, or answer. Otherwise open Phone |
| F2 red | End or decline. Otherwise go home; on home, lock |
| F3, F4 | The two labels at the bottom. F4 is always Back |
| Esc | Back |
| Digits on home or Phone | Start dialling |
| Digits in contacts | Jump to the next name starting with one of the key's letters, in either language |
| 0 held in a number | `+` |

Held arrows and Backspace repeat after 450 ms. Events with value 2 are ignored, as is a second key-down without a key-up.

Touch does all of the above on screen. An action happens on release, so sliding off cancels it. On-screen typing keys act on the press. Dragging scrolls.

## Text entry

F3 goes round `가나다`, `Abc`, `ABC` and `123` while a text field has the focus. The same twelve keys appear on screen after a touch.

- Korean keypad is Cheonjiin: 1 `ㅣ`, 2 `ㆍ`, 3 `ㅡ`, 4 `ㄱㅋㄲ`, 5 `ㄴㄹ`, 6 `ㄷㅌㄸ`, 7 `ㅂㅍㅃ`, 8 `ㅅㅎㅆ`, 9 `ㅈㅊㅉ`, 0 `ㅇㅁ`.
- English is multi-tap, with a capital at the start of a sentence or name in `Abc`.
- In every mode `*` is punctuation and `#` is a space. Waiting one second lets the same key start a new letter; so does the right arrow.
- Backspace takes back one stroke of the syllable being written, then whole characters.
- A full keyboard types letters directly: two-set (Dubeolsik) in Korean mode. Its digit row still acts as the keypad, so use `123` for digits. `Abc` also capitalises letters typed this way.

## Locking and calls

The phone sleeps after 60 seconds, or 10 on the lock screen. Any key or touch lights it and does nothing else. "Hold to unlock" and "Hold to dial" each need 600 ms, by touch or Enter. Holding the green key also opens the dialler.

An incoming call takes over any screen and lights the display. Only then is all input ignored, for the first 400 ms, so that a press meant for the previous screen cannot answer or decline. On a locked phone the on-screen buttons and Enter have to be held, while the green and red keys act at once.

**Ending a call is never held back.** From the moment a call is dialled or answered, the red key and End call act at once, also while the call is changing state. A finger that went down on End call before a change and comes up after it counts. If the call is already over, the same press only closes the screen.

- Double presses are told apart by key and place instead. For 400 ms after a call is dialled, answered or closed, the same key again does nothing, except the red key during a call. For 400 ms after any change, neither does a touch where another button was just before, except on End call and Close. End call is in the same place in every state, and the dialler's Call button is clear of it.
- **A live call that comes back into view lights the display once**, as an incoming call does (TEL-001, UI-001): after Close, after a restart of the interface, or when it takes the place of another call or of a call that failed. Close only hides a live call until the phone service next reports it, also if nothing about it has changed. A service that was restarted tells the interface at once; one that only hung is asked again at least every 15 seconds. This holds on a locked phone too, and one press on End call or the red key ends the call. After that the usual time-out applies: later reports of the same call do not light the display again. A call that was on the screen all along, dark or not, is no new appearance when the phone service restarts.
- During a call the screen goes dark after 30 seconds. The red key still ends the call. A touch only lights the screen, unless it comes within a second of going dark: then it was probably meant for what was there.
- Requests are carried one at a time. Dialling, answering and ending go before all others that wait, and ending is never given up while waiting. It can still be delayed by the one request being carried: up to 1.5 seconds for reads, 8 for actions and 12 for stopping location sharing, if that service does not answer.

**One press on End call or Decline is enough** (TEL-001, REL-001), even if the phone service crashes, hangs or is restarted meanwhile. The interface remembers the wish to end that call and shows "Ending…" until the call is known to be over. The button says so from the press on, even while a service that hangs has not been ended yet.

- The wish is repeated each time the phone service again reports the same call and is not ending it yet. A service that dies after accepting the wish is asked again too. Dialling, answering and sending are never repeated.
- The contract has no call identity that survives a restart of the phone service. "The same call" means the same number, a direction that fits and a state that can follow: a call being dialled may be dialling, ringing or active, a declined one incoming or active, an active one only active. Two withheld numbers count as the same. A number that is reported for a call whose number was withheld, or the reverse, does not, unless the number only arrives after the first ring from a service that has kept running.
- Anything else drops the wish at once: another call, an end by either side, dialling or answering. A hang-up that had to wait more than a second behind another request is not sent before the call has been checked again.
- A call that ends is reported as ended first. Going straight from a call to no call means that the service has restarted, and at first it does not know the modem's calls. So the call counts as over only after 5 seconds of "no call" with the modem answering. A failed request to the service starts those 5 seconds again. Without a wish, the screen also goes after 60 seconds if the restarted service finds no modem. Until then the screen stays, and End call works.
- The wish lasts for 60 seconds without a sign that the service is ending the call. That leaves room for several hangs or crashes in a row with init's growing pauses, which are in [service lifecycle](service-lifecycle.md). Then the screen says "Couldn't end the call" and that it may still be on, with End call to try again.
- While the phone service does not answer, Close leaves the call screen. The wish goes on, and the screen returns if it fails. Closing a call that got no answer to dialling also counts as such a wish, because the modem may have dialled it.

Limits:

- If a declined caller hangs up and calls again within the restart and those 5 seconds, the new call cannot be told from the old one and is declined as well. The caller can call once more. An active or dialled call has no such case, because only the person can make another.
- Between the check and the hang-up the call can still change, as between looking at the screen and pressing. Only a hang-up that names its call could close that gap.
- A restart of the interface forgets the wish. A press that it had already read is lost with it and is not kept on purpose: the new interface could not know which call it was meant for. A press that the old interface had not read yet does reach the new one, but before that knows of any call, so it does not end one either. The restarted interface shows the call, and End call works again.

Hanging up shows "Ending…" with the timer standing still until the phone service reports the end; the red key asks again. If dialling or ending takes longer than 5 seconds the screen says that the phone is still trying. Dialling goes on until the person cancels.

A normal end closes itself after 5 seconds. Failures stay until closed. New messages do not light the screen: there are only the unread and missed counts.

## Screens

Names as returned by `App::describe`, which tests can use together with the wording and position of everything on the screen.

| Name | Contents |
| --- | --- |
| `home` | Clock, date, Phone (missed), Messages (unread), Contacts, Settings |
| `phone` | "Dial a number", then recent calls |
| `dialler` | Number, matching contact, keys, Call, erase |
| `messages`, `conversation` | "New message" and conversations; messages with state, field, send button |
| `pick-contact`, `type-number` | Whom to write to |
| `contacts`, `person`, `edit-contact` | List; call, message, edit, delete; form |
| `confirm` | Question with the harmless answer in focus |
| `settings`, `appearance`, `time-zone` | Language, text size, Light, Dark or Terminal, 24-hour clock, UTC offset, sharing |
| `location`, `recipients` | Explanation, people, interval, start, send now, stop |
| `dialing`, `ringing`, `incoming`, `active`, `ending`, `not-ended`, `ended`, `call-failed` | Call screens |
| `lock`, `off` | Clock, counts and the two hold buttons; black |

Contacts are matched to numbers by `littleos_proto::number::same`. Until the SIM's country is known, a national and an international number are not taken to be the same person.

A sender or caller that `check::number` refuses is shown by its own name, or "Unknown" if empty. It offers no reply, call or saving, and says why.

In the call list a number that nobody saved is never shortened, because it may be all that tells who called. If it does not fit beside its time, the time goes on the second line. An unknown time is always there. What is shown while the time is not known is in [clock.md](clock.md#what-each-program-does).

While sharing is on, "Sharing location" is in the status bar of every lit screen, shortened to "Sharing" if a 12-hour clock or large counts leave no room.

Unread texts and missed calls are counted beside the signal bars on every screen. Terminal says "2 new 1 missed", or only the sum ("3 new") when "Sharing location" leaves no room for that. Home and the lock screen say them in words in every appearance. Nothing pops up or moves.

## Look

480 x 800, two text sizes (large by default: 31 px body, 32 in Terminal) and three appearances. In Light and Dark the focus is solid ink with paper text, or a heavy outline around coloured buttons and fields. Colour appears only for calling, ending, deleting and failure. Tests compute at least 7:1 contrast (WCAG 2.2 formula) for all text in every appearance, check that everything touchable is at least 64 px each way, and check that fixed wording fits in both languages and sizes.

Terminal looks like a character terminal: green on near-black, one letter per cell and Hangul in two, square outlines, focus in inverse video, a block cursor, titles written as paths and words in brackets for buttons. Amber marks what wants attention and red what ends, deletes or failed. Actions and errors keep their ordinary words, and there is no fake output or animation. Its signs are `*` unread, `<!` missed, `->` outgoing, `<-` incoming, `<x` declined, `@` location, `x` delete and `[x]` chosen.

The appearance is data in `theme.rs` plus a few drawing functions in `screens.rs`. There is one layout for all three, so keys, focus order and touch areas are the same, and the flow tests run again in Terminal.

## Font

LittleOS Sans is generated from Pretendard 1.3.9 (commit `5c41199ea0024a9e0b2cb31735265056e5472d76`) under the SIL Open Font License 1.1. `crates/ui/font/convert.py` pins the source checksums and rebuilds the data; `OFL.txt` is the licence. The derived font does not use the reserved name.

LittleOS Mono, for Terminal, comes the same way from NAVER's D2 Coding 1.4.0 (commit `48d294137e3b65158deef2f5846d2e335e43f92f`) under the same licence, in `OFL-mono.txt`. Bold is the regular weight drawn twice.

Outlines are stored rather than pictures, so every size comes from the same data: regular and semibold with all 11,172 syllables, and light digits for the clock. Sans takes 3.04 MB and Mono 1.70 MB of read-only data. Glyphs are filled with integer arithmetic only and kept in a cache of about 768 KiB. A character the font lacks is drawn as an open box.

## Looking at it

```sh
cargo run --release -p littleos-ui --example shots -- target/shots --sheets
```

This writes every scene in both languages, themes and text sizes. Use `--cost` for drawing times.

Drawing in the guest, timed on 25 December 2026 at 5b9f0c7 with a temporary trace build in the Light appearance: 8.7 ms for the first whole screen, a median of 1.4 ms (at most 3.8) for 26 redraws of 10,000 to 300,000 pixels and 0.24 ms (at most 0.55) for 11 smaller ones. This is QEMU emulation on a Mac that was also doing other work (load average 7), so it only shows that drawing is not a bottleneck there. It says nothing about a handset.

## Known limits

- Service calls are synchronous, so the screen does not react while one is waiting: up to 8 seconds for an action and 12 for stopping sharing if a service hangs. The screen says what it is waiting for first. A service that died answers at once.
- No sound, vibration, proximity sensor or backlight control exists yet. A cheek can press "End call" while the screen is lit.
- Hold times, sleep times and sizes are choices made without testing by children or older people.
- Received text with emoji shows boxes. Right-to-left scripts are not supported.
- Dates and grouping of numbers cover English and Korean usage and a few mobile number layouts.
