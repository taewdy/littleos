"""Runs the programs of finished images in a container, with made-up partitions and a made-up modem.

Needs Docker, out/backup.img and out/call-incomplete.img. No kernel of ours runs, and no phone is involved.
Run: python3 -m unittest test_container
"""

import gzip
import os
import pathlib
import shutil
import subprocess
import tempfile
import time
import unittest

import check_image

HERE = pathlib.Path(__file__).parent
CONTAINER = next(line.split("=", 1)[1].split()[0] for line in (HERE / "versions.env").read_text().splitlines()
                 if line.startswith("CONTAINER="))


class Image(unittest.TestCase):
    image = ""

    @classmethod
    def setUpClass(cls):
        path = HERE / "out" / cls.image
        if not path.exists():
            raise unittest.SkipTest(f"{path} is not built")
        cls.work = pathlib.Path(tempfile.mkdtemp(dir=HERE / "out"))
        (cls.work / "image.cpio").write_bytes(gzip.decompress(check_image.boot_image(path.read_bytes())[1]))
        cls.name = f"littleos-4g-test-{os.getpid()}"
        cls.docker("run", "-d", "--rm", "--name", cls.name, "-v", f"{cls.work}:/work:ro",
                   "-p", "127.0.0.1:0:22", CONTAINER, "sleep", "600")
        cls.inside("mkdir /i && cd /i && cpio -id < /work/image.cpio && mkdir -p run/test run/log && "
                   "for d in null zero urandom random; do cp -a /dev/$d dev/; done")

    @classmethod
    def tearDownClass(cls):
        subprocess.run(["docker", "kill", cls.name], capture_output=True)
        shutil.rmtree(cls.work)

    @staticmethod
    def docker(*arguments):
        return subprocess.run(["docker", *arguments], check=True, capture_output=True, text=True).stdout

    @classmethod
    def inside(cls, command):
        """In the container, outside the image."""
        return cls.docker("exec", cls.name, "sh", "-c", command)

    @classmethod
    def run_image(cls, command):
        """In the image."""
        return subprocess.run(["docker", "exec", cls.name, "chroot", "/i", "/bin/sh", "-c", command],
                              capture_output=True, text=True)


class Backup(Image):
    image = "backup.img"

    @classmethod
    def setUpClass(cls):
        super().setUpClass()
        for number, name in enumerate(["modemst1", "modemst2", "fsg", "fsc", "persist", "boot_a"]):
            folder = f"/i/sys/class/block/mmcblk0p{number}"
            size = 64 if name == "fsc" else 2048
            source = "/dev/zero" if name == "fsc" else "/dev/urandom"
            cls.inside(f"mkdir -p {folder} && printf 'DEVTYPE=partition\\nPARTNAME={name}\\n' > {folder}/uevent && "
                       f"echo 1 > {folder}/ro && echo {size} > {folder}/size && "
                       f"dd if={source} of=/i/dev/mmcblk0p{number} bs=512 count={size} 2>/dev/null")
        # As in the image, but for the name of the port.
        line = next(line.strip() for line in (HERE / "overlay/common/etc/test/common.sh").read_text().splitlines()
                    if line.strip().startswith("dropbear "))
        cls.inside(f"chroot /i /usr/sbin/{line.replace('usb0', 'eth0')}")
        cls.port = cls.docker("port", cls.name, "22").split(":")[-1].strip()
        time.sleep(1)

    def phone(self, *command, **settings):
        environment = {**os.environ, "PHONE_ADDRESS": "127.0.0.1", "PHONE_PORT": self.port, **settings}
        return subprocess.run([HERE / "phone.sh", *command], capture_output=True, text=True, env=environment)

    def backup(self, folder, **settings):
        environment = {**os.environ, "PHONE_ADDRESS": "127.0.0.1", "PHONE_PORT": self.port, **settings}
        return subprocess.run([HERE / "backup.sh", folder], capture_output=True, text=True, env=environment)

    def test_login_with_the_key_only(self):
        self.assertEqual(self.phone("echo here").stdout, "here\n")
        wrong = subprocess.run(
            ["ssh", "-v", "-F", "/dev/null", "-p", self.port, "-o", "BatchMode=yes", "-o", "IdentitiesOnly=yes",
             "-i", "/dev/null", "-o", "StrictHostKeyChecking=no", "-o", "UserKnownHostsFile=/dev/null",
             "root@127.0.0.1", "true"], capture_output=True, text=True)
        self.assertNotEqual(wrong.returncode, 0)
        self.assertIn("continue: publickey\n", wrong.stderr.replace("\r", ""))

    def test_copies_are_complete(self):
        with tempfile.TemporaryDirectory() as folder:
            result = self.backup(f"{folder}/radio")
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn("fsc: 32768 bytes, same twice, EMPTY", result.stdout)
            self.assertNotIn("modemst1: 1048576 bytes, same twice, EMPTY", result.stdout)
            self.assertEqual(sorted(os.listdir(f"{folder}/radio")),
                             ["SHA256SUMS", "fsc.img", "fsg.img", "modemst1.img", "modemst2.img", "persist.img"])
            there = self.inside("sha256sum < /i/dev/mmcblk0p0").split()[0]
            self.assertIn(f"{there}  ./modemst1.img", pathlib.Path(f"{folder}/radio/SHA256SUMS").read_text())
            self.assertNotEqual(self.backup(f"{folder}/radio").returncode, 0, "an old copy is never replaced")

    def test_no_copy_into_a_repository(self):
        result = self.backup(str(self.work / "radio"))
        self.assertIn("inside a git repository", result.stderr)
        self.assertNotEqual(result.returncode, 0)

    def test_two_reads_that_differ(self):
        with tempfile.TemporaryDirectory() as folder:
            fake = pathlib.Path(folder, "phone")
            fake.write_text(f'#!/bin/sh\n[ "$2" = read ] && {{ date +%s; head -c 20 /dev/urandom; exit; }}\necho 31\n')
            fake.chmod(0o755)
            result = self.backup(f"{folder}/radio", PHONE=str(fake))
            self.assertIn("FAILED: modemst1 differs", result.stderr)

    def test_other_partitions_are_refused(self):
        for name in ["boot_a", "mmcblk0", "../x", ""]:
            self.assertNotEqual(self.run_image(f"partition read '{name}'").returncode, 0)

    def test_a_writable_partition_is_refused(self):
        self.inside("echo 0 > /i/sys/class/block/mmcblk0p4/ro")
        result = self.run_image("partition read persist")
        self.inside("echo 1 > /i/sys/class/block/mmcblk0p4/ro")
        self.assertIn("not read-only", result.stderr)
        self.assertEqual(result.stdout, "")


if __name__ == "__main__":
    unittest.main()
