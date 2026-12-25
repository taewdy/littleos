"""AT dialogue checks from 3GPP TS 27.007 V18.6.0 and TS 27.005 V18.0.0."""

import random
import unittest

import gsm
from modem import Modem, Refused

NUMBER = "+15550100"


class Bench(unittest.TestCase):
    """A terminal with a clock that only moves when told to."""

    def setUp(self):
        self.now = 1000.0
        self.modem = Modem(clock=lambda: self.now)
        self.modem.connected()

    def read(self):
        return self.modem.take_output().decode("latin-1")

    def at(self, command):
        self.modem.feed(command.encode() + b"\r")
        return self.read()

    def ready(self, *extra):
        for command in ["ATE0", "AT+CMEE=1", "AT+CREG=1", "AT+CLIP=1", "AT+CMGF=0",
                        "AT+CSMS=1", "AT+CNMI=2,2,0,1,0", "AT+CCWA=1", *extra]:  # fmt: skip
            self.assertTrue(self.at(command).endswith("\r\nOK\r\n"), command)
        if not self.modem.echo:
            self.read()

    def wait(self, seconds):
        self.now += seconds
        self.modem.tick()
        return self.read()

    def kinds(self):
        return [event.kind for event in self.modem.record.events]

    def last(self, kind):
        return [e for e in self.modem.record.events if e.kind == kind][-1]

    def submit(self, text="hi", report=True, header=b"", first=0x01):
        septets = gsm.to_septets(text)
        first |= 0x20 if report else 0
        first |= 0x40 if header else 0
        if septets is None or header:
            body, coding = header + text.encode("utf-16-be"), 8
            length = len(body)
        else:
            body, coding, length = gsm.pack(septets), 0, len(septets)
        tpdu = bytes([first, 3]) + gsm.address(NUMBER)
        tpdu += bytes([0, coding, length]) + body
        self.assertEqual(self.at(f"AT+CMGS={len(tpdu)}"), "\r\n> ")
        self.modem.feed(b"00" + tpdu.hex().upper().encode() + b"\x1a")
        return self.read()


