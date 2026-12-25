"""Reads the words on a screen with the text recognition of macOS.

A picture comparison only shows that a screen is the approved one. This shows that it
says what the scenario claims, so that a wrong picture cannot be approved unnoticed.
It knows nothing about the phone's fonts or wording. Other systems lack it, and there
the runner says that no words were checked.
"""

import json
import shutil
import subprocess
import tempfile
from dataclasses import dataclass
from pathlib import Path

from screen import Screen

TOOL = "/usr/bin/osascript"
# With English first it cannot read a Korean screen. With Korean first it reads both,
# but sometimes takes one Latin letter for another.
BOTH, ENGLISH_FIRST = "ko-KR,en-US", "en-US,ko-KR"
# Prints [[text, top, left, middle], ...] in pixels, for the picture and its size.
SCRIPT = """
ObjC.import('Vision')
function run([path, width, height, languages]) {
  const request = $.VNRecognizeTextRequest.alloc.init
  request.recognitionLevel = 0
  request.usesLanguageCorrection = false
  request.recognitionLanguages = $(languages.split(','))
  const url = $.NSURL.fileURLWithPath(path)
  const handler = $.VNImageRequestHandler.alloc.initWithURLOptions(url, $({}))
  if (!handler.performRequestsError($([request]), null)) throw new Error('not readable')
  const found = []
  for (let i = 0; i < request.results.count; i++) {
    const one = request.results.objectAtIndex(i), box = one.boundingBox
    const text = ObjC.unwrap(one.topCandidates(1).objectAtIndex(0).string)
    const top = (1 - box.origin.y - box.size.height) * height
    const left = box.origin.x * width
    const middle = [left + box.size.width * width / 2, top + box.size.height * height / 2]
    found.push([text, Math.round(top), Math.round(left), middle.map(Math.round)])
  }
  return JSON.stringify(found)
}
"""


@dataclass(frozen=True)
class Line:
    text: str
    top: int
    left: int
    middle: tuple[int, int]


def available() -> bool:
    return shutil.which(TOOL) is not None


def read(screen: Screen, languages=BOTH) -> list[Line]:
    """Every piece of text, from top to bottom."""
    with tempfile.TemporaryDirectory() as folder:
        picture = Path(folder) / "screen.png"
        picture.write_bytes(screen.png())
        done = subprocess.run(
            [TOOL, "-l", "JavaScript", "-e", SCRIPT, picture,
             str(screen.width), str(screen.height), languages],
            capture_output=True, text=True, timeout=60,
        )  # fmt: skip
    if done.returncode:
        raise RuntimeError(f"Text recognition failed: {done.stderr.strip()}")
    lines = [Line(*found) for found in json.loads(done.stdout)]
    return sorted(lines, key=lambda line: (line.top, line.left))


def judge(screen: Screen, says=(), never=()) -> str:
    """What is wrong with the words of a screen, or nothing.

    Recognition may take one letter for another, such as "Calt ended". A phrase that
    is missing gets a second reading, but has to be there exactly in one of the two.
    Words that must not be there are looked for in every reading.
    """
    first = read(screen)
    missing = [phrase for phrase in says if complaint(first, (phrase,))]
    if missing and not complaint(first, (), never):
        if not complaint(read(screen, ENGLISH_FIRST), missing, never):
            return ""
    return complaint(first, says, never)


def plain(text: str) -> str:
    """Without what recognition is unsure about: case, spaces, kinds of apostrophe."""
    return "".join(text.casefold().replace("’", "'").replace("‘", "'").split())


def complaint(lines: list[Line], says=(), never=()) -> str:
    """What is wrong with the words, or nothing."""
    text = plain("".join(line.text for line in lines))
    problems = [f"does not say {want!r}" for want in says if plain(want) not in text]
    problems += [f"says {bad!r}" for bad in never if plain(bad) in text]
    if not problems:
        return ""
    return f"The screen {' and '.join(problems)}. It says {[line.text for line in lines]}"


def below(lines: list[Line], text: str) -> str:
    """The next line under the one that says exactly this, such as a message's state."""

    def letters(text):
        # The edge of a bubble may be read as a stroke beside the text.
        return "".join(c for c in plain(text) if c.isalnum())

    for at, line in enumerate(lines):
        if letters(line.text) == letters(text):
            under = [other for other in lines[at + 1 :] if other.top > line.top + 15]
            return under[0].text if under else ""
    raise AssertionError(f"No line says {text!r}, only {[line.text for line in lines]}")
