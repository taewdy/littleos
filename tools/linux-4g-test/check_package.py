#!/usr/bin/env python3
"""Compares an Alpine package with its checksum in the index: check_package.py FILE CHECKSUM"""

import base64
import hashlib
import re
import sys
import zlib


def matches(package, checksum):
    """The index has the SHA-1 of the second of three gzip parts. That part has the SHA-256 of the third."""
    parts = []
    for _ in range(2):
        part = zlib.decompressobj(31)
        text = part.decompress(package)
        parts.append((package[: len(package) - len(part.unused_data)], text))
        package = part.unused_data
    control, text = parts[1]
    content = re.search(rb"^datahash = (\w+)$", text, re.M)
    return (
        checksum == "Q1" + base64.b64encode(hashlib.sha1(control).digest()).decode()
        and content is not None
        and content[1].decode() == hashlib.sha256(package).hexdigest()
    )


if __name__ == "__main__":
    with open(sys.argv[1], "rb") as file:
        if not matches(file.read(), sys.argv[2]):
            sys.exit(f"{sys.argv[1]} is not the expected package")
