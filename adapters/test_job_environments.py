"""Made-up machines of one job. No provider, account, network or real folder."""

import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import job_environments as machines


START = 1_800_000_000
REQUEST = {
    "provider": "example-cloud", "image": "example/build@sha256:" + "0a" * 32, "job": "issue-12",
    "minutes": 60,
    "limit": {"allowance": "cloud jobs", "approved": 500, "most": 200, "unit": "cents"},
}


class JobMachineTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.record = Path(folder.name) / "issue-12.json"
        self.now = START

    def do(self, command, *args, body=None, minutes=0):
        """One command as its own start of the program: only the file carries anything over."""
        self.now += minutes * 60
        stream = None if body is None else io.BytesIO(json.dumps(body).encode())
        return machines.run([command, str(self.record), *args], stream, self.now)

    def new(self, **changes):
        return self.do("new", body={**REQUEST, **changes})

    def step(self, action, *args, machine=None, minutes=0):
        self.do("ask", action, *args, minutes=minutes)
        return self.do("answer", "done", *(["--machine", machine] if machine else []))

    def refused(self, reason, command, *args, **options):
        before = self.record.read_bytes() if self.record.exists() else None
        with self.assertRaises(machines.Refused) as caught:
            self.do(command, *args, **options)
        self.assertEqual(str(caught.exception), reason)
        self.assertEqual(self.record.read_bytes() if self.record.exists() else None, before)

    def ready(self, **changes):
        self.new(**changes)
        self.step("create", machine="vm-1")
        return self.step("ready")

    def test_a_machine_goes_from_create_to_destroy_and_each_step_survives_a_restart(self):
        first = self.new()
        self.assertEqual((first["state"], first["machine"], first["ends_at"]), ("planned", None, None))
        self.assertEqual(first["next"], {
            "action": "create", "why": "no_machine_yet", "provider": "example-cloud",
            "image": REQUEST["image"], "minutes": 60, "limit": REQUEST["limit"],
        })
        made = self.step("create", machine="vm-1", minutes=5)
        self.assertEqual((made["state"], made["machine"]), ("created", "vm-1"))
        self.assertEqual(made["ends_at"], START + 65 * 60)
        self.assertEqual(made["next"], {"action": "ready", "why": "not_ready_yet", "machine": "vm-1"})
        ready = self.step("ready")
        self.assertEqual((ready["state"], ready["next"], ready["uncollected"]), ("ready", None, "issue-12"))
        self.assertEqual(ready["allowed"], ["suspend", "collect"])
        self.assertEqual(self.step("suspend")["state"], "suspended")
        self.assertEqual(self.do("next")["allowed"], ["resume"])
        self.assertEqual(self.step("resume")["state"], "ready")
        self.do("ended")
        self.assertEqual(self.do("next")["next"], {"action": "collect", "why": "job_ended", "machine": "vm-1"})
        collected = self.step("collect")
        self.assertEqual((collected["state"], collected["uncollected"]), ("collected", None))
        self.assertEqual(collected["next"], {"action": "destroy", "why": "result_collected", "machine": "vm-1"})
        gone = self.step("destroy")
        self.assertEqual((gone["state"], gone["next"], gone["allowed"]), ("destroyed", None, []))
        self.assertEqual(self.do("next"), gone)

    def test_an_action_out_of_order_is_refused_and_changes_nothing(self):
        self.new()
        for action in ("ready", "suspend", "resume", "collect", "destroy"):
            self.refused("out_of_order", "ask", action)
        self.refused("nothing_asked", "answer", "done")
        self.do("ask", "create")
        for action in ("create", "ready", "destroy"):
            self.refused("answer_the_last_action_first", "ask", action)
        self.refused("machine_needed", "answer", "done")
        self.do("answer", "done", "--machine", "vm-1")
        for action in ("create", "suspend", "collect"):
            self.refused("out_of_order", "ask", action)
        self.do("ask", "ready")
        self.refused("machine_only_with_create", "answer", "done", "--machine", "vm-2")
        self.do("answer", "done")
        for action in ("create", "ready", "resume"):
            self.refused("out_of_order", "ask", action)
        self.step("collect")
        for action in ("suspend", "collect"):
            self.refused("out_of_order", "ask", action)
        self.step("destroy")
        for action in machines.ACTIONS:
            self.refused("out_of_order", "ask", action)

    def test_no_machine_without_a_limit_out_of_an_approved_allowance(self):
        without = {key: value for key, value in REQUEST.items() if key != "limit"}
        self.refused("limit_missing", "new", body=without)
        limit = REQUEST["limit"]
        for bad, reason in ((None, "limit_missing"), ({**limit, "most": 501}, "limit_above_allowance"),
                            ({**limit, "most": 0}, "invalid_limit"), ({**limit, "most": True}, "invalid_limit"),
                            ({**limit, "most": 1.5}, "invalid_limit"), ({**limit, "approved": "500"}, "invalid_limit"),
                            ({"most": 1, "unit": "cents"}, "invalid_limit")):
            self.refused(reason, "new", body={**REQUEST, "limit": bad})
        # Nor when somebody takes the limit out of the record afterwards.
        self.new()
        saved = json.loads(self.record.read_text())
        del saved["request"]["limit"]
        self.record.write_text(json.dumps(saved))
        self.refused("limit_missing", "next")
        self.refused("limit_missing", "ask", "create")

    def test_a_create_without_an_answer_is_never_repeated(self):
        self.new()
        # The program stopped after it asked, and nobody knows what the provider did.
        waiting = self.do("ask", "create")
        self.assertEqual((waiting["state"], waiting["asked"], waiting["next"]), ("planned", "create", None))
        self.assertEqual(waiting["allowed"], [])
        doubt = self.do("answer", "unknown")
        self.assertEqual((doubt["state"], doubt["asked"]), ("uncertain", "create"))
        self.assertEqual((doubt["allowed"], doubt["next"]), ([], None))
        self.refused("look_for_the_machine_first", "ask", "create")
        self.refused("look_for_the_machine_first", "ask", "destroy", "--lose-result")
        # Time alone settles nothing either.
        self.assertEqual(self.do("next", minutes=600)["next"], None)
        self.refused("look_for_the_machine_first", "ask", "create")

        found = self.do("answer", "done", "--machine", "vm-1")
        self.assertEqual((found["state"], found["machine"]), ("created", "vm-1"))
        self.assertEqual(found["next"], {"action": "destroy", "why": "time_over", "machine": "vm-1"})

    def test_a_create_that_made_nothing_can_be_asked_again_with_its_full_time(self):
        self.new()
        self.do("ask", "create")
        self.do("answer", "unknown")
        absent = self.do("answer", "failed", minutes=90)
        self.assertEqual((absent["state"], absent["ends_at"], absent["next"]["action"]), ("planned", None, "create"))
        self.assertEqual(self.step("create", machine="vm-1")["ends_at"], self.now + 3600)

    def test_a_result_is_collected_before_the_machine_goes_unless_the_owner_gives_it_up(self):
        self.ready()
        self.refused("result_not_collected", "ask", "destroy")
        self.step("suspend")
        self.refused("result_not_collected", "ask", "destroy")
        self.step("resume")
        self.do("ask", "collect")
        self.do("answer", "failed")
        self.refused("result_not_collected", "ask", "destroy")
        self.assertEqual(self.do("next")["uncollected"], "issue-12")
        lost = self.step("destroy", "--lose-result")
        self.assertEqual((lost["state"], lost["uncollected"], lost["lost"]), ("destroyed", None, True))

    def test_giving_up_a_result_counts_for_that_destroy_alone(self):
        self.ready()
        self.do("ask", "destroy", "--lose-result")
        kept = self.do("answer", "failed")
        self.assertEqual((kept["state"], kept["uncollected"], kept["lost"]), ("ready", "issue-12", False))
        self.refused("result_not_collected", "ask", "destroy")
        self.refused("nothing_to_lose", "ask", "suspend", "--lose-result")

    def test_a_machine_that_never_ran_the_job_can_go_at_once(self):
        self.new()
        self.step("create", machine="vm-1")
        ended = self.do("ended")
        self.assertEqual(ended["next"], {"action": "destroy", "why": "job_ended", "machine": "vm-1"})
        self.assertEqual(self.step("destroy")["state"], "destroyed")

    def test_time_running_out_proposes_to_collect_and_then_to_destroy(self):
        self.ready()
        self.assertIsNone(self.do("next", minutes=59)["next"])
        over = self.do("next", minutes=1)
        self.assertEqual(over["next"], {"action": "collect", "why": "time_over", "machine": "vm-1"})
        self.assertEqual((over["allowed"], over["uncollected"]), (["collect"], "issue-12"))
        self.refused("time_over", "ask", "suspend")
        self.assertEqual(self.step("collect")["next"]["action"], "destroy")
        self.assertEqual(self.step("destroy")["state"], "destroyed")

    def test_a_paused_machine_wakes_only_to_hand_over_its_result_when_time_is_over(self):
        self.ready()
        self.step("suspend")
        self.assertIsNone(self.do("next")["next"])
        over = self.do("next", minutes=61)
        self.assertEqual(over["next"], {"action": "resume", "why": "time_over", "machine": "vm-1"})
        self.assertEqual(self.step("resume")["next"]["action"], "collect")

    def test_a_job_that_ended_early_makes_no_machine(self):
        self.new()
        ended = self.do("ended")
        self.assertEqual((ended["next"], ended["allowed"]), (None, []))
        self.refused("job_ended", "ask", "create")
        self.assertEqual(self.do("ended"), ended)

    def test_a_machine_that_nobody_ended_can_be_ended_by_what_comes_next(self):
        self.ready()
        self.do("ask", "destroy", "--lose-result")
        doubt = self.do("answer", "unknown")
        for _ in range(2):
            self.assertEqual((doubt["next"]["action"], doubt["allowed"]), ("destroy", ["destroy"]))
            self.do("ask", doubt["next"]["action"])
            doubt = self.do("answer", "unknown")
        self.do("ask", "destroy")
        ended = self.do("answer", "done")
        self.assertEqual((ended["lost"], ended["next"]), (True, None))

    def test_an_unknown_answer_about_a_known_machine_can_be_asked_again(self):
        self.ready()
        self.do("ask", "suspend")
        doubt = self.do("answer", "unknown")
        self.assertEqual((doubt["state"], doubt["allowed"]), ("uncertain", ["suspend", "resume"]))
        self.assertEqual(doubt["next"], {"action": "suspend", "why": "not_answered", "machine": "vm-1"})
        self.refused("out_of_order", "ask", "collect")
        self.refused("result_not_collected", "ask", "destroy")
        self.assertEqual(self.do("ended")["next"]["action"], "resume")
        self.assertEqual(self.step("resume")["state"], "ready")
        self.step("collect")
        self.do("ask", "destroy")
        doubt = self.do("answer", "unknown")
        self.assertEqual((doubt["state"], doubt["allowed"]), ("uncertain", ["destroy"]))
        self.assertEqual(doubt["next"]["action"], "destroy")
        # Whoever looks and finds it gone may say so without asking once more.
        self.assertEqual(self.do("answer", "done")["state"], "destroyed")

    def test_a_check_or_a_copy_without_an_answer_counts_as_not_done(self):
        self.new()
        self.step("create", machine="vm-1")
        self.do("ask", "ready")
        self.assertEqual(self.do("answer", "unknown")["next"]["action"], "ready")
        self.step("ready")
        self.do("ask", "collect")
        again = self.do("answer", "unknown")
        self.assertEqual((again["state"], again["uncollected"]), ("ready", "issue-12"))
        self.assertIn("collect", again["allowed"])

    def test_a_clock_that_goes_back_gives_no_machine_more_time(self):
        self.ready()
        self.do("ask", "suspend", minutes=59)
        self.now -= 3600
        self.do("answer", "done")
        self.assertEqual(json.loads(self.record.read_text())["events"][-1]["at"], START + 59 * 60)

    def test_the_record_takes_no_key_and_never_repeats_one(self):
        key = "sk-" + "made-up-key-0123456789"
        for body, reason in (
            ({**REQUEST, "token": key}, "unknown_field"),
            ({**REQUEST, "limit": {**REQUEST["limit"], "key": key}}, "invalid_limit"),
            ({**REQUEST, "job": key}, "looks_like_a_key"),
            ({**REQUEST, "image": "https://user:pass@example.test/image"}, "invalid_name"),
            ({**REQUEST, "image": "user:pass@example.test/image"}, "invalid_name"),
            ({**REQUEST, "provider": "a b"}, "invalid_name"),
        ):
            self.refused(reason, "new", body=body)
        self.new()
        self.do("ask", "create")
        self.refused("looks_like_a_key", "answer", "done", "--machine", key)
        self.refused("invalid_name", "answer", "done", "--machine", "vm 1")

    def test_a_request_names_everything_and_a_time_that_ends(self):
        for name in ("provider", "image", "job", "minutes"):
            self.refused("missing_field", "new", body={k: v for k, v in REQUEST.items() if k != name})
        for minutes in (0, -5, True, 1.5, "60", 60 * 24 * 31):
            self.refused("invalid_minutes", "new", body={**REQUEST, "minutes": minutes})

    def test_a_record_is_never_replaced_by_a_new_one(self):
        self.ready()
        self.refused("record_exists", "new", body=REQUEST)

    def test_a_record_that_does_not_add_up_is_refused(self):
        self.ready()
        good = self.record.read_text()
        saved = json.loads(good)
        for change in (
            {"version": 2}, {"kind": "other"}, {"note": 1}, {"events": {}}, {"request": []},
            {"events": [saved["events"][0], {"at": START, "answer": "perhaps"}]},
            {"events": saved["events"][1:]}, {"events": saved["events"] + [{"at": START, "ask": "resume"}]},
            {"events": [dict(saved["events"][0], at=START + 9), *saved["events"][1:]]},
            {"events": [{"at": START, "ask": "create", "token": "x"}]}, {"events": [{"at": True, "ask": "create"}]},
        ):
            self.record.write_text(json.dumps({**saved, **change}))
            self.refused("record_damaged", "next")
        self.record.write_text(good[:-20])
        self.refused("record_damaged", "next")
        self.record.unlink()
        self.refused("no_record", "next")

    def test_two_who_ask_at_once_get_one_machine(self):
        self.new()
        write, tried = machines.write_once, []

        def meanwhile(*args):
            # The first has read the record and has not written it yet.
            machines.write_once = write
            self.refused("busy_try_again", "ask", "create")
            tried.append(True)
            write(*args)

        self.addCleanup(setattr, machines, "write_once", write)
        machines.write_once = meanwhile
        self.assertEqual(self.do("ask", "create")["asked"], "create")
        self.assertEqual(tried, [True])
        self.refused("answer_the_last_action_first", "ask", "create")
        self.assertEqual(len(json.loads(self.record.read_text())["events"]), 1)

    def test_the_program_answers_in_json_and_says_what_it_refuses(self):
        def call(*args, given=b""):
            done = subprocess.run([sys.executable, "-I", "-S", "-B", machines.__file__, *args], input=given,
                                  capture_output=True, timeout=30, env={"PATH": os.environ.get("PATH", "")})
            self.assertEqual(done.stderr, b"")
            return done.returncode, json.loads(done.stdout)

        record = str(self.record)
        self.assertEqual(call("new", record, given=json.dumps(REQUEST).encode())[1]["next"]["action"], "create")
        self.assertEqual(call("ask", record, "create")[1]["asked"], "create")
        self.assertEqual(call("answer", record, "done", "--machine", "vm-1")[1]["machine"], "vm-1")
        self.assertEqual(call("ask", record, "suspend"), (2, {"version": 1, "refused": "out_of_order"}))
        self.assertEqual(call("start", record), (2, {"version": 1, "refused": "arguments_check_help"}))
        if os.name != "nt":
            self.assertEqual(self.record.stat().st_mode & 0o777, 0o600)


if __name__ == "__main__":
    unittest.main()
