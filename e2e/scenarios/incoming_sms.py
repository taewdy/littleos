"""MSG-001, REL-001: a received message is complete, and acknowledged only once safe."""

import json
from dataclasses import dataclass
from pathlib import Path


@dataclass(frozen=True)
class Incoming:
    name: str
    sender: str
    text: str
    named: bool = False
    parts: tuple[int, ...] | None = None
    # Lose power as soon as this many parts are acknowledged. None keeps it on.
    power_loss_after: int | None = None


def cases(dataset: Path) -> list[Incoming]:
    """Each message as listed, then again with a power cut between any two parts."""
    import qemu  # noqa: F401  Adds the simulator to the import path.
    from gsm import segment

    out = []
    for entry in json.loads(dataset.read_text(encoding="utf-8")):
        text = entry.pop("text") * entry.pop("repeat", 1)
        parts = entry.pop("parts", None)
        message = Incoming(text=text, parts=tuple(parts) if parts else None, **entry)
        count = len(parts or segment(text))
        out.append(message)
        for cut in range(1, count):
            out.append(
                Incoming(
                    f"{message.name}, power lost after {cut} of {count}", message.sender,
                    text, message.named, message.parts, cut,
                )
            )  # fmt: skip
    if not out or len({case.name for case in out}) != len(out):
        raise ValueError("Expected messages with distinct names")
    return out


def scenario(phone, case: Incoming, references) -> None:
    """Given a phone that is ready for messages
    When the network delivers the message, and power may be lost between parts
    Then every part is acknowledged exactly once
    And the whole text is shown, from the named sender or number.
    """
    given_ready(phone)
    before = phone.show("home")
    ids = phone.modem.deliver_sms(
        case.sender,
        case.text,
        parts=list(case.parts) if case.parts else None,
        named=case.named,
    )
    if case.power_loss_after:
        phone.record.wait("sms_acknowledged", 30, id=ids[case.power_loss_after - 1])
        # Only flushed writes survive, so an early acknowledgement loses text.
        phone.cut_power_losing_unflushed_writes()
        given_ready(phone)
    for part in ids:
        phone.record.wait("sms_acknowledged", 30, id=part)
    done = [event.id for event in phone.record.find("sms_acknowledged")]
    if done != ids:
        raise AssertionError(f"Acknowledged parts {done}, expected {ids}")
    phone.changed_from(before)
    screen = phone.show("message arrived")
    # A split message after a power cut is allowed, lost text is not, so each
    # outcome has its own approved picture.
    slug = "".join(c if c.isalnum() else "-" for c in case.name)
    references.check(f"incoming-{slug}", screen, phone.results)


def given_ready(phone):
    mark = phone.record.mark()
    phone.switch_on()
    phone.record.wait("command", 20, since=mark, text="AT+CLCC")
