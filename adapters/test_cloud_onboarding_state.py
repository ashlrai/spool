"""The customers here are made up."""

import json
from pathlib import Path
import subprocess
import sys
import unittest

COMMAND = Path(__file__).resolve().with_name("cloud_onboarding_state.py")
ME = {"user_id": "usr_me"}
OTHER = {"user_id": "usr_other"}
PRO = {**ME, "plan": "pro", "status": "active"}
ORDER = ["sign_in", "choose_plan", "choose_repositories", "create_factory"]


def run(data):
    text = data if isinstance(data, str) else json.dumps(data)
    return subprocess.run([sys.executable, "-I", "-S", "-B", str(COMMAND)], input=text, capture_output=True, encoding="utf-8")


def customer(**changes):
    """Somebody who is signed in and has nothing else yet."""
    return {**ME, "session": True, "entitlement": None, "checkout": None, "github": [], "factories": [],
            "computers": [], "spend_left_usd": 10, **changes}


class OnboardingTests(unittest.TestCase):
    def read(self, **changes):
        done = run(customer(**changes))
        self.assertEqual((done.returncode, done.stderr), (0, ""))
        return json.loads(done.stdout)

    def next(self, **changes):
        found = self.read(**changes)
        at = {"waiting_for_payment": 1, "start_job": 4}.get(found["next"])
        self.assertEqual(found["completed"], ORDER[:ORDER.index(found["next"]) if at is None else at])
        return found["next"]

    def test_each_step_comes_after_the_one_before(self):
        have = {"session": False, "user_id": None}
        self.assertEqual(self.next(**have), "sign_in")
        have = {}
        self.assertEqual(self.next(**have), "choose_plan")
        have["entitlement"] = PRO
        self.assertEqual(self.next(**have), "choose_repositories")
        have["github"] = [{**ME, "installed": True, "selected_repos": 0}]
        self.assertEqual(self.next(**have), "choose_repositories")
        have["github"] = [{**ME, "installed": True, "selected_repos": 2}]
        # No computer of their own is asked for.
        self.assertEqual(self.next(**have), "create_factory")
        have["factories"] = [{**ME, "factory_id": "f1"}]
        self.assertEqual(self.next(**have), "start_job")

    def test_signed_out_nothing_else_counts(self):
        self.assertEqual(self.read(session=False, entitlement=PRO, factories=[{**ME, "factory_id": "f"}]),
                         {"completed": [], "next": "sign_in", "explanation": "Sign in with GitHub to begin."})

    def test_only_stripe_confirms_a_payment(self):
        back = {**ME, "returned": True, "confirmed": False}
        self.assertEqual(self.next(checkout=back), "waiting_for_payment")
        self.assertEqual(self.next(checkout={**back, "returned": False}), "choose_plan")
        self.assertEqual(self.next(checkout=back, entitlement=PRO), "choose_repositories")
        # The plan of somebody without one is called local.
        self.assertEqual(self.next(checkout=back, entitlement={**ME, "plan": "local", "status": "active"}), "waiting_for_payment")
        self.assertEqual(self.next(entitlement={**ME, "plan": "local", "status": "active"}), "choose_plan")

    def test_a_late_payment_is_renewed_and_not_bought_twice(self):
        found = self.read(entitlement={**PRO, "status": "past_due"})
        self.assertEqual(found["next"], "choose_plan")
        self.assertIn("Manage billing", found["explanation"])

    def test_what_another_user_has_neither_helps_nor_shows(self):
        ready = {"entitlement": PRO, "github": [{**ME, "installed": True, "selected_repos": 1}]}
        self.assertEqual(self.next(entitlement={**OTHER, "plan": "pro", "status": "active"}), "choose_plan")
        self.assertEqual(self.next(checkout={**OTHER, "returned": True, "confirmed": False}), "choose_plan")
        self.assertEqual(self.next(entitlement=PRO, github=[{**OTHER, "installed": True, "selected_repos": 9}]), "choose_repositories")
        done = run(customer(**ready, factories=[{**OTHER, "factory_id": "secret-name"}]))
        self.assertEqual(json.loads(done.stdout)["next"], "create_factory")
        self.assertNotIn("other", done.stdout + done.stderr)
        self.assertNotIn("secret", done.stdout + done.stderr)

    def test_the_last_step_says_where_the_job_runs(self):
        ready = {"entitlement": PRO, "github": [{**ME, "installed": True, "selected_repos": 1}], "factories": [{**ME, "factory_id": "f"}]}
        mac = [{**ME, "computer_id": "mac"}]
        for left, computers, words in ((None, [], "you need no computer"), (0, [], "raise your limit or connect a computer"),
                                       (0, mac, "Nothing is left"), (5, mac, "own computers and in the cloud")):
            with self.subTest(left=left, computers=computers):
                self.assertIn(words, self.read(**ready, spend_left_usd=left, computers=computers)["explanation"])

    def test_bad_input_gives_no_answer(self):
        for bad in ("", "[]", "{}", json.dumps(customer())[:-1], '{"user_id": "a", "user_id": "b"}', customer(session="yes"), customer(user_id=None),
                    customer(entitlement=[]), customer(entitlement={**ME, "plan": "pro"}), customer(github=[{**ME, "installed": True, "selected_repos": -1}]),
                    customer(github=[{**ME, "installed": True, "selected_repos": True}]), customer(factories=[7]), customer(spend_left_usd=-1), customer(spend_left_usd="10"),
                    json.dumps(customer()).replace("10", "NaN")):
            with self.subTest(bad=bad):
                done = run(bad)
                self.assertEqual((done.returncode, done.stdout), (2, ""))
                self.assertIn("The input cannot be read", done.stderr)


if __name__ == "__main__":
    unittest.main()
