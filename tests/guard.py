"""Tests of tools/guard.py with harmless programs. None uses more than 300 MB, and
all end by themselves after a minute.

Usage: python3 tests/guard.py
"""

import os
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools"))
import guard  # noqa: E402

# A child that ignores polite signals, and a grandchild that does the work. Both
# write down their numbers.
FAMILY = """
import os, signal, subprocess, sys, time
for number in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
    signal.signal(number, signal.SIG_IGN)
place, work = sys.argv[1:]
def note(name):
    with open(f"{place}/{name}.new", "w") as file:
        file.write(str(os.getpid()))
    os.rename(f"{place}/{name}.new", f"{place}/{name}")
if work.startswith("grandchild-"):
    kept = []
    if work == "grandchild-grow":
        while not os.path.exists(f"{place}/go"):
            time.sleep(0.01)
        for _ in range(30):
            kept.append(bytearray(b"x" * (10 << 20)))
            time.sleep(0.02)
    time.sleep(60)
else:
    note("child")
    grandchild = subprocess.Popen([sys.executable, __file__, place, "grandchild-" + work])
    with open(f"{place}/grandchild.new", "w") as file:
        file.write(str(grandchild.pid))
    os.rename(f"{place}/grandchild.new", f"{place}/grandchild")
    if work == "leave":
        print("left")
        sys.exit(3)
    time.sleep(60)
"""


class Family:
    def __init__(self, place, work):
        self.place = Path(place)
        (self.place / "family.py").write_text(FAMILY)
        self.command = [sys.executable, str(self.place / "family.py"), place, work]

    def go(self):
        (self.place / "go").touch()

    def pids(self):
        """Both numbers, once both run."""
        end = time.monotonic() + 10
        names = [self.place / "child", self.place / "grandchild"]
        while not all(name.exists() for name in names):
            assert time.monotonic() < end, "never started"
            time.sleep(0.01)
        return [int(name.read_text()) for name in names]

    def check_gone(self, seconds=3):
        end = time.monotonic() + seconds
        for pid in self.pids():
            while alive(pid):
                assert time.monotonic() < end, f"{pid} is still there"
                time.sleep(0.01)


def alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    return True


def cli(family, *, seconds=50):
    """The runner as a program of its own, so that it can be ended."""
    limits = ["--seconds", str(seconds), "--megabytes", "200"]
    command = [sys.executable, ROOT / "tools/guard.py", *limits, "--", *family.command]
    return subprocess.Popen(command, stdout=subprocess.PIPE, text=True, start_new_session=True)


def check_end(place):
    family = Family(place, "leave")
    output = Path(place) / "output"
    result = guard.run(family.command, seconds=20, megabytes=200, output=output)
    assert (result.status, result.code) == ("exit", 3), result
    assert output.read_text() == "left\n"
    family.check_gone(0)


def check_memory(place):
    family = Family(place, "grow")
    family.go()
    result = guard.run(family.command, seconds=30, megabytes=200)
    assert result.status == "memory" and 200 < result.peak < 280, result
    family.check_gone(0)


def check_time(place):
    family = Family(place, "sleep")
    start = time.monotonic()
    result = guard.run(family.command, seconds=1, megabytes=200)
    assert result.status == "time" and time.monotonic() - start < 5, result
    family.check_gone(0)


def check_exception(place):
    family = Family(place, "sleep")

    def interrupt(*_):
        raise KeyError("in the runner")

    signal.signal(signal.SIGALRM, interrupt)
    signal.setitimer(signal.ITIMER_REAL, 1)
    try:
        guard.run(family.command, seconds=30, megabytes=200)
    except KeyError:
        family.check_gone(0)
    else:
        raise AssertionError("not interrupted")


def check_unreadable(place):
    """Memory cannot be read: from the start, and later, once it runs."""
    script = Path(place) / "watcher.py"
    usual = guard.WATCHER
    for later in (False, True):
        family = Family(place, "sleep")
        script.write_text(
            f"import sys, json, os; sys.path.insert(0, {str(ROOT / 'tools')!r}); import guard\n"
            "real = guard.footprint\n"
            "def broken(pid):\n"
            f"    if {later} and not os.path.exists({place + '/grandchild'!r}): return real(pid)\n"
            "    raise OSError(1, 'cannot read')\n"
            "guard.footprint = broken\n"
            "guard.watch(json.loads(sys.argv[2]))\n"
        )
        guard.WATCHER = [sys.executable, str(script), "--watch"]
        try:
            result = guard.run(family.command, seconds=30, megabytes=200)
        finally:
            guard.WATCHER = usual
        assert result.status == "unwatched" and "cannot read" in result.detail, result
        if later:
            family.check_gone(0)
        else:
            assert not (family.place / "child").exists(), "started although unwatched"


def check_watcher_killed(place):
    family = Family(place, "sleep")
    with cli(family) as runner:
        child, _ = family.pids()
        os.kill(os.getpgid(child), signal.SIGKILL)
        assert "unwatched" in runner.stdout.read()
    assert runner.returncode == 1
    family.check_gone(0)


def check_runner_ended(place):
    for number in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP, signal.SIGKILL):
        with tempfile.TemporaryDirectory(dir=place) as inner:
            family = Family(inner, "sleep")
            with cli(family) as runner:
                family.pids()
                runner.send_signal(number)
            assert runner.returncode, number
            family.check_gone()


def check_runner_stopped(place):
    """As with Ctrl-Z: the limits must hold on."""
    family = Family(place, "grow")
    with cli(family) as runner:
        family.pids()
        runner.send_signal(signal.SIGSTOP)
        family.go()
        # The dead watcher keeps the runner's attention. The others are gone.
        family.check_gone(10)
        runner.send_signal(signal.SIGCONT)
        assert "memory" in runner.stdout.read()


def check_alone(place):
    family = Family(place, "sleep")
    with guard.alone(), cli(family) as runner:
        assert runner.wait(10) == 1
    assert not (family.place / "child").exists()


def main():
    for check in (
        check_end,
        check_memory,
        check_time,
        check_exception,
        check_unreadable,
        check_watcher_killed,
        check_runner_ended,
        check_runner_stopped,
        check_alone,
    ):
        with tempfile.TemporaryDirectory(prefix="los") as place:
            check(place)
        print(f"PASS {check.__name__.removeprefix('check_')}", flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
