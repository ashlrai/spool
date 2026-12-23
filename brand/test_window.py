"""The window of the download: its picture and the file that arranges it."""
from pathlib import Path
import plistlib
import re
import struct
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import draw  # noqa: E402
import window  # noqa: E402


def records(file):
    """Read an arrangement the way that Finder does, from the head of the file to its records."""
    word = lambda at: struct.unpack_from(">I", file, at)[0]
    book = 4 + word(8)
    place = lambda number: 4 + (word(book + 8 + 4 * number) & ~31)
    names = book + 8 + 256 * 4
    assert file[4:8] == b"Bud1" and file[names + 4:names + 9] == b"\x04DSDB"
    at, out = place(word(place(word(names + 9)))), {}
    count, at = word(at + 4), at + 8
    for _ in range(count):
        size = word(at)
        name, at = file[at + 4:at + 4 + 2 * size].decode("utf-16-be"), at + 4 + 2 * size
        key, kind, at = file[at:at + 4], file[at + 4:at + 8], at + 8
        length = word(at) if kind == b"blob" else 0
        at += 4 * (kind == b"blob")
        out[name, key.decode()] = file[at:at + (length or 4)]
        at += length or 4
    return out


def light(color):
    parts = [int(color[i:i + 2], 16) / 255 for i in (1, 3, 5)]
    parts = [part / 12.92 if part <= 0.04045 else ((part + 0.055) / 1.055) ** 2.4 for part in parts]
    return 0.2126 * parts[0] + 0.7152 * parts[1] + 0.0722 * parts[2]


class WindowTests(unittest.TestCase):
    def test_both_files_are_what_the_script_makes(self):
        self.assertEqual([str(path) for path in window.stale()], [], "Run python3 brand/window.py on a Mac")

    def test_finder_finds_the_picture_and_the_place_of_each_icon(self):
        found = records((window.OUT / "DS_Store").read_bytes())
        for name, place in (("Spool.app", window.APP), ("Applications", window.FOLDER)):
            self.assertEqual(struct.unpack(">II", found[name, "Iloc"][:8]), place)
        icons = plistlib.loads(found[".", "icvp"])
        self.assertEqual((icons["backgroundType"], icons["iconSize"]), (2, window.ICON))
        self.assertIn(b"/.background/window.png", icons["backgroundImageAlias"])
        # The bar at the top takes its part of the window.
        size = plistlib.loads(found[".", "bwsp"])["WindowBounds"]
        self.assertTrue(size.endswith(f"{{{window.WIDTH}, {window.HEIGHT + window.TITLE}}}}}"), size)

    def test_the_picture_is_sharp_and_as_large_as_the_window(self):
        png = (window.OUT / "window.png").read_bytes()
        self.assertEqual(struct.unpack(">II", png[16:24]), (window.WIDTH * 2, window.HEIGHT * 2))
        # 144 dots for an inch, written as dots for a meter.
        self.assertEqual(struct.unpack(">IIB", png[png.index(b"pHYs") + 4:][:9]), (5669, 5669, 1))

    def test_a_name_can_be_read_in_black_and_in_white(self):
        shade = light(window.LABEL)
        self.assertGreater((shade + 0.05) / 0.05, 4.4)
        self.assertGreater(1.05 / (shade + 0.05), 4.4)
        self.assertEqual(window.picture().count(f'fill="{window.LABEL}"/>'), 2)

    def test_the_thread_goes_round_both_and_the_front_one_leads_to_the_folder(self):
        front, back = window.Thread(1), window.Thread(-1)
        (app, y), (folder, _) = window.APP, window.FOLDER
        reel, middle = window.REEL, (app + folder) / 2
        far = [front.at(app - reel, y), front.at(middle, y), front.at(folder + reel, y)]
        self.assertEqual(far, sorted(far), "It does not run from the app to the folder.")
        for thread in (front, back):
            self.assertIsNone(thread.at(app, y), "It covers the app.")
            self.assertIsNone(thread.at(folder, y), "It covers the folder.")
        # In front it leaves the app below and comes to the folder above.
        self.assertIsNotNone(front.at(app + 40, y + reel - 6))
        self.assertGreater(front.at(folder - 40, y - reel + 6)[0], front.at(app + 40, y + reel - 6)[0])

    def test_the_words_say_what_to_do(self):
        words = " ".join(re.findall(r">([^<>]*Open Anyway)<", window.picture()))
        self.assertIn("If macOS stops Spool the first time", words)


if __name__ == "__main__":
    unittest.main()
