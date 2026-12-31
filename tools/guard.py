"""Run one command that may run away, and end it with everything it started.

Usage: python3 tools/guard.py --seconds N --megabytes N [--output FILE] -- COMMAND...

There are three processes: this runner, a watcher and the command. The watcher
leads a process group of its own, with the command in it. It kills the whole group
if the command ends, takes too long, uses too much memory or cannot be watched, and
also when the runner ends in any way: a pipe from the runner then closes. The
runner kills the group if the watcher ends. So one of the two may even be killed or,
in the runner's case, stopped with Ctrl-Z.

A program that leaves the process group, as a daemon does, ESCAPES all of this. Do
not run one here. The memory limit is for the whole group together. Memory can only
be read on macOS. Elsewhere nothing is started.
"""

import argparse
import contextlib
import ctypes
import errno
import fcntl
import json
import os
import select
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import NamedTuple

# Seconds between two looks at the memory.
INTERVAL = 0.02
WATCHER = [sys.executable, "-I", str(Path(__file__).resolve()), "--watch"]


class Result(NamedTuple):
    # "exit", "time", "memory", or "unwatched" with the reason in `detail`.
    status: str
    # Exit status of the command, negative for a signal.
    code: int | None = None
    # Highest memory seen, in MiB, of the whole group without the watcher.
    peak: int = 0
    detail: str = ""


def system():
    # Raises where there is no such library, so nothing can start unwatched.
    return ctypes.CDLL("/usr/lib/libproc.dylib", use_errno=True)


def members(group):
    """The processes in a group, also dead ones that nobody has waited for."""
    found = (ctypes.c_int * 65536)()
    count = system().proc_listpgrppids(group, found, ctypes.sizeof(found))
    if not 0 <= count < len(found):
        raise OSError(ctypes.get_errno(), "cannot list the process group")
    return set(found[:count])


def footprint(pid):
    """Bytes of memory of one process. It includes what is compressed or swapped
    out, which the resident size does not."""
    # struct rusage_info_v4 in sys/resource.h: ri_phys_footprint is at byte 72.
    usage = (ctypes.c_uint64 * 64)()
    if system().proc_pid_rusage(pid, 4, usage):
        raise OSError(ctypes.get_errno(), f"cannot read the memory of {pid}")
    return usage[9]


def memory(group):
    """Bytes used by everything in the group but this process."""
    total = 0
    for pid in members(group) - {os.getpid()}:
        try:
            total += footprint(pid)
        except OSError as error:
            # It may have ended since it was listed. Nothing else is accepted.
            if error.errno != errno.ESRCH or pid in members(group):
                raise
    return total


def watch(job):
    """The watcher. Never returns: it is in the group that it kills."""
    group, peak = os.getpid(), 0
    result = Result("unwatched", detail="interrupted")
    try:
        if os.getpgid(0) != group:
            raise RuntimeError("not the leader of its own process group")
        # Before anything starts: can memory be read at all?
        memory(group)
        footprint(group)
        end = time.monotonic() + job["seconds"]
        with open(job["output"], "wb") as output:
            child = subprocess.Popen(
                job["command"],
                stdin=subprocess.DEVNULL,
                stdout=output,
                stderr=subprocess.STDOUT,
                cwd=job["cwd"],
            )
        while True:
            used = memory(group) >> 20
            peak = max(peak, used)
            if used > job["megabytes"]:
                result = Result("memory", peak=peak)
                break
            code = child.poll()
            if code is not None:
                result = Result("exit", code, peak)
                break
            if time.monotonic() > end:
                result = Result("time", peak=peak)
                break
            # Nothing is ever sent, so this is the end of the runner.
            if select.select([0], [], [], INTERVAL)[0]:
                break
    except BaseException as error:
        result = Result("unwatched", peak=peak, detail=f"{type(error).__name__}: {error}")
    finally:
        try:
            os.write(1, json.dumps(result).encode())
        finally:
            os.killpg(group, signal.SIGKILL)


def run(command, *, seconds, megabytes, cwd=None, output=os.devnull):
    """Run a command to its end or its limits. Afterwards nothing of it is left."""
    job = {
        "command": [str(part) for part in command],
        "seconds": seconds,
        "megabytes": megabytes,
        "cwd": str(cwd or Path.cwd()),
        "output": str(output),
    }
    watcher = subprocess.Popen(
        [*WATCHER, json.dumps(job)],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        start_new_session=True,
    )
    try:
        # Until the watcher ends. The command does not have this pipe.
        said = watcher.stdout.read()
    finally:
        # The watcher has not been waited for, so its number is still the group's.
        # macOS answers EPERM if only dead processes are left.
        with contextlib.suppress(ProcessLookupError, PermissionError):
            os.killpg(watcher.pid, signal.SIGKILL)
        watcher.wait()
        watcher.stdin.close()
        watcher.stdout.close()
        end = time.monotonic() + 10
        while members(watcher.pid):
            if time.monotonic() > end:
                raise RuntimeError(f"process group {watcher.pid} is still there")
            time.sleep(INTERVAL)
    if not said:
        return Result("unwatched", detail="the watcher was ended")
    return Result(*json.loads(said))


@contextlib.contextmanager
def alone():
    """Only one user of this at a time. The system lets go if the holder ends."""
    with open(Path(tempfile.gettempdir()) / "littleos-guard.lock", "w") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise SystemExit("another guarded run is active") from None
        yield


def main():
    if sys.argv[1:2] == ["--watch"]:
        watch(json.loads(sys.argv[2]))
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--seconds", type=float, required=True)
    parser.add_argument("--megabytes", type=int, required=True)
    parser.add_argument("--output", default=os.devnull)
    parser.add_argument("command", nargs="+")
    options = parser.parse_args()
    limits = {"seconds": options.seconds, "megabytes": options.megabytes}
    with alone():
        result = run(options.command, **limits, output=options.output)
    print(result)
    return 0 if result.status == "exit" and result.code == 0 else 1


if __name__ == "__main__":
    raise SystemExit(main())
