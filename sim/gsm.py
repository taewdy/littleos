"""Network side of SMS coding.

Written from 3GPP TS 23.038 V18.0.0 (alphabet, packing, data coding) and
3GPP TS 23.040 V18.0.0 (TPDU layout). It shares nothing with the guest.
"""

from dataclasses import dataclass
from datetime import datetime

# TS 23.038 6.2.1, column by column. Position 0x1B is the escape code.
BASIC = (
    "@£$¥èéùìòÇ\nØø\rÅåΔ_ΦΓΛΩΠΨΣΘΞ\x1bÆæßÉ"
    " !\"#¤%&'()*+,-./0123456789:;<=>?"
    "¡ABCDEFGHIJKLMNOPQRSTUVWXYZÄÖÑÜ§"
    "¿abcdefghijklmnopqrstuvwxyzäöñüà"
)
ESCAPE = 0x1B
# TS 23.038 6.2.1.1.
EXTENSION = {
    0x0A: "\f", 0x14: "^", 0x28: "{", 0x29: "}", 0x2F: "\\",
    0x3C: "[", 0x3D: "~", 0x3E: "]", 0x40: "|", 0x65: "€",
}  # fmt: skip
SEPTETS = {char: [code] for code, char in enumerate(BASIC) if code != ESCAPE}
SEPTETS |= {char: [ESCAPE, code] for code, char in EXTENSION.items()}
SEMI_OCTETS = "0123456789*#abc"


def to_septets(text: str) -> list[int] | None:
    """None if any character is outside the default alphabet."""
    out = []
    for char in text:
        if char not in SEPTETS:
            return None
        out += SEPTETS[char]
    return out


def from_septets(septets: list[int]) -> str:
    out, codes = [], iter(septets)
    for code in codes:
        if code == ESCAPE:
            code = next(codes, ESCAPE)
            # An unknown extension shows the basic character; a second escape a space.
            out.append(
                EXTENSION.get(code, " " if code == ESCAPE else BASIC[code])
            )
        else:
            out.append(BASIC[code])
    return "".join(out)


