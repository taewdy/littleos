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
                   "-v", f"{HERE}/out/packages:/packages:ro",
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

    def write(self, name, text):
        """A file in the image, for everyone to read and run."""
        subprocess.run(["docker", "exec", "-i", self.name, "sh", "-c", f"cat > /i/{name} && chmod 755 /i/{name}"],
                       input=text, text=True, check=True)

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

    def test_storage_that_appears_late(self):
        """The real functions, with a made-up blockdev: the container has no right to lock a real device."""
        self.write("usr/local/bin/blockdev", '#!/bin/sh\necho "$*" >> /run/locked\n'
                                             'echo 1 > "/sys/class/block/${2#/dev/}/ro"\n')
        self.inside("mkdir -p /i/sys/class/block/mmcblk0 /i/sys/bus/mmc && echo 0 > /i/sys/class/block/mmcblk0/ro")
        script = (". /etc/test/common.sh; . /etc/test/storage.sh; lock_all_storage; keep_storage_locked & "
                  "sleep 4; mkdir /sys/class/block/mmcblk1; echo 0 > /sys/class/block/mmcblk1/ro; sleep 3; "
                  "cat /sys/class/block/mmcblk1/ro /sys/bus/mmc/drivers_autoprobe; cat /run/locked; kill %1")
        result = self.run_image(script)
        self.inside("rm -r /i/usr/local/bin/blockdev /i/run/locked /i/sys/class/block/mmcblk0 /i/sys/class/block/mmcblk1")
        self.assertIn("UNEXPECTED: storage appeared late", result.stdout)
        self.assertEqual(result.stdout.splitlines()[-4:],
                         ["1", "0", "--setro /dev/mmcblk0", "--setro /dev/mmcblk1"], result.stdout + result.stderr)


MODEM = """modem.generic.sim : /org/freedesktop/ModemManager1/SIM/0
modem.generic.access-technologies.length : 1
modem.generic.access-technologies.value[1] : lte
modem.3gpp.registration-state : home
modem.3gpp.imei : 350000001234569
"""
MMCLI = r"""#!/bin/sh
# A made-up modem. Writes down what it is asked, and by whom.
echo "$(id -un) $*" >> /tmp/asked
case "$*" in
"-m any -K") cat /tmp/modem ;;
"-i "*) echo "sim.properties.emergency-numbers : --"; echo "sim.properties.imsi : 505990000012345" ;;
*create-call*) echo "Successfully created new call: /org/freedesktop/ModemManager1/Call/7" ;;
*create-sms*) echo "Successfully created new SMS: /org/freedesktop/ModemManager1/SMS/3" ;;
*list-calls) echo "    /org/freedesktop/ModemManager1/Call/8 incoming (ringing-in)" ;;
"-o "*" -K")
	n=$(grep -c -- "-o .* -K" /tmp/asked)
	state=active
	[ "$n" -gt 1 ] || state=$(cat /tmp/first)
	[ "$n" -lt 4 ] || state=terminated
	echo "call.properties.state : $state"
	echo "call.properties.state-reason : terminated"
	;;
esac
"""
QMICLI = r"""#!/bin/sh
case "$*" in
*file-attributes*) [ -e /tmp/broken ] || printf "\tRecord size: 5\n\tRecord count: 2\n" ;;
*record-number=1,*) printf "Read result:\n\t11:F2:FF:41:00\n" ;;
*record-number=2,*) cat /tmp/second ;;
esac
"""


