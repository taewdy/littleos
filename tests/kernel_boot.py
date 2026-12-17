"""Build the freestanding kernel and delegate verification to the independent tester."""

import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
KERNEL = ROOT / "kernel"
TARGET = "aarch64-unknown-none-softfloat"
OUT = KERNEL / "target"


def main():
    subprocess.run(
        [
            "cargo",
            "build",
            "--locked",
            "--target",
            TARGET,
            "--release",
            "--target-dir",
            OUT,
        ],
        cwd=KERNEL,
        check=True,
    )
    image = OUT / TARGET / "release/littleos-kernel"
    return subprocess.call([sys.executable, ROOT / "e2e/run.py", "--image", image])


if __name__ == "__main__":
    raise SystemExit(main())
