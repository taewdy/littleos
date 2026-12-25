# Virtual phone architecture (proposed)

This is the contract for roadmap steps 2 to 4 under [RFC-0001](../rfcs/0001-ground-up-kernel.md) and [ADR-0005](../adr/0005-process-and-driver-model.md). It covers TEL-001, MSG-001, CON-001, LOC-001, UI-001, APP-001, PRI-001, SEC-001 and REL-001 in emulation only. Nothing here is evidence about a carrier, emergency calls, audio, battery or a handset.

## Definition of done

A user of the QEMU phone can, by keypad alone or by touch alone:

- dial, answer, reject and end calls, seeing each state and any network failure
- send and receive SMS, including long and Korean text, and see sent, delivered or failed
- create, edit, delete and select contacts, which survive a power cycle
- see the clock, signal, unread messages and missed calls on a quiet home screen
- change settings, and opt in to sharing location by SMS with chosen contacts, see that it is on, and revoke it
- keep using the phone after any one service crashes or stops answering

Black-box tests on the shipped kernel image must show each of these.

## Processes and authority

All services run at EL0 in separate address spaces. The kernel identifies the sender of every message. Each program has a fixed manifest in `abi::manifest`, and the kernel refuses anything outside it.

| Program | Devices | May call | Purpose |
| --- | --- | --- | --- |
| init | spawn | none | Start services, restart those that crash or stop answering, with backoff |
| data | block | none | Contacts, messages, call log, settings; crash-safe journal |
| phone | modem port | data | Modem, calls, SMS |
| location | none | data, phone | Sharing policy and scheduled location SMS |
| ui | display, input | data, phone, location | Launcher and all screens |

The call graph is acyclic, so synchronous calls cannot deadlock. Services signal upward with `notify` bits, which never block. The receiver then calls down to fetch the change.

Operation permissions are checked by the receiving service from the kernel-supplied sender, as listed on each request in `proto`.

## Kernel

One CPU, 4 KiB pages, 39-bit addresses, W^X mappings, preemptive round-robin scheduling. Virtio-mmio drivers live in the kernel for now because the board has no IOMMU to confine a DMA-capable user driver. A kernel fault prints one diagnostic line and halts. A user fault kills only that process.

### Programs that stop answering

REL-001, TEL-001. A program that loops for ever or never answers is ended like one that crashed, and init starts it again with the same growing pause. Its callers get `PeerGone`. `ExitInfo` gives the reason as `STUCK`, with a code for the rule it broke.

The kernel keeps two clocks for each program:

| Clock | Runs while | Starts again when |
| --- | --- | --- |
| Turn | it has the CPU, or the kernel carries out one of its system calls | `Receive` hands it something, or it goes to sleep in `Receive` |
| Hold | it has taken a call and could work on it: it runs, waits for the CPU or sleeps in `Receive` | it answers any call it holds. An answer to a caller that has given up counts, once. One that fails while the caller still waits does not |

Both stand still while the program waits for a device or for a call to another program. So a slow disk or a slow service is never blamed on its caller, and only the program at the end of a chain is judged. The kernel limits each device request to 5 seconds itself.

- **Why two clocks.** Phone keeps a caller waiting on purpose while it looks for a position, and still handles everything else. Judging it by how long a caller has waited would end healthy work, or need a limit too long to be of use for a loop.
- **Nobody calls ui.** The turn needs no caller, so it covers ui and init as well. If init is ended, the kernel starts it again after a second.
- **`Receive` with a time limit of 0** that finds nothing does not end a turn. Otherwise a loop around it would go unnoticed.
- **A machine that is held up.** If the kernel gets the CPU back over 100 ms later than it asked for, it counts at most 100 ms of that time. So a paused emulator is not blamed on the program that was running. One gap remains: while everything sleeps and a program holds a call, a pause that ends before the next alarm cannot be told from sleep, and counts towards the hold.
- **Battery.** An alarm is needed only while a program runs or holds a call. A sleeping phone gets no additional wake-ups.
- **No new authority.** The limits are fixed in the manifest, and no program can change them or end another one.

Limits, with the longest times measured on the emulated phone:

