"""Build one bootable kernel ELF with its EL0 programs embedded.

Usage: python3 tools/build.py [--variant NAME] [--features a,b]
                              [--target-dir DIR] [--output FILE]
                              [--board pixel3a [--device-tree FILE]]

The normal image goes to kernel/target/aarch64-unknown-none-softfloat/release.
Other variants share a second build directory, so they never replace it.
The crash variant is copied to littleos-kernel-crash beside it.
Beside each ELF goes the same kernel as an arm64 `Image`, named `*.Image`.
Give each concurrent build its own --target-dir. The last line printed is the
image path.

For the Pixel 3a the last line is the `Image`, or with a device tree the boot
image for `fastboot boot`, which starts from RAM. This script never talks to a
phone. The device tree is the owner's file and must not be published, so neither
must the boot image.
"""

import argparse
import gzip
import hashlib
import json
import os
import shutil
import struct
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TARGET = "aarch64-unknown-none-softfloat"
PROGRAMS = ["init", "data", "phone", "location", "ui"]
SERVICES = {name: name for name in PROGRAMS}
# Which binary runs as each program.
VARIANTS = {
    "phone": SERVICES,
    # Negative tests of the kernel boundary.
    "selftest": {name: f"selftest-{name}" for name in PROGRAMS},
    # Checks of each device from EL0, with the shipped init.
    "devices": {
        "init": "init",
        "data": "devices-data",
        "phone": "devices-phone",
        "location": "selftest-location",
        "ui": "devices-ui",
    },
    # Steady use of disk and display, in a kernel that can disturb both.
    "faults": {
        "init": "init",
        "data": "faults-data",
        "phone": "devices-phone",
        "location": "selftest-location",
        "ui": "faults-ui",
    },
    # The shipped services in a kernel that crashes them on request.
    "crash": SERVICES,
}
CRASH_FEATURE = "crash-test"
FAULT_FEATURE = "fault-devices"
LIGHT_FEATURES = {"first-light", "first-light-40"}
# The kernel embeds these wherever the feature is on.
MARKERS = {
    CRASH_FEATURE: b"LITTLEOS CRASH TEST IMAGE",
    FAULT_FEATURE: b"LITTLEOS DEVICE FAULT IMAGE",
}


def check_private(name, contents):
    """Nobody who gets an image learns whose computer made it, or where."""
    for place in (Path.home(), ROOT):
        if str(place).encode() in contents:
            raise SystemExit(f"{name}: contains a path of this computer")


def firmware_calls(elf):
    """How many instructions of the kernel, HVC or SMC, call firmware."""
    segments, size = *struct.unpack_from("<Q", elf, 32), struct.unpack_from("<H", elf, 54)[0]
    found = 0
    for index in range(struct.unpack_from("<H", elf, 56)[0]):
        kind, flags, offset, _, _, length = struct.unpack_from("<IIQQQQ", elf, segments + index * size)
        if kind == 1 and flags & 1:
            words = struct.unpack_from(f"<{length // 4}I", elf, offset)
            found += sum(word & 0xFFE0001F in (0xD4000002, 0xD4000003) for word in words)
    return found


def cargo(directory, target_dir, *arguments, **environment):
    # Panic messages name source files. The last match counts, so those of this
    # repository become relative to it. Cargo adds this to the flags in
    # .cargo/config.toml.
    flags = [f"--remap-path-prefix={Path.home()}=~", f"--remap-path-prefix={ROOT}/="]
    command = ["cargo", "build", "--locked", "--release", "--target", TARGET]
    command += ["--config", f"target.{TARGET}.rustflags={json.dumps(flags)}"]
    subprocess.run(
        [*command, "--target-dir", target_dir, *arguments],
        cwd=directory,
        env={**os.environ, **environment},
        check=True,
    )
    return target_dir / TARGET / "release"


def beside(image):
    """Where the arm64 `Image` of this ELF is."""
    return image.with_name(image.name + ".Image")


def arm64_image(elf):
    """The same kernel as a raw file with the header of an arm64 `Image`, for
    loaders that follow Linux's boot protocol. Memory after the file is cleared
    by the kernel itself."""
    kind, machine = struct.unpack_from("<HH", elf, 16)
    if (elf[:6], kind, machine) != (b"\x7fELF\x02\x01", 3, 183):
        raise SystemExit("the kernel is not a position-independent arm64 ELF")
    segments, sections = struct.unpack_from("<QQ", elf, 32)
    size, count, section_size, section_count = struct.unpack_from("<4H", elf, 54)
    loaded = []
    for index in range(count):
        kind, flags, offset, address, physical, length, memory = struct.unpack_from(
            "<IIQQQQQ", elf, segments + index * size
        )
        if kind == 1:
            if address != physical:
                raise SystemExit("a segment is not where it is linked")
            loaded.append((address, offset, length, address + memory, flags & 1))
    base = min(address for address, *_ in loaded)
    raw = bytearray(max(address + length for address, _, length, *_ in loaded) - base)
    for address, offset, length, *_ in loaded:
        raw[address - base : address - base + length] = elf[offset : offset + length]
    # The start code can only correct plain addresses. In code there are none.
    code = [range(address, address + length) for address, _, length, _, run in loaded if run]
    for index in range(section_count):
        _, kind, _, _, offset, length = struct.unpack_from(
            "<IIQQQQ", elf, sections + index * section_size
        )
        if kind != 4:
            continue
        for entry in range(offset, offset + length, 24):
            place, relocation, _ = struct.unpack_from("<QQq", elf, entry)
            inside = base <= place <= base + len(raw) - 8
            if relocation != 1027 or not inside or any(place in part for part in code):
                raise SystemExit(f"cannot relocate type {relocation} at {place:#x}")
    header = (*struct.unpack_from("<QQQ", raw, 8), raw[56:60])
    end = max(end for *_, end, _ in loaded)
    if header != (0x80000, end - base, 0xA, b"ARMd"):
        raise SystemExit("wrong Image header")
    return bytes(raw)


