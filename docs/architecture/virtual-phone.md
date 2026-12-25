# Virtual phone architecture (proposed)

This is the contract for roadmap steps 2 to 4 under [RFC-0001](../rfcs/0001-ground-up-kernel.md) and [ADR-0005](../adr/0005-process-and-driver-model.md). It covers TEL-001, MSG-001, CON-001, LOC-001, UI-001, APP-001, PRI-001, SEC-001 and REL-001 in emulation only. Nothing here is evidence about a carrier, emergency calls, audio, battery or a handset.

## Definition of done

A user of the QEMU phone can, by keypad alone or by touch alone:

- dial, answer, reject and end calls, seeing each state and any network failure
- send and receive SMS, including long and Korean text, and see sent, delivered or failed
- create, edit, delete and select contacts, which survive a power cycle
- see the clock, signal, unread messages and missed calls on a quiet home screen
- change settings, and opt in to sharing location by SMS with chosen contacts, see that it is on, and revoke it
- keep using the phone after any one service crashes

Black-box tests on the shipped kernel image must show each of these.

## Processes and authority

All services run at EL0 in separate address spaces. The kernel identifies the sender of every message. Each program has a fixed manifest in `abi::manifest`, and the kernel refuses anything outside it.

| Program | Devices | May call | Purpose |
| --- | --- | --- | --- |
| init | spawn | none | Start services, restart crashed ones with backoff |
| data | block | none | Contacts, messages, call log, settings; crash-safe journal |
| phone | modem port | data | Modem, calls, SMS |
| location | none | data, phone | Sharing policy and scheduled location SMS |
| ui | display, input | data, phone, location | Launcher and all screens |

The call graph is acyclic, so synchronous calls cannot deadlock. Services signal upward with `notify` bits, which never block. The receiver then calls down to fetch the change.

Operation permissions are checked by the receiving service from the kernel-supplied sender, as listed on each request in `proto`.

## Kernel

One CPU, 4 KiB pages, 39-bit addresses, W^X mappings, preemptive round-robin scheduling. Virtio-mmio drivers live in the kernel for now because the board has no IOMMU to confine a DMA-capable user driver. A kernel fault prints one diagnostic line and halts. A user fault kills only that process.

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
