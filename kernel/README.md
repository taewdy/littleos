# LittleOS kernel

An original Rust kernel for one emulated ARM64 board, QEMU `virt-11.1` with one CPU. It runs the services of the [virtual phone](../docs/architecture/virtual-phone.md) as isolated EL0 processes. Related: [RFC-0001](../docs/rfcs/0001-ground-up-kernel.md), [ADR-0005](../docs/adr/0005-process-and-driver-model.md) and proposed SEC-001, REL-001 and BAT-001. QEMU loads the ELF directly: there is no firmware, Linux, C library or external crate.

Everything here was tested in emulation only. It is not evidence about any handset, its power use or its hardware protection.

## Build and test

Needs Rust with rustup, Python 3.10+ and QEMU with the `virt-11.1` machine. Tested with Rust 1.94.0, Python 3.13.3 and QEMU 11.1.4 on Apple Silicon.

```sh
rustup target add aarch64-unknown-none-softfloat
cargo test --manifest-path kernel/Cargo.toml --locked --lib
cargo test --manifest-path programs/Cargo.toml --locked -p rt -p init --lib
python3 tools/build.py
python3 tests/kernel_boot.py
```

`tools/build.py` builds the [EL0 programs](../programs), embeds them and prints the image path. A plain `cargo build` in this directory fails, because the programs are missing. A healthy boot prints one line, with or without phone devices.

```text
Hello, LittleOS kernel!
```

`tests/kernel_boot.py` builds and checks these images, then runs the [black-box tester](../e2e/README.md).

| Image | `tools/build.py` options | Checks |
| --- | --- | --- |
| Shipped | none | Greeting only, no faults or guest errors, idle CPU use below 2.5% of the host's, 128 to 1024 MiB |
| Self-test | `--variant selftest --features trace` | Hostile programs: forbidden calls, bad pointers, writes to code, executing data, stack overflow, token reuse, timeouts, 100 restarts holding 4 MiB each, a runaway loop that is ended twice, a program that never answers, a slow one that must survive, init crashing |
| Devices | `--variant devices --features trace` | Disk contents seen from the host, modem echo and hang-ups, exact screen pixels, key and touch events, an input flood |
| Crash test | `--variant crash` | Serial bytes `1` to `4` crash data, phone, location or ui, and `5` to `8` make them loop for ever until the kernel ends them. The build fails if the shipped image contains this |
| Device faults | `--variant faults --features trace`, also with `fault-small-disk` | Disk and display disturbed underneath their real drivers: a reset request, no answer at all, an interrupt that never ends, a disk the kernel refuses. The rest of the phone must keep running. With `crash-test` as well, data loops while a disk request is under way. The build fails if the shipped image contains this |
| Fault probes | `--features probe-stack` or `probe-text` | A kernel fault prints one line and stops |

## How it works

