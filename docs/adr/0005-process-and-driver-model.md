# ADR-0005 — Isolated services, kernel virtio drivers

- Status: Proposed
- Related: [RFC-0001](../rfcs/0001-ground-up-kernel.md), [ADR-0004](0004-ground-up-kernel.md), proposed [SEC-001](../requirements/non-functional/security.md)

## Context and decision

Phone features need isolation before they need speed. Run each service at EL0 with its own address space, synchronous kernel-copied IPC with kernel-stamped sender identity, and a static authority manifest. Keep virtio drivers in the kernel until a board with an IOMMU is chosen. Details are in the [virtual phone architecture](../architecture/virtual-phone.md).

## Alternatives and consequences

A single kernel-mode program would be quicker but could not contain a crash. User-mode drivers without an IOMMU can still write any memory through DMA, so they would add complexity without a real boundary. A static manifest rules out installable apps, consistent with proposed APP-001. In-kernel drivers enlarge the trusted code and should be revisited on real hardware.

## Verification and revisit criteria

Negative tests for forbidden syscalls, IPC and memory access; crash tests for every service. Revisit when a handset is selected.
