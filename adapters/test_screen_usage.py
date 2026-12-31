"""The limit on a tool's own screen. Every tool here is made up."""

from datetime import datetime
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest

if os.name == "nt":
    raise unittest.SkipTest("Windows has no such terminal")

import screen_usage

READER = Path(screen_usage.__file__)
NOW = int(datetime(2030, 12, 27, 9, 30).timestamp())
GROK = """  Context usage   Usage limit   Session info

  Weekly limit (Example Plan)
  ■■■■                                    8%
  Resets: January 2, 20:21
"""
# Draws in pieces, asks where the cursor is, and needs /usage and Return for its box.
TOOL = r"""#!%s
import os, sys, termios, time, tty
tool, how = os.path.basename(sys.argv[0]), open(os.path.dirname(os.path.abspath(sys.argv[0])) + "/how").read()
out = lambda text: (sys.stdout.write(text), sys.stdout.flush())
tty.setraw(0)
out("\x1b[?1049h\x1b[2J\x1b[H\x1b[6n")
answer = os.read(0, 20)
assert answer == b"\x1b[1;1R", answer
if how == "second account":
    assert os.environ["GROK_HOME"] == os.environ["HOME"] + "/.grok-work"
elif tool == "grok":
    assert "GROK_HOME" not in os.environ
if how == "sessions":
    # What was done before stands there first, and the rest comes a moment later.
    out("\x1b[3;3HSessions\x1b[4;3HLog in to staging fails on Safari   2h ago\x1b[5;3HSign in to the shop   3h ago")
    time.sleep(0.6)
if how == "signed out":
    out("How would you like to log in?")
elif how == "ends":
    sys.exit()
elif how == "other form":
    out("Everything is new here. Ready.")
elif tool == "devin":
    out("\x1b[5;3HMax \xb7 \x1b[1m7")
    time.sleep(0.05)
    out("2%% remaining\x1b[0m (resets in 4d 5h)")
else:
    out("\x1b[40;1HEnter:create")
    assert os.read(0, 20) == b"/usage"
    out("\x1b[41;1H\u276f /usage      View usage")
    assert os.read(0, 20) == b"\r"
    if how == "sessions":
        out("\x1b[40;1H\x1b[J\x1b[41;1HLoading usage")
        time.sleep(0.6)
    else:
        out("\x1b[2J")
    out("\x1b[13;5HWeekly limit (Example)\x1b[14;40H8%%\x1b[15;5HResets: " + time.strftime("%%B %%-d", time.localtime(time.time() + 3 * 86400)) + ", 20:21")
time.sleep(60)
""" % sys.executable


