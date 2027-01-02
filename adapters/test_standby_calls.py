"""What becomes of the calls that a laptop has under way when it cannot reach the second computer any
more, and that one does the same jobs. Two factories, as in `test_standby_ssh.py`."""

import json
import os
import signal
import time
import unittest
from concurrent.futures import ThreadPoolExecutor

from test_standby import PACE, SPOOL
from test_standby_ssh import OverSsh


class Beside(unittest.TestSuite):
    """Each test mostly waits, and has two factories of its own. So some run at the same time."""

    def run(self, result, debug=False):
        def alone(test):
            said = unittest.TestResult()
            test.run(said)
            return said

        with ThreadPoolExecutor(4) as pool:
            for said in pool.map(alone, self):
                result.testsRun += said.testsRun
                for kind in ("failures", "errors", "skipped"):
                    getattr(result, kind).extend(getattr(said, kind))
        return result


def load_tests(loader, _tests, _pattern):
    return Beside(loader.loadTestsFromTestCase(CallsTests))


@unittest.skipUnless(SPOOL and os.name == "posix", "needs an engine in SPOOL_BIN and signals")
class CallsTests(OverSsh):
    def under_way(self):
        """The laptop is in the middle of its second job, and the lease knows that."""
        (self.laptop.root / "hold").touch()
        self.laptop.add("second")
        self.until("the second job", lambda: "second" in self.laptop.calls())
        time.sleep(3 * 5 / PACE)

    def test_a_job_makes_no_further_call_once_the_other_computer_can_take_over(self):
        self.both()
        laptop, standby = self.laptop, self.standby
        # Its first answer will not pass the check, so it needs another call.
        (laptop.root / "wrong").touch()
        self.under_way()
        self.cut()
        self.stopped()
        (laptop.root / "hold").unlink()
        self.until("the end of that call", lambda: laptop.jobs()["second"] == "paused")
        time.sleep(2)
        self.assertEqual(laptop.calls(), ["first", "second"])
        self.until("the standby", lambda: standby.jobs().get("second") == "verified")
        self.mend()
        self.until("the way back", lambda: laptop.jobs()["second"] == "verified")
        self.assertEqual((laptop.calls(), standby.calls()), (["first", "second"], ["second"]))

    def test_a_call_ends_before_the_other_computer_makes_it_again(self):
        self.both()
        laptop, standby = self.laptop, self.standby
        (standby.root / "hold").touch()
        self.under_way()
        self.cut()
        broke, last = time.time(), 0
        while not standby.calls():
            self.assertLess(time.time() - broke, 40, laptop.says())
            # The time before the look: `ps` takes a while, and the call can end during it.
            seen = time.time()
            if laptop.at_work():
                last = seen
            time.sleep(.05)
        self.assertEqual(laptop.at_work(), 0, "both make the same call")
        # It could go on for as long as that is safe.
        self.assertGreater(last - broke, 60 / PACE)
        self.assertLess(last, standby.starts()[0])
        self.until("its job to wait", lambda: laptop.jobs()["second"] == "paused")
        # It says so at its next look at the lease, a moment after the job waits.
        self.until("its word about it", lambda: "the calls that still ran have ended" in laptop.says())
        self.assertIn("The other computer that shares this queue can be at this job by now",
                      (laptop.root / ".spool/runs/q-second/record.json").read_text())
        (standby.root / "hold").unlink()
        self.until("the standby", lambda: standby.jobs()["second"] == "verified")
        self.mend()
        self.until("the way back", lambda: laptop.jobs()["second"] == "verified")
        self.assertEqual((laptop.calls(), standby.calls()), (["first", "second"], ["second"]))

    def test_a_job_whose_call_ended_for_nobody_goes_on_when_the_lease_is_back(self):
        self.both()
        laptop, standby = self.laptop, self.standby
        self.under_way()
        # The standby goes off at the moment at which the way breaks, and the laptop cannot tell.
        self.cut()
        standby.off()
        self.until("the end of its call", lambda: laptop.jobs()["second"] == "paused")
        (laptop.root / "hold").unlink()
        self.mend()
        self.until("the second job", lambda: laptop.jobs()["second"] == "verified")
        self.assertEqual(laptop.calls(), ["first", "second", "second"])

    def test_a_call_goes_on_if_no_other_computer_is_there_to_make_it_again(self):
        self.both()
        laptop, standby = self.laptop, self.standby
        self.under_way()
        standby.off()
        # The lease says for how long that one is quiet, as it can still be asked.
        time.sleep(3 * 5 / PACE + 15 / PACE)
        self.cut()
        self.stopped()
        time.sleep(100 / PACE)
        self.assertEqual(laptop.at_work(), 1)
        (laptop.root / "hold").unlink()
        self.until("the end of what it began", lambda: laptop.jobs()["second"] == "verified")
        self.assertEqual(laptop.calls(), ["first", "second"])

    def test_a_laptop_that_is_back_soon_keeps_its_calls(self):
        self.both()
        laptop, standby = self.laptop, self.standby
        self.under_way()
        self.cut()
        # The standby has the queue by now, and would make this call again before the laptop is there
        # for half a minute.
        time.sleep(60 / PACE)
        self.assertIn("The laptop is away", standby.says())
        self.mend()
        # It hears that the laptop is there, and gives the queue back.
        self.until("the way back", lambda: "The laptop is back" in standby.says())
        time.sleep(40 / PACE)
        self.assertEqual((laptop.at_work(), standby.calls()), (1, []))
        (laptop.root / "hold").unlink()
        self.until("the second job", lambda: laptop.jobs()["second"] == "verified")
        self.until("its turn", lambda: "This computer works" in laptop.says())
        self.assertEqual((laptop.calls(), standby.calls()), (["first", "second"], []))

    def test_a_call_goes_on_if_somebody_ended_it_on_the_other_computer(self):
        self.both()
        laptop, standby = self.laptop, self.standby
        self.under_way()
        standby.spool("cloud", "standby", "--off")
        self.stopped()
        time.sleep(100 / PACE)
        self.assertEqual(laptop.at_work(), 1)
        (laptop.root / "hold").unlink()
        self.until("the end of what it began", lambda: laptop.jobs()["second"] == "verified")
        self.assertEqual((laptop.calls(), standby.calls()), (["first", "second"], []))

    def test_a_laptop_that_slept_asks_before_it_ends_a_call(self):
        self.both()
        laptop, standby = self.laptop, self.standby
        self.under_way()
        # Both sleep, so nobody took over. The lease still answers.
        for one in (standby, laptop):
            one.tell(signal.SIGSTOP)
        time.sleep(100 / PACE)
        laptop.tell(signal.SIGCONT)

        def spoke():
            return json.loads((self.lease / "lease.json").read_text())["last_beat"]

        self.until("its turn", lambda: spoke() > time.time() * PACE - 5)
        time.sleep(20 / PACE)
        self.assertEqual(laptop.at_work(), 1)
        (laptop.root / "hold").unlink()
        self.until("the second job", lambda: laptop.jobs()["second"] == "verified")
        self.assertEqual((laptop.calls(), standby.calls()), (["first", "second"], []))


if __name__ == "__main__":
    unittest.main()
