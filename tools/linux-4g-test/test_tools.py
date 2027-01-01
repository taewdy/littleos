"""Tests of the image check and the log mask. All identities are made up. Run: python3 -m unittest test_tools"""

import gzip
import pathlib
import struct
import unittest

import check_image
import collect_log

HERE = pathlib.Path(__file__).parent
RULES = "etc/dbus-1/system.d/modem-test.conf"


def newc(files):
    data = b""
    for name, content in [*files.items(), ("TRAILER!!!", b"")]:
        mode = 0o100755
        if isinstance(content, tuple):
            mode, content = content
        name = name.encode() + b"\0"
        data += b"070701" + b"".join(b"%08X" % n for n in (0, mode, 0, 0, 1, 0, len(content), 0, 0, 0, 0, len(name), 0))
        data += name
        data += bytes(-len(data) % 4) + content
        data += bytes(-len(data) % 4)
    return data


def tree(status, extra=()):
    names = b"status\0compatible\0"
    body = b""

    def begin(name):
        return struct.pack(">I", 1) + name + bytes(4 - len(name) % 4)

    def put(offset, value):
        return struct.pack(">3I", 3, len(value), offset) + value + bytes(-len(value) % 4)

    body += begin(b"") + put(7, b"google,sargo\0google,sdm670\0") + begin(b"soc@0")
    for name, state in [(b"mmc@7c4000", status), *extra]:
        body += begin(name) + put(0, state) + struct.pack(">I", 2)
    body += struct.pack(">3I", 2, 2, 9)
    size = 40 + len(body) + len(names)
    return struct.pack(">10I", 0xD00DFEED, size, 40, 40 + len(body), 0, 17, 16, 0, len(names), len(body)) + body + names


def image(files, status, extra=()):
    kernel, ramdisk = b"kernel" + tree(status, extra), gzip.compress(newc(files))
    header = b"ANDROID!" + struct.pack("<9I", len(kernel), 0, len(ramdisk), 0, 0, 0, 0, 4096, 0)
    return b"".join(part + bytes(-len(part) % 4096) for part in (header, kernel, ramdisk))


def overlay(variant):
    """The files that go into an image from this folder, and the accounts."""
    files = {}
    for folder in ("common", variant):
        root = HERE / "overlay" / folder
        for path in root.rglob("*"):
            if path.is_file() and path.name != ".DS_Store":
                files[str(path.relative_to(root))] = path.read_bytes()
    files["etc/passwd"] = b"root:x:0:0:root:/root:/bin/sh\n"
    files["etc/shadow"] = b"root:*:0:::::\n"
    files["root/.ssh/authorized_keys"] = b"ssh-ed25519 AAAA made-up\n"
    return files


