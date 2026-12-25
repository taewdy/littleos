"""What the phone did, in order, for people and tests to inspect."""

import threading
import time
from types import SimpleNamespace


class Record:
    def __init__(self):
        self.events = []
        self.listeners = []
        self._changed = threading.Condition(threading.RLock())

    def add(self, kind, **fields):
        event = SimpleNamespace(kind=kind, at=time.time(), **fields)
        with self._changed:
            self.events.append(event)
            self._changed.notify_all()
        for listener in self.listeners:
            listener(event)

    def mark(self) -> int:
        """A position to pass as `since`, to ignore everything earlier."""
        with self._changed:
            return len(self.events)

    def find(self, kind, since=0, **fields):
        with self._changed:
            return [
                event
                for event in self.events[since:]
                if event.kind == kind
                and all(getattr(event, k, None) == v for k, v in fields.items())
            ]

    def wait(self, kind, timeout=10.0, since=0, **fields):
        """Return the first matching event, or fail with what did happen."""
        deadline = time.monotonic() + timeout
        with self._changed:
            while not (found := self.find(kind, since, **fields)):
                left = deadline - time.monotonic()
                if left <= 0:
                    raise AssertionError(
                        f"The phone did not cause {describe(kind, fields)} within "
                        f"{timeout} s. It caused: {self.summary(since)}"
                    )
                self._changed.wait(left)
        return found[0]

    def never(self, kind, seconds, since=0, **fields):
        """Fail if a matching event exists or appears during the given time."""
        deadline = time.monotonic() + seconds
        with self._changed:
            while not self.find(kind, since, **fields):
                left = deadline - time.monotonic()
                if left <= 0:
                    return
                self._changed.wait(left)
        raise AssertionError(f"Unexpected {describe(kind, fields)}")

    def summary(self, since=0) -> str:
        with self._changed:
            shown = [e for e in self.events[since:] if e.kind != "command"][-20:]
        return "; ".join(show(event) for event in shown) or "nothing"


def describe(kind, fields) -> str:
    return " ".join([kind, *(f"{k}={v!r}" for k, v in fields.items())])


def show(event) -> str:
    hidden = ("kind", "at")
    return describe(event.kind, {k: v for k, v in vars(event).items() if k not in hidden})
