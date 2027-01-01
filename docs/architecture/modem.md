# Modem dialogue (proposed)

The exact conversation between the phone service (`crates/telephony`) and a modem, for [TEL-001](../requirements/functional/telephony.md), [MSG-001](../requirements/functional/messaging.md) and [LOC-001](../requirements/functional/location.md). It refines the modem section of the [virtual phone architecture](virtual-phone.md). The only modem used so far is the host simulator. Nothing here is evidence about a real modem, carrier or emergency call.

## Specifications

Release 18 versions. The clauses used here were read on 25 December 2026 in these files from the [3GPP archive](https://www.3gpp.org/ftp/Specs/archive/).

| Specification | Version | Used for | SHA-256 of the archive |
| --- | --- | --- | --- |
| TS 27.007 | 18.8.0 (`27007-i80.zip`) | Calls, registration, signal, SIM | `5d417dbe118656769fa1a8607adad4ea4890b4f22d937dbb083908788a1525e9` |
| TS 27.005 | 18.0.0 (`27005-i00.zip`) | SMS commands, PDU mode | `00e6fbdb7d19af7a9c0c178fc958d2f1a311f75a03ba8f8b2a8678bd180c35ab` |
| TS 23.040 | 18.0.0 (`23040-i00.zip`) | SMS TPDU, concatenation, reports | `fe5b845611e88a8ec2cb2bb7b827f186c2d513ddea6ca2a807ac3cd1694bc576` |
| TS 23.038 | 18.0.0 (`23038-i00.zip`) | 7-bit alphabet, data coding scheme | `983056d20781f35dd72ac19ff93c25e6ad0f8ee75ce643bf1ea5c06e84f0c830` |
| TS 24.011 | 18.0.0 (`24011-i00.zip`), read on 26 December 2026 | How long a modem waits for an acknowledgement | `47a05c34ddbf05530fa7fae7274236fc6dd2840a04b6c4f336da1b66fa7ecbd9` |

The SIM's country comes from the ITU-T lists of mobile country codes ([E.212 list, position on 1 February 2017](https://www.itu.int/dms_pub/itu-t/opb/sp/T-SP-E.212A-2017-PDF-E.pdf), SHA-256 `432fc3cf139ae94644176ad106be0382767a0ca2e978f9d2e688c8051b75c9c9`) and calling codes ([E.164 list, position on 15 December 2016](https://www.itu.int/dms_pub/itu-t/opb/sp/T-SP-E.164D-2016-PDF-E.pdf), SHA-256 `c52a37282b51777656f18b5200de3433b8af5985384037d4c5dd963424955ce2`). Newer editions were not checked.

`AT+LGNSS?` is our own and exists only in the simulator.

## Framing

- The phone ends a command with `<CR>`. Commands are upper case with no spaces. One command is outstanding at a time: the next is sent only after a final result or a time limit. The one exception is an SMS, which a call does not wait for (see [Calls before SMS](#calls-before-sms)).
- The modem sends each line as `<CR><LF>text<CR><LF>`. The phone accepts any mix of CR and LF and ignores empty lines. Only bytes 0x20 to 0x7E are valid in a line; a line with others, or over 512 bytes, is dropped whole.
- Final results: `OK`, `ERROR`, `+CME ERROR: <n>`, `+CMS ERROR: <n>`. `ATD` and `ATA` may also end with `NO CARRIER`, `BUSY`, `NO ANSWER` or `NO DIALTONE`. Each command gets exactly one.
- Unsolicited lines may appear between any two whole lines, including before a response. They must not appear between a `+CMT`/`+CDS` header and its PDU, or between `<CR><LF>> ` and the final result of a cancelled `AT+CMGS`.
- Echo is tolerated: a line starting `AT` is ignored.

## Start and recovery

Run when the port connects, when the phone service starts, and after any command times out. The modem's settings are assumed lost each time.

1. Every second until answered, send `<ESC>AT+CSQ<CR>`. The ESC cancels a half-entered PDU; at any other time the modem ignores it. If the port stalled in the middle of a command, backspaces (0x08) come before the ESC and erase what the modem has of it. Success is a `+CSQ:` line followed by `OK`. An `OK` alone is a late answer to something older and is ignored.
2. Wait for 200 ms without a response line, so late answers drain.
3. Send in order:

| Command | Expected | If it fails |
| --- | --- | --- |
| `ATE0` | `OK` | continue |
| `AT+CMEE=1` | `OK` | continue |
| `AT+CPIN?` | `+CPIN: READY`, `OK` | see below |
| `AT+CIMI` | `<IMSI>` as a line of digits, `OK` | country unknown, continue |
| `AT+CMGF=0` | `OK` | SMS unavailable, retry whole sequence in 10 s |
| `AT+CSMS=1` | `+CSMS: 1,1,1` or `1,1,0`, `OK` | same |
| `AT+CNMI=2,2,0,1,0` | `OK` | same |
| `AT+CLIP=1` | `OK` | continue |
| `AT+CCWA=1` | `OK` | continue |
| `AT+CREG=1` | `OK` | continue |
| `AT+CREG?` | `+CREG: 1,<stat>`, `OK` | continue |
| `AT+CLCC` | zero or more `+CLCC:`, `OK` | continue |

`+CPIN: SIM PIN`, any other `+CPIN` value, or `+CME ERROR: 10` means no usable SIM. The rest still runs, and the sequence repeats every 10 s, or at once on an unsolicited `+CPIN: READY`. PIN entry is not implemented.

The first three digits of the IMSI give the country calling code, by a table of the larger networks in `crates/telephony/src/country.rs`. The data service stores it to compare national and international numbers. The IMSI itself is neither stored nor logged. For test networks (001) and unlisted countries nothing is stored.

A call found by this `AT+CLCC` is adopted, so a phone-service crash does not lose a live call. Its duration is then counted from adoption.

## Timeouts

| Command | Limit |
| --- | --- |
| `AT+CSQ` as a probe | 1 s |
| `AT+LGNSS?`, towards the location service | 3 s |
| `ATD` | 30 s |
| `ATA` | 20 s |
| `AT+CHUP`, `AT+CHLD=0` | 10 s |
| `AT+CMGS`, to the prompt | 5 s |
| `AT+CMGS`, after the PDU | 60 s |
| all others | 5 s |

After a timeout the phone restarts the sequence above, except when a call goes before an SMS. The result of the timed-out command is unknown. An acknowledgement that was still owed is dropped, because the modem delivers the message again. If the port did not take a whole command, what is left is discarded, so nothing goes out long after it was meant.

If `ATD` or `ATA` has no answer, `AT+CLCC` comes first in the new session. The command is repeated only if the modem does not have the call.

Five unanswered probes show as no modem. If the port disconnects, that shows at once.

## Network

- `AT+CREG?` returns `+CREG: <n>,<stat>`. The unsolicited form is `+CREG: <stat>`. One field is always read as unsolicited. Status 1, 6, 9 is home; 5, 7, 10 roaming; 3 and 8 denied; others searching.
- Status 6 and 7 mean registered for SMS only. They show as home or roaming because `proto` has no separate state. A call is then refused by the modem and ends as failed.
- `AT+CSQ` returns `+CSQ: <rssi>,<ber>`. Polled every 10 s and right after registration changes.
- Every 60 s the phone repeats `AT+CREG?`, in case a line was lost. Every 10 s, together with the signal poll, it repeats `AT+CNMI=2,2,0,1,0`, in case the modem disabled delivery (see [SMS](#sms)). Bars: rssi 0-1 or 99 = 0, 2-6 = 1, 7-12 = 2, 13-18 = 3, 19-31 = 4. Zero when unregistered.

## Calls

| Purpose | Phone sends | Modem answers |
| --- | --- | --- |
| Dial | `ATD<number>;` | `OK` as soon as the attempt starts, or its refusal |
| Progress | `AT+CLCC` | `+CLCC: <id>,<dir>,<stat>,<mode>,<mpty>,"<number>",<type>` per call, then `OK` |
| Answer | `ATA` | `OK` when connected, `NO CARRIER` if the caller has gone |
| Hang up or reject | `AT+CHUP`, then `AT+CLCC` | `OK`, and no `NO CARRIER`. The call is no longer listed |
| Reject a second call | `AT+CHLD=0` | `OK`; the active call is untouched |
| Tone | `AT+VTS=<c>`, c one of `0-9*#` | `OK` |

- `<dir>` 0 = outgoing, 1 = incoming. `<stat>` 0 active, 1 held, 2 dialling, 3 alerting, 4 incoming, 5 waiting. `<mode>` 0 is voice; others are ignored. `<type>` is 145 with a leading `+`, otherwise 129.
- Polled every 500 ms while dialling or alerting, every 1 s while incoming, every 2 s while active, and not at all otherwise. A call must show in the list from its `OK` or first `RING`. The call is taken as ended after two consecutive lists without it, unless an end code came first.
- Incoming: `RING` then `+CLIP: "<number>",<type>`, both repeated about every 3 s. Withheld is `+CLIP: "",128,,,,1`.
- Second incoming call during a call: `+CCWA: "<number>",<type>,1,` (TS 27.007 clause 7.12 has the last comma; it is optional here), or status 5 in `+CLCC`. The phone sends `AT+CHLD=0` and logs a missed call. `RING` while a call exists is treated the same way.
- End codes, unsolicited after `ATD` returned `OK`: `BUSY`, `NO ANSWER`, `NO CARRIER`. `NO CARRIER` is a remote hang up if active, a refusal if alerting, a failure if dialling, and a caller giving up if incoming.
- Network loss during a call: the modem sends `+CREG: 2` (or 0) and then `NO CARRIER`. The other order also works if both come within 2 s. An outgoing call that had not been answered then ends as failed, not as lost, because it was never up. The same holds if the modem refuses it for lack of service (`+CME ERROR: 30`) or is unplugged.
- Call collision: `ATD` fails and `RING` has been seen. The outgoing call is logged as unsuccessful and the incoming one is offered to the person. `NO CARRIER` could also mean that the caller gave up, so then `AT+CLCC` decides, and the number is dialled again if no call is listed.
- Hanging up: the state is `Ending` until `AT+CLCC` no longer lists the call or an end code comes. If `AT+CHUP` fails or the call is still listed, `AT+CHUP` is repeated every second without limit. A different call found in that list is taken over. `ERROR` to `AT+CLCC` means the modem has no list; then `OK` to `AT+CHUP` is believed.

The number in `ATD` is checked first: 1 to 20 characters, digits, `*` and `#`, with `+` only at the start, and at least one digit. Nothing else can reach the command, so it cannot be extended or terminated. Service codes that start with `*` or `#` and end with `#` are refused, because they could change network settings such as forwarding and their replies are not shown.

**No call is held back by registration, signal or SIM state.** Every valid number goes to the modem as entered and its refusal is shown. So there is no list of emergency numbers here that could be incomplete. A call is refused locally only when the port is disconnected or another call exists. If the modem is still starting, silent or unplugged after the number was accepted, the number waits. The state stays `Dialing` until the call goes out or the person cancels it. Somebody who calls meanwhile is rejected with `AT+CHUP` and logged as missed. **Dialling 000, 112, 911 or any other number has only ever been tested against simulators and says nothing about real emergency calling.**

### Calls before SMS

An SMS can occupy the modem for a minute or more. So:

- No part is started while a call is being dialled, ringing, active or ending. Queued messages wait for the end of the call.
- If the `> ` prompt comes during a call or call attempt, the phone answers with ESC instead of the PDU. The part goes out after the call.
- Dial, answer and hang up wait at most 1 s for an SMS that is with the modem. Then `ATD`, `ATA` or `AT+CHUP` is sent although `AT+CMGS` has no result. The modem may answer the two in either order: `+CMGS` and `+CMS ERROR` belong to the SMS.
- A prompt that comes after that is refused with ESC. If the call command does not get an answer within 1 s it may have been swallowed by the prompt, and the phone starts a new session.

On QEMU with the simulated modem busy with an SMS for 20 s (`e2e/scenarios/busy_modem.py`, 25 December 2026), one run of each case took this long from the key press until the modem acted:

| Modem | Answer | Dial 000 |
| --- | --- | --- |
| takes commands meanwhile | 1.0 s | 1.0 s |
| ignores everything until the SMS is finished | 18.6 to 19.7 s | 19.1 to 20.3 s |

Hanging up was measured the same way with a text that was sent before the call and had no result until about 40 s after the key press. No text starts during a call, so this is the only way the two can meet.

| Modem | End an active call | Reject a ringing call |
| --- | --- | --- |
| takes commands meanwhile | under 0.01 s (3 runs) | 1.0 s (1 run) |
| ignores everything until the SMS is finished | 38.7 to 38.8 s (3 runs) | 42.7 s (1 run) |

The first 1 s wait covers the whole call: once a call command has gone ahead of the text, later ones do not wait. In the second row the phone wrote `AT+CHUP` just as soon, after under 0.01 s and 1.0 s, but the modem acted on it only when the text was finished. **Until then the line stays open**, and the screen says that the call is ending, not that it has ended. For an active call the modem fell silent after it had been answered, because a silent one could not have taken `ATA`. This was a one-off measurement with the services from b286733. The script is not in the repository.

On one channel the phone cannot do better than the second rows, and a real modem may take minutes over an SMS. So this is a **requirement for real hardware: calls need an AT channel of their own**, on which `ATD`, `ATA`, `AT+CHUP` and `AT+CLCC` are answered while an SMS is in progress on another. Without it, 000 could be dialled, and a call ended, only after the SMS. Multiplexing by TS 27.010 or a second port of the modem might provide it. Neither has been studied, and it must be measured on the chosen modem.

## SMS

PDU mode, hexadecimal, upper case from the phone, either case from the modem.

Sending, one part at a time:

```
phone  AT+CMGS=<TPDU octets, without the SMSC field><CR>
modem  <CR><LF>> 
phone  <SMSC and TPDU in hex><Ctrl-Z>
modem  <CR><LF>+CMGS: <mr><CR><LF><CR><LF>OK<CR><LF>
```

Failure is `+CMS ERROR: <n>` or `ERROR` at either step. The PDU begins `00` (use the SIM's service centre). It is an SMS-SUBMIT with first octet `31` or, with a header, `71`: relative validity period and status report requested. TP-MR is 0; the modem chooses the reference and returns it in `<mr>`. Validity is `A7`, 24 hours. An `OK` with no `+CMGS:` line is ignored as stale.

After 60 s without a result the message is shown as failed. The result is still recognised for 2 minutes. If it comes, the message changes to sent, and a retry that has not started is dropped. No other SMS starts in that time, because `+CMGS` does not say which message it is for. If the prompt never came or the PDU was not handed over completely, nothing went out.

The location service can cancel what it has queued. Those messages become failed. A part that the modem already has cannot be stopped, and the phone service reports how many messages that concerns.

Long messages use the 8-bit reference header `05 00 03 <ref> <total> <part>`, 153 septets or 67 UCS-2 units per part. The reference is the low byte of the stored message ID, so a retry can complete a partly received message.

Receiving:

```
modem  <CR><LF>+CMT: ,<TPDU octets><CR><LF><SMSC and SMS-DELIVER in hex><CR><LF>
phone  AT+CNMA=1<CR>          only after this part is durable
modem  <CR><LF>OK<CR><LF>
```

- Each part of a long message is acknowledged once that part is durable; withholding it would stop the rest from coming. The stored message grows in place, with `…` for parts still missing. Text over 600 characters continues in further stored messages, and an acknowledgement waits for all that changed. After a restart, or 24 hours, the remaining parts form a message of their own. No text is lost.
- Delivery reports arrive as `+CDS: <TPDU octets>`, `<CR><LF>`, PDU, and are acknowledged the same way. TP-MR must equal the `<mr>` returned for that part and TP-RA the address dialled, compared with the SIM's country in mind.
- The modem sends no further `+CMT` or `+CDS` until the previous one is acknowledged (TS 27.005 clause 4.6).
- **If storage fails or is not ready, the phone sends no acknowledgement and keeps what it received.** It saves again as soon as the data service reports a change in its health, and otherwise 1, 2 and 4 s after a failure and then every 5 s. A delivery report whose state could not be stored is treated the same way. Once it is durable it is acknowledged, if the modem still waits. What the data service refuses for good, which should not happen, is neither acknowledged nor kept, so that it does not hold up others. Otherwise nothing is given up while the phone service runs; if that restarts, the modem still has the message.
- **How long the modem waits is not assumed.** TS 27.005 clauses 3.4.4 and 4.6 say only that without an acknowledgement "within required time (network timeout)" it sets `<mt>` and `<ds>` of `+CNMI` to 0, which ends all delivery, and refer to TS 24.011. There, timer TR2M is over 12 s and under 20 s (clause 10.1). The simulator uses 15 s. A `+CNMI` sent before that time is over changes nothing. So:
  - While an acknowledgement is owed, the phone does not send `AT+CNMI`.
  - If the modem refuses `AT+CNMA`, it had given up. `AT+CNMI=2,2,0,1,0` follows at once, but not within 2 s of the last one. What the modem then delivers again is recognised, acknowledged and not stored twice.
  - If the phone does not know that a message is unacknowledged, because its line was damaged or the phone service restarted, the repetition every 10 s restores delivery. That is the longest delay after the modem gave up.
- The simulator must also redeliver after a reconnect.
- `AT+CNMA=2` (negative) is sent only for a PDU that cannot be decoded at all: bad hexadecimal, wrong length or not a DELIVER or STATUS-REPORT. The modem may drop or redeliver it.
- `+CMS ERROR: 340` in answer to `AT+CNMA` means nothing was waiting: the modem gave up, as above.
- An acknowledgement is sent only for the latest delivery. If the same PDU arrives again while its acknowledgement is in flight, no second one is sent, as the modem would take it for the next message.
- An identical PDU is stored only once if the modem did not confirm the acknowledgement of the first with `OK`, for up to 60 s into the next session, or if it is part of a long message. Otherwise it is another message with the same text and is stored too. If a save succeeded but its answer was lost, the next attempt stores the message a second time, and so does redelivery if the phone service restarted before the acknowledgement: a duplicate is preferred to a loss.

## Position

```
phone  AT+LGNSS?<CR>
modem  <CR><LF>+LGNSS: 1,<latitude>,<longitude>,<accuracy>,<time><CR><LF><CR><LF>OK<CR><LF>
```

- `<latitude>` and `<longitude>`: decimal degrees, WGS 84, optional `-`, one to three integer digits, a point, exactly six decimals. South and west are negative. Ranges ±90 and ±180.
- `<accuracy>`: whole metres, 0 to 4294967295. `<time>`: Unix seconds, UTC, when the fix was taken.
- No spaces after the first one, which follows the colon. No fix is `+LGNSS: 0`, then `OK`. Lack of a receiver is `ERROR`.

Example: `+LGNSS: 1,-33.856800,151.215300,12,1766620800`

## Limits

- PIN entry, supplementary services, conference and held calls, cell broadcast, SMS stored on the SIM (`+CMTI`, class 2) and national language tables are not implemented. Binary and compressed messages show as unsupported.
- Registration is read with `+CREG` only, so an LTE modem that reports only `+CEREG` would show as searching. Calls would still be tried.
- Delivery reports are matched in memory. After a phone-service restart, earlier messages stay at sent.
- During a call no SMS is sent, so a long call delays messages, including shared positions.
- A message whose send was interrupted by a restart, time-out or disconnection after its PDU was handed over is marked failed. It may have gone out, so only the person can send it again.

## The two programs

`programs/phone` and `programs/location` only connect the logic to system calls. Each sleeps in `receive` until a message, a notification or its next deadline, so an idle phone wakes about every 10 s for the signal poll.

- Requests and the modem are looked at between any two actions, and everything for the modem goes before questions to `data`. A question blocks the phone service for 5 s at most, or 2 s if there is a call. So a data service that hangs can hold up `Dial` or `Answer` by at most 5 s. While `data` is opening its disk, restarting or has no disk, an SMS is kept and not acknowledged, a send is refused, and call records and message states are kept in memory and retried every 5 s. They are lost if the phone service restarts first. After the data service reports a change in its health, messages it lists as sending that the phone service is not sending are marked failed, because a recovery can bring back an old state.
- `location` looks for waiting requests between any two of its calls, so `Revoke` waits for one call at most: 3 s for a position, 10 s if the phone service hangs altogether.
- `Revoke` is confirmed only after the phone service has cancelled the queue and the data service has stored that sharing is off. Sharing stops at once in any case. If either cannot be reached, `Revoke` answers with a fault and both are tried again every 5 s. The same cancelling happens when a recipient is removed, deleted or gets another number, and when `location` starts. The numbers the person agreed to are kept in memory and compared again before every message.
- A round is one position sent to all recipients. `last_tried` is stored before its first SMS, so that a crash cannot send again and again. `last_sent` is set when the network accepts the first SMS of the round (`+CMGS`), and `last_fault` when all have settled and somebody did not get theirs. It is cleared when the next round starts.
- After a failure `last_tried` is later than `last_sent` if nobody got it, by at least a second, and not later if somebody did. That also holds if nothing could be queued.
- The phone service signals `MESSAGES_CHANGED` when a location SMS settles, and `location` asks with `SendOutcome`. It also asks every 10 s until then. An SMS that was given up but may still go out counts as being sent.
- A new round waits until the one before has settled, so positions do not pile up during a call or without a network. If nothing could be queued, the next try is after 5 minutes, or at the interval if that is sooner. If the network refused, it is at the interval. [clock.md](clock.md) says when a round is due, also without a clock.
- An outcome after `Revoke` changes nothing. The times are written together with the recipients the data service has at that moment.
- `last_fault` is `Unavailable` if an SMS may have gone out although nobody knows: the modem gave no result, or one of the two services restarted before the outcome. `SendOutcome` then answers `NotFound`. Every other fault means that somebody certainly did not get it, `NoNetwork` if the network refused. If both happen in a round, `Unavailable` is shown. After a restart, `location` shows it unless it had stored that somebody got the latest one. That only some got it is not stored, so it is forgotten in a restart.
- If the phone service queued an SMS but its answer was lost, that contact may get a second message 5 minutes later.