class Check(unittest.TestCase):
    def problems(self, variant, change=None, status=None, extra=()):
        files = overlay(variant)
        if change:
            change(files)
        status = status or (b"disabled\0" if variant == "call" else b"okay\0")
        return check_image.check(variant, image(files, status, extra))[0]

    def refused(self, variant, change, words):
        found = self.problems(variant, change)
        self.assertTrue(any(words in problem for problem in found), f"{words!r} not in {found}")

    def test_our_images_pass(self):
        self.assertEqual(self.problems("backup"), [])
        self.assertEqual(self.problems("call"), [])

    def test_bad_lines(self):
        for line, words in {
            "mount /dev/mmcblk0p1 /mnt": "mounts something",
            "mount -t ext4 /dev/x /mnt": "mounts something",
            "if true; then mount -o rw /dev/x /mnt; fi": "mounts something",
            "x=$(mount -t vfat /dev/x /mnt)": "mounts something",
            "true && /bin/mount -t f2fs /dev/x /mnt": "mounts something",
            "nohup mount -t ext4 /dev/x /mnt": "unexpected place",
            "mount \\\n -t ext4 /dev/x /mnt": "mounts something",
            "dd if=/run/a of=/dev/mmcblk0": "runs dd",
            "cat a | tee /dev/mmcblk0": "runs tee",
            "busybox dd of=/dev/mmcblk0": "runs busybox",
            "su root dd": "runs su root",
            "eval $x": "runs eval",
            "cat a > /dev/mmcblk0": "writes to /dev/mmcblk0",
            "cat a >> \"/dev/$device\"": "writes to",
            "cat a >/dev/mmcblk0p1": "writes to",
            "cat a 1>$x": "writes to",
            "cat a >| /dev/mmcblk0": "writes to",
            "exec 3<> /dev/mmcblk0": "for writing",
            "echo 1 > /run/../dev/mmcblk0": "writes to",
            "blockdev --setrw /dev/mmcblk0": "blockdev",
            "rmtfs -o /var/lib/rmtfs -s": "rmtfs without -r",
            "rmtfs -r -P -o /x": "rmtfs without -r",
            "/usr/bin/rmtfs -s &": "rmtfs without -r",
            "nohup /usr/bin/rmtfs -s": "rmtfs in an unexpected",
            "telnetd -l /bin/sh": "runs telnetd",
            "getty tty1": "runs getty",
        }.items():
            for variant in ("backup", "call"):
                with self.subTest(line=line, variant=variant):
                    self.refused(variant, lambda files: files.update(init=files["init"] + b"\n" + line.encode() + b"\n"),
                                 words)

    def test_harmless_lines(self):
        for line in ["# mount /dev/x /mnt", "echo a 2>&1", "echo a 2> /dev/null", 'say "no mount here"']:
            with self.subTest(line=line):
                self.assertEqual(self.problems("call", lambda f: f.update(init=f["init"] + b"\n" + line.encode())), [])

    def test_storage_is_locked_first(self):
        def change(name, old, new):
            def apply(files):
                self.assertIn(old, files[name])
                files[name] = files[name].replace(old, new)
            return apply

        for old, new in [(b"lock_all_storage\n", b""), (b"keep_storage_locked &\n", b""),
                         (b"start_system\n", b"start_system\nstart_usb\n")]:
            self.refused("backup", change("init", old, new), "before the phone can be reached")
        for old, new in [(b"blockdev --setro /dev/mmcblk0\n", b"true\n"),
                         (b"echo 0 > /sys/bus/mmc/drivers_autoprobe", b"true"),
                         (b"echo 0 > /sys/bus/mmc/drivers_autoprobe", b"echo 1 > /sys/bus/mmc/drivers_autoprobe"),
                         (b'|| stop "storage is not read-only"', b"|| true")]:
            self.refused("backup", change("etc/test/storage.sh", old, new), "storage.sh")

    def test_storage_controllers(self):
        self.assertIn("device tree: the storage controller is not disabled", self.problems("call", status=b"okay\0"))
        for variant in ("backup", "call"):
            found = self.problems(variant, extra=[(b"ufshc@1d84000", b"okay\0")])
            self.assertIn("device tree: the storage controllers are not the expected ones", found)

    def test_dialling(self):
        self.refused("call", lambda f: f.update(init=f["init"] + b"\nmmcli -o 1 --start\n"), "init: dials")
        self.refused("call", lambda f: f.update({"usr/local/bin/x": b"#!/bin/sh\nsu caller -c x\n"}), "another user")
        for name in ("call", "text"):
            path = f"usr/local/bin/{name}"
            self.refused("call", lambda f: f.update({path: f[path].replace(b"\nallowed_number\n", b"\n")}), "without checking")
        send = (b'<allow send_destination="org.freedesktop.ModemManager1" '
                b'send_interface="org.freedesktop.ModemManager1.Call" send_member="Start"/>')
        broad = b'<allow send_destination="org.freedesktop.ModemManager1"/>'
        for rule in (send, broad):
            self.refused("call", lambda f: f.update({RULES: f[RULES].replace(b'<policy user="root">', b'<policy user="root">' + rule)}),
                         'user="root" can dial')
        self.refused("call", lambda f: f.update({"usr/share/dbus-1/system.d/org.freedesktop.ModemManager1.conf": broad}),
                     "not ours alone")

    def test_access(self):
        self.refused("call", lambda f: f.update({"etc/shadow": b"root::0:::::\n"}), "password")
        self.refused("call", lambda f: f.update({"etc/passwd": b"root::0:0::/:/bin/sh\n"}), "password")
        self.refused("call", lambda f: f.update({"root/.ssh/authorized_keys": b"a\nb\n"}), "one key")
        common = "etc/test/common.sh"
        for old, new in [(b" -s ", b" "), (b" -l usb0", b"")]:
            self.refused("backup", lambda f: f.update({common: f[common].replace(old, new)}), "dropbear")

    def test_files(self):
        self.refused("backup", lambda f: f.update({"usr/bin/qmicli": b""}), "part of the modem")
        self.refused("call", lambda f: f.update({"usr/bin/dd": b""}), "dd is in the image")
        self.refused("call", lambda f: f.update({"usr/bin/populate-readwrite.sh": b""}), "not on the list")
        self.refused("call", lambda f: f.update({"dev/sda": (0o060600, b"")}), "a device file")
        self.refused("call", lambda f: f.update({"usr/lib/modules/7/kernel/drivers/scsi/sd_mod.ko.zst": b""}), "storage driver")

    def test_private_images_are_named(self):
        files = overlay("call")
        self.assertFalse(check_image.check("call", image(files, b"disabled\0"))[1])
        files["var/lib/rmtfs/modem_fs1"] = b"x"
        self.assertTrue(check_image.check("call", image(files, b"disabled\0"))[1])

    def test_damaged_images(self):
        good = image(overlay("call"), b"disabled\0")
        for bad in (b"", b"x" * 5000, good[:8000], good.replace(b"\xd0\x0d\xfe\xed", b"\0\0\0\0")):
            with self.assertRaises(Exception):
                check_image.check("call", bad)