| Program | Turn limit | Longest turn, fast | Longest turn, slow | Hold limit | Longest hold, slow |
| --- | --- | --- | --- | --- | --- |
| init | 2 s | 0.02 s | 0.06 s | 5 s | takes no calls |
| data, blank 64 MiB disk | 5 s | 0.34 s | 0.91 s | 8 s | 0.91 s |
| data, full store | 5 s | 0.12 s | 0.42 s | 8 s | 0.45 s |
| phone | 2 s | 0.008 s | 0.02 s | 6 s | 0.21 s measured, 3 s by design |
| location | 2 s | 0.006 s | 0.013 s | 5 s | 0.005 s |
| ui | 3 s | 0.10 s | 0.28 s | 5 s | takes no calls |

"Fast" is QEMU 11.1.4 on an Apple silicon Mac, "slow" the same with macOS background priority, which was about 3 times slower. Each figure is the longest of two or more runs, and most include the kernel's work on system calls. The full store held 10,000 messages in 5,001 conversations, 500 contacts and 500 calls, with its journal full, so that recovery read all of it and the next change caused a compaction. The rest covers start-up, all four lists, the longest conversation, 12 long texts at once, calls and 15 seconds of dragging without a pause. Phone's design limit is `POSITION_LIMIT`.

The turn limits of the other programs are at least ten times their longest slow turn. Data's is five times, because it checks a whole blank disk in one turn. **That turn grows with the disk, so on a large enough blank disk, 4 GiB in a review, data is ended after every restart and never starts.** Until that is changed, the limit holds only for disks like the 64 MiB one of the virtual phone. A recovery that is cut short is cut short again after every restart in the same way, so data's limit must stay well above its longest turn. A build with `--features trace` prints each new longest turn and hold, so that the limits can be checked again. They must be measured again on a handset.

Not covered: a program that keeps coming back to `Receive` but does nothing useful with what it gets, unless it holds a call. A loop made mostly of waiting for the disk or for another program is found late, because only its own CPU time counts.

Serial output in a healthy boot remains exactly `Hello, LittleOS kernel!`. Missing phone devices are not an error: a service without its device keeps answering with `Unavailable`.

## Devices on QEMU virt-11.1

| Device | Use |
| --- | --- |
| GICv2, EL1 generic timer | Interrupts, scheduling |
| PL031 | Wall clock |
| virtio-gpu-device, 480 x 800 | Display, 32-bit XRGB, stride 1920 |
| virtio-keyboard-device | Keypad |
| virtio-tablet-device | Touch, as absolute pointer with BTN_LEFT |
| virtio-blk-device | Raw data disk, 512-byte sectors |
| virtio-serial-device with virtserialport `littleos.modem` | AT command stream to the modem simulator |

Virtio-mmio is modern only (`-global virtio-mmio.force-legacy=false`).

Keypad codes (Linux evdev): digits 2-11, arrows 103/108/105/106, Enter 28 = select, Esc 1 = back, F1 59 = green call key, F2 60 = red end key, F3 61 and F4 62 = left and right soft keys, Backspace 14 = delete, KP asterisk 55 = `*`, F5 63 = `#`. On-screen touch keys cover all of these. A normal computer keyboard may also type letters.

## Modem

AT commands from 3GPP TS 27.007 and 27.005 in PDU mode: `CPIN CREG CSQ ATD ATA ATH CHUP CLCC CLIP CMGS CMTI/CMT CNMA CMGF CDS`, plus vendor-style `AT+LGNSS?` returning a simulated fix. The simulator is a host program that can be told to ring, drop, reject, lose signal, delay or fail. It stands in for a network and never contacts one. Emergency numbers go to the simulator only.

## Storage

An append-only journal of checksummed records, compacted between two regions. An interrupted write loses at most the record being written. An incoming SMS is flushed to disk before it is acknowledged to the modem. A corrupt tail is dropped; an unknown version is refused and never overwritten.

## Principles in the interface

No feeds, badges beyond unread and missed counts, advertising, accounts or browser. High contrast, large text, always-visible focus, plain-language errors. English and Korean text display.