class Reading(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.home = Path(temporary.name).resolve()
        for tool in ("grok", "devin"):
            (self.home / tool).write_text(TOOL, encoding="utf-8")
            (self.home / tool).chmod(0o700)
        # Another computer is this one, and ssh hands the order to a shell.
        (self.home / "ssh").write_text(
            '#!/bin/sh\necho "$@" > "$HOME/asked"\necho Welcome\nfor order; do :; done\nexec /bin/sh -c "$order"\n')
        (self.home / "ssh").chmod(0o700)
        (self.home / "spool-home/devin").mkdir(parents=True)
        # There the reader finds a tool where people have their own.
        (self.home / ".local/bin").mkdir(parents=True)
        for name in ("devin", "how"):
            (self.home / ".local/bin" / name).symlink_to(self.home / name)

    def read(self, how, *words, seconds=None):
        (self.home / "how").write_text(how)
        script = READER
        if seconds:
            script = self.home / "reader.py"
            script.write_text(READER.read_text(encoding="utf-8").replace("SECONDS = 25", f"SECONDS = {seconds}"), encoding="utf-8")
        env = {"HOME": str(self.home), "PATH": f"{self.home}:{os.environ['PATH']}"}
        if how == "second account":
            env["GROK_HOME"] = f"{self.home}/.grok-work"
        return subprocess.run([sys.executable, "-I", script, *words], capture_output=True, env=env, timeout=50, text=True)

    def test_both_tools_tell_their_week(self):
        for tool, left in (("grok", 9200), ("devin", 7200)):
            with self.subTest(tool):
                before = int(time.time())
                done = self.read("fine", tool, "--map", "weekly=week")
                self.assertEqual((done.returncode, done.stderr), (0, ""))
                said = json.loads(done.stdout)
                self.assertGreaterEqual(said["observed_at"], before)
                week = said["windows"]["week"]
                self.assertEqual(week["remaining_bps"], left)
                self.assertTrue(before < week["reset_at"] <= before + 7 * 86400)

    def test_an_earlier_session_about_signing_in_signs_nobody_out(self):
        for tool, left in (("grok", 9200), ("devin", 7200)):
            with self.subTest(tool):
                done = self.read("sessions", tool, "--map", "weekly=week")
                self.assertEqual((done.returncode, done.stderr), (0, ""), done.stdout)
                self.assertEqual(json.loads(done.stdout)["windows"]["week"]["remaining_bps"], left)

    def test_a_second_account_has_a_folder_of_its_own(self):
        done = self.read("second account", "grok", "--map", "weekly=week")
        self.assertEqual((done.returncode, done.stderr), (0, ""), done.stdout)

    def test_a_page_that_asks_to_sign_in_is_not_waited_for_to_the_end(self):
        began = time.monotonic()
        done = self.read("signed out", "grok", "--map", "weekly=week")
        self.assertEqual(json.loads(done.stdout)["reason"], "Nobody is signed in to Grok Build. Run grok login.")
        self.assertLess(time.monotonic() - began, 15)

    def test_on_another_computer(self):
        done = self.read("fine", "devin", "--map", "weekly=week", "--host", "studio", "--folder", str(self.home / "spool-home/devin"))
        self.assertEqual((done.returncode, done.stderr), (0, ""))
        self.assertEqual(json.loads(done.stdout)["windows"]["week"]["remaining_bps"], 7200)
        self.assertIn(" -oControlMaster=no ", (self.home / "asked").read_text())

    def test_it_says_why_there_is_no_reading(self):
        for how, why in (("signed out", "Nobody is signed in to Devin CLI. Run devin auth login."), ("ends", "ended before it showed"),
                         ("other form", "in the form that Spool knows")):
            with self.subTest(how):
                done = self.read(how, "devin", "--map", "weekly=week", seconds=2)
                self.assertEqual((done.returncode, done.stderr), (75, ""))
                said = json.loads(done.stdout)
                self.assertEqual(said.keys(), {"version", "reason"})
                self.assertIn(why, said["reason"])
        (self.home / "spool-home/devin").rmdir()
        for place in ([], ["--host", "studio"]):
            said = json.loads(self.read("fine", "devin", "--map", "weekly=week", *place).stdout)["reason"]
            self.assertIn("an empty folder that it trusts", said)
            self.assertEqual(said.startswith("On studio: "), bool(place))

    def test_the_box_of_grok(self):
        reset = int(datetime(2031, 1, 2, 20, 21).timestamp())
        self.assertEqual(screen_usage.grok(GROK, NOW), (92, reset))
        # A line of another form is not read as this one.
        for old, new in (("20:21", "8:21 PM"), ("8%", ""), ("8%", "99.5%"), ("8%", "8,0%"), ("Weekly", "Monthly")):
            self.assertIsNone(screen_usage.grok(GROK.replace(old, new), NOW), new)
        for text in (GROK.replace("January 2", "March 2"), "Couldn't load usage"):
            with self.assertRaises(screen_usage.Reason):
                screen_usage.grok(text, NOW)

    def test_the_first_screen_of_devin(self):
        # The same reset, whenever in the hour somebody looks.
        reset = NOW // 3600 * 3600 + 101 * 3600
        for seconds, shown in ((100 * 3600 + 3599, "4d 4h"), (100 * 3600 + 1, "4d 4h"), (3 * 3600 + 60, "3h"), (90, "1m")):
            self.assertEqual(screen_usage.devin(f"Max · 5% remaining (resets in {shown})", reset - seconds), (5, reset))
        for text in ("Max · 5% remaining", "Pro · 5% remaining (resets in 3h)", "Max · 5% remaining (resets in soon)"):
            self.assertIsNone(screen_usage.devin(text, NOW))

    def test_what_a_terminal_shows(self):
        screen = screen_usage.Screen()
        self.assertEqual(screen.feed("one\r\ntwo\x1b[1;1HO\x1b[2;4H!\x1b[6n"), "\x1b[2;5R")
        self.assertEqual(screen.text().strip(), "One\ntwo!")
        screen.feed("\x1b[1;2H\x1b[K\x1b[2;1H\x1b[")
        screen.feed("2X\x1b]0;a title\x07\x1b(B")
        self.assertEqual(screen.text().strip(), "O\n  o!")
        screen.feed("\x1b[2J" + "\n" * 60 + "\rlast")
        self.assertEqual(screen.text().strip(), "last")

    def test_erasing_up_to_the_cursor_keeps_what_follows(self):
        screen = screen_usage.Screen()
        answer = screen.feed("old row\r\nabc75% remaining\r\nreset soon\x1b[2;3H\x1b[1J\x1b[6n")
        self.assertEqual(answer, "\x1b[2;3R")
        self.assertEqual(screen.text().splitlines()[:3], ["", "   75% remaining", "reset soon"])
        # Past the last column the row keeps its width.
        screen.feed("\x1b[2J\x1b[H" + "x" * screen_usage.COLUMNS + "\x1b[1J")
        self.assertEqual(len(screen.cells[0]), screen_usage.COLUMNS)
        self.assertEqual(screen.text().strip(), "")


if __name__ == "__main__":
    unittest.main()
