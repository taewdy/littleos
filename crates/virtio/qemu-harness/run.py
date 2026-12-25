#!/usr/bin/env python3
"""Runs the virtio drivers against real QEMU devices and checks the host side.

Usage: run.py [--qemu PATH] [--keep DIR]
"""
import argparse
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
SECTORS = 4096
TARGET = "aarch64-unknown-none-softfloat"


def pattern(sector, rounds):
    return bytes((sector * 31 + rounds * 7 + i + (i >> 8)) & 255 for i in range(512))


def connect(path):
    deadline = time.monotonic() + 10
    while True:
        s = socket.socket(socket.AF_UNIX)
        try:
            s.connect(str(path))
            s.settimeout(120)
            return s
        except OSError:
            s.close()
            if time.monotonic() > deadline:
                raise
            time.sleep(0.05)


class Qmp:
    def __init__(self, path):
        self.file = connect(path).makefile("rw")
        json.loads(self.file.readline())
        self("qmp_capabilities")

    def __call__(self, command, **arguments):
        self.file.write(json.dumps({"execute": command, "arguments": arguments}) + "\n")
        self.file.flush()
        while True:
            reply = json.loads(self.file.readline())
            if "error" in reply:
                raise AssertionError(reply["error"])
            if "return" in reply:
                return reply["return"]


class Guest:
    def __init__(self, work):
        self.work = work
        self.log = work / "serial.log"
        self.modem = None

    def text(self):
        return self.log.read_text(errors="replace") if self.log.exists() else ""

    def expect(self, regex, start=0, timeout=60):
        deadline = time.monotonic() + timeout
        while True:
            text = self.text()
            found = re.search(regex, text[start:], re.M)
            if found:
                return found
            if "PANIC" in text or time.monotonic() > deadline:
                raise AssertionError(f"wanted {regex!r}, serial log:\n{text[-3000:]}")
            time.sleep(0.02)

    def open(self):
        start = len(self.text())
        self.modem = connect(self.work / "modem.sock")
        self.expect("^LINK true", start)

    def receive(self, count):
        data = b""
        while len(data) < count:
            part = self.modem.recv(count - len(data))
            assert part, "modem closed: " + self.text()[-2000:]
            data += part
        return data

    def command(self, text):
        self.modem.sendall(text.encode() + b"\n")
        try:
            answer = self.receive(5)
        except TimeoutError:
            raise AssertionError(f"{text}: no answer\n{self.text()[-3000:]}") from None
        assert answer == b"done\n", answer


def screenshot(qmp, path):
    qmp("screendump", filename=str(path), format="ppm")
    data = path.read_bytes()
    head = re.match(rb"P6\s+(\d+)\s+(\d+)\s+255\s", data)
    size = int(head[1]), int(head[2])
    assert size == (480, 800), size
    pixels = data[head.end():]
    return lambda x, y: pixels[(y * 480 + x) * 3:(y * 480 + x) * 3 + 3].hex()


