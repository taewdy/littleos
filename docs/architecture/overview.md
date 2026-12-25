# Architecture (proposed)

```text
Phone / SMS / Contacts / Launcher / Settings
Rust application framework
Typed IPC and permission boundaries
Telephony / Messaging / Location / Power / Audio
Network / Display / Policy / Update services
Hardware abstraction interfaces
LittleOS Rust kernel
QEMU / ARM64
```
[RFC-0001](../rfcs/0001-ground-up-kernel.md) and [ADR 0004](../adr/0004-ground-up-kernel.md) propose building the kernel and userspace ourselves. The [virtual phone](virtual-phone.md) implements a first version of these layers in QEMU: the kernel, isolated services, telephony, messaging, contacts, location and the interface. Audio, power management, networking, updates and real hardware remain design goals.

Prefer explicit state machines and testable hardware interfaces. Authenticate IPC peers and minimise privileges. The earlier [IPC candidates](ipc.md) assume hosted services and need reevaluation before selecting a native interface. See [service lifecycle](service-lifecycle.md) and [hardware research](../HARDWARE.md).