class Commands(Bench):
    def test_echo_is_on_until_disabled(self):
        self.assertEqual(self.at("AT"), "AT\r\r\nOK\r\n")
        self.assertEqual(self.at("ATE0"), "ATE0\r\r\nOK\r\n")
        self.assertEqual(self.at("AT"), "\r\nOK\r\n")

    def test_unknown_commands_fail_and_are_recorded(self):
        self.ready()
        for command in ["AT+NOPE", "AT+CREG=9", "AT+CMGF=2", "ATQ", "AT+CNMI=9"]:
            self.assertRegex(self.at(command), r"ERROR(: \d+)?\r\n$")
        unknown = self.modem.record.find("unknown_command")
        self.assertEqual([event.text for event in unknown], ["AT+NOPE", "ATQ"])

    def test_error_format_follows_cmee(self):
        self.at("ATE0")
        self.modem.sim_ready = False
        self.assertEqual(self.at("AT+CPIN?"), "\r\nERROR\r\n")
        self.at("AT+CMEE=1")
        self.assertEqual(self.at("AT+CPIN?"), "\r\n+CME ERROR: 10\r\n")

    def test_status_queries(self):
        self.ready()
        self.assertEqual(self.at("AT+CPIN?"), "\r\n+CPIN: READY\r\n\r\nOK\r\n")
        self.assertEqual(self.at("AT+CREG?"), "\r\n+CREG: 1,1\r\n\r\nOK\r\n")
        self.modem.set_signal(17)
        self.assertEqual(self.at("AT+CSQ"), "\r\n+CSQ: 17,99\r\n\r\nOK\r\n")

    def test_chained_commands_give_one_result(self):
        self.ready()
        self.assertEqual(
            self.at("AT+CREG?;+CSQ").count("OK"), 1
        )
        self.assertEqual(self.at("ATE0V1"), "\r\nOK\r\n")

    def test_input_may_arrive_byte_by_byte(self):
        for byte in b"at+cpin?\r":
            self.modem.feed(bytes([byte]))
        self.assertIn("+CPIN: READY", self.read())

    def test_noise_and_endless_lines_do_not_break_the_modem(self):
        rng = random.Random(3)
        self.modem.feed(bytes(rng.randrange(256) for _ in range(50000)))
        self.modem.feed(b"\x1b\r")
        self.read()
        self.modem.connected()
        self.assertIn("OK", self.at("AT"))

    def test_settings_reset_with_the_link(self):
        self.ready()
        self.modem.disconnected()
        self.modem.connected()
        self.assertEqual(self.at("AT"), "AT\r\r\nOK\r\n")
        self.assertIn("+CREG: 0,1", self.at("AT+CREG?"))


    def test_escape_before_a_probe(self):
        """modem.md: ESC cancels a half-entered PDU and is ignored at other times."""
        self.at("ATE0")
        self.assertIn("+CSQ: 20,99", self.at("\x1bAT+CSQ"))
        self.assertEqual(self.at("AT+CMGS=20"), "\r\n> ")
        self.modem.feed(b"0001")
        out = self.at("\x1bAT+CSQ")
        self.assertTrue(out.startswith("\r\nOK\r\n\r\n+CSQ:"), out)

    def test_position(self):
        self.at("ATE0")
        self.assertEqual(self.at("AT+LGNSS?"), "\r\n+LGNSS: 0\r\n\r\nOK\r\n")
        for fix, line in {
            (-33.8568, 151.2153, 12, 1766620800):
                "1,-33.856800,151.215300,12,1766620800",
            (0, -0.0000001, 0, 0): "1,0.000000,0.000000,0,0",
            (-90, 180, 4294967295, 1): "1,-90.000000,180.000000,4294967295,1",
        }.items():  # fmt: skip
            self.modem.set_position(*fix)
            self.assertIn(f"+LGNSS: {line}\r\n", self.at("AT+LGNSS?"))
        for bad in [(91, 0, 1, 1), (0, 181, 1, 1), (0, 0, -1, 1), (0, 0, 1, -1)]:
            with self.assertRaises(Refused):
                self.modem.set_position(*bad)
        self.modem.lose_position()
        self.assertIn("+LGNSS: 0\r\n", self.at("AT+LGNSS?"))
        self.modem.receiver_present = False
        self.assertRegex(self.at("AT+LGNSS?"), r"^\r\n(\+CME )?ERROR")

    def test_message_service_reply_with_and_without_broadcast(self):
        self.at("ATE0")
        for broadcast in (0, 1):
            self.modem.broadcast = broadcast
            self.assertIn(f"+CSMS: 1,1,{broadcast}\r\n", self.at("AT+CSMS=1"))

    def test_whole_start_sequence_of_modem_md(self):
        for command, want in {
            "\x1bAT+CSQ": "+CSQ: ", "ATE0": "", "AT+CMEE=1": "",
            "AT+CPIN?": "+CPIN: READY", "AT+CMGF=0": "",
            "AT+CSMS=1": "+CSMS: 1,1,1", "AT+CNMI=2,2,0,1,0": "",
            "AT+CLIP=1": "", "AT+CCWA=1": "", "AT+CREG=1": "",
            "AT+CREG?": "+CREG: 1,1", "AT+CLCC": "",
        }.items():  # fmt: skip
            out = self.at(command)
            self.assertIn(want, out)
            self.assertTrue(out.endswith("\r\nOK\r\n"), command)
            self.assertEqual(out.count("OK\r\n"), 1)


