#!/usr/bin/env python3
"""Inspects a finished image: check_image.py backup|call IMAGE

It reads the image, not the build script. It proves what our own scripts and
settings say. It cannot prove what the programs of others do: see LIMITS.
"""

import gzip
import re
import struct
import sys

LIMITS = """Not proved by this check:
- What the kernel, busybox, ModemManager, qmicli, rmtfs and the modem's own firmware do inside.
- busybox contains dd, tee and more. Without a link they can still be started as "busybox dd".
- In the backup image the kernel refuses ordinary writes, but not its own, nor raw commands to the
  storage chip. Root can undo it. Between the start of Linux and the lock, storage is not protected.
- In the call image Linux has no storage device, if the phone uses the device tree of this image.
  The modem and the boot program are other processors or run earlier: no check of Linux covers them.
- mmcli can dial when it is run as the user "caller". Nobody may do that by hand."""

PSEUDO = {"proc", "sysfs", "devtmpfs", "tmpfs", "configfs", "devpts"}
# Commands that could write a partition, hide what a script does, or open a way in.
BANNED = """dd tee cp mv install truncate shred cpio tar losetup mmc mkfs mke2fs fsck e2fsck tune2fs resize2fs
mkswap swapon fdisk sfdisk sgdisk parted partprobe blkdiscard fstrim flash_erase nandwrite fastboot switch_root
pivot_root eval base64 uudecode wget curl nc telnetd getty login udhcpd mknod debugfs busybox python3 perl""".split()
# Nothing with these names may be in the image at all.
ABSENT = [name for name in BANNED if name != "busybox"] + "strace fsck.ext4 mkfs.ext4 mkfs.vfat sulogin sshd adbd fastbootd gdbus dbus-send busctl".split()
# Every program an image may have. Our own scripts are in usr/local/bin.
PROGRAMS = {"backup": set("""busybox sh kmod depmod modprobe dropbear blockdev cat chmod cut date dmesg echo grep head
hostname id ip kill ln ls mkdir mount printf ps reboot rm sed seq sha256sum sleep touch tr true uname wc""".split())}
PROGRAMS["call"] = PROGRAMS["backup"] - {"blockdev"} | set("""awk su tail udevadm udevd dbus-daemon ModemManager mmcli
qmicli qrtr-lookup rmtfs tqftpserv 81voltd q6voiced amixer""".split())
WRITABLE = re.compile(r"/run/(?!.*\.\.)|/dev/null$|/dev/tty0$|\$gadget/|\$number_file$|&[12]$|"
                      r"/sys/bus/mmc/drivers_autoprobe$")
MODEM_NAMES = ("modemmanager", "mmcli", "qmicli", "rmtfs", "tqftpserv", "81voltd", "q6v5", "qrtr", "modem_fs", "ipa.ko")
CONTROLLER = "mmc@7c4000"
# What the backup image must do, in this order, before the phone can be reached.
LOCK = ["start_system", "lock_all_storage", "keep_storage_locked", "start_usb"]
LOCK_LINES = ["blockdev --setro /dev/mmcblk0", "echo 0 > /sys/bus/mmc/drivers_autoprobe",
              'lock_storage || lock_storage || stop "storage is not read-only"']
DIAL = re.compile(r"--(voice-create-call|messaging-create-sms|start|send|command|voice-transfer|deflect|3gpp-ussd\S*)\b")
# Methods that reach somebody else. D-Bus lets only the user "caller" use them.
CALLER_ONLY = {"CreateCall", "Start", "Create", "Send"}


def boot_image(data):
    """The kernel with its device tree, and the ramdisk."""
    if data[:8] != b"ANDROID!":
        raise ValueError("not a boot image")
    kernel_size, _, ramdisk_size, _, second_size, _, _, page, version = struct.unpack_from("<9I", data, 8)
    if (page, version, second_size) != (4096, 0, 0):
        raise ValueError("unexpected header")
    start = page + (kernel_size + page - 1) // page * page
    if start + ramdisk_size > len(data):
        raise ValueError("the image is not complete")
    return data[page : page + kernel_size], data[start : start + ramdisk_size]


def archive(data):
    """The files of a newc archive: name to (mode, content)."""
    files, at = {}, 0
    while True:
        if data[at : at + 6] != b"070701":
            raise ValueError("bad archive")
        field = [int(data[at + 6 + 8 * i : at + 14 + 8 * i], 16) for i in range(13)]
        mode, size, name_size = field[1], field[6], field[11]
        name = data[at + 110 : at + 109 + name_size].decode()
        body = (at + 110 + name_size + 3) & ~3
        if name == "TRAILER!!!":
            return files
        files[name.removeprefix("./")] = (mode, data[body : body + size])
        at = (body + size + 3) & ~3


