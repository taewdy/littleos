#!/usr/bin/env python3
"""Saves the log of the test phone without what identifies it: collect_log.py NAME

The log goes from the cable into memory, is masked there, and only then saved
to out/logs/NAME.txt. Read the file before you show it to anyone: a mask can
only know the forms that are listed here.
"""

import pathlib
import re
import subprocess
import sys

HERE = pathlib.Path(__file__).parent
STAMP = re.compile(r"^(?:\[ *\d+\.\d+\]|<\w+> *\[?\d{10}\.\d+\]?|\[?\d{4}-\d\d-\d\d[T ][\d:.]+Z?\]?)")
PATTERNS = [
    # What the boot program tells Linux: the serial number is among it.
    (re.compile(r"\b(androidboot\.[\w.]+|\w*serial(?:no|number)?)(\s*[=:]\s*)\S+", re.I), r"\1\2<masked>"),
    (re.compile(r"\b(?:[0-9a-f]{2}:){5}[0-9a-f]{2}\b", re.I), "<address>"),
    (re.compile(r"(?<![\w:])(?:[0-9a-f]{1,4}:){3,7}[0-9a-f]{1,4}(?![\w:])|(?<![\w:])(?:[0-9a-f]{1,4}:)+:[0-9a-f:]*",
                re.I), "<address>"),
    (re.compile(r"\b\d{1,3}(?:\.\d{1,3}){3}\b"), "<address>"),
    (re.compile(r"[\w.+-]+@[\w-]+(?:\.[\w-]+)+"), "<address>"),
    # Where the phone is: cell, tracking area, location area and physical cell.
    (re.compile(r"\b((?:global |physical )?cell[ _-]?id(?:entity)?|e?ci|eci|pci|tac|lac|enb[ _-]?id|"
                r"(?:tracking|location) area(?: code)?|latitude|longitude)\b(['\"]?\s*[:=]?\s*['\"]?)"
                r"(?:0x)?-?[0-9a-f.]*\d[0-9a-f.]*", re.I), r"\1\2<masked>"),
    (re.compile(r"\b(number|text|from|to)(['\"]?\s*[:=]\s*)(['\"])(?:(?!\3).)*\3", re.I), r"\1\2<masked>"),
    # Six digits or more in a row, also with a + or with spaces and dashes.
    (re.compile(r"(?<![\w.])\+?\d(?:[ -]?\d){5,}"), "<number>"),
    (re.compile(r"\d{6,}"), "<number>"),
    # Bytes in hex: a message, or an identity with its digits swapped.
    (re.compile(r"\b(?:[0-9a-f]{2}[: ]){5,}[0-9a-f]{2}\b", re.I), "<bytes>"),
    (re.compile(r"\b(?=\w*\d)[0-9a-f]{12,}\b", re.I), "<bytes>"),
]


def forms(value):
    """The ways in which a known value can be written."""
    found = {value, value.lstrip("+")}
    digits = re.sub(r"\D", "", value)
    if len(digits) >= 6:
        found.add(digits)
        for padded in (digits + "F" * (len(digits) % 2), "8" + digits, "9" + digits):
            if len(padded) % 2 == 0:
                swapped = [padded[i + 1] + padded[i] for i in range(0, len(padded), 2)]
                found |= {joint.join(swapped) for joint in ("", ":", " ")}
        # A number as it is dialled inside Australia.
        if digits.startswith("61"):
            found |= {"0" + digits[2:], digits[2:]}
        # The last digit of an IMEI is a check digit, which many messages leave out.
        if len(digits) == 15:
            found.add(digits[:14])
    return [form for form in found if len(form) >= 4]


def mask(text, identities):
    known = sorted({form for value in identities for form in forms(value)}, key=len, reverse=True)
    exact = re.compile("|".join(map(re.escape, known)), re.I) if known else None
    lines = []
    for line in text.splitlines():
        if exact:
            line = exact.sub("<identity>", line)
        stamp = STAMP.match(line)
        start = stamp.group() if stamp else ""
        rest = line[len(start):]
        for pattern, replacement in PATTERNS:
            rest = pattern.sub(replacement, rest)
        lines.append(start + rest)
    return "\n".join(lines) + "\n"


def phone(*command):
    result = subprocess.run([HERE / "phone.sh", *command], capture_output=True, check=True)
    return result.stdout.decode(errors="replace")


def main():
    if len(sys.argv) != 2 or not re.fullmatch(r"[\w-]+", sys.argv[1]):
        sys.exit(__doc__)
    path = HERE / "out" / "logs" / f"{sys.argv[1]}.txt"
    if path.exists():
        sys.exit(f"{path} exists. Give another name.")
    identities = [line.strip() for line in phone("log", "identities").splitlines() if line.strip()]
    masked = mask(phone("log", "all"), identities)
    path.parent.mkdir(mode=0o700, exist_ok=True)
    path.write_text(masked)
    print(f"{path}: {len(masked.splitlines())} lines, {len(identities)} known identities masked")
    if not identities:
        print("The modem gave no identities, so only their usual forms are masked. Read the file with care.")


if __name__ == "__main__":
    main()
