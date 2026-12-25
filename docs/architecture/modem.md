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

`AT+LGNSS?` is our own and exists only in the simulator.

## Framing

- The phone ends a command with `<CR>`. Commands are upper case with no spaces. One command is outstanding at a time: the next is sent only after a final result.
- The modem sends each line as `<CR><LF>text<CR><LF>`. The phone accepts any mix of CR and LF and ignores empty lines. Only bytes 0x20 to 0x7E are valid in a line; a line with others, or over 512 bytes, is dropped whole.
- Final results: `OK`, `ERROR`, `+CME ERROR: <n>`, `+CMS ERROR: <n>`. `ATD` and `ATA` may also end with `NO CARRIER`, `BUSY`, `NO ANSWER` or `NO DIALTONE`. Each command gets exactly one.
- Unsolicited lines may appear between any two whole lines, including before a response. They must not appear between a `+CMT`/`+CDS` header and its PDU, or between `<CR><LF>> ` and the final result of a cancelled `AT+CMGS`.
- Echo is tolerated: a line starting `AT` is ignored.

## Start and recovery

Run when the port connects, when the phone service starts, and after any command times out. The modem's settings are assumed lost each time.

1. Every second until answered, send `<ESC>AT+CSQ<CR>`. The ESC cancels a half-entered PDU; at any other time the modem ignores it. Success is a `+CSQ:` line followed by `OK`. An `OK` alone is a late answer to something older and is ignored.
2. Wait for 200 ms without a response line, so late answers drain.
3. Send in order:

| Command | Expected | If it fails |
| --- | --- | --- |
| `ATE0` | `OK` | continue |
| `AT+CMEE=1` | `OK` | continue |
| `AT+CPIN?` | `+CPIN: READY`, `OK` | see below |
| `AT+CMGF=0` | `OK` | SMS unavailable, retry whole sequence in 10 s |
| `AT+CSMS=1` | `+CSMS: 1,1,1` or `1,1,0`, `OK` | same |
| `AT+CNMI=2,2,0,1,0` | `OK` | same |
| `AT+CLIP=1` | `OK` | continue |
| `AT+CCWA=1` | `OK` | continue |
| `AT+CREG=1` | `OK` | continue |
| `AT+CREG?` | `+CREG: 1,<stat>`, `OK` | continue |
| `AT+CLCC` | zero or more `+CLCC:`, `OK` | continue |

`+CPIN: SIM PIN`, any other `+CPIN` value, or `+CME ERROR: 10` means no usable SIM. The rest still runs, and the sequence repeats every 10 s, or at once on an unsolicited `+CPIN: READY`. PIN entry is not implemented.

A call found by this `AT+CLCC` is adopted, so a phone-service crash does not lose a live call. Its duration is then counted from adoption.

## Timeouts

| Command | Limit |
| --- | --- |
| `AT+CSQ` as a probe | 1 s |
| `ATD` | 30 s |
| `ATA` | 20 s |
| `AT+CHUP`, `AT+CHLD=0` | 10 s |
| `AT+CMGS`, to the prompt | 5 s |
| `AT+CMGS`, after the PDU | 60 s |
| all others | 5 s |

After a timeout the phone restarts the sequence above. The result of the timed-out command is unknown. Five unanswered probes show as no modem. If the port disconnects, that shows at once.

## Network

- `AT+CREG?` returns `+CREG: <n>,<stat>`. The unsolicited form is `+CREG: <stat>`. One field is always read as unsolicited. Status 1, 6, 9 is home; 5, 7, 10 roaming; 3 and 8 denied; others searching.
- Status 6 and 7 mean registered for SMS only. They show as home or roaming because `proto` has no separate state. A call is then refused by the modem and ends as failed.
- `AT+CSQ` returns `+CSQ: <rssi>,<ber>`. Polled every 10 s and right after registration changes.
- Every 60 s the phone repeats `AT+CNMI=2,2,0,1,0` and `AT+CREG?`, in case the modem disabled delivery or a line was lost. Bars: rssi 0-1 or 99 = 0, 2-6 = 1, 7-12 = 2, 13-18 = 3, 19-31 = 4. Zero when unregistered.

## Calls

| Purpose | Phone sends | Modem answers |
| --- | --- | --- |
| Dial | `ATD<number>;` | `OK` as soon as the attempt starts, or its refusal |
| Progress | `AT+CLCC` | `+CLCC: <id>,<dir>,<stat>,<mode>,<mpty>,"<number>",<type>` per call, then `OK` |
| Answer | `ATA` | `OK` when connected, `NO CARRIER` if the caller has gone |
| Hang up or reject | `AT+CHUP` | `OK`, and no `NO CARRIER` |
| Reject a second call | `AT+CHLD=0` | `OK`; the active call is untouched |
| Tone | `AT+VTS=<c>`, c one of `0-9*#` | `OK` |