IMEI, IMSI, ICCID, NUMBER = "350000001234569", "505990000012345", "8961990000000012345", "+61491570156"


class Mask(unittest.TestCase):
    def check(self, line, *secrets, known=()):
        result = collect_log.mask(line, known)
        for secret in secrets:
            self.assertNotIn(secret.lower(), result.lower(), result)
        return result

    def test_unknown_identities(self):
        for value in (IMEI, IMSI, ICCID, NUMBER, "0491 570 156", "0491-570-156"):
            for text in ("{}", "imei: {}", "id='{}'", "x{}y", "got {}.", "a={},b"):
                line = text.format(value)
                with self.subTest(line=line):
                    self.check(line, value, value.lstrip("+"), value.lstrip("+")[-6:])

    def test_known_identities_in_bytes(self):
        # The IMEI and IMSI with digits swapped and a parity digit, as in 3GPP TS 24.008.
        self.check("a 53:00:00:00:21:43:65:F9", "21:43:65", known=[IMEI])
        self.check("sent 8305050990000000", "83050509900000", known=[IMSI])
        for joint in ("", ":", " "):
            swapped = joint.join(["98", "16", "99", "00", "00", "00", "00", "21", "43", "F5"])
            self.check(f"iccid {swapped}", swapped, known=[ICCID])
        self.check("to 0491570156 and 491570156", "491570156", known=[NUMBER])

    def test_place(self):
        for line, secret in [("cell id: 12345", "12345"), ("Cell ID=0x1a2b3", "1a2b3"), ("tac '4021'", "4021"), ("LAC: FFFE1", "FFFE1"),
                             ("global cell id 8123", "8123"), ("tracking area code: 312", "312"), ("pci=77", "77"),
                             ("latitude: -33.1", "33.1")]:
            with self.subTest(line=line):
                self.check(line, secret)

    def test_addresses_and_serial(self):
        for line, secret in [("androidboot.serialno=94AAY0ABCD x", "94AAY0ABCD"), ("SerialNumber: 94AAY0", "94AAY0"),
                             ("mac 02:1d:05:aa:bb:cc", "aa:bb"), ("ip 10.12.13.14", "10.12"), ("ip 2001:db8:1:2::5", "db8"),
                             ("ip fe80::1234:5", "1234"), ("sip:user@ims.example.org", "ims.example"),
                             ("text: 'see you at six'", "six"), ('number = "111"', "111")]:
            with self.subTest(line=line):
                self.check(line, secret)

    def test_useful_parts_stay(self):
        for line in ["[  123.456789] remoteproc remoteproc0: remote processor mpss is now up",
                     "<info> [1798840800.123456] [modem0] state changed (enabling -> registered)",
                     "modem.generic.access-technologies.value[1] : lte", "Status: 'registered'",
                     "qmi_client: error 23", "== ModemManager.log"]:
            with self.subTest(line=line):
                self.assertEqual(collect_log.mask(line, [IMEI]), line + "\n")


if __name__ == "__main__":
    unittest.main()
