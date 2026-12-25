"""Open the LittleOS virtual phone in a window, with a prompt for the other party.

    python3 sim/phone.py --image ELF --disk PATH
"""

import argparse
import subprocess
import sys
import threading
from pathlib import Path

from console import Console
from server import Simulator

DISK_BYTES = 64 << 20


def ensure_disk(path: Path):
    """Create a blank disk if there is none. An existing disk is never changed here."""
    if not path.exists():
        path.parent.mkdir(parents=True, exist_ok=True)
        with path.open("xb") as stream:
            stream.truncate(DISK_BYTES)
    size = path.stat().st_size
    if not size or size % 512:
        raise ValueError(f"{path} is not a disk image: {size} bytes")


def quote(path) -> str:
    """QEMU uses commas as option separators."""
    return str(Path(path).resolve()).replace(",", ",,")


def devices(disk: Path | None, modem: str | None, blockdev: list[str] | None = None):
    """Devices from docs/architecture/virtual-phone.md. `blockdev` replaces the disk
    backend and must define a node called `disk`."""
    args = [
        "-global", "virtio-mmio.force-legacy=false",
        "-device", "virtio-gpu-device,xres=480,yres=800",
        "-device", "virtio-keyboard-device",
        "-device", "virtio-tablet-device",
    ]  # fmt: skip
    if disk is not None and blockdev is None:
        blockdev = [
            "-blockdev", f"driver=raw,node-name=disk,file.driver=file,file.filename={quote(disk)}",
        ]  # fmt: skip
    if blockdev:
        args += [*blockdev, "-device", "virtio-blk-device,drive=disk"]
    if modem is not None:
        args += [
            "-chardev", f"socket,id=modem,path={quote(modem)},reconnect-ms=250",
            "-device", "virtio-serial-device",
            "-device", "virtserialport,chardev=modem,name=littleos.modem",
        ]  # fmt: skip
    return args


def machine(image: Path, cpu="cortex-a57", memory_mib=256):
    return [
        "qemu-system-aarch64", "-machine", "virt-11.1", "-cpu", cpu, "-accel", "tcg",
        "-smp", "1", "-m", f"{memory_mib}M", "-nodefaults", "-nic", "none",
        "-no-reboot", "-device", f"loader,file={quote(image)},cpu-num=0",
    ]  # fmt: skip


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--image", type=Path, required=True, help="kernel ELF")
    parser.add_argument("--disk", type=Path, required=True, help="kept between runs")
    parser.add_argument("--display", default="cocoa,zoom-to-fit=on")
    args = parser.parse_args()
    if not args.image.is_file():
        parser.error(f"Missing image: {args.image}")
    try:
        ensure_disk(args.disk)
    except (OSError, ValueError) as error:
        parser.error(str(error))

    with Simulator() as simulator:
        command = machine(args.image) + devices(args.disk, simulator.path)
        command += ["-display", args.display, "-monitor", "none", "-serial", "stdio"]
        # A separate session keeps Ctrl-C at the prompt from killing the phone.
        try:
            guest = subprocess.Popen(
                command, stdin=subprocess.DEVNULL, start_new_session=True
            )
        except FileNotFoundError:
            parser.error("qemu-system-aarch64 is not installed")
        console = Console(simulator.modem, simulator)
        print("You are the network and everyone else. No real network is used.")
        print("Type help for commands. Closing the window switches the phone off.")
        prompt = threading.Thread(target=read, args=(console, guest), daemon=True)
        prompt.start()
        try:
            return guest.wait()
        except KeyboardInterrupt:
            return 0
        finally:
            if guest.poll() is None:
                guest.terminate()
                try:
                    guest.wait(5)
                except subprocess.TimeoutExpired:
                    guest.kill()


def read(console, guest):
    for line in sys.stdin:
        if not console.run(line.rstrip("\n")):
            guest.terminate()
            return


if __name__ == "__main__":
    raise SystemExit(main())
