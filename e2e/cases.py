"""Expand boot datasets without depending on guest code."""

import json
import re
from dataclasses import dataclass
from itertools import product
from pathlib import Path


@dataclass(frozen=True)
class Case:
    cpu: str
    memory_mib: int
    expected: bytes


def given_machines(dataset: Path) -> list[Case]:
    """Given every CPU and RAM combination in the dataset."""
    data = json.loads(dataset.read_text(encoding="utf-8"))
    if not isinstance(data, dict) or data.keys() != {
        "cpus",
        "memory_mib",
        "expected_serial",
    }:
        raise ValueError("Expected exactly cpus, memory_mib and expected_serial")
    cpus, sizes, expected = data["cpus"], data["memory_mib"], data["expected_serial"]
    if (
        not isinstance(cpus, list)
        or not cpus
        or not all(
            isinstance(cpu, str) and re.fullmatch(r"[a-z0-9][a-z0-9-]*", cpu)
            for cpu in cpus
        )
    ):
        raise ValueError("Expected a nonempty list of CPU model names")
    if (
        not isinstance(sizes, list)
        or not sizes
        or not all(type(n) is int and n > 0 for n in sizes)
    ):
        raise ValueError("Expected a nonempty list of positive RAM sizes in MiB")
    if len(set(cpus)) != len(cpus) or len(set(sizes)) != len(sizes):
        raise ValueError("Duplicate machine input")
    if (
        not isinstance(expected, str)
        or not expected.strip()
        or not expected.endswith("\n")
        or expected.count("\n") != 1
    ):
        raise ValueError("Expected one newline-terminated serial line")
    return [Case(cpu, size, expected.encode()) for cpu, size in product(cpus, sizes)]