def device_tree(kernel):
    """Path to properties, from the tree at the end of the kernel."""
    at = kernel.rfind(b"\xd0\x0d\xfe\xed")
    while at >= 0 and at + struct.unpack_from(">I", kernel, at + 4)[0] != len(kernel):
        at = kernel.rfind(b"\xd0\x0d\xfe\xed", 0, at)
    if at < 0:
        raise ValueError("no device tree after the kernel")
    tree = kernel[at:]
    structure, strings = struct.unpack_from(">2I", tree, 8)
    nodes, path, at = {}, [], structure
    while True:
        token = struct.unpack_from(">I", tree, at)[0]
        at += 4
        if token == 1:
            end = tree.index(b"\0", at)
            path.append(tree[at:end].decode())
            nodes["/".join(path) or "/"] = {}
            at = (end + 4) & ~3
        elif token == 2:
            path.pop()
        elif token == 3:
            size, name = struct.unpack_from(">2I", tree, at)
            name = tree[strings + name : tree.index(b"\0", strings + name)].decode()
            nodes["/".join(path) or "/"][name] = tree[at + 8 : at + 8 + size]
            at = (at + 8 + size + 3) & ~3
        elif token == 9:
            return nodes
        elif token != 4:
            raise ValueError("bad device tree")


def commands(text):
    """Every simple command of a script, as (line number, words). Errs on the strict side."""
    lines = re.sub(r"\\\n", "  ", text).split("\n")
    for number, line in enumerate(lines, 1):
        if line.lstrip().startswith("#"):
            continue
        line = re.sub(r"\s#\s.*$", "", line)
        for part in re.split(r"&&|\|\||[;|(){}`]|(?<![<>0-9])&(?!\d)|\$\(", line):
            words = part.replace('"', " ").replace("'", " ").split()
            while words and (words[0] in ("if", "then", "else", "elif", "while", "until", "do", "!", "exec", "setsid")
                             or re.fullmatch(r"\w+=\S*", words[0])):
                words.pop(0)
            if words:
                yield number, words


def check_script(name, text):
    problems = []

    def bad(number, what):
        problems.append(f"{name}:{number}: {what}")

    for number, words in commands(text):
        program = words[0].rsplit("/", 1)[-1]
        mentioned = {word.rsplit("/", 1)[-1] for word in words}
        if program == "mount":
            if len(words) < 3 or words[1] != "-t" or words[2] not in PSEUDO:
                bad(number, "mounts something that is not a pseudo file system")
        elif "mount" in mentioned and program not in ("say", "echo"):
            bad(number, "mount in an unexpected place")
        if program in BANNED or (mentioned & set(BANNED) and program in ("su", "sh", "xargs", "env", "nohup")):
            bad(number, f"runs {' '.join(words[:2])}")
        if program == "blockdev" and words[1] != "--setro":
            bad(number, "uses blockdev for something else than read-only")
        if program == "rmtfs" and ("-r" not in words or "-P" in words or "-o" not in words):
            bad(number, "rmtfs without -r, without -o, or with -P")
        elif program != "rmtfs" and any(word.endswith("bin/rmtfs") for word in words):
            bad(number, "rmtfs in an unexpected place")
    for number, line in enumerate(text.split("\n"), 1):
        if line.lstrip().startswith("#"):
            continue
        for target in re.findall(r"(?:\d|&)?>[>|]?\s*([^\s;)]+)", line):
            if not WRITABLE.match(target.strip("\"'")):
                bad(number, f"writes to {target}")
        if "<>" in line:
            bad(number, "opens a file for writing")
    return problems


def check_lock(scripts):
    """The backup image locks all storage, and keeps it locked, before anyone can log in."""
    problems = []
    order = [words[0] for _, words in commands(scripts.get("init", "")) if words[0] in LOCK]
    if order != LOCK:
        problems.append("init: storage is not locked before the phone can be reached")
    lines = [line.strip() for line in scripts.get("etc/test/storage.sh", "").splitlines()]
    at = [lines.index(line) if line in lines else -1 for line in LOCK_LINES]
    if -1 in at or at != sorted(at):
        problems.append("storage.sh: does not lock the disk, stop new devices and check, in this order")
    return problems


def check_dialling(scripts, files):
    """Only two scripts dial or send, after the check of the number, and root cannot."""
    problems = []
    for name, text in scripts.items():
        code = re.sub(r"(?m)^\s*#.*$", "", text)
        dials = DIAL.search(code)
        if dials and name not in ("usr/local/bin/call", "usr/local/bin/text"):
            problems.append(f"{name}: dials or sends")
        elif dials and not 0 <= code.find("\nallowed_number\n") < dials.start():
            problems.append(f"{name}: dials or sends without checking the number")
        if re.search(r"\bsu\b", code) and name != "etc/test/modem.sh":
            problems.append(f"{name}: becomes another user")
    rules = {name: content.decode() for name, (_, content) in files.items()
             if re.search(r"dbus-1/system(\.d/.*|-local)?\.conf$", name) and b"ModemManager1" in content}
    if list(rules) != ["etc/dbus-1/system.d/modem-test.conf"]:
        problems.append("D-Bus: the rules for ModemManager are not ours alone")
    for text in rules.values():
        for section, body in re.findall(r"<policy (.*?)>(.*?)</policy>", text, re.S):
            for allow in re.findall(r"<allow\s+([^>]*)>", body):
                rule = dict(re.findall(r'(\w+)="([^"]*)"', allow))
                plain = "own" in rule or rule.get("send_interface", "").startswith("org.freedesktop.DBus.")
                if not plain and section != 'user="caller"' and rule.get("send_member", "Send") in CALLER_ONLY:
                    problems.append(f"D-Bus: {section} can dial or send")
    return problems


