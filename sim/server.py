"""Serve the simulated modem on a Unix socket for QEMU's `littleos.modem` port."""

import os
import random
import select
import shutil
import socket
import tempfile
import threading
import time
from dataclasses import dataclass, field

from modem import Modem


@dataclass
class LineFaults:
    """What goes wrong between the modem and the phone. All off by default."""

    delay: float = 0.0
    chunk: int = 0
    gap: float = 0.0
    garble: float = 0.0
    mute: bool = False
    seed: int = 0
    _random: random.Random = field(init=False, repr=False, compare=False)

    def __post_init__(self):
        self._random = random.Random(self.seed)

    def apply(self, data: bytes) -> bytes:
        """Replace each byte with a different one at the given rate."""
        if not self.garble:
            return data
        rng = self._random
        return bytes(
            octet ^ rng.randrange(1, 256) if rng.random() < self.garble else octet
            for octet in data
        )

    def pieces(self, data: bytes) -> list[bytes]:
        size = self.chunk or len(data) or 1
        return [data[i : i + size] for i in range(0, len(data), size)]


class Simulator:
    """Listens until closed. One phone connects at a time."""

    def __init__(self, modem: Modem | None = None):
        self.modem = modem or Modem()
        self.faults = LineFaults()
        # Unix socket paths are limited to about 100 bytes, so keep this short.
        self._folder = tempfile.mkdtemp(prefix="los-")
        self.path = os.path.join(self._folder, "modem")
        self._listener = self._connection = None
        self._lock = threading.RLock()
        self._outgoing = []
        self._closing = False
        self._wake_read, self._wake_write = os.pipe()
        os.set_blocking(self._wake_write, False)
        os.set_blocking(self._wake_read, False)
        self.modem.wake = self._wake
        self.plug_in()
        self._thread = threading.Thread(target=self._run, daemon=True)
        self._thread.start()

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()

    def _wake(self):
        try:
            os.write(self._wake_write, b"x")
        except (BlockingIOError, OSError):
            pass

    def plug_in(self):
        """Accept a phone. QEMU reconnects by itself."""
        with self._lock:
            if self._listener is None:
                listener = socket.socket(socket.AF_UNIX)
                listener.bind(self.path)
                listener.listen(1)
                listener.setblocking(False)
                self._listener = listener
        self._wake()

    def unplug(self):
        """Close the link and refuse new ones, as if the modem were removed."""
        with self._lock:
            if self._listener:
                self._listener.close()
                self._listener = None
                os.unlink(self.path)
            self._drop()
        self._wake()

    def _drop(self):
        if self._connection:
            self._connection.close()
            self._connection = None
            self._outgoing.clear()
            self.modem.disconnected()

    def close(self):
        self._closing = True
        self._wake()
        self._thread.join(5)
        self.unplug()
        self.modem.wake = lambda: None
        os.close(self._wake_read)
        os.close(self._wake_write)
        shutil.rmtree(self._folder, ignore_errors=True)

    def _run(self):
        while not self._closing:
            with self._lock:
                self._collect()
                readers = [self._wake_read]
                readers += [s for s in (self._listener, self._connection) if s]
                now = time.monotonic()
                due = self._outgoing[0][0] if self._outgoing else None
                writers = [self._connection] if due is not None and due <= now else []
                times = [t for t in (self.modem.next_deadline(), due) if t is not None]
            # When a write is due, wait for the socket instead of polling.
            if writers:
                times = [t for t in times if t > now]
            limit = min([max(0.0, min(times, default=now + 1) - now), 1.0])
            try:
                ready, writable, _ = select.select(readers, writers, [], limit)
            except (OSError, ValueError):
                continue  # A socket was closed by another thread.
            if self._wake_read in ready:
                try:
                    os.read(self._wake_read, 4096)
                except BlockingIOError:
                    pass
            with self._lock:
                if self._listener and self._listener in ready:
                    self._accept()
                elif self._connection and self._connection in ready:
                    self._receive()
                if writable:
                    self._write()
            self.modem.tick()

    def _accept(self):
        try:
            connection, _ = self._listener.accept()
        except OSError:
            return
        self._drop()
        connection.setblocking(False)
        self._connection = connection
        self.modem.connected()

    def _receive(self):
        try:
            data = self._connection.recv(65536)
        except BlockingIOError:
            return
        except OSError:
            data = b""
        if data:
            self.modem.feed(data)
        else:
            self._drop()

    def _collect(self):
        data = self.modem.take_output()
        if not data or not self._connection or self.faults.mute:
            return
        when = time.monotonic() + self.faults.delay
        if self._outgoing:
            when = max(when, self._outgoing[-1][0] + self.faults.gap)
        for piece in self.faults.pieces(self.faults.apply(data)):
            self._outgoing.append([when, piece])
            when += self.faults.gap

    def _write(self):
        while self._outgoing and self._outgoing[0][0] <= time.monotonic():
            when, piece = self._outgoing[0]
            try:
                sent = self._connection.send(piece)
            except BlockingIOError:
                return
            except (OSError, AttributeError):
                if self._connection:
                    self._drop()
                return
            if sent < len(piece):
                self._outgoing[0] = [when, piece[sent:]]
                return
            self._outgoing.pop(0)
