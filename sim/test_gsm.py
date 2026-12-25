"""Codec checks taken from 3GPP TS 23.038 and 23.040 V18.0.0, not from any guest code."""

import random
import unittest
from datetime import datetime, timedelta, timezone

import gsm

KST = timezone(timedelta(hours=9))
SENT = datetime(2026, 3, 4, 5, 6, 7, tzinfo=KST)


def submit(
    first=0x01, mr=7, number=b"\x0b\x91\x28\x10\x55\x55\x10\xf0", dcs=0, udl=0, ud=b""
):
    """Hand-built SMS-SUBMIT so that the parser is not tested with its own encoder."""
    return bytes([first, mr]) + number + bytes([0, dcs, udl]) + ud


class Alphabet(unittest.TestCase):
    def test_every_septet_of_both_tables(self):
        self.assertEqual(len(gsm.BASIC), 128)
        self.assertEqual(len(set(gsm.BASIC)), 128)
        for code, char in enumerate(gsm.BASIC):
            if code != 0x1B:
                self.assertEqual(gsm.to_septets(char), [code])
                self.assertEqual(gsm.from_septets([code]), char)
        # TS 23.038 6.2.1.1, column and row of each symbol.
        table = {
            0x0A: "\f", 0x14: "^", 0x28: "{", 0x29: "}", 0x2F: "\\",
            0x3C: "[", 0x3D: "~", 0x3E: "]", 0x40: "|", 0x65: "€",
        }  # fmt: skip
        for code, char in table.items():
            self.assertEqual(gsm.to_septets(char), [0x1B, code])
            self.assertEqual(gsm.from_septets([0x1B, code]), char)

    def test_positions_that_differ_from_ascii(self):
        for char, code in {
            "@": 0, "£": 1, "$": 2, "_": 0x11, "Δ": 0x10, "¡": 0x40,
            "¿": 0x60, "à": 0x7F, "§": 0x5F, "¤": 0x24, "É": 0x1F,
        }.items():  # fmt: skip
            self.assertEqual(gsm.to_septets(char), [code])

    def test_text_outside_the_alphabet_is_refused(self):
        for char in "한`😀ç\u200b":
            self.assertIsNone(gsm.to_septets("a" + char))

    def test_unknown_escape_shows_the_basic_character(self):
        self.assertEqual(gsm.from_septets([0x1B, 0x41]), "A")
        self.assertEqual(gsm.from_septets([0x1B, 0x1B]), " ")

    def test_packing_every_length_and_fill(self):
        """Compare with the bit layout in 6.1.2.1.1: septets least significant bit first."""
        rng = random.Random(1)
        for count in range(0, 161):
            for fill in range(7):
                septets = [rng.randrange(128) for _ in range(count)]
                bits = "0" * fill + "".join(f"{s:07b}"[::-1] for s in septets)
                bits += "0" * (-len(bits) % 8)
                want = bytes(
                    int(bits[i : i + 8][::-1], 2) for i in range(0, len(bits), 8)
                )
                self.assertEqual(gsm.pack(septets, fill), want)
                self.assertEqual(gsm.unpack(want, count, fill), septets)

    def test_known_vector(self):
        self.assertEqual(
            gsm.pack(gsm.to_septets("hellohello")).hex().upper(), "E8329BFD4697D9EC37"
        )


class Addresses(unittest.TestCase):
    def test_types_and_digit_order(self):
        for number, want in {
            "+15550100": "0891" + "51551000",
            "+1555010": "0791515510F0",
            "119": "038111F9",
            "*12#": "0481" + "1A" + "B2",
            "": "0080",
        }.items():
            with self.subTest(number=number):
                self.assertEqual(gsm.address(number).hex().upper(), want)
                self.assertEqual(gsm.read_address(bytes.fromhex(want), 0)[0], number)

    def test_alphanumeric_sender(self):
        raw = gsm.address("LittleOS", alphanumeric=True)
        self.assertEqual((raw[0], raw[1]), (14, 0xD0))
        self.assertEqual(gsm.read_address(raw, 0), ("LittleOS", len(raw)))

    def test_seven_letters_do_not_grow_an_at_sign(self):
        """7 septets are 49 bits, so 13 useful semi-octets and 3 fill bits."""
        raw = gsm.address("ABCDEFG", alphanumeric=True)
        self.assertEqual(raw[0], 13)
        self.assertEqual(gsm.read_address(raw, 0)[0], "ABCDEFG")

    def test_bad_numbers(self):
        for number in ["12x", "+", "1" * 21, "++1"]:
            with self.assertRaises(ValueError):
                gsm.address(number)


class Time(unittest.TestCase):
    def test_stamp(self):
        self.assertEqual(gsm.timestamp(SENT).hex(), "62304050607063")
        west = SENT.replace(tzinfo=timezone(-timedelta(hours=9, minutes=30)))
        # 38 quarters with the sign in bit 3 of the first semi-octet.
        self.assertEqual(gsm.timestamp(west)[-1], 0x8B)


