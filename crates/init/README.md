# First ARM64 boot

[POC-001](https://github.com/taewdy/littleos/issues/1) explores independent Rust userspace under [ADR 0001](../../docs/adr/0001-independent-os.md) and [ADR 0002](../../docs/adr/0002-rust-first.md). The [Linux strategy](../../docs/adr/0003-kernel-strategy.md) remains proposed.

## Run from the repository root

Install Rust with rustup, Python 3.9+, curl, bsdtar (libarchive) and QEMU with `qemu-system-aarch64`. On macOS, Homebrew provides QEMU via `brew install qemu`. No root privileges or physical device are required.

```sh
rustup target add aarch64-unknown-linux-musl
cargo test --locked --workspace
python3 tests/boot.py
tail -n 2 target/boot/serial.log
shasum -a 256 target/boot/{Image,init,initramfs.cpio}
```

The [boot test](../../tests/boot.py) downloads a 95 MB ISO once, checks its SHA-256 on each run and extracts just the kernel. It builds a static release binary using Rust's bundled linker and creates a newc initramfs containing only `/init`. QEMU boots the ARM64 virt machine with 512 MiB RAM, no network and no disk. Outputs stay under `target/boot/`. Archive hashes can vary with host file metadata.

Expected serial output includes these lines with a variable kernel timestamp.

```text
[    0.521286] Run /init as init process
Hello, LittleOS
```

The test allows 30 seconds for boot and observation. It requires a kernel launch message followed by exactly one newline-terminated greeting and two more seconds without a kernel panic or emulator exit. The harness then terminates QEMU. A signal 15 message at teardown is expected.

## Behaviour and limits

Outside PID 1, the binary exits with status 1 and no output. As PID 1 it attempts one line on inherited stdout and parks indefinitely, including on a write error. There are no child processes, service supervision, fallback console or shutdown handlers. Add child reaping before introducing services.

The host tests simulate console errors. The guest test exercises the real console path in emulation. A serial greeting does not verify handset boot, display, physical input, restoration or proposed [REL-001](../../docs/requirements/non-functional/reliability.md).

## Provenance

- [Alpine Linux 3.23.8 aarch64 virt ISO](https://dl-cdn.alpinelinux.org/alpine/v3.23/releases/aarch64/alpine-virt-3.23.8-aarch64.iso) supplies Linux 6.18.60-0-virt (GPL-2.0-only). The [release checksum](https://dl-cdn.alpinelinux.org/alpine/v3.23/releases/aarch64/alpine-virt-3.23.8-aarch64.iso.sha256) is pinned in the test. No kernel binary or Alpine userspace is committed.
- The [Linux v6.18 EFI zboot header](https://github.com/torvalds/linux/blob/v6.18/drivers/firmware/efi/libstub/zboot-header.S) specifies the payload offset, size and compression fields used to extract the raw ARM64 image for direct boot.
- Initial verification used rustc 1.94.0, Python 3.13.3, bsdtar 3.5.3 and QEMU 11.1.4 on Apple Silicon.
