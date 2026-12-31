# ADR-0005 — Isolated services, kernel virtio drivers

- Status: Proposed
- Related: [RFC-0001](../rfcs/0001-ground-up-kernel.md), [ADR-0004](0004-ground-up-kernel.md), proposed [SEC-001](../requirements/non-functional/security.md)

## Context and decision

Phone features need isolation before they need speed. Run each service at EL0 with its own address space, synchronous kernel-copied IPC with kernel-stamped sender identity, and a static authority manifest. Keep virtio drivers in the kernel until a board with an IOMMU is chosen. Details are in the [virtual phone architecture](../architecture/virtual-phone.md).

Amendment, also proposed (REL-001, TEL-001): the kernel ends a program that uses too much CPU time without coming back to `Receive`, or holds a call too long without answering any. The limits are fixed per program in the manifest. The rules, measured times and limits are in the [virtual phone architecture](../architecture/virtual-phone.md#programs-that-stop-answering).

Second amendment, also proposed (TEL-001, MSG-001, SEC-001): on the Pixel 3a a separate EL0 program, `modem`, owns the link to the modem and the helper services that the modem asks for, such as files and the data connection for 4G calls. `phone` keeps the rules for calls and texts and reaches the modem only through `modem`. `modem` may not reach contacts, messages or the screen. Files that the modem writes stay in RAM. Details are in the [Pixel 3a modem design](../architecture/modem-qmi.md#6-helper-services). The owner has not accepted this yet, and no code depends on it.

## Alternatives and consequences

A single kernel-mode program would be quicker but could not contain a crash. User-mode drivers without an IOMMU can still write any memory through DMA, so they would add complexity without a real boundary. A static manifest rules out installable apps, consistent with proposed APP-001. In-kernel drivers enlarge the trusted code and should be revisited on real hardware.

Stopped programs could also be found by heartbeats to init, or by how long callers have waited. Heartbeats wake a sleeping phone and need init to be able to end programs. Waiting callers alone would miss ui, which nobody calls, and would punish services that rightly answer late. The cost of the chosen rule is that healthy work above the limit is ended, so the limits need new measurements whenever a service does more in one turn or the hardware changes.

The helper services could also run inside `phone`, which saves one program and one copy of each message. But they take file names, addresses and lengths from the modem, and a fault there would end a call and expose messages. The cost of the separate program is that a restart of either one must be handled by the other, and may delay a call longer than today.

## Verification and revisit criteria

Negative tests for forbidden syscalls, IPC and memory access; crash and hang tests for every service, and for `modem` and `phone` with either one ended at every step of a call and a text. Revisit when a handset is selected.
