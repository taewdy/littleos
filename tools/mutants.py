"""Break the kernel's safe modules one line at a time, and list the changes that the
host tests do not notice.

Usage: python3 tools/mutants.py [--list | --baseline] [MODULE[:FIRST_LINE]...]

It works on a copy of the last commit in target/mutants. Every build and every test
program runs alone, through tools/guard.py, because a broken loop can fill all
memory within seconds.
"""

import argparse
import io
import json
import os
import re
import shutil
import subprocess
import tarfile
from pathlib import Path

import guard

ROOT = Path(__file__).resolve().parents[1]
WORK = ROOT / "target/mutants"
KERNEL = WORK / "tree/kernel"
MODULES = ["memory", "fdt", "gicv3", "screen", "watchdog", "frames", "paging"]
# The unchanged tests need far less of both, which is checked first.
TEST_LIMITS = {"seconds": 30, "megabytes": 2048}
# With three compilers at once. If this is ever too little, use fewer.
BUILD_LIMITS = {"seconds": 300, "megabytes": 2048}
SWAPS = [
    (r" < ", " <= "),
    (r" <= ", " < "),
    (r" > ", " >= "),
    (r" >= ", " > "),
    (r" == ", " != "),
    (r" != ", " == "),
    (r" && ", " || "),
    (r" \|\| ", " && "),
    (r" \+ ", " - "),
    (r" - ", " + "),
    (r"\.min\(", ".max("),
    (r"\.max\(", ".min("),
    (r" & !", " & "),
    (r"\b1 << (?=\d)", "2 << "),
]
KEPT = ("let ", "return", "const", "pub", "}", "break", "continue", "type")


def mutations(lines):
    """Line number and changed line, for every change."""
    for number, line in enumerate(lines, 1):
        code = line.strip()
        if code == "#[cfg(test)]":
            return
        if not code or code.startswith(("//", "#", "impl", "use ")):
            continue
        for pattern, swap in SWAPS:
            for match in re.finditer(pattern, line):
                yield number, line[: match.start()] + swap + line[match.end() :]
        if code.endswith(";") and not code.startswith(KEPT):
            yield number, ""


def checked(result):
    """A result that says something about the code. Anything else ends the run."""
    if result.status == "unwatched":
        raise SystemExit(f"stopped: {result}")
    return result


def attempt(first=False):
    """Build, then run the test program itself. Returns what happened."""
    log = WORK / "log"
    command = ["cargo", "test", "--locked", "--lib", "--no-run", "--message-format=json", "-j3"]
    built = checked(guard.run(command, **BUILD_LIMITS, cwd=KERNEL, output=log))
    if built.status != "exit":
        raise SystemExit(f"stopped: the build reached its limit: {built}")
    if built.code:
        return "no build", built
    if first:
        print(f"build from nothing: {built}", flush=True)
    programs = []
    for line in log.read_text(errors="replace").splitlines():
        if line.startswith("{"):
            programs.append(json.loads(line).get("executable"))
    (program,) = filter(None, programs)
    tested = checked(guard.run([program], **TEST_LIMITS, cwd=KERNEL, output=log))
    if tested.status == "exit":
        return "found" if tested.code else "SURVIVED", tested
    return f"found by its {tested.status}", tested


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--list", action="store_true", help="only count the changes")
    parser.add_argument("--baseline", action="store_true", help="only test the unchanged code")
    parser.add_argument("modules", nargs="*", default=MODULES)
    options = parser.parse_args()
    # Other settings for the build would only confuse.
    os.environ.pop("CARGO_TARGET_DIR", None)
    with guard.alone():
        shutil.rmtree(WORK, ignore_errors=True)
        (WORK / "tree").mkdir(parents=True)
        packed = subprocess.check_output(["git", "archive", "HEAD", "kernel", "crates"], cwd=ROOT)
        with tarfile.open(fileobj=io.BytesIO(packed)) as archive:
            archive.extractall(WORK / "tree", filter="data")
        if not options.list:
            outcome, result = attempt(first=True)
            print(f"unchanged: {result}", flush=True)
            if outcome != "SURVIVED":
                raise SystemExit("the unchanged tests fail")
            if options.baseline:
                return 0
        for module in options.modules:
            name, _, first = module.partition(":")
            source, counts = KERNEL / f"src/{name}.rs", {}
            original = source.read_text()
            lines = original.split("\n")
            for number, changed in mutations(lines):
                if number < int(first or 1):
                    continue
                outcome = "listed"
                if not options.list:
                    source.write_text("\n".join([*lines[: number - 1], changed, *lines[number:]]))
                    outcome, result = attempt()
                counts[outcome] = counts.get(outcome, 0) + 1
                if outcome not in ("found", "no build", "listed"):
                    change = changed.strip() or "(deleted)"
                    line = lines[number - 1].strip()
                    print(f"{outcome} {name}:{number}: {line}  =>  {change}", flush=True)
            source.write_text(original)
            print(f"{name}: {counts}", flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
