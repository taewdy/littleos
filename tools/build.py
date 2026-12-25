"""Build one bootable kernel ELF with its EL0 programs embedded.

Usage: python3 tools/build.py [--selftest] [--features a,b]

The normal image goes to kernel/target/aarch64-unknown-none-softfloat/release.
Other variants go to a separate directory, so they never replace it. The last
line printed is the image path.
"""

import argparse
import os
import shutil
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TARGET = "aarch64-unknown-none-softfloat"
PROGRAMS = ["init", "data", "phone", "location", "ui"]


def cargo(directory, target_dir, *arguments, **environment):
    command = ["cargo", "build", "--locked", "--release", "--target", TARGET]
    subprocess.run(
        [*command, "--target-dir", target_dir, *arguments],
        cwd=directory,
        env={**os.environ, **environment},
        check=True,
    )
    return target_dir / TARGET / "release"


def build(selftest=False, features=()):
    """Return the path of the finished image."""
    prefix = "selftest-" if selftest else ""
    packages = ["selftest"] if selftest else PROGRAMS
    built = cargo(
        ROOT / "programs",
        ROOT / "programs/target",
        *(part for name in packages for part in ("-p", name)),
    )
    name = "-".join(["selftest" if selftest else "phone", *sorted(features)])
    embedded = ROOT / "programs/target/embedded" / name
    embedded.mkdir(parents=True, exist_ok=True)
    for program in PROGRAMS:
        shutil.copyfile(built / f"{prefix}{program}", embedded / program)
    target_dir = ROOT / "kernel/target"
    if name != "phone":
        target_dir /= name
    arguments = ["--features", ",".join(features)] if features else []
    release = cargo(
        ROOT / "kernel", target_dir, *arguments, LITTLEOS_PROGRAMS=str(embedded)
    )
    return release / "littleos-kernel"


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--selftest", action="store_true")
    parser.add_argument("--features", default="", help="kernel Cargo features")
    options = parser.parse_args()
    features = [name for name in options.features.split(",") if name]
    print(build(options.selftest, features))


if __name__ == "__main__":
    main()
