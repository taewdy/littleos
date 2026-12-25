# LittleOS

**Less phone. More life.**

작은 기술, 소소한 일상.

An independent, Rust-first mobile operating system for ordinary people. Built to connect us to people without capturing our attention. Not an Android fork, not another technology empire.

## Status
LittleOS runs as a virtual phone in QEMU, on our own Rust kernel. Calls, SMS, contacts, settings and opt-in location sharing work by keypad and by touch, in English and Korean, against a simulated network.

**It is not a phone you can carry or rely on.** Nothing has run on a real handset, SIM or network. There is no call audio or ringtone, and stored data is not encrypted. Emergency calls have only ever reached a simulator.

## Try it

You need Rust with rustup, Python 3.10+ and QEMU with the `virt-11.1` machine.

```sh
rustup target add aarch64-unknown-none-softfloat
python3 tools/build.py
python3 sim/phone.py --disk ~/littleos-phone.img \
  --image kernel/target/aarch64-unknown-none-softfloat/release/littleos-kernel
```

The terminal plays the network: type `help`, then for example `ring +15550100`. See the [simulator guide](sim/README.md) for keys.

[RFC-0001](docs/rfcs/0001-ground-up-kernel.md) and the [virtual phone architecture](docs/architecture/virtual-phone.md) describe the design. Both are still proposals. The earlier [Linux PID 1 prototype](crates/init/README.md) remains a separate experiment.

## Testing

- Libraries: `cargo test --locked` from the root. This also covers the earlier Linux experiment.
- Kernel and isolation: see the [kernel guide](kernel/README.md).
- The whole phone, as a person would use it: see the [end-to-end tests](e2e/README.md), including their known limits.

## Start here
- [Manifesto](docs/MANIFESTO.md)
- [Vision](docs/VISION.md)
- [How we work](docs/WORKFLOW.md)
- [Requirements](docs/requirements/README.md)
- [Architecture](docs/architecture/overview.md)
- [Roadmap](docs/ROADMAP.md)
- [Governance](docs/GOVERNANCE.md)
- [RFCs](docs/rfcs/README.md) and [ADRs](docs/adr/README.md)
- [Contributing](CONTRIBUTING.md) and [agent instructions](AGENTS.md)

Ideas belong in Discussions when enabled, tasks in Issues, and accepted requirements in Markdown. No mandatory cloud account, advertisements or algorithmic feeds. WhatsApp is an optional research target, not a promise.

See [LICENSE](LICENSE). Upstream components retain their own licences.
