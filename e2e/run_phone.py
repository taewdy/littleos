"""Run phone scenarios on a supplied ELF image, saving a picture at each step."""

import argparse
import re
import signal
import sys
from pathlib import Path

from handset import Handset
from scenarios import (
    busy_modem,
    calls,
    contacts,
    crash,
    damage,
    dialling,
    early_sms,
    hang,
    home_settings,
    incoming_sms,
    location,
    location_interval,
    outgoing_sms,
    power_cuts,
    revoking,
    themes,
    threads,
    unknown_time,
)
from screen import References

HERE = Path(__file__).parent
SCENARIOS = {
    "dialling": dialling,
    "calls": calls,
    "contacts": contacts,
    "outgoing_sms": outgoing_sms,
    "incoming_sms": incoming_sms,
    "early_sms": early_sms,
    "home_settings": home_settings,
    "location": location,
    "location_interval": location_interval,
    "busy_modem": busy_modem,
    "revoking": revoking,
    "damage": damage,
    "power_cuts": power_cuts,
    "threads": threads,
    "unknown_time": unknown_time,
    "themes": themes,
    "crash": crash,
    "hang": hang,
}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--image", type=Path, required=True)
    parser.add_argument("--only", choices=SCENARIOS, action="append")
    parser.add_argument("--match", default="", help="run cases containing this text")
    parser.add_argument("--references", type=Path, default=HERE / "references")
    parser.add_argument("--results", type=Path, default=HERE / "results/phone")
    parser.add_argument(
        "--approve",
        action="store_true",
        help="save this run's pictures as references. Look at each before committing",
    )
    parser.add_argument(
        "--crash-image",
        type=Path,
        help="the separate crash-test image. Without it crash and hang do not run",
    )
    args = parser.parse_args()
    # Leave through the context managers, or QEMU would go on without us.
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    if args.crash_image and not args.crash_image.is_file():
        parser.error(f"Missing image: {args.crash_image}")
    if not args.image.is_file():
        parser.error(f"Missing image: {args.image}")
    references = References(args.references, args.approve)
    failed = total = 0
    for group in args.only or SCENARIOS:
        module, image = SCENARIOS[group], args.image
        if module in (crash, hang):
            image = args.crash_image
            if image is None:
                print(f"NOT RUN {group}: needs --crash-image", flush=True)
                continue
        for case in module.cases(HERE / f"datasets/{group}.json"):
            if args.match not in case.name:
                continue
            total += 1
            folder = args.results / group / re.sub(r"[^A-Za-z0-9]+", "-", case.name)
            phone = Handset(image, folder)
            try:
                with phone:
                    module.scenario(phone, case, references)
            except (AssertionError, OSError) as error:
                failed += 1
                print(f"FAIL {group}: {case.name}: {error} (see {folder})", flush=True)
            else:
                resets = phone.simulator.resets
                note = f" ({resets} QEMU reconnect worked around)" if resets else ""
                print(f"PASS {group}: {case.name}{note}", flush=True)
            if phone.words_unchecked:
                print(f"     WORDS NOT CHECKED on {phone.words_unchecked} screens, needs macOS")
            for what, value in phone.measurements.items():
                shown = f"{value:.2f} s" if isinstance(value, float) else value
                print(f"     {what}: {shown}", flush=True)
    print(f"{total - failed}/{total} phone scenarios passed")
    # Approving is not testing, and running nothing proves nothing.
    return int(failed != 0 or total == 0 or args.approve)


if __name__ == "__main__":
    raise SystemExit(main())
