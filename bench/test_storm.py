"""What a storm finds afterwards, and a short one with the real engine. No account."""
import contextlib
import io
import json
import os
from pathlib import Path
import unittest

import session_storm
import storm

ONE, TWO = "0000000a", "0000000b"


def landed(name, **more):
    return {"job": f"job-{name}", "state": "landed", "title": f"Add g_{name} to m1. It was missing", **more}


class Faults(unittest.TestCase):
    def faults(self, kind="good", log=None, main=None, people=(), still=(), rest=None):
        wrote = [{"name": ONE, "kind": kind}, {"name": TWO, "kind": "good"}]
        log = [landed(ONE), landed(TWO)] if log is None else log
        return storm.faults(wrote, log, {ONE: 1, TWO: 1} if main is None else main, people, set(still), rest)

    def test_nothing_is_wrong_when_each_change_is_there_once(self):
        self.assertEqual(self.faults(), [])

    def test_a_lost_and_a_double_change_are_faults(self):
        self.assertEqual(self.faults(main={TWO: 1}), [f"g_{ONE} landed in job-{ONE} and is lost"])
        self.assertEqual(self.faults(main={ONE: 2, TWO: 1}), [f"g_{ONE} is there 2 times"])

    def test_a_wrong_change_must_not_get_in(self):
        self.assertEqual(self.faults("wrong"), [f"g_{ONE} is there, and is wrong"])
        out = landed(ONE, state="broke", why="whole failed on GitHub with it.")
        self.assertEqual(self.faults("bad", [out, landed(TWO)], {TWO: 1}), [])

    def test_a_good_change_must_not_be_blamed_or_left_out(self):
        out = landed(ONE, state="broke", why="whole failed on GitHub with it.")
        self.assertEqual(self.faults(log=[out, landed(TWO)], main={TWO: 1}),
                         [f"g_{ONE} is good and was blamed: whole failed on GitHub with it."])
        # Nor left out because somebody else added to the same file. Its issue can be closed.
        out.update(state="overtaken", why=None)
        self.assertEqual(self.faults(log=[out, landed(TWO)], main={TWO: 1}),
                         [f"g_{ONE} was left out because of what others added"])
        out["why"] = "Its issue was closed or lost its label."
        self.assertEqual(self.faults(log=[out, landed(TWO)], main={TWO: 1}), [])

    def test_an_issue_is_closed_only_with_its_change(self):
        did = [{"number": 7, "what": "open", "names": [ONE]}]
        self.assertEqual(self.faults(people=did), [])
        without = {"log": [landed(TWO)], "main": {TWO: 1}}
        self.assertEqual(self.faults(**without, people=did), [f"issue 7 is closed without g_{ONE}"])
        self.assertEqual(self.faults(**without, people=did, still={7}), [])
        self.assertEqual(self.faults(**without, people=[*did, {"number": 7, "what": "close", "names": [ONE]}]), [])

    def test_a_loop_that_finds_no_rest_is_a_fault(self):
        rest = "The loop is not at rest after 9 seconds: checking"
        # What it did not send yet can still come.
        self.assertEqual(self.faults(main={TWO: 1}, rest=rest), [rest])


class Sessions(unittest.TestCase):
    def test_a_second_session_and_an_answer_that_should_not_be_there_are_faults(self):
        started = [{"job": "job-1", "id": "one"}, {"job": "job-2", "id": "two"}]
        good = {"name": ONE, "kind": "good", "state": "MERGED"}
        found = lambda started=started, main=(ONE,), **pull: session_storm.faults(started, {"1001": {**good, **pull}}, main)
        self.assertEqual(found(), [])
        self.assertEqual(found(started * 2), ["job-1 started 2 sessions", "job-2 started 2 sessions"])
        self.assertEqual(found(kind="stray"), ["#1001 was merged, and is stray"])
        self.assertEqual(found(main=()), [f"g_{ONE} of #1001 was merged and is lost"])
        self.assertEqual(found(main=(), kind="stray", state="OPEN"), [])


@unittest.skipUnless(os.environ.get("SPOOL_BIN"), "set SPOOL_BIN for the real engine")
class Short(unittest.TestCase):
    def blow(self, kind, seed):
        out, said = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(said):
            code = storm.main(["--spool", os.environ["SPOOL_BIN"], "--seconds", "30", "--seed", str(seed)], kind)
        report = json.loads(out.getvalue())
        self.assertEqual((code, report["faults"]), (0, []), said.getvalue())
        self.assertGreater(report["in_main"], 5, said.getvalue())
        self.assertGreater(report["killed"], 0, said.getvalue())
        return report

    def test_changes_land_while_it_blows_and_all_are_there_afterwards(self):
        self.blow(storm.Storm, 5)

    def test_sessions_start_while_it_blows_and_none_twice(self):
        self.assertGreater(self.blow(session_storm.SessionStorm, 4)["sessions"], 1)


if __name__ == "__main__":
    unittest.main()
