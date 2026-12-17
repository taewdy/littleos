# LittleOS

**Less phone. More life.**

작은 기술, 소소한 일상.

An independent, Rust-first mobile operating system for ordinary people. Built to connect us to people without capturing our attention. Not an Android fork, not another technology empire.

## Status
Our own freestanding Rust kernel boots directly on an emulated ARM64 CPU and writes `Hello, LittleOS kernel!` to the serial console. This is an early kernel, with no supported handset or phone features yet.

Follow the [kernel quick start](kernel/README.md) to try it. [RFC-0001](docs/rfcs/0001-ground-up-kernel.md) records the proposed architecture change. The earlier [Linux PID 1 prototype](crates/init/README.md) remains a separate experiment.

## Testing

Run [kernel unit tests and the build wrapper](kernel/README.md) from the repository root. The [independent end-to-end tester](e2e/README.md) accepts a prebuilt ELF and separate scenario data. The root Cargo workspace still covers the earlier Linux experiment.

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
