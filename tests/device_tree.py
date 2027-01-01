"""Writes flattened device trees for tests/kernel_boot.py, from the Devicetree
Specification v0.4, chapter 5."""

import struct


def cells(*values):
    """64-bit numbers, as with two cells for addresses and sizes."""
    return b"".join(struct.pack(">Q", value) for value in values)


def text(*strings):
    return b"".join(string.encode() + b"\0" for string in strings)


WIDE = {"#address-cells": struct.pack(">I", 2), "#size-cells": struct.pack(">I", 2)}


def blob(root, reserve=()):
    """`root` is (properties, children), and children are {name: (...)}."""
    names, words = bytearray(), bytearray()

    def pad():
        words.extend(b"\0" * (-len(words) % 4))

    def node(name, properties, children):
        words.extend(struct.pack(">I", 1) + name.encode() + b"\0")
        pad()
        for key, value in properties.items():
            words.extend(struct.pack(">III", 3, len(value), len(names)) + value)
            names.extend(key.encode() + b"\0")
            pad()
        for key, child in children.items():
            node(key, *child)
        words.extend(struct.pack(">I", 2))

    node("", *root)
    words.extend(struct.pack(">I", 9))
    entries = cells(*(number for entry in (*reserve, (0, 0)) for number in entry))
    start = 40 + len(entries)
    strings = start + len(words)
    size = strings + len(names)
    header = (0xD00DFEED, size, start, strings, 40, 17, 16, 0, len(names), len(words))
    return struct.pack(">10I", *header) + entries + bytes(words) + bytes(names)


def phone(controller, banks, holes, chosen=None, reserve=(), firmware=None):
    """A tree of the Pixel's kind for the devices of QEMU virt."""
    compatible, *bases = controller
    regions = {
        f"region@{base:x}": ({"reg": cells(base, size), "no-map": b""}, {})
        for base, size in holes
    }
    memory = {"device_type": text("memory"), "reg": cells(*(n for bank in banks for n in bank))}
    children = {
        "chosen": ({**WIDE, "ranges": b""}, chosen or {}),
        "memory@80000000": (memory, {}),
        "reserved-memory": ({**WIDE, "ranges": b""}, regions),
        "soc@0": (
            {**WIDE, "ranges": cells(0, 0, 1 << 36)},
            {
                f"interrupt-controller@{bases[0]:x}": (
                    {"compatible": text(compatible), "reg": cells(*bases)},
                    {},
                )
            },
        ),
    }
    if firmware:
        # What calls it: "hvc" or "smc".
        children["psci"] = ({"compatible": text("arm,psci-1.0"), "method": text(firmware)}, {})
    return blob((WIDE, children), reserve)