- **Layout.** [entry.rs](src/entry.rs) holds the vectors and turns on the MMU. The kernel is identity mapped in the lower half of a 39-bit address space and closed to EL0. Programs live in the upper half. No page is both writable and executable. Unmapped pages lie below the kernel stack and every user stack.
- **Memory.** RAM size comes from the device tree QEMU puts at the start of RAM, parsed as untrusted input. Pages are zeroed before a program gets them. The kernel panics if a dead process does not return exactly the frames it was given. Cached translations of a dead process are dropped before its pages are reused; host tests check the order of these steps, but QEMU does not show whether a stale translation would have been used.
- **Control flow.** The kernel runs with interrupts masked and never blocks, so there is one kernel stack and no locking. [kernel.rs](src/kernel.rs) is a state machine that saves a trap, changes states and picks the next program. Turns are 10 ms and round robin. There is no periodic tick: when nothing can run, the CPU sleeps until the next deadline or interrupt. Nothing sleeps while an interrupt is being served, because no other one arrives until it ends.
- **Programs that stop answering.** [watch.rs](src/watch.rs) decides when a program is ended because it no longer comes back to `Receive` or never answers. The rules, limits and measurements are in the [architecture](../docs/architecture/virtual-phone.md#programs-that-stop-answering). Such a program is ended only while no device works on its memory. The clock is looked at every 100 ms while a program runs on, and not at all while everything sleeps.
- **User pointers.** The kernel never dereferences one. It walks the caller's tables and copies through its own mapping.
- **Devices.** [devices.rs](src/devices.rs) connects the [virtio library](../crates/virtio/README.md) to the system calls. An interrupt handler only marks a broken device. The reset follows once the interrupt has ended, and does not wait for the device beyond a short, bounded check that the reset took effect. The owner's request fails with `Io`, and after a display reset the kernel shows the picture again.
  - A disk or display request that takes over 5 seconds fails with `Io` and resets the device.
  - An interrupt with no owner is turned off. One that fires over 64 times in 100 ms with no finished work counts as a fault.
  - After eight resets in quick succession the device is reported as `Unavailable` until the next boot. Each minute without a fault makes up for one reset.

All logic apart from registers and raw memory is safe code in the library half of this crate, tested on the host against fake memory and devices. In QEMU, resets and timeouts are tested for the disk and display; those of the modem port and input devices are tested on the host only.

## Behaviour the ABI leaves open

- Checks run in this order: permission, arguments, pointers, then whether the device exists. A sector range is checked last, and `DisplayFlush` checks the device before its rectangle.
- `Reply` returns `BadArgument` for any token that is not outstanding, including one whose caller timed out or died.
- A reply larger than the caller's buffer fails with `TooLarge` on both sides. A request larger than the receiver's buffer fails at the caller only, and the receiver keeps waiting.
- `Notify` to a program that is not running returns `PeerGone` and the bits are lost.
- `Spawn` returns `Busy` until an ended child has been reaped. If init ends, the kernel starts it again after one second and the other services keep running.
- `ExitInfo.code` holds ESR_EL1 after a fault, and which limit was passed after `STUCK`.
- For the hold limit, answering a caller that has given up counts as an answer, once per token and for the last eight tokens a program was given.
- `PortRead` and `PortWrite` return `Unavailable` while the modem link is down, once any bytes already received have been read. If the modem device itself fails and is reset, unread bytes are lost.
- After an input overflow, ui receives the latest touch position and a release for every key it missed. Presses in between are lost.
- Floating point, EL0 counter access and `svc` with a non-zero immediate end the process.

## Limits

- The board's addresses are fixed in [virt.rs](src/board/virt.rs), and [board.rs](src/board.rs) lists what a board must supply. Only RAM size is discovered.
- Virtio drivers run in the kernel and the board has no IOMMU, so a malicious device could write anywhere.
- A device that keeps finishing work without pause can still take most of the CPU. Only interrupts without finished work are limited.
- A program that loops forever uses its share of the CPU until its limit of 2 to 5 seconds. One that keeps coming back to `Receive` without doing its work is not noticed.
- A program gets all its memory when it starts and cannot ask for more.
- Loading a program and copying a message happen with interrupts masked.
- Images are not signed, and there is no address randomisation or defence against speculative side channels.
- Cache maintenance for DMA and memory ordering have not been tested on a real CPU.
- QEMU 11.1.4 can hold back all modem output for one connection after the host hangs up with output pending. `flush_buf` in `hw/char/virtio-console.c` sets the throttle again after the close event cleared it. The guest cannot undo this. The next close does.

## Reference sources

No upstream code is linked or copied. The Arm and Devicetree documents are named for the reader: the register layouts were written from prior knowledge and checked only by running on QEMU, not against a pinned issue of each document.

| Source | Used for |
| --- | --- |
| [QEMU v11.1.4](https://github.com/qemu/qemu/tree/v11.1.4), `hw/arm/virt.c`, `hw/char/pl011.c`, `hw/core/generic-loader.c`, `hw/char/virtio-console.c`, `hw/char/virtio-serial-bus.c` | Board addresses and interrupts, serial, image loading, modem port behaviour |
| Arm Architecture Reference Manual, DDI 0487 | Exceptions, translation tables, timer, system registers |
| Arm GICv2 (IHI 0048B) and PL031 (DDI 0224) | Interrupt controller and clock registers |
| Devicetree Specification v0.4 | RAM discovery |
| [Linux v6.18 serial definitions](https://github.com/torvalds/linux/blob/v6.18/include/linux/amba/serial.h) | Cross-check of PL011 registers |