class Call(Image):
    image = "call-incomplete.img"

    @classmethod
    def setUpClass(cls):
        super().setUpClass()
        cls.inside("mkdir -p /i/tmp /i/proc && chmod 1777 /i/tmp && cp /proc/uptime /i/proc/uptime")

    def made_up_modem(self, number, record="\tFF:FF:FF:FF:FF", first="ringing-out"):
        self.addCleanup(self.inside, "rm -f /i/usr/local/bin/mmcli /i/usr/local/bin/qmicli /i/tmp/* /i/run/test/*")
        self.write("usr/local/bin/mmcli", MMCLI)
        self.write("usr/local/bin/qmicli", QMICLI)
        self.write("tmp/modem", MODEM)
        self.write("tmp/second", f"Read result:\n{record}\n")
        self.write("tmp/first", first)
        self.write("tmp/asked", "")
        self.inside("chmod 666 /i/tmp/asked")
        if number is not None:
            self.write("run/test/number", number)

    def script(self, command):
        return self.run_image(f"export PATH=/usr/local/bin:/usr/sbin:/usr/bin; {command}")

    def asked(self):
        return self.inside("cat /i/tmp/asked").splitlines()

    def test_only_the_caller_may_dial(self):
        """The real D-Bus, polkit and ModemManager, without a modem."""
        self.inside("mkdir -p /i/run/dbus; tar xzf /packages/dbus-1*.apk -C /tmp usr/bin/dbus-send 2> /dev/null; "
                    "cp /tmp/usr/bin/dbus-send /i/tmp/ && chmod 755 /i/tmp/dbus-send")
        self.script("dbus-daemon --system --nopidfile; sleep 1; /usr/lib/polkit-1/polkitd --no-debug > /run/log/p 2>&1 & "
                    "sleep 2; ModemManager --log-file=/run/log/mm > /run/log/e 2>&1 & sleep 5")
        seen = self.script("mmcli -L")
        self.assertIn("No modems were found", seen.stdout + seen.stderr)
        target = "org.freedesktop.ModemManager1"
        allowed = set()
        for user in ("root", "caller", "polkitd"):
            for path, method in [("Modem/0", "Modem.Voice.CreateCall"), ("Call/0", "Call.Start"),
                                 ("Modem/0", "Modem.Messaging.Create"), ("SMS/0", "Sms.Send"), ("Call/0", "Call.Hangup"),
                                 ("Modem/0", "Modem.Command"), ("Modem/0", "Modem.Modem3gpp.Ussd.Initiate"),
                                 ("Modem/0", "Modem.Voice.Transfer"), ("Call/0", "Call.Deflect")]:
                answer = self.script(f"su -s /bin/sh {user} -c '/tmp/dbus-send --system --print-reply --dest={target} "
                                     f"/org/freedesktop/ModemManager1/{path} {target}.{method}'").stderr
                self.assertRegex(answer, "AccessDenied|UnknownMethod|UnknownObject")
                if "AccessDenied" not in answer:
                    allowed.add((user, method))
        self.assertEqual(allowed, {("caller", "Modem.Voice.CreateCall"), ("caller", "Call.Start"),
                                   ("caller", "Modem.Messaging.Create"), ("caller", "Sms.Send"), ("root", "Call.Hangup")})

    def test_a_call(self):
        self.made_up_modem("+61491570156\n")
        result = self.script("call")
        self.assertEqual(result.returncode, 0, result.stderr)
        for words in ("dialling", "ringing-out lte", "active lte", "Ended: terminated"):
            self.assertIn(words, result.stdout)
        asked = self.asked()
        self.assertIn("caller -m any --voice-create-call=number=+61491570156", asked)
        self.assertIn("caller -o /org/freedesktop/ModemManager1/Call/7 --start", asked)
        self.assertEqual(asked[-1], "root -m any --voice-hangup-all")

    def test_nothing_else_is_dialled(self):
        cases = ["000", "112", "911", "106", "+000", "+112", "+61000", "+61112", "000000000", "+000000000", "0491570156",
                 "", "+", "+61491570156;112", "+61 491570156", "+6149157015x", "+61491570156,number=112", "*#06#",
                 "+1234567890123456", "112\n+61491570156", "$(mmcli -o x --start)"]
        for number in [*cases, None]:
            for command in ("call", "text", "call during-text"):
                with self.subTest(number=number, command=command):
                    self.made_up_modem(None if number is None else number + "\n")
                    result = self.script(command)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertNotRegex("\n".join(self.asked()), "create|start|send")

    def test_emergency_numbers_of_the_sim(self):
        self.made_up_modem("+611157015\n", record="\t51:07:51:FF:FF")
        listed = self.script(". /etc/test/modem.sh; emergency_numbers").stdout.split()
        self.assertEqual(listed, "000 112 911 106 08 110 118 119 999 112 157015".split())
        # No usual number of this length ends in one. If a SIM has such an entry, it is refused all the same.
        self.write("run/test/number", "+614157015\n")
        self.assertIn("REFUSED: an emergency number", self.script("call").stderr)
        self.assertNotRegex("\n".join(self.asked()), "create|start")

    def test_unreadable_sim_means_no_call(self):
        self.made_up_modem("+61491570156\n")
        self.write("tmp/second", "")
        self.assertIn("nothing is dialled", self.script("call").stderr)
        self.write("tmp/broken", "")
        self.assertIn("nothing is dialled", self.script("call").stderr)
        self.assertIn("nothing is dialled", self.script("text").stderr)
        self.assertNotRegex("\n".join(self.asked()), "create|start|send")

    def test_an_incoming_call(self):
        self.made_up_modem(None, first="ringing-in")
        result = self.script("answer")
        self.assertIn("active lte", result.stdout, result.stderr)
        self.assertIn("root -o /org/freedesktop/ModemManager1/Call/8 --accept", self.asked())

    def test_texts(self):
        self.made_up_modem("+61491570156\n")
        result = self.script("text long")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("text sent", result.stdout)
        create = next(line for line in self.asked() if "create-sms" in line)
        self.assertRegex(create, r"^caller -m any --messaging-create-sms=text='LittleOS.* Part 40 .*',number=\+61491570156$")

    def test_set_number(self):
        self.made_up_modem(None)
        result = self.script(r"printf '+61491570156\n+61491570156\n' | set-number")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.inside("cat /i/run/test/number"), "+61491570156\n")
        self.assertNotEqual(self.script(r"printf '+61491570156\n+61491570157\n' | set-number").returncode, 0)

    def test_status_shows_no_identity(self):
        self.made_up_modem("+61491570156\n")
        shown = self.script("status").stdout
        self.assertIn("lte", shown)
        self.assertNotRegex(shown, r"\d{6}")
        identities = self.script("log identities").stdout
        self.assertIn("350000001234569", identities)
        self.assertIn("505990000012345", identities)

    def test_the_modem_stays_off_without_its_settings(self):
        result = self.script("start-modem")
        self.assertIn("no radio settings", result.stderr)
        self.assertNotEqual(result.returncode, 0)


if __name__ == "__main__":
    unittest.main()
