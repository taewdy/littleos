"""Run phone scenarios on a supplied ELF image, saving a picture at each step."""

import argparse
import re
from pathlib import Path

from handset import Handset
from scenarios import dialling, incoming_sms
from screen import References

HERE = Path(__file__).parent
SCENARIOS = {"dialling": dialling, "incoming_sms": incoming_sms}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--image", type=Path, required=True)
    parser.add_argument("--only", choices=SCENARIOS, action="append")
    parser.add_argument("--match", default="", help="run cases containing this text")
    parser.add_argument("--results", type=Path, default=HERE / "results/phone")
    parser.add_argument(
        "--approve",
        action="store_true",
        help="save this run's pictures as references. Look at each before committing",
    )
    args = parser.parse_args()
    if not args.image.is_file():
        parser.error(f"Missing image: {args.image}")
    references = References(HERE / "references", args.approve)
    failed = total = 0
    for group in args.only or SCENARIOS:
        module = SCENARIOS[group]
        for case in module.cases(HERE / f"datasets/{group}.json"):
            if args.match not in case.name:
                continue
            total += 1
            folder = args.results / group / re.sub(r"[^A-Za-z0-9]+", "-", case.name)
            try:
                with Handset(args.image, folder) as phone:
                    module.scenario(phone, case, references)
            except (AssertionError, OSError) as error:
                failed += 1
                print(f"FAIL {group}: {case.name}: {error} (see {folder})", flush=True)
            else:
                print(f"PASS {group}: {case.name}", flush=True)
    print(f"{total - failed}/{total} phone scenarios passed")
    # Approving is not testing, and running nothing proves nothing.
    return int(failed != 0 or total == 0 or args.approve)


if __name__ == "__main__":
    raise SystemExit(main())