def check(variant, data):
    """What is wrong, and whether the image holds the identity of a phone."""
    kernel, ramdisk = boot_image(data)
    nodes = device_tree(kernel)
    files = archive(gzip.decompress(ramdisk))
    problems = []
    names = {path.rsplit("/", 1)[-1] for path, (mode, _) in files.items() if mode & 0o170000 != 0o040000}

    controllers = {path: node for path, node in nodes.items() if path.rsplit("/", 1)[-1] == CONTROLLER}
    others = [p for p, n in nodes.items() if re.match(r"(mmc|ufshc|ufs|sdhci)@", p.rsplit("/", 1)[-1])
              and p not in controllers and n.get("status") != b"disabled\0"]
    if len(controllers) != 1 or others:
        problems.append("device tree: the storage controllers are not the expected ones")
    if variant == "call" and any(node.get("status") != b"disabled\0" for node in controllers.values()):
        problems.append("device tree: the storage controller is not disabled")
    if nodes["/"].get("compatible", b"").split(b"\0")[0] != b"google,sargo":
        problems.append("device tree: not the Pixel 3a")

    for name in ABSENT:
        if name in names:
            problems.append(f"{name} is in the image")
    for name in files:
        folder, _, program = name.rpartition("/")
        if folder in ("usr/bin", "usr/sbin", "usr/libexec") and program not in PROGRAMS[variant]:
            problems.append(f"{name}: a program that is not on the list")
    for name, (mode, content) in files.items():
        if mode & 0o170000 in (0o060000, 0o020000):
            problems.append(f"{name}: a device file")
        if mode & 0o170000 == 0o100000 and mode & 0o6000 and name.rsplit("/", 1)[-1] not in (
                "dbus-daemon-launch-helper", "polkit-agent-helper-1", "unix_chkpwd"):
            problems.append(f"{name}: runs with the rights of its owner")
        ours = name == "init" or name.startswith(("etc/test/", "usr/local/"))
        if mode & 0o170000 == 0o100000 and (ours or content.startswith(b"#!")):
            problems += check_script(name, content.decode(errors="replace"))
    if "init" not in files:
        problems.append("no init")

    shadow = files.get("etc/shadow", (0, b""))[1].decode()
    passwd = files.get("etc/passwd", (0, b""))[1].decode()
    if not shadow or any(line.split(":")[1] != "*" for line in shadow.splitlines()):
        problems.append("an account that can be used with a password, or without one")
    if any(line.split(":")[1] != "x" for line in passwd.splitlines()):
        problems.append("an account without a locked password")
    keys = files.get("root/.ssh/authorized_keys", (0, b""))[1].split(b"\n")
    if len([key for key in keys if key]) != 1:
        problems.append("not exactly one key")
    servers = [words for name in ("init", "etc/test/common.sh") if name in files
               for _, words in commands(files[name][1].decode()) if words[0] == "dropbear"]
    if len(servers) != 1 or "-s" not in servers[0] or ("-l", "usb0") not in zip(servers[0], servers[0][1:]):
        problems.append("dropbear does not run once, with keys only and on the cable only")

    scripts = {name: content.decode(errors="replace") for name, (mode, content) in files.items()
               if mode & 0o170000 == 0o100000 and (name == "init" or name.startswith(("etc/test/", "usr/local/")))}
    private = any("modem_f" in name for name in files)
    if variant == "backup":
        problems += check_lock(scripts)
        for name in files:
            if any(word in name.lower() for word in MODEM_NAMES) or name.startswith("usr/lib/firmware/"):
                problems.append(f"{name}: a part of the modem in the backup image")
    else:
        if not any(words[0] == "rmtfs" for text in scripts.values() for _, words in commands(text)):
            problems.append("no script starts rmtfs, so the check of -r means nothing")
        problems += check_dialling(scripts, files)
        for name in files:
            if re.search(r"/drivers/(block|md|mtd|nvme|scsi|usb/storage)/", name):
                problems.append(f"{name}: a storage driver")
    return problems, private, files


def main():
    variant, path = sys.argv[1:]
    if variant not in ("backup", "call"):
        sys.exit(__doc__)
    with open(path, "rb") as file:
        data = file.read()
    problems, private, files = check(variant, data)
    print(f"{path}: {len(data)} bytes, {len(files)} files")
    for problem in problems:
        print("PROBLEM:", problem)
    print("PRIVATE: this image holds the identity of a phone." if private else "No radio settings in this image.")
    print(LIMITS)
    if problems:
        sys.exit(1)
    print("All checks passed.")


if __name__ == "__main__":
    main()
