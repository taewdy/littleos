# LittleOS init preview

[POC-001](https://github.com/taewdy/littleos/issues/1) explores independent Rust userspace under [ADR 0001](../../docs/adr/0001-independent-os.md) and [ADR 0002](../../docs/adr/0002-rust-first.md). The [Linux strategy](../../docs/adr/0003-kernel-strategy.md) remains proposed. This experiment does not verify the proposed [REL-001](../../docs/requirements/non-functional/reliability.md).

## Proposed boot contract

- Outside PID 1, exit unsuccessfully without writing a greeting or waiting.
- As PID 1, write `Hello, LittleOS` followed by a newline once to the inherited console.
- Wait without busy looping even if the write fails. This first experiment starts no children.

## Structure review

Run from the workspace root. Both host previews simulate PID 1, produce no output and return immediately. The second simulates a broken console. Neither verifies boot behaviour.

```sh
STUB_FAIL_RATE=0 cargo run --locked -p littleos-init
STUB_FAIL_RATE=1 cargo run --locked -p littleos-init
rustup target add aarch64-unknown-linux-musl
cargo build --locked --workspace --target aarch64-unknown-linux-musl
```

The ARM64 executable is a stub. Do not install it as /init. A later QEMU test needs a Linux kernel and an initramfs with a console and the real executable as /init. Capture serial output and confirm PID 1 stays alive. Physical display and button or touch evidence remain separate.
