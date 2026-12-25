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


if __name__ == "__main__":
    unittest.main()
