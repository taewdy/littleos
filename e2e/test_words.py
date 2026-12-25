"""The word check must notice a screen that does not say what a scenario claims."""

import tempfile
import unittest
from pathlib import Path
from unittest import mock

import words
from scenarios.busy_modem import FAILED, is_state
from screen import References, Screen
from test_handset import FakeHandset
from test_reading import draw
from words import Line, below, complaint


def lines(*texts):
    return [Line(text, 40 * at, 0, (0, 0)) for at, text in enumerate(texts)]


class Words(unittest.TestCase):
    def test_missing_and_forbidden_words_are_reported(self):
        home = lines("05:06", "Phone", "Hold to unlock")
        self.assertEqual(complaint(home, ("hold to unlock", "05:06"), ("Call ended",)), "")
        self.assertIn("does not say 'Call ended'", complaint(home, ("Call ended",)))
        self.assertIn("says 'Phone'", complaint(home, never=("Phone",)))

    def test_a_phrase_may_go_on_in_the_next_line(self):
        self.assertEqual(complaint(lines("sharing was", "turned off"), ("was turned off",)), "")

    def test_each_message_has_the_state_below_it(self):
        shown = lines("| Hello", "05:06 • Sent", "Next", "Not delivered. Select to try again.")
        self.assertTrue(is_state(below(shown, "Hello"), ("Sent",)))
        self.assertTrue(is_state(below(shown, "Next"), FAILED))
        self.assertFalse(is_state(below(shown, "Next"), ("Sent",)))
        self.assertFalse(is_state(below(shown, "Next"), ("Delivered",)))
        self.assertFalse(is_state(below(shown, "Hello"), FAILED))
        with self.assertRaisesRegex(AssertionError, "No line says 'Other'"):
            below(shown, "Other")

    @unittest.skipUnless(words.available(), "needs macOS")
    def test_words_are_really_read_from_pixels(self):
        found = words.read(draw(["01234567"]))
        self.assertEqual(complaint(found, ("01234567",)), "")
        self.assertIn("does not say", complaint(found, ("76543210",)))
        self.assertEqual(words.read(Screen(480, 800, bytes(480 * 800 * 3))), [])

    def test_a_second_reading_helps_only_what_is_really_there(self):
        first, second = lines("Calt ended", "Sharing is off"), lines("Call ended", "Sharing is off")
        screen = Screen(1, 1, bytes(3))
        with mock.patch.object(words, "read", side_effect=lambda _, *other: second if other else first):
            self.assertEqual(words.judge(screen, ("Call ended",)), "")
            self.assertIn("Sharing is on", words.judge(screen, ("Call ended", "Sharing is on")))
            self.assertIn("says 'Calt'", words.judge(screen, ("Call ended",), ("Calt",)))
            self.assertTrue(words.judge(screen, ("Call ended",), ("Call ended",)))

    @unittest.skipUnless(words.available(), "needs macOS")
    def test_neither_a_candidate_nor_an_approved_picture_hides_wrong_words(self):
        with tempfile.TemporaryDirectory() as folder:
            screen, root = draw(["01234567"]), Path(folder)
            for approve in (True, False):
                phone = FakeHandset(root, screen)
                references = References(root / "approved", approve)
                with self.subTest(approve=approve):
                    with self.assertRaisesRegex(AssertionError, "does not say 'Call ended'"):
                        phone.look(references, "ended", ("Call ended",), timeout=0.1)
                    self.assertNotIn("ended", references.used)
                    phone.look(references, "digits", ("01234567",), timeout=5)
                # Approve the picture under the wrong name, as a person might.
                (root / "approved/ended.png").write_bytes(screen.png())
            with self.assertRaises(ValueError):
                phone.look(references, "digits", ())