def check_screens(qmp, guest):
    guest.command("screen1")
    at = screenshot(qmp, guest.work / "screen1.ppm")
    bad = 0
    for y in range(800):
        for x in range(480):
            want = {(0, 0): "ff0000", (1, 0): "00ff00", (0, 1): "0000ff"}.get(
                (x // 240, y // 400), "102030")
            if (x, y) == (479, 799):
                want = "ffffff"
            bad += at(x, y) != want
    assert bad == 0, f"{bad} wrong pixels"
    guest.command("screen2")
    at = screenshot(qmp, guest.work / "screen2.ppm")
    for x, y, want in [(100, 300, "123456"), (149, 359, "123456"), (99, 300, "ff0000"),
                       (150, 359, "ff0000"), (100, 299, "ff0000"), (100, 360, "ff0000"),
                       (320, 320, "00ff00")]:
        assert at(x, y) == want, (x, y, at(x, y), want)


def check_input(qmp, guest):
    start = len(guest.text())

    def key(code, down):
        return {"type": "key", "data": {"down": down, "key": {"type": "qcode", "data": code}}}

    def axis(name, value):
        return {"type": "abs", "data": {"axis": name, "value": value}}

    def button(down):
        return {"type": "btn", "data": {"down": down, "button": "left"}}

    for code, number in [("ret", 28), ("f1", 59), ("up", 103), ("kp_multiply", 55), ("1", 2)]:
        for down in (True, False):
            qmp("input-send-event", events=[key(code, down)])
            guest.expect(f"^EVENT k 1 {number} {int(down)}$", start)
    for raw_x, raw_y, x, y in [(0, 0, 0, 0), (0x7FFF, 0x7FFF, 479, 799), (0x4000, 0x4000, 240, 400)]:
        start = len(guest.text())
        qmp("input-send-event", events=[axis("x", raw_x), axis("y", raw_y), button(True)])
        qmp("input-send-event", events=[button(False)])
        guest.expect(f"^EVENT t 3 0 {x}\nEVENT t 3 1 {y}\nEVENT t 1 272 1\nEVENT t 0 0 0\n"
                     "EVENT t 1 272 0\nEVENT t 0 0 0$", start)
    # QEMU discards reports that find the 64-event ring full, so batches of 30
    # reports (60 events) must all arrive however slow the guest is.
    for _ in range(20):
        start = len(guest.text())
        for _ in range(15):
            qmp("input-send-event", events=[key("a", True)])
            qmp("input-send-event", events=[key("a", False)])
        guest.expect("(EVENT k 1 30 1\nEVENT k 0 0 0\nEVENT k 1 30 0\nEVENT k 0 0 0\n){15}", start)
    # Unpaced, some may be discarded, but input must work afterwards.
    for _ in range(300):
        qmp("input-send-event", events=[key("b", True)])
        qmp("input-send-event", events=[key("b", False)])
    start = len(guest.text())
    deadline = time.monotonic() + 60
    while not re.search("^EVENT k 1 46 1$", guest.text()[start:], re.M):
        assert time.monotonic() < deadline, "no input after a flood"
        qmp("input-send-event", events=[key("c", True)])
        qmp("input-send-event", events=[key("c", False)])
        time.sleep(0.2)


def check_disk(guest, image):
    guest.command("disk")
    data = image.read_bytes()
    for sector in [*range(1000, 1128), SECTORS - 1]:
        assert data[sector * 512:][:512] == pattern(sector, 1), f"sector {sector}"
    for sector in (0, 127, 128, 999, 1128, SECTORS - 2):
        assert data[sector * 512:][:512] == pattern(sector, 0), f"sector {sector} disturbed"


def echo(guest, size):
    data = os.urandom(size)
    guest.modem.sendall(f"echo {size}\n".encode())
    assert guest.receive(5) == b"done\n"
    sent, received = 0, b""
    while len(received) < size:
        if sent < size and sent - len(received) < 8192:
            sent += guest.modem.send(data[sent:sent + 4096])
        else:
            received += guest.modem.recv(65536)
    assert received == data


def check_modem(guest):
    echo(guest, 1)
    echo(guest, 2_000_000)
    for _ in range(5):
        start = len(guest.text())
        guest.modem.close()
        guest.expect("^LINK false lost=0", start)
        guest.open()
        guest.command("ping")
    # Fill the pipe without reading, then hang up on it.
    start = len(guest.text())
    guest.modem.sendall(b"spew\n")
    guest.expect("^COMMAND spew", start)
    time.sleep(2)
    guest.modem.close()
    lost = guest.expect(r"^LINK false lost=(\d+)", start)
    guest.open()
    guest.command("ping")
    echo(guest, 10_000)
    # A driver restart keeps the host connection.
    start = len(guest.text())
    guest.modem.sendall(b"reopen\n")
    guest.expect("^LINK true", start)
    guest.command("ping")
    return int(lost[1])


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--qemu", default="qemu-system-aarch64")
    parser.add_argument("--keep", type=Path, help="copy logs and screenshots here")
    args = parser.parse_args()
    target = ROOT / "target" / "virtio-harness"
    subprocess.run(["cargo", "build", "--release", "--locked", "--target", TARGET,
                    "--manifest-path", HERE / "Cargo.toml", "--target-dir", target], check=True)
    elf = target / TARGET / "release" / "virtio-qemu-harness"
    print(subprocess.check_output([args.qemu, "--version"], text=True).splitlines()[0])
    with tempfile.TemporaryDirectory(prefix="lvq") as name:
        work = Path(name)
        image = work / "disk.img"
        image.write_bytes(b"".join(pattern(s, 0) for s in range(SECTORS)))
        disk = {"driver": "blkdebug", "node-name": "disk",
                "image": {"driver": "raw", "file": {"driver": "file", "filename": str(image)}},
                "inject-error": [{"event": "none", "iotype": "read", "errno": 5, "sector": 500}]}
        qemu = subprocess.Popen([
            args.qemu, "-machine", "virt-11.1,gic-version=2", "-accel", "tcg",
            "-cpu", "cortex-a57", "-m", "128M",
            "-nodefaults", "-display", "none", "-nic", "none",
            "-global", "virtio-mmio.force-legacy=false",
            "-serial", f"file:{work}/serial.log",
            "-qmp", f"unix:{work}/qmp.sock,server=on,wait=off",
            "-device", "virtio-gpu-device,xres=480,yres=800",
            "-device", "virtio-keyboard-device", "-device", "virtio-tablet-device",
            "-blockdev", json.dumps(disk), "-device", "virtio-blk-device,drive=disk",
            "-device", "virtio-serial-device",
            "-chardev", "null,id=other", "-device", "virtserialport,chardev=other,name=decoy.port",
            "-chardev", f"socket,id=modem,path={work}/modem.sock,server=on,wait=off",
            "-device", "virtserialport,chardev=modem,name=littleos.modem",
            "-device", f"loader,file={elf},cpu-num=0",
        ])
        guest = Guest(work)
        try:
            qmp = Qmp(work / "qmp.sock")
            guest.expect("^DISK 4096 flush=true ro=false")
            guest.expect("^GPU DisplayInfo { width: 480, height: 800, enabled: true }")
            guest.open()
            for title, check in [
                ("display", lambda: check_screens(qmp, guest)),
                ("input", lambda: check_input(qmp, guest)),
                ("disk", lambda: check_disk(guest, image)),
                ("modem", lambda: f"lost buffers at hang-up: {check_modem(guest)}"),
                ("disk ring wrap, 72000 requests", lambda: guest.command("wrap")),
                ("display ring wrap, 80000 commands", lambda: guest.command("flushes")),
                ("restart", lambda: guest.command("restart")),
                ("display after restart", lambda: check_screens(qmp, guest)),
                ("input after restart", lambda: check_input(qmp, guest)),
                ("disk after restart", lambda: check_disk_again(guest, image)),
            ]:
                began = time.monotonic()
                note = check()
                print(f"ok   {title} ({time.monotonic() - began:.1f}s) {note or ''}".rstrip())
        finally:
            qemu.kill()
            qemu.wait()
            if args.keep:
                args.keep.mkdir(parents=True, exist_ok=True)
                for path in [*work.glob("*.ppm"), work / "serial.log"]:
                    if path.exists():
                        shutil.copy(path, args.keep)
    print("PASS")


def check_disk_again(guest, image):
    """The guest re-reads its own expected data, so restore sectors first."""
    with image.open("r+b") as disk:
        for sector in range(1000, 1128):
            disk.seek(sector * 512)
            disk.write(pattern(sector, 0))
    check_disk(guest, image)


if __name__ == "__main__":
    try:
        main()
    except AssertionError as error:
        sys.exit(f"FAIL {error}")
