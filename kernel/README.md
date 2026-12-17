# LittleOS kernel

This is the first experiment in [RFC-0001](../docs/rfcs/0001-ground-up-kernel.md). The guest is one original Rust executable with a short assembly entry point. QEMU loads the ELF directly. There is no guest firmware image, Linux kernel, initramfs, Android runtime, allocator or C library. The compiler supplies Rust core and compiler builtins.

## Reproduce the boot

From the repository root, use Rust with rustup, Python 3.10+ and QEMU with the `virt-11.1` machine. Tested with Rust 1.94.0, Python 3.13.3 and QEMU 11.1.4 on Apple Silicon.

```sh
rustup target add aarch64-unknown-none-softfloat
cargo test --manifest-path kernel/Cargo.toml --locked --lib
python3 tests/kernel_boot.py
cat e2e/results/cortex-a57-128MiB/serial.log
```

Expected serial output is one complete line.

```text
Hello, LittleOS kernel!
```

Rust unit tests live beside the [UART transmit loop](src/uart.rs) in a `#[cfg(test)]` module. Host tests inject register operations and check 256 bytes × 512 initial flag patterns, including a full FIFO that clears on the next poll. Separate tests cover an empty message and repeated waits. These checks do not emulate the physical UART.

The [build wrapper](../tests/kernel_boot.py) builds once and hands the ELF to the [standalone black-box tester](../e2e/README.md). It runs every CPU and memory combination in the boot dataset. The tester terminates QEMU after observation. A signal 15 notice at teardown is expected. Logs now live under `e2e/results/`, grouped by machine.

For an interactive boot after the build, run the following and use Ctrl-A then X to exit.

```sh
qemu-system-aarch64 -machine virt-11.1 -cpu cortex-a57 -accel tcg -smp 1 -m 128M \
  -nodefaults -nographic -nic none -serial mon:stdio \
  -device loader,file=kernel/target/aarch64-unknown-none-softfloat/release/littleos-kernel,cpu-num=0
```

## Boot contract and limitations

- The [linker script](kernel.ld) leaves the first 2 MiB of guest RAM unused. The ELF loader sets the entry PC and zero-fills uninitialised segments. Startup assumes a single privileged CPU, interrupts masked and the MMU off. The entry point installs a 16-byte aligned 64 KiB stack before entering Rust.
- [Board code](src/virt.rs) configures the PL011 transmitter for 115200 baud at 24 MHz and polls for space. A panic attempts a diagnostic over the same UART. Both paths end in an Arm wait-for-interrupt loop.
- Addresses and clock settings apply only to this emulated board. There is no exception vector table, scheduler, memory protection, userspace or hardware driver discovery yet. The separate [Linux init](../crates/init/README.md) requires Linux system calls and cannot run on this kernel.

## Reference sources

The implementation uses the board contract observed in QEMU v11.1.4. The [virt board](https://github.com/qemu/qemu/blob/v11.1.4/hw/arm/virt.c) maps RAM at 0x40000000 and UART0 at 0x09000000. The [PL011 model](https://github.com/qemu/qemu/blob/v11.1.4/hw/char/pl011.c) resets with UART enable clear and reports writes made while disabled. The [generic loader](https://github.com/qemu/qemu/blob/v11.1.4/hw/core/generic-loader.c) uses the ELF entry when a CPU is specified. Register offsets were cross-checked against the [Arm serial register definitions in Linux v6.18](https://github.com/torvalds/linux/blob/v6.18/include/linux/amba/serial.h). No upstream driver code is linked into the guest.