def device_trees(contents):
    """Check a file with one device tree or several, one after another, as stock
    software has them."""
    at = 0
    while at < len(contents):
        magic, size = struct.unpack_from(">II", contents.ljust(at + 8, b"\0"), at)
        if magic != 0xD00DFEED or not 40 <= size <= min(2 << 20, len(contents) - at):
            raise SystemExit(f"no device tree at byte {at} of the file")
        at += size
    if not at:
        raise SystemExit("the device tree file is empty")
    return contents


def boot_image(raw, trees):
    """An Android boot image, header version 0 (AOSP, mkbootimg, bootimg.h). The
    load addresses are those of postmarketOS for this phone. A bootloader finds
    the device tree by the end of the compressed kernel, so it must be compressed."""
    page = 4096
    kernel = gzip.compress(raw, 9, mtime=0) + device_trees(trees)
    # An empty cpio archive: some bootloaders insist on a RAM disk. Nobody reads it.
    ramdisk = b"070701" + b"0" * 88 + b"0000000B" + b"0" * 8 + b"TRAILER!!!\0"
    ramdisk += b"\0" * (-len(ramdisk) % 4)
    digest = hashlib.sha1()
    for part in (kernel, ramdisk, b""):
        digest.update(part + struct.pack("<I", len(part)))
    header = struct.pack(
        "<8s10I16s512s32s1024s",
        b"ANDROID!",
        *(len(kernel), 0x8000),
        *(len(ramdisk), 0x1000000),
        *(0, 0),
        0x100,
        page,
        *(0, 0),
        b"LittleOS",
        b"",
        digest.digest(),
        b"",
    )
    return b"".join(part + b"\0" * (-len(part) % page) for part in (header, kernel, ramdisk))


def build(variant="phone", features=(), target_dir=None, output=None):
    """Return the path of the finished image."""
    binaries = VARIANTS[variant]
    if variant == "crash":
        features = sorted({*features, CRASH_FEATURE})
    if variant == "faults":
        features = sorted({*features, FAULT_FEATURE})
    base = Path(target_dir).resolve() if target_dir else None
    programs_dir = base / "programs" if base else ROOT / "programs/target"
    kernel_dir = base / "kernel" if base else ROOT / "kernel/target"
    built = cargo(
        ROOT / "programs",
        programs_dir,
        *(part for binary in binaries.values() for part in ("--bin", binary)),
    )
    name = "-".join([variant, *sorted(features)])
    embedded = programs_dir / "embedded" / name
    embedded.mkdir(parents=True, exist_ok=True)
    for program, binary in binaries.items():
        shutil.copyfile(built / binary, embedded / program)
    shipped = kernel_dir / TARGET / "release"
    if name != "phone":
        kernel_dir /= "variants"
    arguments = ["--features", ",".join(features)] if features else []
    release = cargo(
        ROOT / "kernel", kernel_dir, *arguments, LITTLEOS_PROGRAMS=str(embedded)
    )
    image = release / "littleos-kernel"
    contents = image.read_bytes()
    raw = arm64_image(contents)
    check_private(image, contents)
    if (firmware_calls(contents) > 0) != bool(LIGHT_FEATURES & {*features}):
        raise SystemExit(f"{image}: only a first-light build may call firmware")
    for feature, marker in MARKERS.items():
        if (marker in contents) != (feature in features):
            raise SystemExit(f"{image}: wrong {feature} setting in the image")
    if name != "phone" and not output:
        # The next variant overwrites the build directory.
        crash = shipped / "littleos-kernel-crash"
        output = crash if variant == "crash" else embedded / "littleos-kernel"
    if output:
        output = Path(output).resolve()
        output.parent.mkdir(parents=True, exist_ok=True)
        # A running QEMU keeps the file it opened.
        partial = output.with_name(output.name + ".partial")
        shutil.copyfile(image, partial)
        partial.replace(output)
        image = output
    beside(image).write_bytes(raw)
    return image


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--variant", choices=VARIANTS, default="phone")
    parser.add_argument("--features", default="", help="kernel Cargo features")
    parser.add_argument("--board", choices=("virt", "pixel3a"), default="virt")
    parser.add_argument("--device-tree", type=Path, help="make a boot image with this file")
    parser.add_argument("--target-dir", help="private directory for all build output")
    parser.add_argument("--output", help="also copy the image to this file")
    options = parser.parse_args()
    features = [name for name in options.features.split(",") if name]
    if options.board == "virt":
        if options.device_tree:
            parser.error("only --board pixel3a takes a device tree")
        print(build(options.variant, features, options.target_dir, options.output))
        return
    trees = options.device_tree and device_trees(options.device_tree.read_bytes())
    features.append("pixel3a")
    image = beside(build(options.variant, features, options.target_dir, options.output))
    if trees:
        packed = image.with_name("littleos-boot.img")
        packed.write_bytes(boot_image(image.read_bytes(), trees))
        image = packed
    print(image)


if __name__ == "__main__":
    main()
