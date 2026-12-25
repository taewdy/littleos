"""Build one bootable kernel ELF with its EL0 programs embedded.

Usage: python3 tools/build.py [--variant NAME] [--features a,b]
                              [--target-dir DIR] [--output FILE]

The normal image goes to kernel/target/aarch64-unknown-none-softfloat/release.
Other variants share a second build directory, so they never replace it.
The crash variant is copied to littleos-kernel-crash beside it.
Give each concurrent build its own --target-dir. The last line printed is the
image path.
"""

import argparse
import os
import shutil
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
# The kernel embeds these wherever the feature is on.
MARKERS = {
    CRASH_FEATURE: b"LITTLEOS CRASH TEST IMAGE",
    FAULT_FEATURE: b"LITTLEOS DEVICE FAULT IMAGE",
}


def cargo(directory, target_dir, *arguments, **environment):
    command = ["cargo", "build", "--locked", "--release", "--target", TARGET]
    subprocess.run(
        [*command, "--target-dir", target_dir, *arguments],
        cwd=directory,
        env={**os.environ, **environment},
        check=True,
    )
    return target_dir / TARGET / "release"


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
    return image


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--variant", choices=VARIANTS, default="phone")
    parser.add_argument("--features", default="", help="kernel Cargo features")
    parser.add_argument("--target-dir", help="private directory for all build output")
    parser.add_argument("--output", help="also copy the image to this file")
    options = parser.parse_args()
    features = [name for name in options.features.split(",") if name]
    print(build(options.variant, features, options.target_dir, options.output))


if __name__ == "__main__":
    main()