class Calls(Bench):
    def setUp(self):
        super().setUp()
        self.ready()

    def test_outgoing_answered_then_ended_by_phone(self):
        self.modem.on_dial("answer", after=5)
        # TS 27.007 6.2: with a semicolon the TA returns to command state at once.
        self.assertEqual(self.at(f"ATD{NUMBER};"), "\r\nOK\r\n")
        self.assertIn(f'+CLCC: 1,0,2,0,0,"{NUMBER}",145', self.at("AT+CLCC"))
        self.wait(1)
        self.assertIn("+CLCC: 1,0,3,", self.at("AT+CLCC"))
        self.wait(5)
        self.assertIn("+CLCC: 1,0,0,", self.at("AT+CLCC"))
        self.assertEqual(self.at("AT+VTS=5"), "\r\nOK\r\n")
        self.assertEqual(self.at("AT+CHUP"), "\r\nOK\r\n")
        self.assertEqual(self.at("AT+CLCC"), "\r\nOK\r\n")
        self.assertEqual(self.last("dialed").number, NUMBER)
        self.assertEqual(self.last("tone").digit, "5")
        self.assertEqual(self.last("ended_by_phone").state, "active")

    def test_every_outgoing_failure(self):
        for plan, line in {
            "busy": "BUSY", "refuse": "NO CARRIER", "ignore": "NO ANSWER",
        }.items():  # fmt: skip
            with self.subTest(plan=plan):
                self.modem.on_dial(plan, after=2)
                self.at("ATD123;")
                self.assertEqual(self.wait(1), "")
                self.assertEqual(self.wait(120), f"\r\n{line}\r\n")
                self.assertEqual(self.at("AT+CLCC"), "\r\nOK\r\n")

    def test_dial_without_network(self):
        self.modem.drop_network()
        self.read()
        self.assertEqual(self.at("ATD123;"), "\r\n+CME ERROR: 30\r\n")
        self.at("AT+CMEE=0")
        self.assertEqual(self.at("ATD123;"), "\r\nNO CARRIER\r\n")

    def test_data_call_and_bad_dial_strings_are_refused(self):
        for command in ["ATD123", "ATD;", "ATD12x4;"]:
            self.assertRegex(self.at(command), "ERROR|NO CARRIER")
        self.assertNotIn("dialed", self.kinds())

    def test_incoming_answered_and_ended_by_network(self):
        self.modem.ring(NUMBER)
        ring = f'\r\nRING\r\n\r\n+CLIP: "{NUMBER}",145\r\n'
        self.assertEqual(self.read(), ring)
        self.assertEqual(self.wait(2.9), "")
        self.assertEqual(self.wait(0.2), ring)
        self.assertIn(f'+CLCC: 1,1,4,0,0,"{NUMBER}",145', self.at("AT+CLCC"))
        self.assertEqual(self.at("ATA"), "\r\nOK\r\n")
        self.assertEqual(self.wait(30), "")
        self.modem.hang_up()
        self.assertEqual(self.read(), "\r\nNO CARRIER\r\n")
        self.assertIn("answered_by_phone", self.kinds())

    def test_incoming_rejected(self):
        for command in ["AT+CHUP", "ATH"]:
            self.modem.ring(NUMBER)
            self.read()
            self.assertEqual(self.at(command), "\r\nOK\r\n")
            self.assertEqual(self.wait(10), "")
            self.assertEqual(self.last("rejected_by_phone").number, NUMBER)

    def test_withheld_number_has_both_allowed_shapes(self):
        self.modem.ring()
        self.assertEqual(self.read(), '\r\nRING\r\n\r\n+CLIP: "",128,,,,1\r\n')
        self.assertIn('+CLCC: 1,1,4,0,0,"",128,,,1', self.at("AT+CLCC"))
        self.at("ATH")
        self.modem.ring(None, silent_clip=True)
        self.assertEqual(self.read(), "\r\nRING\r\n")

    def test_caller_gives_up_with_and_without_a_result_code(self):
        self.modem.ring(NUMBER)
        self.read()
        self.modem.hang_up()
        self.assertEqual(self.read(), "\r\nNO CARRIER\r\n")
        self.modem.ring(NUMBER)
        self.read()
        self.modem.hang_up(silent=True)
        self.assertEqual(self.wait(20), "")
        self.assertEqual(self.at("AT+CLCC"), "\r\nOK\r\n")

    def test_network_loss_ends_a_call(self):
        self.modem.ring(NUMBER)
        self.at("ATA")
        self.modem.drop_network()
        self.assertEqual(self.read(), "\r\n+CREG: 2\r\n\r\nNO CARRIER\r\n")
        self.assertIn("+CSQ: 99,99", self.at("AT+CSQ"))
        self.modem.restore_network()
        self.assertEqual(self.read(), "\r\n+CREG: 1\r\n")

    def test_the_other_party_cannot_do_the_impossible(self):
        for action in [self.modem.hang_up, self.modem.answer]:
            with self.assertRaises(Refused):
                action()
        self.modem.ring(NUMBER)
        with self.assertRaises(Refused):
            self.modem.ring(NUMBER)
        self.modem.hang_up()
        self.modem.drop_network()
        with self.assertRaises(Refused):
            self.modem.ring(NUMBER)

    def test_network_loss_in_either_order(self):
        self.modem.ring(NUMBER)
        self.at("ATA")
        self.modem.drop_network(call_first=True)
        self.assertEqual(self.read(), "\r\nNO CARRIER\r\n\r\n+CREG: 2\r\n")

    def test_failure_before_alerting(self):
        self.modem.on_dial("fail")
        self.at("ATD123;")
        self.assertIn("+CLCC: 1,0,2,", self.at("AT+CLCC"))
        self.assertEqual(self.wait(30), "\r\nNO CARRIER\r\n")
        self.assertEqual(self.last("released").state, "dialing")

    def test_second_call_is_waiting_and_can_be_rejected(self):
        """TS 27.007 7.12 has a comma after the class; modem.md leaves it out."""
        self.modem.ring(NUMBER)
        self.at("ATA")
        for short, tail in ((False, "1,"), (True, "1")):
            with self.subTest(short=short):
                self.modem.short_ccwa = short
                self.modem.ring("+15550101")
                self.assertEqual(
                    self.read(), f'\r\n+CCWA: "+15550101",145,{tail}\r\n'
                )
                calls = self.at("AT+CLCC")
                self.assertIn(f'+CLCC: 1,1,0,0,0,"{NUMBER}",145', calls)
                self.assertIn('+CLCC: 2,1,5,0,0,"+15550101",145', calls)
                self.assertEqual(self.at("AT+CHLD=0"), "\r\nOK\r\n")
                self.assertEqual(self.last("waiting_rejected").number, "+15550101")
                self.assertNotIn("+CLCC: 2", self.at("AT+CLCC"))
                self.assertIn("+CLCC: 1,1,0", self.at("AT+CLCC"))
        self.assertRegex(self.at("AT+CHLD=0"), "ERROR")
        self.assertRegex(self.at("AT+CHLD=1"), "ERROR")

    def test_waiting_call_rings_after_the_first_ends(self):
        self.modem.ring(NUMBER)
        self.at("ATA")
        self.modem.ring()
        self.assertEqual(self.read(), '\r\n+CCWA: "",128,1,,1\r\n')
        self.at("AT+CHUP")
        self.assertIn("RING", self.wait(1))
        self.assertIn("+CLCC: 1,1,4", self.at("AT+CLCC"))

    def test_waiting_caller_gives_up(self):
        self.modem.ring(NUMBER)
        self.at("ATA")
        self.modem.ring("+15550101")
        self.read()
        self.modem.hang_up_waiting()
        self.assertEqual(self.read(), "")
        self.assertNotIn("+CLCC: 2", self.at("AT+CLCC"))

    def test_second_call_is_busy_without_call_waiting(self):
        self.at("AT+CCWA=0")
        self.modem.ring(NUMBER)
        self.at("ATA")
        with self.assertRaises(Refused):
            self.modem.ring("+15550101")

    def test_call_collision(self):
        self.modem.on_dial("collide", caller="+15550101")
        out = self.at("ATD123;")
        self.assertLess(out.index("RING"), out.index("NO CARRIER"))
        self.assertIn('+CLCC: 1,1,4,0,0,"+15550101"', self.at("AT+CLCC"))
        self.assertNotIn("dialed", self.kinds())

    def test_emergency_call_without_sim_or_registration(self):
        """Limited service carries emergency calls only; no coverage carries none."""
        self.modem.sim_ready = False
        self.assertEqual(self.at("ATD112;"), "\r\nOK\r\n")
        self.at("AT+CHUP")
        self.assertIn("+CME ERROR", self.at("ATD123;"))
        self.modem.sim_ready = True
        self.modem.drop_network("denied")
        self.read()
        self.assertEqual(self.at("ATD112;"), "\r\nOK\r\n")
        self.at("AT+CHUP")
        self.modem.drop_network("searching")
        self.read()
        self.assertIn("+CME ERROR: 30", self.at("ATD112;"))

    def test_every_dial_attempt_is_recorded_whatever_the_outcome(self):
        """The network decides, so a phone that blocks a call itself is noticed."""
        states = [("no sim", False, "home"), ("denied", True, "denied"),
                  ("no service", True, "searching")]  # fmt: skip
        for name, sim, registration in states:
            self.modem.sim_ready, self.modem.registration = sim, registration
            for number in ["000", "112", "119", "5550100"]:
                with self.subTest(state=name, number=number):
                    mark = self.modem.record.mark()
                    out = self.at(f"ATD{number};")
                    (attempt,) = self.modem.record.find("dial_attempt", mark)
                    self.assertEqual(attempt.number, number)
                    carried = number != "5550100" and name != "no service"
                    self.assertEqual("OK" in out, carried)
                    self.at("AT+CHUP")

    def test_registered_for_sms_only(self):
        for state, code in (("sms_only", 6), ("sms_only_roaming", 7)):
            with self.subTest(state=state):
                self.modem.restore_network(state)
                self.assertEqual(self.read(), f"\r\n+CREG: {code}\r\n")
                self.assertIn("+CSQ: 20,", self.at("AT+CSQ"))
                self.assertIn("+CME ERROR: 30", self.at("ATD5550100;"))
                with self.assertRaises(Refused):
                    self.modem.ring(NUMBER)
                self.modem.deliver_sms(NUMBER, "still works")
                self.assertIn("+CMT:", self.read())
                self.at("AT+CNMA=1")

    def test_answer_without_a_call(self):
        self.assertEqual(self.at("ATA"), "\r\nNO CARRIER\r\n")

    def test_emergency_numbers_stay_in_the_simulator(self):
        self.at("ATD112;")
        self.assertTrue(self.last("dialed").emergency)


