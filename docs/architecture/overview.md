# Architecture (proposed)

```text
Phone / SMS / Contacts / Launcher / Settings
Rust application framework
Typed IPC and permission boundaries
Telephony / Messaging / Location / Power / Audio
Network / Display / Policy / Update services
Hardware abstraction interfaces
Linux kernel (proposed)
QEMU / ARM64
```
Own the userspace; reuse appropriate libraries and drivers. Prefer explicit state machines, mockable hardware and isolated services where useful; not one daemon per responsibility by default. Candidate stack: Cargo, Tokio, Unix sockets or D-Bus, Serde/Protobuf, SQLite, Slint, DRM/KMS or Wayland, ModemManager, GNSS/NMEA, ALSA/PipeWire. Choose through experiments and ADRs. Authenticate IPC peers, minimise privileges, design signed updates and recovery. See [IPC](ipc.md), [service lifecycle](service-lifecycle.md), [hardware](../HARDWARE.md).
