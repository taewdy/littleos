"""Run independent scenarios on a supplied ELF image."""
from pathlib import Path

from scenarios.boot import given_machines, scenario


def main() -> int:
    """Read arguments, run each case and return nonzero on any failure."""
    for case in given_machines(Path("datasets/boot.json")):
        scenario(Path("image.elf"), case, Path("results"))
    return 0  # STUB


if __name__ == "__main__":
    raise SystemExit(main())
