"""Tiny hand-encoded ARM64 guests, so the tester can be tested against real QEMU logs.

They contain no LittleOS code and need no compiler. Each prints the greeting
and then behaves well or misbehaves in one known way.
"""

import struct
from pathlib import Path

BASE = 0x40200000
GREETING = b"Hello, LittleOS kernel!\n"

BOOT = [
    0x10004000,  # adr x0, vectors
    0xD518C000,  # msr vbar_el1, x0
    0xD2A12001,  # mov x1, #0x09000000      PL011
    0x52806022,  # mov w2, #0x301
    0xB9003022,  # str w2, [x1, #0x30]      enable transmit
    0x10000163,  # adr x3, greeting
    0x38401462,  # 1: ldrb w2, [x3], #1
    0x34000062,  # cbz w2, 2f
    0xB9000022,  # str w2, [x1]
    0x17FFFFFD,  # b 1b
    0x140003F6,  # 2: b payload
]
# At 0xf84. Returns from SVC, serves the timer interrupt, and parks on anything else.
HANDLER = [
    0xD5385209,  # mrs x9, esr_el1
    0xD35AFD29,  # lsr x9, x9, #26
    0xF100553F,  # cmp x9, #0x15
    0x54000140,  # b.eq 3f
    0xD538C109,  # mrs x9, isr_el1
    0xB4000129,  # cbz x9, 4f
    0xD2A1002A,  # mov x10, #0x08010000     GIC CPU interface
    0xB9400D4B,  # ldr w11, [x10, #0xc]
    0xD53BE00C,  # mrs x12, cntfrq_el0
    0xD347FD8C,  # lsr x12, x12, #7
    0xD51BE30C,  # msr cntv_tval_el0, x12
    0xD5033FDF,  # isb
    0xB900114B,  # str w11, [x10, #0x10]
    0xD69F03E0,  # 3: eret
    0xD503207F,  # 4: wfi
    0x17FFFFFF,  # b 4b
]
# Starts the virtual timer, drops to EL0, then makes one system call and spins a while.
USER = [
    0xD2A1000A,  # mov x10, #0x08000000     GIC distributor
    0x5280002B,  # mov w11, #1
    0xB900014B,  # str w11, [x10]
    0x52A1000C,  # mov w12, #1 << 27
    0xB901014C,  # str w12, [x10, #0x100]
    0xD2A1002A,  # mov x10, #0x08010000
    0x52801FEC,  # mov w12, #0xff
    0xB900054C,  # str w12, [x10, #4]
    0xB900014B,  # str w11, [x10]
    0xD53BE00C,  # mrs x12, cntfrq_el0
    0xD347FD8C,  # lsr x12, x12, #7
    0xD51BE30C,  # msr cntv_tval_el0, x12
    0xD51BE32B,  # msr cntv_ctl_el0, x11
    0x10000080,  # adr x0, user
    0xD5184020,  # msr elr_el1, x0
    0xD518401F,  # msr spsr_el1, xzr
    0xD69F03E0,  # eret
    0xD4000001,  # user: svc #0
    0xD280FA00,  # mov x0, #2000
    0xF1000400,  # 6: subs x0, x0, #1
    0x54FFFFE1,  # b.ne 6b
]
HALT = 0x14000000  # b .
FAR_ADDRESS = 0xD2C20001  # mov x1, #0x100000000000

GOOD = {
    "quiet": [HALT],
    "interrupts and system calls": [*USER, 0x17FFFFFC],  # b user
}
# Name: payload, and what the tester must say about it.
BAD = {
    "undefined instruction": ([0x00000000, HALT], "Undefined Instruction"),
    "data abort": ([FAR_ADDRESS, 0xF9400020, HALT], "Data Abort"),
    "prefetch abort": ([FAR_ADDRESS, 0xD61F0020, HALT], "Prefetch Abort"),
    "breakpoint": ([0xD4200000, HALT], "Breakpoint"),
    "hypervisor call": ([0xD4000002, HALT], "Hypervisor Call"),
    "system call by the kernel itself": ([0xD4000001, HALT], "from EL1 to EL1"),
    "bad device access": ([0xD2A12001, 0xB9410020, HALT], "pl011_read"),
    "data abort in a service": ([*USER, FAR_ADDRESS, 0xF9400020, HALT], "Data Abort"),
    "privileged register in a service": (
        [*USER, 0xD538C000, HALT],
        "Undefined Instruction",
    ),
    "unknown system call instruction": ([*USER, 0xD4000021, HALT], "0x56000001"),
}


def write_elf(path: Path, payload: list[int], greeting: bytes = GREETING) -> Path:
    code = bytearray(struct.pack(f"<{len(BOOT)}I", *BOOT).ljust(0x40, b"\0"))
    code += (greeting + b"\0").ljust(0x800 - 0x40, b"\0")
    for offset in range(0, 0x800, 0x80):
        # Every vector branches to the handler at 0xf84.
        words = (0xF84 - 0x800 - offset) // 4
        code += struct.pack("<I", 0x14000000 | words & 0x3FFFFFF).ljust(0x80, b"\0")
    code[0xF84 : 0xF84 + 4 * len(HANDLER)] = struct.pack(f"<{len(HANDLER)}I", *HANDLER)
    code += struct.pack(f"<{len(payload)}I", *payload)
    header = b"\x7fELF\x02\x01\x01" + bytes(9)
    header += struct.pack(
        "<HHIQQQIHHHHHH", 2, 183, 1, BASE, 64, 0, 0, 64, 56, 1, 0, 0, 0
    )
    header += struct.pack(
        "<IIQQQQQQ", 1, 7, 4096, BASE, BASE, len(code), len(code), 4096
    )
    path.write_bytes(header.ljust(4096, b"\0") + code)
    return path