class NetworkToPhone(unittest.TestCase):
    def test_deliver_layout(self):
        (tpdu,) = gsm.deliver("+15550100", "hello", SENT)
        self.assertEqual(
            tpdu.hex().upper(), "0408915155100000006230405060706305E8329BFD06"
        )

    def test_segment_sizes_and_reassembly(self):
        cases = [
            ("a" * 160, [160]), ("a" * 161, [153, 8]), ("a" * 306, [153, 153]),
            ("a" * 307, [153, 153, 1]), ("€" * 80, [80]), ("€" * 81, [76, 5]),
            ("가" * 70, [70]), ("가" * 71, [67, 4]), ("😀" * 35, [35]),
            ("😀" * 36, [33, 3]), ("", [0]),
        ]  # fmt: skip
        for text, sizes in cases:
            with self.subTest(text=text[:1], length=len(text)):
                parts = gsm.segment(text)
                self.assertEqual([len(p) for p in parts], sizes)
                self.assertEqual("".join(parts), text)
                for tpdu in gsm.deliver("+15550100", text, SENT, reference=9):
                    # First octet, address, PID, DCS, SCTS and UDL are 17 octets here.
                    self.assertLessEqual(len(tpdu) - 17, 140)

    def test_concatenation_header(self):
        for wide, head in ((False, "050003C90201"), (True, "06080400C90201")):
            first, second = gsm.deliver(
                "+15550100", "가" * 71, SENT, reference=0xC9, wide_reference=wide
            )
            self.assertEqual(first[0], 0x44)
            self.assertEqual(first[17 : 17 + len(head) // 2].hex().upper(), head)
            self.assertEqual(second[17 + len(head) // 2 - 1], 2)

    def test_status_report_layout(self):
        raw = gsm.status_report(0x2A, "+15550100", SENT, SENT, 0x46)
        self.assertEqual(
            raw.hex().upper(), "062A0891515510006230405060706362304050607063" + "46"
        )


class PhoneToNetwork(unittest.TestCase):
    def test_plain_submit(self):
        message = gsm.parse_submit(
            submit(0x21, 7, udl=5, ud=bytes.fromhex("E8329BFD06"))
        )
        self.assertEqual(
            (message.number, message.text, message.reference, message.wants_report),
            ("+82015555010", "hello", 7, True),
        )
        self.assertEqual((message.part, message.parts, message.group), (1, 1, None))

    def test_every_validity_period_format(self):
        """TP-VPF 00 absent, 10 one octet, 01 and 11 seven octets (9.2.3.3)."""
        for bits, size in {0x00: 0, 0x10: 1, 0x08: 7, 0x18: 7}.items():
            raw = bytearray(submit(0x01 | bits, udl=5, ud=bytes.fromhex("E8329BFD06")))
            raw[12:12] = bytes(size)
            self.assertEqual(gsm.parse_submit(bytes(raw)).text, "hello")

    def test_ucs2_with_surrogates_and_header(self):
        body = bytes.fromhex("0500034D0302") + "한😀".encode("utf-16-be")
        message = gsm.parse_submit(submit(0x41, dcs=8, udl=len(body), ud=body))
        self.assertEqual(
            (message.text, message.group, message.parts, message.part),
            ("한😀", 0x4D, 3, 2),
        )

    def test_seven_bit_header_fill(self):
        # Six header octets take seven septets with one fill bit.
        body = bytes.fromhex("0500034D0201") + gsm.pack(gsm.to_septets("hi"), 1)
        message = gsm.parse_submit(submit(0x41, udl=9, ud=body))
        self.assertEqual((message.text, message.part), ("hi", 1))

    def test_malformed_input_is_refused_not_guessed(self):
        good = submit(udl=5, ud=bytes.fromhex("E8329BFD06"))
        bad = [good[:n] for n in range(len(good))]
        bad += [good + b"\0"]
        bad += [bytes([kind]) + good[1:] for kind in (0x00, 0x02, 0x03)]
        bad += [submit(dcs=8, udl=3, ud=b"\0a\0"), submit(dcs=8, udl=2, ud=b"\xd8\x3d")]
        bad += [submit(udl=161, ud=bytes(141)), submit(0x41, udl=2, ud=b"\x09\x00")]
        for raw in bad:
            with self.subTest(raw=raw.hex()), self.assertRaises(ValueError):
                gsm.parse_submit(raw)

    def test_random_octets_never_crash(self):
        rng = random.Random(2)
        for _ in range(20000):
            raw = bytes(rng.randrange(256) for _ in range(rng.randrange(40)))
            try:
                gsm.parse_submit(raw)
            except ValueError:
                pass


if __name__ == "__main__":
    unittest.main()
