# Roadmap (proposed)

[Ground-up kernel proposal](rfcs/0001-ground-up-kernel.md)

1. Boot our Rust kernel on ARM64 QEMU and verify serial output.
2. Establish exception handling, timers and memory management.
3. Define protection boundaries, scheduling, system calls and IPC. Bring up isolated userspace.
4. Virtual phone: display, keypad or touch input, simulated calls, SMS and contacts.
5. Hardware feasibility: select device, display/input, modem, audio, battery and GNSS.
6. Connected phone: validated calls/SMS/data, optional family location.
7. Production readiness: threat model, sandbox, signed OTA, recovery, carrier and emergency call verification.

WhatsApp and additional messaging remain optional research. The Linux init experiment is independent of this sequence.

No calendar commitments. No primary-phone recommendation until safety and reliability gates pass.
