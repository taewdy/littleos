# RFC-0001 — Build the LittleOS kernel from the ground up

- Status: Proposed for maintainer review
- Origin: Project owner request, 18 December 2026. No public discussion yet.
- Related: [ADR 0003](../adr/0003-kernel-strategy.md), [POC-001](https://github.com/taewdy/littleos/issues/1)

## Problem and goals

LittleOS should own the kernel as well as the phone experience. Start with an original Rust kernel on emulated ARM64. Keep the distraction-free phone as the product goal. No kernel architecture or handset selection is needed for the first boot.

## Proposal and alternatives

Load a freestanding executable directly into QEMU, establish a stack, enter Rust, write to a serial device and wait. Retain the Linux PID 1 test as independent historical evidence. Keeping Linux as the primary kernel would reduce driver work. Adopting an existing Rust kernel would reuse its abstractions. Neither meets the goal of building the kernel ourselves. Doing nothing leaves only the Linux prototype.

## Impact and cost

This adds responsibility for isolation, drivers, power and maintenance. The experiment handles no personal data, has no networking or feeds and cannot yet provide an accessible phone UI. Toolchains, Rust core and an emulator are development dependencies. A physical phone may require vendor boot firmware and device-specific components.

## Acceptance criteria and test plan

Boot our ELF directly on one emulated ARM64 CPU. Require a unique complete greeting, reject panic or premature exit, and observe continued operation. Keep the existing Linux test separate. No phone features or [SEC-001](../requirements/non-functional/security.md) claims follow from this test.

## Open questions and decision

Evaluate privilege boundaries, driver placement and hardware after initial boot. This proposal is distinct from the physical handset issue. It does not close or redefine POC-001. Maintainer decision pending.
