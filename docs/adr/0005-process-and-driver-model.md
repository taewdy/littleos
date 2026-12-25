# ADR-0005 — Isolated services, kernel virtio drivers

- Status: Proposed
- Related: [RFC-0001](../rfcs/0001-ground-up-kernel.md), [ADR-0004](0004-ground-up-kernel.md), proposed [SEC-001](../requirements/non-functional/security.md)

## Context and decision

Phone features need isolation before they need speed. Run each service at EL0 with its own address space, synchronous kernel-copied IPC with kernel-stamped sender identity, and a static authority manifest. Keep virtio drivers in the kernel until a board with an IOMMU is chosen. Details are in the [virtual phone architecture](../architecture/virtual-phone.md).

Amendment, also proposed (REL-001, TEL-001): the kernel ends a program that uses too much CPU time without coming back to `Receive`, or holds a call too long without answering any. The limits are fixed per program in the manifest. The rules, measured times and limits are in the [virtual phone architecture](../architecture/virtual-phone.md#programs-that-stop-answering).

## Alternatives and consequences

A single kernel-mode program would be quicker but could not contain a crash. User-mode drivers without an IOMMU can still write any memory through DMA, so they would add complexity without a real boundary. A static manifest rules out installable apps, consistent with proposed APP-001. In-kernel drivers enlarge the trusted code and should be revisited on real hardware.

Stopped programs could also be found by heartbeats to init, or by how long callers have waited. Heartbeats wake a sleeping phone and need init to be able to end programs. Waiting callers alone would miss ui, which nobody calls, and would punish services that rightly answer late. The cost of the chosen rule is that healthy work above the limit is ended, so the limits need new measurements whenever a service does more in one turn or the hardware changes.

## Verification and revisit criteria

Negative tests for forbidden syscalls, IPC and memory access; crash and hang tests for every service. Revisit when a handset is selected.