def pack(septets: list[int], fill: int = 0) -> bytes:
    value = sum(code << (fill + 7 * i) for i, code in enumerate(septets))
    return value.to_bytes((fill + 7 * len(septets) + 7) // 8, "little")


def unpack(raw: bytes, count: int, fill: int = 0) -> list[int]:
    value = int.from_bytes(raw, "little") >> fill
    return [(value >> (7 * i)) & 0x7F for i in range(count)]


def number_type(number: str) -> int:
    """TS 23.040 9.1.2.5: international or unknown, in the telephone numbering plan."""
    return 0x91 if number.startswith("+") else 0x81


def check_number(number: str) -> str:
    digits = number.removeprefix("+")
    if not digits or len(digits) > 20 or any(c not in SEMI_OCTETS for c in digits):
        raise ValueError(f"Not a phone number: {number!r}")
    return digits


def address(number: str, alphanumeric: bool = False) -> bytes:
    if alphanumeric:
        septets = to_septets(number)
        if not septets or len(septets) > 11:
            raise ValueError("An alphanumeric sender has 1 to 11 GSM characters")
        return bytes([(7 * len(septets) + 3) // 4, 0xD0]) + pack(septets)
    if not number:
        return b"\x00\x80"
    codes = [SEMI_OCTETS.index(c) for c in check_number(number)]
    count = len(codes)
    codes += [15] * (count % 2)
    pairs = zip(codes[::2], codes[1::2])
    return bytes([count, number_type(number)]) + bytes(
        low | high << 4 for low, high in pairs
    )


def read_address(raw: bytes, at: int) -> tuple[str, int]:
    """Return the number and the offset after the field."""
    if len(raw) < at + 2:
        raise ValueError("Truncated address")
    count, kind = raw[at], raw[at + 1]
    end = at + 2 + (count + 1) // 2
    if count > 20 or not kind & 0x80 or len(raw) < end:
        raise ValueError("Bad address length or type")
    body = raw[at + 2 : end]
    if kind & 0x70 == 0x50:
        return from_septets(unpack(body, count * 4 // 7)), end
    codes = [code for octet in body for code in (octet & 15, octet >> 4)]
    if any(code == 15 for code in codes[:count]):
        raise ValueError("Fill inside an address")
    digits = "".join(SEMI_OCTETS[code] for code in codes[:count])
    return ("+" if kind & 0x70 == 0x10 else "") + digits, end


def timestamp(when: datetime) -> bytes:
    """TS 23.040 9.2.3.11, local time with the zone in quarters of an hour."""
    offset = when.utcoffset()
    if offset is None:
        raise ValueError("A network time needs a time zone")
    quarters = int(offset.total_seconds()) // 900
    fields = [
        when.year % 100, when.month, when.day,
        when.hour, when.minute, when.second, abs(quarters),
    ]  # fmt: skip
    out = bytearray(value // 10 | value % 10 << 4 for value in fields)
    out[-1] |= 0x08 if quarters < 0 else 0
    return bytes(out)


def _units(char: str, seven_bit: bool) -> int:
    return len(SEPTETS[char]) if seven_bit else len(char.encode("utf-16-be")) // 2


def segment(text: str, header: int = 6) -> list[str]:
    """Split without breaking an escape sequence or a surrogate pair (9.2.3.24.1)."""
    seven_bit = to_septets(text) is not None
    limit = 160 if seven_bit else 70
    if sum(_units(c, seven_bit) for c in text) <= limit:
        return [text]
    limit = (140 - header) * 8 // 7 if seven_bit else (140 - header) // 2
    parts, current, used = [], "", 0
    for char in text:
        size = _units(char, seven_bit)
        if used + size > limit:
            parts.append(current)
            current, used = "", 0
        current += char
        used += size
    return parts + [current]


def deliver(
    number: str,
    text: str,
    when: datetime,
    reference: int = 1,
    wide_reference: bool = False,
    alphanumeric: bool = False,
) -> list[bytes]:
    """SMS-DELIVER TPDUs in order (9.2.2.1)."""
    septet_text = to_septets(text) is not None
    parts = segment(text, 7 if wide_reference else 6)
    if len(parts) > 255:
        raise ValueError("A message has at most 255 parts")
    out = []
    for index, part in enumerate(parts, 1):
        header = b""
        if len(parts) > 1:
            tail = bytes([len(parts), index])
            if wide_reference:
                header = b"\x06\x08\x04" + reference.to_bytes(2, "big") + tail
            else:
                header = b"\x05\x00\x03" + bytes([reference]) + tail
        if septet_text:
            fill = -8 * len(header) % 7
            septets = to_septets(part) or []
            length = (8 * len(header) + fill) // 7 + len(septets)
            body = header + pack(septets, fill)
        else:
            body = header + part.encode("utf-16-be")
            length = len(body)
        # TP-MTI 00, TP-MMS 1 meaning no more messages wait, TP-UDHI if a header follows.
        first = 0x04 | (0x40 if header else 0)
        out.append(
            bytes([first])
            + address(number, alphanumeric)
            + bytes([0, 0 if septet_text else 8])
            + timestamp(when)
            + bytes([length])
            + body
        )
    return out


def status_report(
    reference: int, number: str, sent: datetime, done: datetime, status: int
) -> bytes:
    """SMS-STATUS-REPORT for one SMS-SUBMIT (9.2.2.3)."""
    return (
        bytes([0x06, reference])
        + address(number)
        + timestamp(sent)
        + timestamp(done)
        + bytes([status])
    )


@dataclass(frozen=True)
class Submit:
    reference: int
    number: str
    text: str
    wants_report: bool
    reject_duplicates: bool
    group: int | None
    parts: int
    part: int


def _concatenation(header: bytes) -> tuple[int | None, int, int]:
    at, found = 0, (None, 1, 1)
    while at < len(header):
        if at + 2 > len(header) or at + 2 + header[at + 1] > len(header):
            raise ValueError("Broken user data header")
        kind, data = header[at], header[at + 2 : at + 2 + header[at + 1]]
        if (kind, len(data)) in ((0, 3), (8, 4)):
            total, index = data[-2], data[-1]
            if 1 <= index <= total:
                found = (int.from_bytes(data[:-2], "big"), total, index)
        at += 2 + len(data)
    return found


def parse_submit(raw: bytes) -> Submit:
    """Read an SMS-SUBMIT strictly. A real service centre would be more forgiving."""
    if len(raw) < 2 or raw[0] & 0x03 != 0x01:
        raise ValueError("Not an SMS-SUBMIT")
    first = raw[0]
    number, at = read_address(raw, 2)
    if not number:
        raise ValueError("No destination")
    if len(raw) < at + 3:
        raise ValueError("Truncated TPDU")
    coding = raw[at + 1]
    at += 2 + {0x00: 0, 0x10: 1, 0x08: 7, 0x18: 7}[first & 0x18]
    if len(raw) <= at:
        raise ValueError("Truncated TPDU")
    length, body = raw[at], raw[at + 1 :]
    if coding not in (0x00, 0x08):
        raise ValueError(f"Unexpected data coding scheme {coding:#04x}")
    want = (length * 7 + 7) // 8 if coding == 0 else length
    if len(body) != want or want > 140:
        raise ValueError(f"User data is {len(body)} octets, length field says {want}")
    header = b""
    if first & 0x40:
        if not body or 1 + body[0] > len(body):
            raise ValueError("Broken user data header")
        header = body[: 1 + body[0]]
    group, parts, part = _concatenation(header[1:])
    if coding == 0:
        skipped = (len(header) * 8 + 6) // 7
        if skipped > length:
            raise ValueError("User data header is longer than the user data")
        fill = skipped * 7 - len(header) * 8
        text = from_septets(unpack(body[len(header) :], length - skipped, fill))
    else:
        # UnicodeDecodeError is a ValueError, so a split surrogate is refused too.
        text = body[len(header) :].decode("utf-16-be")
    return Submit(
        raw[1], number, text, bool(first & 0x20), bool(first & 0x04), group, parts, part
    )
