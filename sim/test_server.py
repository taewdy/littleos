"""The socket side: connection handling and line faults, with a pretend phone."""

import socket
import time
import unittest

from server import LineFaults, Simulator

NUMBER = "+15550100"


class Phone:
    """Connects the way QEMU's socket chardev does."""

    def __init__(self, path):
        self.socket = socket.socket(socket.AF_UNIX)
        self.socket.settimeout(5)
        try:
            self.socket.connect(path)
        except OSError:
            self.socket.close()
            raise

    def send(self, text):
        self.socket.sendall(text.encode() + b"\r")

    def until(self, wanted, seconds=5):
        data, deadline = b"", time.monotonic() + seconds
        while wanted not in data:
            if time.monotonic() > deadline:
                raise AssertionError(f"No {wanted!r} in {data!r}")
            chunk = self.socket.recv(4096)
            if not chunk:
                raise AssertionError(f"Link closed after {data!r}")
            data += chunk
        return data


class Server(unittest.TestCase):
    def setUp(self):
        self.sim = Simulator()
        self.addCleanup(self.sim.close)

    def phone(self):
        phone = Phone(self.sim.path)
        self.addCleanup(phone.socket.close)
        self.sim.modem.record.wait("connected", 5)
        return phone

    def test_path_fits_a_unix_socket(self):
        self.assertLess(len(self.sim.path.encode()), 104)

    def test_dialogue_and_timers_over_the_socket(self):
        phone = self.phone()
        phone.send("ATE0")
        phone.until(b"OK\r\n")
        self.sim.modem.on_dial("busy", after=0.1)
        phone.send("ATD123;")
        phone.until(b"BUSY\r\n")
        self.sim.modem.ring(NUMBER)
        phone.until(b"RING\r\n")

    def test_link_loss_and_return(self):
        phone = self.phone()
        mark = self.sim.modem.record.mark()
        self.sim.unplug()
        self.assertEqual(phone.socket.recv(100), b"")
        with self.assertRaises(OSError):
            Phone(self.sim.path)
        self.sim.modem.record.wait("disconnected", 1, since=mark)
        self.sim.plug_in()
        again = Phone(self.sim.path)
        self.addCleanup(again.socket.close)
        again.send("AT")
        again.until(b"OK\r\n")

    def test_phone_power_cycle(self):
        first = self.phone()
        mark = self.sim.modem.record.mark()
        first.socket.close()
        self.sim.modem.record.wait("disconnected", 5, since=mark)
        second = Phone(self.sim.path)
        self.addCleanup(second.socket.close)
        second.send("AT")
        self.assertIn(b"AT\r", second.until(b"OK\r\n"))

    def test_split_bytes_keep_their_content(self):
        self.sim.faults = LineFaults(chunk=1, gap=0.001)
        phone = self.phone()
        phone.send("ATE0")
        phone.until(b"OK\r\n")
        phone.send("AT+CPIN?")
        self.assertEqual(
            phone.until(b"OK\r\n"), b"\r\n+CPIN: READY\r\n\r\nOK\r\n"
        )

    def test_delay(self):
        self.sim.faults = LineFaults(delay=0.3)
        phone = self.phone()
        start = time.monotonic()
        phone.send("AT")
        phone.until(b"OK\r\n")
        self.assertGreater(time.monotonic() - start, 0.29)

    def test_mute(self):
        self.sim.faults = LineFaults(mute=True)
        phone = self.phone()
        phone.socket.settimeout(0.3)
        phone.send("AT")
        with self.assertRaises(TimeoutError):
            phone.socket.recv(1)
        self.sim.faults = LineFaults()
        phone.socket.settimeout(5)
        phone.send("AT")
        phone.until(b"OK\r\n")


class Faults(unittest.TestCase):
    def test_garbling_is_reproducible_and_real(self):
        data = bytes(range(256)) * 20
        one, two = LineFaults(garble=0.05, seed=4), LineFaults(garble=0.05, seed=4)
        first = one.apply(data)
        self.assertEqual(first, two.apply(data))
        changed = sum(a != b for a, b in zip(first, data))
        self.assertTrue(100 < changed < 500, changed)
        self.assertEqual(LineFaults().apply(data), data)


class QemuReconnect(unittest.TestCase):
    """QEMU 11.1.4 can hold back guest output on the connection after we close one."""

    def setUp(self):
        self.sim = Simulator()
        self.sim.quiet_limit = 0.3
        self.addCleanup(self.sim.close)
        self.record = self.sim.modem.record

    def connect(self, mark):
        phone = Phone(self.sim.path)
        self.addCleanup(phone.socket.close)
        self.record.wait("connected", 5, since=mark)
        return phone

    def replug(self):
        self.connect(0)
        self.sim.unplug()
        self.sim.plug_in()
        return self.connect(self.record.mark())

    def test_one_silent_connection_is_closed_once_and_reported(self):
        self.replug()
        self.record.wait("line_reset", 3)
        phone = self.connect(self.record.mark())
        phone.send("AT")
        phone.until(b"OK")
        time.sleep(0.6)
        self.assertEqual(self.sim.resets, 1)
        self.assertEqual(len(self.record.find("line_reset")), 1)
        self.assertEqual(self.record.find("phone_silent"), [])

    def test_a_second_silent_connection_is_the_phones_fault(self):
        self.replug()
        self.record.wait("line_reset", 3)
        self.connect(self.record.mark())
        self.record.wait("phone_silent", 3)
        self.record.never("line_reset", 0.6, since=self.record.mark())
        self.assertEqual(self.sim.resets, 1)

    def test_a_phone_that_speaks_is_left_alone(self):
        phone = self.replug()
        phone.send("AT")
        phone.until(b"OK")
        self.record.never("line_reset", 0.6)

    def test_a_first_connection_is_never_reset(self):
        """QEMU has nothing held back then, so silence can only be the phone's."""
        self.connect(0)
        self.record.never("line_reset", 0.6)
        self.assertEqual(self.sim.resets, 0)

    def test_a_new_machine_starts_afresh(self):
        self.connect(0)
        self.sim.unplug()
        self.sim.plug_in()
        self.sim.new_machine()
        self.connect(self.record.mark())
        self.record.never("line_reset", 0.6)

    def test_everything_sent_before_closing_is_read(self):
        phone = self.connect(0)
        for count in range(1, 30):
            phone.send(f"AT+X{count}")
        self.sim.unplug()
        self.assertEqual(len(self.record.find("command")), 29)


if __name__ == "__main__":
    unittest.main()