class IncomingMessages(Bench):
    def test_one_unacknowledged_message_at_a_time(self):
        self.ready()
        self.modem.deliver_sms(NUMBER, "one")
        self.modem.deliver_sms(NUMBER, "two")
        first = self.read()
        self.assertEqual(first.count("+CMT:"), 1)
        head, pdu = first.strip().split("\r\n")
        raw = bytes.fromhex(pdu)
        self.assertEqual(head, f"+CMT: ,{len(raw) - 1 - raw[0]}")
        self.assertEqual(self.at("AT+CNMA").count("+CMT:"), 1)
        self.assertEqual(self.at("AT+CNMA"), "\r\nOK\r\n")
        self.assertEqual(self.at("AT+CNMA"), "\r\n+CMS ERROR: 340\r\n")
        self.assertEqual(self.kinds().count("sms_acknowledged"), 2)

    def test_unacknowledged_message_disables_routing_and_returns(self):
        self.ready()
        self.modem.deliver_sms(NUMBER, "one")
        self.read()
        self.assertEqual(self.wait(60), "")
        self.assertIn("sms_unacknowledged", self.kinds())
        self.assertIn("+CNMI: 2,0,0,0,0", self.at("AT+CNMI?"))
        self.assertIn("+CMT:", self.at("AT+CNMI=2,2,0,1,0"))

    def test_power_loss_before_acknowledgement_delivers_again(self):
        self.ready()
        self.modem.deliver_sms(NUMBER, "one")
        first = self.read()
        self.modem.disconnected()
        self.modem.connected()
        for command in ["ATE0", "AT+CSMS=1"]:
            self.at(command)
        self.assertIn(first.strip(), self.at("AT+CNMI=2,2,0,1,0"))
        self.at("AT+CNMA")
        self.assertEqual(self.kinds().count("sms_acknowledged"), 1)

    def test_negative_acknowledgement_is_retried(self):
        self.ready()
        self.modem.deliver_sms(NUMBER, "one")
        self.read()
        self.assertEqual(self.at("AT+CNMA=2"), "\r\nOK\r\n")
        self.assertIn("sms_refused", self.kinds())
        self.assertIn("+CMT:", self.wait(60))

    def test_stored_route(self):
        self.at("ATE0")
        self.at("AT+CNMI=2,1,0,0,0")
        self.modem.deliver_sms(NUMBER, "hello")
        self.assertEqual(self.read(), '\r\n+CMTI: "ME",1\r\n')
        self.assertRegex(
            self.at("AT+CMGR=1"), r"\r\n\+CMGR: 0,,22\r\n[0-9A-F]+\r\n\r\nOK\r\n"
        )
        self.assertIn("+CMGL: 1,1,,22", self.at("AT+CMGL=4"))
        self.assertEqual(self.at("AT+CMGD=1"), "\r\nOK\r\n")
        self.assertIn("+CMS ERROR: 321", self.at("AT+CMGR=1"))

    def test_nothing_is_pushed_without_cnmi(self):
        self.at("ATE0")
        self.modem.deliver_sms(NUMBER, "hello")
        self.assertEqual(self.wait(10), "")

    def test_parts_can_be_reordered_repeated_and_lost(self):
        self.ready()
        self.modem.deliver_sms(NUMBER, "가" * 150, parts=[3, 1, 1])
        seen = []
        out = self.read()
        while "+CMT:" in out:
            raw = bytes.fromhex(out.strip().split("\r\n")[-1])
            tpdu = raw[1 + raw[0] :]
            seen.append(tpdu[17 + 5])
            self.assertEqual(tpdu[17 + 4], 3)
            out = self.at("AT+CNMA")
        self.assertEqual(seen, [3, 1, 1])
        with self.assertRaises(Refused):
            self.modem.deliver_sms(NUMBER, "short", parts=[2])

    def test_message_does_not_interrupt_a_pdu_prompt(self):
        self.ready()
        self.assertEqual(self.at("AT+CMGS=10"), "\r\n> ")
        self.modem.deliver_sms(NUMBER, "one")
        self.modem.ring(NUMBER)
        self.assertEqual(self.read(), "")
        self.modem.feed(b"\x1b")
        out = self.read()
        self.assertTrue(out.startswith("\r\nOK\r\n"))
        self.assertIn("+CMT:", out)
        self.assertIn("RING", out)

    def test_named_sender_is_alphanumeric_on_the_wire(self):
        """TS 23.040 9.1.2.5: type of number 101, GSM 7-bit, no digits to reply to."""
        self.ready()
        for name in ["LittleBank", "A", "ABCDEFG", "Bank 24", "12345678901x"[:11]]:
            with self.subTest(name=name):
                self.modem.deliver_sms(name, "Code 1234", named=True)
                raw = bytes.fromhex(self.read().strip().split("\r\n")[-1])
                tpdu = raw[1 + raw[0] :]
                self.assertEqual(tpdu[2], 0xD0)
                self.assertEqual(gsm.read_address(tpdu, 1)[0], name)
                self.at("AT+CNMA")
                self.assertEqual(self.last("sms_acknowledged").number, name)

    def test_names_need_to_be_requested_and_fit(self):
        self.ready()
        for name, named in [("LittleBank", False), ("TwelveLetter", True),
                            ("은행", True), ("", True)]:  # fmt: skip
            with self.subTest(name=name), self.assertRaises(Refused):
                self.modem.deliver_sms(name, "x", named=named)
        self.assertEqual(self.read(), "")

    def test_message_longer_than_600_characters(self):
        """Every part arrives once, in full, each after the previous acknowledgement."""
        self.ready()
        for char, limit in (("a", 153), ("가", 67)):
            text = "".join(f"{i:04d}{char}" for i in range(300))
            with self.subTest(char=char):
                mark = self.modem.record.mark()
                ids = self.modem.deliver_sms(NUMBER, text)
                self.assertEqual(len(ids), -(-len(text) // limit))
                whole, out = "", self.read()
                for index in range(1, len(ids) + 1):
                    self.assertEqual(out.count("+CMT:"), 1)
                    self.assertEqual(
                        len(self.modem.record.find("sms_acknowledged", mark)), index - 1
                    )
                    raw = bytes.fromhex(out.strip().split("\r\n")[-1])
                    tpdu = raw[1 + raw[0] :]
                    self.assertEqual(tpdu[17 + 4 : 17 + 6], bytes([len(ids), index]))
                    if tpdu[8] == 8:
                        whole += tpdu[17 + 6 :].decode("utf-16-be")
                    else:
                        septets = gsm.unpack(tpdu[17 + 6 :], tpdu[16] - 7, 1)
                        whole += gsm.from_septets(septets)
                    out = self.at("AT+CNMA")
                self.assertEqual(whole, text)
                done = self.modem.record.find("sms_acknowledged", mark)
                self.assertEqual([event.id for event in done], ids)

    def test_power_loss_mid_message_repeats_only_unacknowledged_parts(self):
        self.ready()
        ids = self.modem.deliver_sms(NUMBER, "가" * 650)
        self.read()
        for _ in range(4):
            self.at("AT+CNMA")
        self.modem.disconnected()
        self.modem.connected()
        self.at("ATE0")
        self.at("AT+CSMS=1")
        out = self.at("AT+CNMI=2,2,0,1,0")
        while "+CMT:" in out:
            out = self.at("AT+CNMA")
        done = self.modem.record.find("sms_acknowledged")
        self.assertEqual([event.id for event in done], ids)


class OutgoingMessages(Bench):
    def setUp(self):
        super().setUp()
        self.ready()

    def test_accepted_with_report(self):
        self.modem.on_send("accept", report="delivered", report_after=3)
        out = self.submit("hi")
        self.assertRegex(out, r"^\r\n\+CMGS: \d+\r\n\r\nOK\r\n$")
        reference = int(out.split()[1])
        self.assertNotEqual(reference, 3, "the modem assigns TP-MR, not the phone")
        self.assertEqual(self.wait(1), "")
        head, pdu = self.wait(3).strip().split("\r\n")
        raw = bytes.fromhex(pdu)
        tpdu = raw[1 + raw[0] :]
        self.assertEqual(head, f"+CDS: {len(tpdu)}")
        self.assertEqual((tpdu[0], tpdu[1], tpdu[-1]), (6, reference, 0))
        self.assertEqual(self.at("AT+CNMA"), "\r\nOK\r\n")
        self.assertEqual(self.last("sms_sent").text, "hi")
        self.assertIn("report_acknowledged", self.kinds())

    def test_report_choices(self):
        self.modem.on_send("accept", report=None)
        self.submit()
        self.assertEqual(self.wait(500), "")
        self.modem.on_send("accept", report="failed")
        self.submit()
        self.assertTrue(self.wait(5).strip().endswith("46"))
        self.at("AT+CNMA")
        self.modem.on_send("accept", report="hold")
        self.submit()
        self.assertEqual(self.wait(500), "")
        self.modem.release_reports(0x30)
        self.assertTrue(self.read().strip().endswith("30"))

    def test_no_report_unless_requested(self):
        self.modem.on_send("accept", report="delivered")
        self.submit(report=False)
        self.assertEqual(self.wait(500), "")

    def test_rejected_and_unanswered(self):
        self.modem.on_send("reject", code=38)
        self.assertEqual(self.submit(), "\r\n+CMS ERROR: 38\r\n")
        self.modem.on_send("ignore")
        self.assertEqual(self.submit(), "")
        self.assertEqual(self.wait(500), "")
        self.assertNotIn("sms_sent", self.kinds())
        self.modem.drop_network()
        self.read()
        self.assertEqual(self.submit(), "\r\n+CMS ERROR: 331\r\n")

    def test_length_must_match(self):
        self.at("AT+CMGS=9")
        self.modem.feed(b"0001\x1a")
        self.assertEqual(self.read(), "\r\n+CMS ERROR: 304\r\n")
        self.assertIn("bad_pdu", self.kinds())

    def test_multipart_is_reassembled_for_assertions(self):
        for part, text in ((2, "둘"), (1, "하나")):
            self.submit(text, header=bytes([5, 0, 3, 77, 2, part]))
        self.assertEqual(self.last("sms_sent").text, "하나둘")
        self.assertEqual(self.last("sms_sent").parts, 2)
        self.assertEqual(self.kinds().count("sms_sent"), 1)

    def test_retry_of_one_part_is_not_a_second_message(self):
        header = bytes([5, 0, 3, 77, 2, 1])
        self.submit("a", header=header)
        self.submit("a", header=header)
        self.assertNotIn("sms_sent", self.kinds())


class Record(unittest.TestCase):
    def test_wait_matches_fields_and_times_out(self):
        modem = Modem()
        modem.record.add("dialed", number="1")
        mark = modem.record.mark()
        self.assertEqual(modem.record.wait("dialed", 0, number="1").number, "1")
        with self.assertRaisesRegex(AssertionError, "number='2'"):
            modem.record.wait("dialed", 0, number="2")
        with self.assertRaises(AssertionError):
            modem.record.wait("dialed", 0, since=mark)
        with self.assertRaises(AssertionError):
            modem.record.never("dialed", 0)
        modem.record.never("dialed", 0, since=mark)


class SlowAndStubborn(Bench):
    """Things real modems do that a prompt and polite one never shows."""

    def setUp(self):
        super().setUp()
        self.ready("ATE0")
        self.modem.on_send(report=None)
        self.pdu = b"00" + (
            bytes([1, 3]) + gsm.address(NUMBER) + bytes([0, 0, 2])
            + gsm.pack(gsm.to_septets("hi"))
        ).hex().encode()  # fmt: skip
        self.length = len(self.pdu) // 2 - 1

    def test_late_prompt_and_late_result(self):
        self.modem.prompt_delay, self.modem.result_delay = 3, 70
        self.assertEqual(self.at(f"AT+CMGS={self.length}"), "")
        self.assertEqual(self.wait(2.9), "")
        self.assertEqual(self.wait(0.2), "\r\n> ")
        self.modem.feed(self.pdu + b"\x1a")
        self.assertEqual(self.read(), "")
        self.assertEqual(self.last("sms_submitted").text, "hi")
        self.assertFalse("sms_sent" in self.kinds())
        self.assertEqual(self.wait(69), "")
        self.assertEqual(self.wait(2), "\r\n+CMGS: 200\r\n\r\nOK\r\n")
        self.assertIn("sms_sent", self.kinds())

    def test_other_commands_are_answered_meanwhile_unless_silent(self):
        self.modem.result_delay = 10
        self.at(f"AT+CMGS={self.length}")
        self.modem.feed(self.pdu + b"\x1a")
        self.assertIn("OK", self.at("AT+CSQ"))

    def test_silent_until_the_result(self):
        self.modem.result_delay, self.modem.silent_while_sending = 10, True
        self.at(f"AT+CMGS={self.length}")
        self.modem.feed(self.pdu + b"\x1a")
        self.read()
        self.assertEqual(self.at("ATD000;"), "")
        self.assertEqual(self.last("held_input").text, "ATD000;\r")
        self.assertNotIn("dial_attempt", self.kinds())
        # Calls still come in: only answers to commands wait.
        self.modem.ring(NUMBER)
        self.assertIn("RING", self.read())
        self.modem.hang_up()
        self.read()
        self.assertRegex(self.wait(10), r"(?s)CMGS: 200.*OK.*OK")
        self.assertEqual(self.last("dial_attempt").number, "000")

    def test_silent_before_the_prompt_takes_early_bytes_as_the_message(self):
        """A serial line has no notion of what the bytes were meant for."""
        self.modem.prompt_delay, self.modem.silent_while_sending = 5, True
        self.at(f"AT+CMGS={self.length}")
        self.assertEqual(self.at("ATD000;"), "")
        self.assertEqual(self.wait(5), "\r\n> ")
        self.assertNotIn("dial_attempt", self.kinds())
        self.modem.feed(b"\x1bATD000;\r")
        self.assertEqual(self.last("dial_attempt").number, "000")
        self.assertNotIn("sms_submitted", self.kinds())

    def test_silence_ends_with_the_link(self):
        self.modem.result_delay, self.modem.silent_while_sending = 10, True
        self.at(f"AT+CMGS={self.length}")
        self.modem.feed(self.pdu + b"\x1a")
        self.modem.disconnected()
        self.modem.connected()
        self.at("ATE0")
        self.assertIn("OK", self.at("AT"))
        self.assertNotIn("CMGS: ", self.wait(20))

    def test_hanging_up_can_fail_with_the_call_still_up(self):
        self.modem.ring(NUMBER)
        self.at("ATA")
        self.modem.refuse_hang_up = 2
        for command in ("AT+CHUP", "ATH"):
            self.assertRegex(self.at(command), "ERROR")
            self.assertEqual(self.modem.call.state, "active")
        self.assertNotIn("ended_by_phone", self.kinds())
        self.assertIn("OK", self.at("AT+CHUP"))
        self.assertIsNone(self.modem.call)
        self.assertEqual(self.kinds().count("hang_up_refused"), 2)

    def test_identity_of_the_sim(self):
        """27.007 5.6: digits without a prefix. The number is from a test network."""
        self.assertEqual(self.at("AT+CIMI"), "\r\n001010000000001\r\n\r\nOK\r\n")
        self.modem.sim_ready = False
        self.assertIn("+CME ERROR: 10", self.at("AT+CIMI"))


if __name__ == "__main__":
    unittest.main()
