import json
from pathlib import Path
import subprocess
import sys
import unittest

PROGRAM = Path(__file__).resolve().parent / "cloud_live_update_stream.py"


def task(name="t", **more):
    return {"task_id": name, "title": "Build", "status": "done", "updated_at": 5, **more}


def event(number, name="t", user="u", factory="f"):
    return {"user_id": user, "factory_id": factory, "cursor": number, "task": task(name)}


def request(cursor=1, events=(), newest=4, size=100, owner="u"):
    return {"user_id": "u", "factory_id": "f", "cursor": cursor, "page_size": size,
            "events": list(events),
            "snapshot": {"user_id": owner, "factory_id": "f", "cursor": newest,
                         "tasks": [task(secret="no")]}}


def run(text):
    return subprocess.run([sys.executable, "-I", "-S", "-B", str(PROGRAM)], input=text,
                          capture_output=True, encoding="utf-8", timeout=30)


def stream(**kwargs):
    done = run(json.dumps(request(**kwargs)))
    assert done.returncode == 0, done.stderr
    return json.loads(done.stdout)


def numbers(report):
    return [row["cursor"] for row in report["events"]]


class CloudLiveUpdateStream(unittest.TestCase):
    def test_a_reconnect_gets_only_the_events_after_its_cursor(self):
        report = stream(cursor=2, events=[event(4), event(2), event(3), event(3)])
        self.assertEqual((report["kind"], numbers(report), report["cursor"], report["more"]),
                         ("updates", [3, 4], 4, False))
        self.assertEqual(numbers(stream(cursor=4, events=[event(4), event(5)])), [])

    def test_a_missing_or_expired_cursor_gets_the_snapshot(self):
        events = [event(3), event(4)]
        self.assertEqual(stream(cursor=None, events=events)["kind"], "snapshot")
        self.assertEqual(stream(cursor=1, events=events)["kind"], "snapshot")
        self.assertEqual(stream(cursor=2, events=events)["kind"], "updates")
        self.assertEqual(stream(cursor=2)["kind"], "snapshot")
        self.assertEqual(stream(cursor=5), {"kind": "future_cursor"})

    def test_the_next_page_continues_from_the_cursor(self):
        events = [event(n) for n in (2, 3, 4)]
        first = stream(events=events, size=2)
        self.assertEqual((numbers(first), first["more"]), ([2, 3], True))
        second = stream(cursor=first["cursor"], events=events, size=2)
        self.assertEqual((numbers(second), second["more"]), ([4], False))

    def test_other_customers_and_extra_fields_stay_out(self):
        others = [event(2, "x", user="v"), event(3, "y", factory="g")]
        report = stream(events=[event(2), event(3), event(4)] + others)
        self.assertEqual([row["task"]["task_id"] for row in report["events"]], ["t"] * 3)
        self.assertEqual(stream(cursor=None)["tasks"], [task()])
        self.assertEqual(stream(owner="v", events=others), {"kind": "not_found"})

    def test_malformed_input_exits_2_with_nothing_on_stdout(self):
        good = request()
        bad = ["", "[]", "{}", "[" * 100000]
        bad += [json.dumps({**good, **change}) for change in (
            {"cursor": -1}, {"cursor": True}, {"page_size": 0}, {"events": {}},
            {"events": [event(2, "a"), event(2, "b")]},
            {"events": [{**event(2), "task": task("\ud800")}]},
            {"snapshot": []})]
        for text in bad:
            with self.subTest(text=text[:80]):
                done = run(text)
                self.assertEqual((done.returncode, done.stdout), (2, ""))
                self.assertTrue(done.stderr.startswith("cloud live update stream:"), done.stderr)


if __name__ == "__main__":
    unittest.main()
