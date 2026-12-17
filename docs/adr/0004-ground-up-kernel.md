# ADR-0004 — Original Rust kernel

- Status: Proposed
- Related: [RFC-0001](../rfcs/0001-ground-up-kernel.md), proposed [SEC-001](../requirements/non-functional/security.md)

## Context and decision

The owner prioritises kernel independence. Propose replacing the Linux-first plan in [ADR 0003](0003-kernel-strategy.md) with an original freestanding Rust kernel. Keep the Linux prototype isolated. Leave microkernel versus monolithic design open.

## Alternatives and consequences

Linux and existing Rust kernels reduce implementation cost. Building our own gives control over kernel interfaces and incurs the full cost of driver development and security review.

## Verification and revisit criteria

First verify direct ARM64 boot and serial output under QEMU. Review isolation before userspace and assess hardware feasibility before promising phone support. Emulation provides no carrier, emergency calling or device recovery evidence.
