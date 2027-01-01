# The Pixel 3a modem over QMI (proposed)

- Status: Proposed. Design only: no code exists and nothing here has run on a phone.
- Requirements: [TEL-001, MSG-001, LOC-001, REL-001, SEC-001](../requirements/README.md). Covers steps 6 and 7 of the [Pixel plan](pixel.md). [modem.md](modem.md) stays the contract for the simulator.

How far to trust a statement:

- **Read**: in a source pinned under [Sources](#sources-and-licences). This is the default.
- **Reported**: one person or project says they saw it on a phone.
- **Guess**: our inference.
- **Phone**: only a phone can show it.

## Summary

1. The rules in `crates/telephony` stay. They stop writing AT text and ask a small interface, `Modem`, for actions. AT becomes one implementation and QMI a second.
2. A new program, `modem`, owns the link to the modem and the helper services it needs. `phone` keeps calls, texts and rules, and speaks QMI through `modem`.
3. Calls and texts are separate services with separate requests. Nothing we read makes a call wait for a text. That is not yet proof.
4. 4G calls are the biggest risk. The modem does the calling itself, but we must give it a data connection, and that needs the IPA data hardware.
5. An Australian provider must refuse service to a phone that it finds is not configured to reach 000. This can stop the project whatever we write.

## 1. The seam

### What stays and what moves

| Stays as it is | Moves behind the interface |
| --- | --- |
| Call phases, collisions, second caller, call log, end reasons | `at.rs`: lines, prompts, late answers |
| Text states, stored before sending, never resent by itself, reassembly, reports, duplicates | Start steps, probing, `ESC` and backspaces |
| `pdu.rs`, `gsm7.rs`, `inbox.rs`, `sharing.rs`, `date.rs` | `AT…` strings now built in `phone.rs`, `calls.rs` and `messages.rs` |
| Permissions, number checks, 000 never blocked by us | Parsing of `+CLCC`, `+CREG`, `+CSQ` and `+CMT` |

`Purpose`, `Outcome` and `Event` are already close to the interface. The leak is that `Command` holds AT text and `Done` returns AT lines.

### Interface

It is `crates/telephony/src/modem.rs`. In short:

```rust
enum Wish {
    ListCalls(CallKey), Dial(CallKey, String), Answer(CallKey), HangUp(CallKey),
    RejectSecond { waiting: bool }, Tone(u8),
    Acknowledge { stored: bool }, SendPart(Id, Submit), Position,
}
trait Modem {
    fn link(&mut self, connected: bool, now: u64);
    fn input(&mut self, bytes: &[u8], now: u64) -> usize;
    fn tick(&mut self, now: u64);
    fn next_deadline(&self, unanswered: bool) -> Option<u64>;
    fn next_ask(&mut self, declined: Option<Ask>, unanswered: bool, now: u64) -> Option<Ask>;
    fn start(&mut self, wish: Wish, now: u64);
    fn next_report(&mut self) -> Option<Report>;    // bytes to send, or what happened
    fn state(&self) -> State;
    fn withdraw_part(&mut self, limit: Option<u64>) -> bool;
    fn hurry_call(&mut self, limit: u64);
}
```

- **The modem asks, the rules answer.** `next_ask` says which kind of wish could start now: one about a call, the call list, or any other. AT needs this because its start sequence and routine questions fit between the wishes in a fixed order. QMI can ask for a call wish while a text is still open.
- **`Outcome` keeps its present meaning.** `TimedOut` means the modem may have acted. `Cancelled` means it cannot have.
- **The rule "calls before texts" stays above the interface.** For AT it still ends a waiting text. QMI has no reason to withdraw one, so there `withdraw_part` can do nothing.
- **Start and recovery live below the interface**, because they have nothing in common.
- **Left out until QMI needs it:** a key for each text, the network's time, end reasons by call, and any mark for an emergency call.

### Keeping AT and the simulator unchanged

- `Phone` becomes `Phone<M = At>`. `Phone::new` still builds the AT one, so existing callers and tests compile unedited.
- **Proof:** every existing telephony and `sim/` test passes with no edit to a test, and the bytes written in recorded dialogues are identical before and after.
- This is one commit with no change in behaviour, before any QMI code.
- The dialogues were recorded on the commit before, in `crates/telephony/tests/recorded`.
- `feature/modem-channels` changes the same files and stays parked. Its tests can be used again.

## 2. Messages

### Framing

Numbers are little-endian.

| Layer | Layout |
| --- | --- |
| QRTR v1 | Eight `u32`: version 1, type, source node, source port, confirm, size, destination node, destination port. Then `size` bytes, padded to 4 |
| QRTR v2 | `u8` version 3, `u8` type, `u8` flags, `u8` option length, `u32` size, four `u16`: source node, source port, destination node, destination port |
| QRTR types | 1 data, 2 hello, 3 bye, 4 new server, 5 server gone, 6 client gone, 7 resume, 10 look up |
| QMI over QRTR | `u8` kind (0 request, 2 response, 4 indication), `u16` transaction, `u16` message, `u16` length, then fields |
| Field | `u8` type, `u16` length, value |
| Result | Field `0x02` in every response: `u16` status (0 is success), `u16` error |

A QRTR service is announced as service, instance, node and port. The modem is node 0 and we are node 1. A packet with the confirm flag must be answered with type 7, or the sender stops. That includes control packets, as NeoSymbian found.

### Services

| Service | Id | Used for |
| --- | --- | --- |
| DMS | 2 | Radio on |
| NAS | 3 | Registration, signal, time |
| WMS | 5 | Texts |
| VOICE | 9 | Calls |
| UIM | 11 | SIM |
| IMSA | 33 | Whether 4G calling is registered |
| WDS, WDA, DPM | 1, 26, 47 | Data connection for 4G calls |
| IMS, PDC | 18, 36 | 4G calling settings, carrier profile |
| Served by us | 14, 49, 64, 770, 4096 | See [section 6](#6-helper-services) |

### Start, SIM, network and time

| Step | Message | Fields used |
| --- | --- | --- |
| Radio on | DMS `0x2E` | `0x01` = `u8` 0. Read back with `0x2D` |
| SIM events | UIM `0x2E` | `0x01` = `u32` 1 |
| SIM state | UIM `0x2F`, indication `0x32` | `0x10`: four `u16`, `u8` cards; each has five `u8` and `u8` applications. Application state 7 is ready, 2 needs a PIN, 3 a PUK |
| Network events | NAS `0x03` | `0x13` serving, `0x17` time, `0x18` system, `0x19` signal, each `u8` 1 |
| Registration | NAS `0x24`, both ways | `0x01`: `u8` state, calls attached, data attached, network, `u8` count, radios (`4` 2G, `5` 3G, `8` 4G). `0x12`: `u16` MCC, `u16` MNC, name. State 1 registered, 2 searching, 3 denied |
| Can it make 4G calls here | NAS `0x4D` | `0x21` and `0x29` (`u8` each), `0x2A` `u32` voice domain: 1 is IMS. Indication `0x4E` only says that it is time to ask: it numbers its fields differently from `0x24` on, and libqmi knows no field for the last two there |
| Signal | NAS `0x4F`, indication `0x51` | `0x14`: `i8` RSSI, `i8` RSRQ, `i16` RSRP, `i16` SNR |
| Network time | NAS indication `0x4C` | `0x01`: `u16` year, then `u8` month, day, hour, minute, second, weekday. `0x10`: `i8` quarter hours from UTC. Ask with `0x7D`, answer in `0x11` |
| Home country | NAS `0x25` | `0x01`: `u16` MCC, `u16` MNC. We never need to read the IMSI |

- **Readiness is per service.** `Link(Ready)` for calls needs only VOICE and the radio on. A missing WMS must not delay a call.
- **Turn the radio on without a SIM too.** NeoSymbian waits for a SIM, which would leave no way to an emergency call.
- **Signal fields for a radio not in use still arrive, with invalid values** (reported). Read only the one for the serving radio.
- PIN entry stays unimplemented, as today. Its message is UIM `0x26`.

### Calls

| Action | Message | Fields |
| --- | --- | --- |
| Turn on call events | VOICE `0x03` | `0x13` = `u8` 1 |
| Dial | VOICE `0x20` | `0x01` digits as text. `0x10` = `u8` call type, 0 for voice ([emergency](#4-emergency-calls)). Answer: `0x10` = `u8` call id |
| Answer | VOICE `0x22` | `0x01` = `u8` id |
| End, reject | VOICE `0x21` | `0x01` = `u8` id |
| Call list | VOICE `0x2F` | Answer `0x10`: `u8` count, then 7 × `u8` each: id, state, type, direction, mode, in a conference, line. `0x11`: `u8` count, then id, presentation, `u8` length, digits |
| Call state, incoming call | VOICE indication `0x2E` | The same lists in `0x01` and `0x10` |
| Tone | VOICE `0x29`, `0x2A` | Start: `0x01` = `u8` id, `u8` character. Stop: `0x01` = `u8` id |

Call states: 1 starting, 2 incoming, 3 talking, 4 being set up, 5 ringing at the other end, 6 held, 7 waiting, 8 ending, 9 ended, 10 setup. Direction 1 is ours, 2 is theirs.

- **The list is the truth.** Each indication carries every call. We replace our list with it rather than applying changes.
- **An incoming call exists from state 10 but can only be answered from state 2** (reported). An early "answer" is kept and sent when it reaches 2.
- **A second caller is ended by its own id.** AT needed a special command.
- **End reason:** libqmi does not describe a field for it in the call list. Until a phone shows one, a call that ended while ringing is "ended", not "busy". The simulator's busy and no-answer cases must not be copied into QMI on trust.

### Texts

| Action | Message | Fields |
| --- | --- | --- |
| Turn on text events | WMS `0x01` | `0x10` = `u8` 1 |
| Route texts to us | WMS `0x32` | `0x01`: `u16` count, then `u8` kind 0, class, storage, action. Classes 0, 1, 3 and none (4): storage `0xFF`, action 2, "hand over only". Class 2: storage 0, action 1. `0x10` = `u8` 1 sends us delivery reports |
| Text or report arrives | WMS indication `0x01` | `0x11`: `u8` 0 if an acknowledgement is wanted, `u32` key, `u8` format (6), `u16` length, the TPDU with no centre address (reported) |
| Acknowledge | WMS `0x37` | `0x01`: `u32` key, `u8` 1 (3GPP), `u8` success. `0x11` = `u8` RP cause, `u8` TP cause when refusing |
| Send | WMS `0x20` | `0x01`: `u8` format 6, `u16` length, `0x00` and the TPDU. Answer `0x01` = `u16` reference. On failure `0x12` = `u16` RP cause, `u8` TP cause, and `0x13` = `u8` temporary or permanent |
| Texts kept by the modem | WMS `0x31`, `0x22`, `0x24` | List by storage and tag, read, delete |

- **Acknowledge only once stored.** The arrival becomes `Report::Text`. `Acknowledge { stored: true }` is sent only after the data service confirms, as today.
- **On a storage failure we stay silent**, as today. `success` = 0 exists and could make the network retry sooner, but how it behaves is unknown (phone).
- **How long the modem waits is unknown** (phone). We keep today's 15 s. After that the text may come again, and the check on the whole PDU finds the copy.
- **ModemManager is not a model here.** It acknowledges before it stores.
- **A delivery report** arrives the same way and is matched by the reference.
- **At start, list, read, store, then delete** texts the modem kept while we were away. Delete only after storing.

### When messages go wrong

Every request has its own transaction number and time limit. A restart of the phone service uses new QRTR ports, so answers to the old one cannot reach the new one.

| Message | Lost | Late | Malformed | Repeated |
| --- | --- | --- | --- | --- |
| Registration, signal, time, SIM | Asked again every 30 s | Applied if newer than what we have | Dropped. The old value is kept, then marked unknown after two failed queries | No effect |
| Dial answer | After 10 s ask for the call list. **Never dial again by ourselves** | Its call id is used if our call is still open. If the person has ended it, end that id | Treated as lost | Ignored: the transaction is closed |
| Answer, End | After 5 s ask for the call list. Repeat End while the call is listed, once a second. Do not repeat Answer unless it is still incoming | Ignored, the list decides | Treated as lost | Ignored |
| Call list | Asked every 5 s while any call is open | Replaced by any later one | The whole list is dropped and asked for again. Never half applied | No effect |
| Text arrival | The network sends it again (guess) | Stored and acknowledged. A refused acknowledgement is not an error for the person | Not acknowledged, counted, logged as a length only | Found by the whole PDU: acknowledged, not shown twice |
| Send answer | After 60 s the text is Failed and may have gone out. **Never sent again by ourselves** | Within 2 minutes it corrects the state, as today | Treated as lost | Ignored |
| Acknowledgement answer | Nothing. A repeat is found as a copy | Ignored | Ignored | Ignored |
| Service gone or modem restart | Every open wish ends: "not sent" if it never left, otherwise "may have acted". A call in progress ends as "connection lost" | | | |

The limits 10 s, 5 s and 60 s are proposals. ModemManager waits 5 minutes for a send. A phone run must measure real answers before we fix them.

### Bounds

Everything from the modem is untrusted. The parsers are in `crates/qmi`. They borrow from the frame, copy only checked values, and never allocate.

| Item | Limit | Above it |
| --- | --- | --- |
| Frame to `phone` | 4 KiB | Dropped and counted |
| Frame to `modem` | 16 KiB | Dropped and counted |
| QRTR `size`, QMI and field lengths | Must fit in what holds them. QMI length must equal the rest of the frame | Whole message dropped |
| Fields in a message | 64. A repeated field type drops the message | Same |
| Calls | 8. Ids non-zero and unique | List dropped |
| Digits in a number | 40, only `0-9 + * #` | Shown as unknown. The call is kept |
| A number for a call that is not in the list | None. It is the sign of a wrong length | List dropped |
| TPDU | 176 bytes | Not acknowledged, counted |
| Cards, applications per card | 4, 8 | Dropped |
| Network name | 64 bytes, valid text, no control characters | Numeric code shown |
| Stored-text list | 255 | First 255 handled, then listed again |
| Announced services | 256. Only nodes we know | Ignored |
| Unknown fields and messages | Skipped | Counted by id, contents not logged |

Counters, kinds and lengths may be logged. Numbers, texts, names and raw frames may not.

## 3. Calls against texts

Today's delay to 000 comes from AT: one command line, blocked while the modem handles a text. It was measured in the simulator at about 19 s when the modem goes quiet.

**What the documents show**

- VOICE and WMS are separate services on separate ports, with their own transaction numbers.
- Linux's QRTR counts unread packets per destination port, so a stalled WMS port does not by itself stop VOICE.
- No description we read says Dial waits for Raw Send. None says it does not.
- On 4G both are signalling over the packet network. There is no obvious radio reason to wait (guess).

**What can still delay a call on our side**

- All QRTR traffic shares one GLINK channel. If the modem stops giving receive buffers, everything stops. `modem` keeps room for a call request: helper and text traffic may never take the last buffer.
- `modem` or `phone` being busy or restarting. Restart times must be measured again with two programs.

**What only a phone can show**

- The time from Dial to its answer and to state 4, with and without a text open. Use a ten-part text and a weak signal.
- Whether a call stops a text, and what the text's answer then says.
- Whether several Raw Sends may be open. We send one at a time anyway.

Target: a Dial leaves our side within 100 ms whatever a text is doing. Host tests can prove that. The modem's share cannot be promised.

## 4. Emergency calls

### How QMI marks them

- libqmi lists call type `0x09`, emergency, in its call list. It describes no call type field for Dial.
- oFono sends Dial field `0x10` as the call type, with 0 for a normal call.
- An oFono fork at sysmocom reportedly sends `0x09` there for emergency numbers and saw an emergency setup on a test network with a Sierra MC7304. We saw this only as a search extract, because the site refuses automated reading. **A person must read that commit before we rely on it.**
- The IMS data service has a connection type "emergency" (2), so an emergency call over 4G may ask us for a second data connection.

### Which numbers

TS 22.101 section 10.1.1 (18.6.0) says a phone recognises:

- 112 and 911 always
- numbers stored on the SIM
- numbers sent by the network
- **000 only when no SIM is present**, unless the SIM or the network lists it

So a modem may treat 000 with a foreign SIM as an ordinary number. We therefore decide ourselves: 000, 112 and 911 are always marked, plus numbers from the SIM and network once we can read them.

### Rules

- An emergency Dial goes out whatever we believe about SIM, PIN, registration, IMS or signal. The modem decides.
- If the modem refuses the emergency mark as an unknown or invalid field, whether to dial again as a normal call at once is an owner decision. A person in danger is better served by a second try. It must not happen after a timeout, because the first call may be in progress.
- If VOICE is not there, the screen says so at once. It never shows "calling" without a request having left.
- Airplane mode, once it exists, must turn the radio on for an emergency call.

### Without a SIM or registration

The specification says such calls shall be supported by the phone and leaves acceptance to national authorities. What this modem does when 4G calling was never set up is unknown. The network side in Australia was not established from a source.

### What a test must never do

- **Never dial 000, 112 or 911, or any number the SIM or network lists as emergency, on a phone with its radio on.** That includes no SIM, bad signal and "just to see the first message".
- Never send call type `0x09` to a real modem with **any** number. The mark may route the call to emergency services whatever the digits are.
- Development builds for the phone refuse both inside `modem`, by a list compiled in. Removing that needs the owner's decision and an authorised procedure.
- A build with that block must say on its screen that it cannot call 000. It must never be someone's only phone.
- Host tests and the simulator cover these numbers with fakes only.
- An authorised test means a carrier's lab or a private test network, arranged first.

## 5. 4G calls

Australia's 3G networks are off, so there is nothing to fall back to. Without 4G calling this is not a phone.

### Who does what

| Part | Done by | Basis |
| --- | --- | --- |
| Registering with the calling system (IMS), its signalling and codecs | The modem | Read: 81voltd contains none of it |
| Dial, answer and end | VOICE, as for any call | Reported |
| The data connection the modem asks for | **Us**, on service 770 | Read |
| Data hardware (IPA) and its firmware | **Us** | Reported: without it the modem crashes on 4G |
| Carrier profile, which says how this carrier does it | In the phone's firmware. Someone must select it | Reported |
| 4G calling switched on | IMS `0x8F`, field `0x10` | Read. A OnePlus 6T answered error 70 to reading the setting |
| Whether this phone is accepted | The carrier | Read |

### What 81voltd supplies

It serves service 770, version 1. The modem asks and we answer.

| Message | Fields |
| --- | --- |
| Start `0x20` | `0x01`: `u8` length and APN, `u32` type 0–5, `u32`, `u32` family (1 is IPv6), then 4 bytes for the profile. `0x10` = `u32` request number. `0x13` = `u32` |
| Its answer | `0x02` result, `0x10` = `u8` connection id, `0x11` = `u32` request number, `0x12` = `u32` from `0x13` |
| Connection up or down, indication `0x20` | `0x02`, `0x01` = `u8` id, `0x10` = `u32` request number, `0x11`: `u32` family, `u8` length, address as text |
| Stop `0x21` | `0x01` = `u8` id, `0x10` = `u32`. Answer `0x02`, `0x10` = `0xFA`, `0x11` = `u32` echoed |

81voltd opens the connection through ModemManager and reports the address. It answers every other request with success.

**The two descriptions disagree.** libqmi names the first two numbers "APN type" and "radio type" and the last 4 bytes one profile number. 81voltd calls them "unknown", "which profiles to use" and two 16-bit profile numbers. Field `0x13` is an instance in libqmi and a subscription in 81voltd. Record the real bytes before choosing.

**What we do better:**

- Tell the modem when the connection fails. 81voltd does not.
- Close connections on Stop and when `modem` restarts.
- Allow only the types and names in our carrier table, and at most 4 connections.

**Order at start:** IPA ready → carrier profile selected → service 770 announced → radio on → modem asks → DPM opens the port, WDA sets the format, WDS starts the connection → address reported → IMSA `0x20` says registered (2) and `0x21` says voice available (2).

A user of a OnePlus 6T reported that the modem asked for its connection once and did not retry after a failure. So everything must be ready before the radio goes on.

### Optus and Telstra

**Facts**

- One developer wrote on 31 July 2024 that 81voltd worked on a Pixel 3a with Optus and not with Telstra. No reason was given. This was **before** the 3G networks closed on 28 October 2024.
- The Debian wiki reports calls with sound on a Pixel 3a with Mobian's image of 26 July 2026, on NTT Docomo and IIJmio in Japan. The user had first made 4G calls on that SIM under Android.
- The wiki gives commands to list and select the carrier profile. It does not know whether that step is needed.
- Telstra lists "Google Pixel phones all models", if bought from Telstra, as able to make 4G calls. Its separate table of devices tested for 4G **emergency** calls has the Pixel 3, 3 XL and 4 onwards. The 3a is not in it. That table is headed as roaming devices, so its absence is not proof.

**Guesses at the cause, most likely first**

1. The Telstra profile was not selected, or was not in that firmware.
2. Telstra needs settings that 81voltd or ModemManager did not give, such as the APN or address family.
3. Telstra did not accept that phone model for 4G calls at the time.

The first run can tell these apart: the profile in use, whether the modem asked for a connection, whether it came up, and the IMSA error code.

### The rule on 000

The Telecommunications (Emergency Call Service) Determination 2019, as in force on 1 November 2025, sections 64 to 69:

- A provider must identify whether a customer's phone is configured to reach the emergency service on its own network and, when that is unavailable, on the others.
- If not, it must not supply service to that phone. For a current customer it gives notice of 28 to 35 days.
- ACMA proposed further changes to these rules in July 2026. We did not establish whether they were made.

Telstra says it blocks by model code (TAC), not single phones, that it uses call records among other sources, and that it cannot verify modified devices.

What follows, in our reading, which is not legal advice:

- A Pixel 3a with our software looks to the network like any Pixel 3a. **It may be accepted although it cannot call 000.** That is a danger to the person, not a success.
- If its behaviour is noticed, service could stop. Because the block is by model, others with a Pixel 3a could in principle be affected.
- Ask the carrier before the first run with a SIM, saying plainly that the software is changed.

## 6. Helper services

The modem expects these from us. The first four are needed before or while it registers.

| Service | Id | What it does | Our rules |
| --- | --- | --- | --- |
| Remote files (rmtfs) | 14 | The modem reads and writes its settings: open 1, close 2, transfer 3, buffer address 4, error 5. Transfer: `u32` handle, `u8` direction, `u8` count of {`u32` sector, `u32` address, `u32` sectors}, `u8` sync | Four names only: `modem_fs1`, `modem_fs2`, `modem_fsg`, `modem_fsc`. **Writes change a copy in RAM.** Each copy has the partition's size and never grows. Every address must lie in the shared 2 MiB at `0xfc201000` |
| Domain lookup | 64 | Says which parts run on which processor: `0x20`, name in, list out | A fixed table for SDM670: ADSP audio and root, CDSP root, modem root and Wi-Fi |
| File transfer | 4096 | TFTP over QRTR. The modem reads extra firmware files and writes small temporary ones | Reads only under the firmware folder. Writes to RAM, 1 MiB in all, 32 files. No `..`, block at most 8 KiB, window at most 16 |
| IPA handshake | 49 | We serve `0x20` and `0x35`, and call the modem's `0x21` with the memory layout | Values come from the kernel driver, never from the modem |
| Shutdown notices | 43 | Orderly stop and restart | |
| IMS data | 770 | Section 5 | |

- **RAM only has a cost:** the modem relearns its network at each start (reported), and a selected carrier profile may be lost too (guess). If so, `modem` selects it at each start.
- **The board record** in shared memory item 134 must be written before the modem starts, or a Pixel's modem crashes. Two sources agree. The kernel does this.
- **A fuse against writes:** `modem` has no right to write any partition, so a bug cannot break the rule in [pixel.md](pixel.md#safety-rules).

### Which program

| Option | For | Against |
| --- | --- | --- |
| Everything in `phone` | One program between a person and 000. No extra IPC | A bug in text parsing also stops the modem's file service. The program that reads texts would hold the radio's settings |
| **`modem` and `phone`** (proposed) | A crash of `phone` leaves the modem registered and a call running. `phone` never sees the radio's settings | Calls need two programs. One more hop |
| One program per helper | Smallest rights | Five programs that must all live for the modem to live. No gain in safety |

NeoSymbian also separates the hub from the phone logic, and reports that the modem took about 9 s to register again after a restart.

- `phone` may call `modem`. `modem` may only notify `phone`, and calls nobody. The call graph stays without loops.
- `modem` lets `phone` use only the services and message ids in section 2. Radio reset, carrier profile, IMS settings and data connections stay in `modem`.
- `modem` never parses a text or a number, except for the emergency block in development builds.
- If `modem` crashes, the kernel stops and restarts the real modem with it. Its file copies are gone, so carrying on is not safe.
- ADR-0005 needs an amendment for the new program and its manifest entry. Location needs GPS through another service (16), which is outside this design.

## 7. What the kernel offers

The kernel keeps everything that can reach physical memory: secure calls, shared memory, GLINK, clocks, loading and checking the modem firmware, IPA and its address translation. This lists only what programs see.

| Interface | Held by | Limits |
| --- | --- | --- |
| Packet channel `IPCRTR`: send one frame, receive one frame, wait | `modem` | Frames of at most 16 KiB, copied. Fixed queues. Send reports "full" instead of blocking |
| Modem power: start, stop, and an event for ready, crashed or stopped | `modem` | At most 3 starts, then one every 5 minutes |
| Read one of four partitions into a buffer | `modem` | Read only, by name from a fixed list. No write call exists |
| Shared file buffer: copy in, copy out | `modem` | Offset and length inside 2 MiB. Not mapped |
| Read firmware files for the modem | `modem` | Read only, from the modem firmware partition |
| IPA: ready event, memory layout, start or stop one data connection | `modem` | At most 4. No packet contents, no addresses |
| The modem's crash message | `modem` | 256 bytes, may identify the person, not logged as is |

- `phone` gets **no device** on the Pixel. Its port exists only on the emulator.
- The kernel treats shared memory as hostile: read each value once, check it, then use the copy.
- Whether the modem can reach memory outside its own areas depends on protections the kernel driver must set and check. That belongs in the driver's design.
- **Open:** whether IMS needs packets to pass through us. 81voltd only opens the connection, but the OnePlus report says texts failed until the network interface was up with its address. If packets must pass, `modem` needs a data channel too, and perhaps some IPv6.

## 8. Call audio

- The sound runs on a separate audio processor (ADSP), which has its own firmware and exchanges voice with the modem directly.
- We would control it with APR messages on the GLINK channel `apr_audio_svc`: start a voice session (`VoiceMMode1`), choose microphone and speaker, volume, mute.
- The amplifiers (two CS35L36) and the microphone chip (RT5514) need their own drivers over I2C or SPI.
- NeoSymbian and the SDM670 Linux patches both have this working, so it is work rather than an unknown.

**It can wait.** NeoSymbian's calls connected silently before it had audio. Registration, texts, ringing, answering and call state can all be tested first. A silent call is still not a usable call, and must not be reported as TEL-001 done. Audio should be its own program, so a sound fault cannot end a call.

## 9. Order of work

### On this Mac, no phone

| | Work | Shows |
| --- | --- | --- |
| 1 | The seam, AT only | Existing tests unedited, same bytes written |
| 2 | QRTR and QMI parsing, with every bound in section 2 | Published examples, each length wrong by one, every cut point |
| 3 | A fake modem that speaks QMI, sharing the network model of `sim/` | Late, lost, repeated and malformed messages |
| 4 | Calls, texts, SIM and registration over QMI | **The same scenario tests run against AT and QMI** |
| 5 | Helper services, with files kept in RAM | A file write past the end, bad addresses, `..`, endless requests |
| 6 | IMS data service, with refusal and restart | The connection is asked for once, and is ready |
| 7 | `modem` and `phone` as programs on the emulator | Either one killed at every step. Dial time while a text is open |

- The fake modem is our reading of the documents. Passing against it says nothing about the real one.
- **Steps 1 and 2 are safe to start now.** Decide on steps 5 and 6 after the first phone run, which may change them.
- Generated and broken-input tests run only through the guard described in [AGENTS.md](../../AGENTS.md).

A cheaper check comes first: run **Linux with 81voltd on the owner's phone and SIM** before building steps 5 to 7. If it cannot make 4G calls there, ours will not either. It needs the owner's go-ahead, and it must be a RAM start or another agreed way that writes no radio partition. Its file service must be started read-only.

### First phone run with a SIM

Before: stock Android on the same phone and SIM makes a 4G call to a number the owner controls. The carrier has been asked. Radio partitions are backed up. The emergency block is on and shown on the screen.

Record, with times from start:

| | Record |
| --- | --- |
| Identity | Model, firmware build, modem build, our commit. **IMEI, IMSI, ICCID and numbers never read, or masked to `***` before they are written** |
| Start | Modem ready, each service announced (id, version, instance), any crash message |
| Helpers | Files opened and refused, bytes written to RAM, TFTP names, domain queries |
| SIM and network | SIM state (not its id), registration states, MCC and MNC, radio, band if given, signal |
| 4G calling | Fields `0x21`, `0x29`, `0x2A`. Carrier profile in use, by name. IMS settings, or the error |
| IMS data | The exact bytes of each request with addresses masked, whether it came up, the end reason, whether it was asked for again |
| IMSA | Registration state, error code and technology. The error text only after checking that it holds no number |
| Stability | 30 minutes registered on 4G. Restarts of the modem |

Stop there. Texts, then calls to the owner's own second phone, are later runs, each with its own go-ahead. **No emergency number in any of them.**

Logs stay outside the repository until a person has checked them. Cell ids and the exact time together show a place, so cell ids are masked too.

## NeoSymbian: reuse or write our own?

| Part | Size there | Choice |
| --- | --- | --- |
| QRTR and QMI parsing | Small | **Our own.** Theirs allocates, takes the first of repeated fields, and reads missing control words as 0 |
| Calls and texts | `modem` 1,769 lines plus parts | **Our own.** The rules differ from ours, below |
| Helper services | `hub` 1,076 lines, `tftp` 543 | **Our own, with theirs as a guide.** Reuse is possible for small parts, with attribution |
| Call audio | `apr` 2,490 lines | **Decide later.** The best candidate for reuse, because the value is in the tables |

What we found by reading their code at the pinned commit:

- **The file service can be made to run out of memory.** A write grows its copy to whatever sector the modem names, up to about 2 TiB. Linux's version stops at 16 MiB.
- Numbers under five digits are refused, on purpose, so it cannot dial 000. The radio stays off without a SIM.
- A call stuck for 30 s while starting is shown as ended without asking the modem, which may still be calling.
- A text is dropped after 60 s without an answer, with no handling of a late one.

Its value is as evidence. It is the only non-Linux system we know that ran this modem. Its calls fell back to 3G with voice set to `cs-only`, and it lists 4G calls as not started.

## Risks, in order

1. **4G calls do not work on the owner's network.** The only Australian report is one person's, from before 3G closed: Optus yes, Telstra no.
2. **000 cannot be reached, or cannot be shown to work.** This may also end the service.
3. **The IPA hardware.** It is needed just to stay on 4G, and is the largest unknown in the kernel.
4. **The carrier profile** may need selecting at every start, and we have not seen how that behaves with files in RAM.
5. **Whether IMS packets pass through us.**
6. **Two programs and a modem restart** make the worst case for a call longer than today.
7. **Sparse sources.** Several layouts rest on one project. Two descriptions of the IMS service disagree.
8. **Behaviour we assume:** acknowledgement times, end reasons, texts during calls.

## Decisions needed

| | Who | Decision | Proposed |
| --- | --- | --- | --- |
| 1 | Owner | Which carrier, and ask it about a Pixel 3a with changed software | **Decided 1 January 2027: Optus** |
| 2 | Owner | Test Linux with 81voltd on the phone before we build the QMI helpers | **Decided 1 January 2027: yes.** See the [test plan](pixel-4g-test.md) |
| 3 | Owner | Development builds block 000 and say so | Yes |
| 4 | Owner | If the emergency mark is refused, try once as a normal call | Yes, only on a clear refusal |
| 5 | Coordinator | A separate `modem` program, amending ADR-0005 | Yes |
| 6 | Coordinator | What happens to `feature/modem-channels` before the seam | Leave it parked. Reuse its tests later |
| 7 | Coordinator | Start steps 1 and 2 now | Yes |
| 8 | Owner | Someone reads the oFono fork's emergency commit | Needed before any emergency code |

## Sources and licences

Licences were read in each repository. GPL and LGPL sources gave facts only. No code was copied from any source.

| Source | Commit | Licence | Used for |
| --- | --- | --- | --- |
| [libqmi](https://gitlab.freedesktop.org/mobile-broadband/libqmi) | `1cad48593c83` | GPL and LGPL texts in the repository | Message ids and fields |
| [ModemManager](https://gitlab.freedesktop.org/mobile-broadband/ModemManager) | `2c0ecd73fc02` | GPL and LGPL texts in the repository | Text acknowledgement, time limits |
| [oFono](https://git.kernel.org/pub/scm/network/ofono/ofono.git) | `00c3cb126746`, dialling added in `39fa992f074e` | GPL-2.0 | Dial call type |
| [81voltd](https://gitlab.postmarketos.org/modem/81voltd) | `41925112e607` | GPL-2.0 or later | IMS data service |
| Linux | `f69035c81d74` | GPL-2.0 | QRTR, IPA messages, domain table |
| [SDM670 patches](https://gitlab.com/sdm670-mainline/linux-patches) | `5ae5d89b91d7` (`sdm670-v7.3.7`) | GPL-2.0 for the driver read | Modem, IPA and board record. Mainline at our pin has none of these for SDM670 |
| [qrtr](https://github.com/linux-msm/qrtr) | `29e36ae16438` | BSD, 3 clauses | Packet layout |
| [rmtfs](https://github.com/linux-msm/rmtfs) | `b30a3eb38f9a` | BSD, 3 clauses | File service |
| [pd-mapper](https://github.com/linux-msm/pd-mapper) | `34ae9570a7ab` | BSD, 3 clauses | Domain lookup |
| [tqftpserv](https://github.com/linux-msm/tqftpserv) | `d46637eb3394` | BSD, 3 clauses | File transfer |
| [NeoSymbian neohw](https://github.com/NeoSymbian/neohw) | `0d163000a0cd` | Apache-2.0 | Review, reported behaviour |
| [NeoSymbian docs](https://github.com/NeoSymbian/docs) | `ac87e024f210` | Apache-2.0 | Reported behaviour on a 3a XL |

The four `linux-msm` tools are BSD, not GPL, so their code could be reused with its notice.

Read on 1 January 2027:

- [3GPP TS 22.101](https://www.3gpp.org/ftp/Specs/archive/22_series/22.101/) 18.6.0 (`22101-i60.zip`), SHA-256 `67e6cf4c3c446a1f4654087f97efbd1650cc272c5d3baf5a39dcee329c932f6c`
- [Emergency Call Service Determination 2019](https://www.legislation.gov.au/F2019L01509/2025-11-01/2025-11-01/text/original/epub/OEBPS/document_1/document_1.html), as in force on 1 November 2025
- [ACMA proposal of July 2026](https://www.acma.gov.au/consultations/2026-07/proposed-updates-emergency-call-service-determination), seen as a search extract only
- Telstra: [device blocking](https://telstra.com.au/support/mobiles-devices/3g-determination) and [4G calling](https://www.telstra.com.au/support/mobiles-devices/enable-volte-mobile-phone). Optus's page refused automated reading
- [Debian wiki, Pixel 3a](https://wiki.debian.org/InstallingDebianOn/Google/Pixel3a)
- [Calls and texts on a OnePlus 6T](https://danieljohnmorris.com/writing/omarchy-6t-calls-and-sms), 14 September 2026: a related chip, one user
- [oFono fork, emergency call type](https://gitea.sysmocom.de/sysmocom/ofono/commit/4925c0af99217263e3bf27446465e055572003d4), seen as a search extract only
