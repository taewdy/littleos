"""Boot only LittleOS init on an emulated ARM64 machine and check the serial log."""

import gzip
import hashlib
from pathlib import Path
import shutil
import struct
import subprocess
import time

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "target/boot"
TARGET = "aarch64-unknown-linux-musl"
ISO = "alpine-virt-3.23.8-aarch64.iso"
URL = f"https://dl-cdn.alpinelinux.org/alpine/v3.23/releases/aarch64/{ISO}"
SHA256 = "a7a629b626a7bb9e72590b5ff37261aea99cf3fa5ddd395ca4681f15465a6f94"
LOG = OUT / "serial.log"
GREETING = "Hello, LittleOS"


def prepare_kernel():
    """Extract the gzip payload from the pinned Alpine EFI zboot header."""
    iso = OUT / ISO
    if not iso.exists():
        subprocess.run(
            ["curl", "-fsSL", "--max-time", "300", URL, "-o", iso.name + ".part"],
            cwd=OUT, check=True,
        )
        (OUT / (ISO + ".part")).replace(iso)
    if hashlib.sha256(iso.read_bytes()).hexdigest() != SHA256:
        raise SystemExit(f"Checksum mismatch, inspect and remove {iso} before retrying")
    image = subprocess.check_output(["bsdtar", "-xOf", iso, "boot/vmlinuz-virt"])
    if image[4:8] != b"zimg" or image[24:29] != b"gzip\0":
        raise SystemExit("Expected a gzip EFI zboot image")
    start, size = struct.unpack_from("<II", image, 8)
    (OUT / "Image").write_bytes(gzip.decompress(image[start:start + size]))


def prepare_initramfs():
    """Build a static init and package it as the sole userspace executable."""
    subprocess.run(
        ["cargo", "build", "--locked", "--release", "--target", TARGET,
         "--target-dir", ROOT / "target", "-p", "littleos-init"],
        cwd=ROOT, check=True,
    )
    shutil.copy(ROOT / "target" / TARGET / "release/littleos-init", OUT / "init")
    subprocess.run(
        ["bsdtar", "--format=newc", "-cf", "initramfs.cpio", "init"],
        cwd=OUT, check=True,
    )


def check_boot(vm):
    """Require one greeting and two more seconds without a panic or VM exit."""
    deadline = time.monotonic() + 30
    announced = None
    while time.monotonic() < deadline:
        serial = LOG.read_text(errors="replace")
        if vm.poll() is not None or "Kernel panic" in serial:
            raise SystemExit(f"Guest failed, see {LOG}")
        # Ignore a partial last line while the guest is still writing.
        lines = serial.split("\n")[:-1]
        if GREETING in lines:
            if lines.count(GREETING) != 1:
                raise SystemExit(f"Repeated greeting, see {LOG}")
            before = lines[:lines.index(GREETING)]
            if not any(line.endswith("Run /init as init process") for line in before):
                raise SystemExit(f"Missing kernel launch evidence, see {LOG}")
            if announced is None:
                announced = time.monotonic()
            elif time.monotonic() - announced >= 2:
                print(f"PASS: {GREETING} (one line, guest still running). Log: {LOG}")
                return
        time.sleep(0.1)
    raise SystemExit(f"Boot timed out, see {LOG}")


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    prepare_kernel()
    prepare_initramfs()
    cmd = ["qemu-system-aarch64", "-machine", "virt", "-cpu", "cortex-a57",
           "-m", "512M", "-display", "none", "-monitor", "none", "-serial", "stdio",
           "-nic", "none", "-no-reboot", "-kernel", "Image", "-initrd", "initramfs.cpio",
           "-append", "console=ttyAMA0 rdinit=/init panic=1"]
    with LOG.open("wb") as log, subprocess.Popen(
        cmd, cwd=OUT, stdout=log, stdin=subprocess.DEVNULL
    ) as vm:
        try:
            check_boot(vm)
        finally:
            vm.terminate()
            try:
                vm.wait(timeout=3)
            except subprocess.TimeoutExpired:
                vm.kill()


if __name__ == "__main__":
    main()
