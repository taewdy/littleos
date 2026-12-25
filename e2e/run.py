"""Run independent boot scenarios on a supplied ELF image."""

import argparse
from pathlib import Path

from cases import given_machines
from scenarios.boot import scenario


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--image", type=Path, required=True)
    parser.add_argument(
        "--dataset", type=Path, default=Path(__file__).parent / "datasets/boot.json"
    )
    parser.add_argument(
        "--results", type=Path, default=Path(__file__).parent / "results"
    )
    args = parser.parse_args()
    if not args.image.is_file():
        parser.error(f"Missing image: {args.image}")
    try:
        cases = given_machines(args.dataset)
    except (ValueError, OSError) as error:
        parser.error(str(error))

    failed = 0
    for case in cases:
        name = f"{case.cpu}-{case.memory_mib}MiB"
        name += "-phone" if case.phone_devices else ""
        logs = args.results / name
        try:
            scenario(args.image, case, logs)
        except (AssertionError, OSError) as error:
            print(f"FAIL {name}: {error} (logs: {logs})")
            failed += 1
        else:
            print(f"PASS {name}: {case.expected!r}")
    print(f"{len(cases) - failed}/{len(cases)} boot scenarios passed")
    return int(failed != 0)


if __name__ == "__main__":
    raise SystemExit(main())