- `<dir>` 0 = outgoing, 1 = incoming. `<stat>` 0 active, 1 held, 2 dialling, 3 alerting, 4 incoming, 5 waiting. `<mode>` 0 is voice; others are ignored. `<type>` is 145 with a leading `+`, otherwise 129.
- Polled every 500 ms while dialling or alerting, every 1 s while incoming, every 2 s while active, and not at all otherwise. A call must show in the list from its `OK` or first `RING`. The call is taken as ended after two consecutive lists without it, unless an end code came first.
- Incoming: `RING` then `+CLIP: "<number>",<type>`, both repeated about every 3 s. Withheld is `+CLIP: "",128,,,,1`.
- Second incoming call during a call: `+CCWA: "<number>",<type>,1,` (TS 27.007 clause 7.12 has the last comma; it is optional here), or status 5 in `+CLCC`. The phone sends `AT+CHLD=0` and logs a missed call. `RING` while a call exists is treated the same way.
- End codes, unsolicited after `ATD` returned `OK`: `BUSY`, `NO ANSWER`, `NO CARRIER`. `NO CARRIER` is a remote hang up if active, a refusal if alerting, a failure if dialling, and a caller giving up if incoming.
- Network loss during a call: the modem sends `+CREG: 2` (or 0) and then `NO CARRIER`. The other order also works if both come within 2 s.
- Call collision: `ATD` fails with `ERROR` or `NO CARRIER` and `RING` has been seen. The outgoing call is logged as unsuccessful and the incoming one is offered to the person.

The number in `ATD` is checked first: 1 to 20 characters, digits, `*` and `#`, with `+` only at the start, and at least one digit. Nothing else can reach the command, so it cannot be extended or terminated. Service codes that start with `*` or `#` and end with `#` are refused, because they could change network settings such as forwarding and their replies are not shown.

**No call is held back by registration, signal or SIM state.** Every valid number goes to the modem as entered and its refusal is shown. So there is no list of emergency numbers here that could be incomplete. A call is refused locally only when the port is disconnected or another call exists. If the modem is still starting, the call goes out as soon as a probe is answered, ahead of the rest of the sequence, and fails after 30 s without one. A call waits at most 5 s for an SMS already being sent; that message is then marked failed, though it may have gone out. **Dialling 000, 112, 911 or any other number has only ever been tested against simulators and says nothing about real emergency calling.**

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

Long messages use the 8-bit reference header `05 00 03 <ref> <total> <part>`, 153 septets or 67 UCS-2 units per part. The reference is the low byte of the stored message ID, so a retry can complete a partly received message.

Receiving:

```
modem  <CR><LF>+CMT: ,<TPDU octets><CR><LF><SMSC and SMS-DELIVER in hex><CR><LF>
phone  AT+CNMA=1<CR>          only after this part is durable
modem  <CR><LF>OK<CR><LF>
```

- Each part of a long message is acknowledged once that part is durable; withholding it would stop the rest from coming. The stored message grows in place, with `…` for parts still missing. Text over 600 characters continues in further stored messages, and an acknowledgement waits for all that changed. After a restart, or 24 hours, the remaining parts form a message of their own. No text is lost.
- Delivery reports arrive as `+CDS: <TPDU octets>`, `<CR><LF>`, PDU, and are acknowledged the same way. TP-MR must equal the `<mr>` returned for that part and TP-RA the address dialled.
- The modem sends no further `+CMT` or `+CDS` until the previous one is acknowledged (TS 27.005 clause 4.6).
- If storage fails the phone sends **no** acknowledgement. The modem then disables delivery, as TS 27.005 requires. After 10 s the phone sends `AT+CNMI=2,2,0,1,0` again, and the modem redelivers what was not acknowledged. The simulator must also redeliver after a reconnect.
- `AT+CNMA=2` (negative) is sent only for a PDU that cannot be decoded at all: bad hexadecimal, wrong length or not a DELIVER or STATUS-REPORT. The modem may drop or redeliver it.
- `+CMS ERROR: 340` in answer to `AT+CNMA` means nothing was waiting. It is ignored.
- An identical redelivered PDU is acknowledged without being stored twice, if it is among the last 16 since the phone service started. If a save succeeded but its answer was lost, the redelivered message is stored a second time: a duplicate is preferred to a loss.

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
- A message whose send was interrupted by a restart, time-out or disconnection is marked failed. It may have gone out, so only the person can send it again.

## The two programs

`programs/phone` and `programs/location` only connect the logic to system calls. Each sleeps in `receive` until a message, a notification or its next deadline, so an idle phone wakes about every 10 s for the signal poll.

- Data calls wait 5 s at most. While `data` is restarting or has no disk, an SMS is not acknowledged, a send is refused, and call records and message states are kept in memory and retried every 5 s. They are lost if the phone service restarts first.
- `location` looks for waiting requests between any two of its calls, so `Revoke` waits for one call at most: 3 s for a position, 10 s if the phone service hangs altogether. If the phone service queued an SMS but its answer was lost, that contact may get a second message 5 minutes later.
