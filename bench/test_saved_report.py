"""Offline --report-only tests: real temporary JSON, no subprocess dispatch."""
from contextlib import redirect_stdout, ExitStack
from io import StringIO
import json
import os
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import ways


class SavedReportTests(unittest.TestCase):
    def setUp(self):
        if not ways.SAVED_DESCRIPTOR_IO:
            self.skipTest("descriptor-relative reads unavailable")
        root = tempfile.TemporaryDirectory()
        self.addCleanup(root.cleanup)
        self.root = Path(root.name).resolve()
        self.args = SimpleNamespace(out=self.root / "out", ways=["base", "new"])
        self.tasks = [dict(commit="a"*40), dict(commit="b"*40)]

    def file(self, task, way, number=0, run="way"):
        return ways.record(ways.homes(self.args, self.tasks[task], way)[number], run)

    def put(self, path, data):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(data), encoding="utf-8")

    def event(self, name, **detail):
        return dict(event=name, detail=detail)

    def snapshot(self):
        return {str(p.relative_to(self.root)): p.read_bytes() for p in self.root.rglob("*") if p.is_file()}

    def test_real_json_all_attempts_and_no_dispatch(self):
        self.put(self.file(0,"base"), {"events":[self.event("joined",elapsed_ms=20), self.event("reply",tokens=100), self.event("check",passed=True)]})
        self.put(self.file(0,"new"), {"events":[self.event("joined",elapsed_ms=60), self.event("reply")]})
        self.put(self.file(0,"new",1), {"events":[self.event("joined",elapsed_ms=5), self.event("reply",tokens=40), self.event("check",passed=True)]})
        self.put(self.file(1,"base"), {"events":[self.event("check",passed=False)]})
        self.put(self.file(1,"new"), {"events":[]})
        manifest = self.root / "tasks.json"
        self.put(manifest, self.tasks)
        before = self.snapshot()
        output = StringIO()
        argv = ["ways.py", str(self.root/"nonexistent-spool"), str(self.root/"factory"),
                str(self.root/"project"), str(manifest), str(self.args.out), "--ways", "base,new", "--report-only"]
        with ExitStack() as stack:
            for name in ("reached","prepare","ask","run","multiwriter","ThreadPoolExecutor","Lock","save"):
                stack.enter_context(patch.object(ways,name,side_effect=AssertionError(f"called {name}")))
            stack.enter_context(patch.object(ways.subprocess,"run",side_effect=AssertionError("subprocess")))
            stack.enter_context(patch.object(sys,"argv",argv))
            stack.enter_context(redirect_stdout(output))
            ways.main()
        data = json.loads(output.getvalue())
        self.assertEqual(self.snapshot(),before)
        self.assertEqual(data["summary"]["base"]["first_readable_passed"],1)
        self.assertEqual(data["summary"]["base"]["first_readable_failed"],1)
        self.assertEqual(data["summary"]["new"]["first_readable_passed"],1)
        self.assertEqual(data["summary"]["new"]["without_readable_answer"],1)
        self.assertEqual(data["summary"]["new"]["observed_joined_ms"],65)
        self.assertEqual(data["summary"]["new"]["observed_tokens"],40)
        new = data["assigned"]["a"*40]["new"]
        self.assertEqual([a["state"] for a in new], ["inconclusive","conclusive","missing"])
        self.assertEqual(new[0]["replies_with_unknown_tokens"],1)
        self.assertIsNone(new[0]["observed_tokens"])
        self.assertIsNone(data["assigned"]["b"*40]["new"][0]["observed_joined_ms"])
        self.assertFalse(data["usage_complete"])
        self.assertIsNone(data["elapsed_wall_seconds"])
        self.assertIsNone(data["actual_cost"])

    def test_corrupt_duplicate_wrong_shape_and_missing(self):
        invalid = self.file(0,"base")
        invalid.parent.mkdir(parents=True)
        invalid.write_text('{"events":[],"events":[]}',encoding="utf-8")
        self.put(self.file(0,"base",1), {"events":[self.event("check",passed="true")]})
        self.put(self.file(0,"base",2), {"events":[self.event("joined",elapsed_ms=-1)]})
        data = ways.saved_report(self.args,self.tasks)["assigned"]["a"*40]
        self.assertEqual([a["state"] for a in data["base"]],["invalid"]*3)
        self.assertEqual([a["state"] for a in data["new"]],["missing"]*3)

    def test_aliases_rejected_before_reads(self):
        for tasks, names in [([dict(commit="a"*40),dict(commit="a"*12+"b"*28)],["base"]),
                ([dict(commit="../escape")],["base"]), (self.tasks,["x:y","x-then-y"]),
                (self.tasks,["X","x"]), (self.tasks,["../escape"]), (self.tasks,["base","base"])]:
            self.args.ways=names
            with patch.object(ways,"saved_attempt",side_effect=AssertionError("read before validation")):
                with self.assertRaises(ValueError):
                    ways.saved_report(self.args,tasks)

    def test_unreadable_and_symlink(self):
        path = self.file(0,"base")
        self.put(path, {"events":[]})
        real_open = os.open
        def opened(p,*a,**k):
            if p == path.name:
                raise PermissionError("fixture denial")
            return real_open(p,*a,**k)
        with patch.object(os,"open",opened):
            data = ways.saved_report(self.args,self.tasks)
        self.assertEqual(data["assigned"]["a"*40]["base"][0]["state"],"unreadable")
        path.unlink()
        other = self.root/"other"
        self.put(other, {"events":[self.event("check",passed=True)]})
        try:
            path.symlink_to(other)
        except OSError:
            self.skipTest("symlinks unavailable")
        self.assertEqual(ways.saved_report(self.args,self.tasks)["assigned"]["a"*40]["base"][0]["state"],"invalid")

    def test_batch_reads_component_and_assembly_and_requires_result(self):
        self.args.ways=["base&new"]
        home = ways.homes(self.args,self.tasks[0],"base&new")[0]
        self.put(home/"batch.json",{"jobs":[{"id":"writer-1"},{"id":"writer-2"}]})
        self.put(ways.record(home,"parts-writer-1"),{"events":[self.event("joined",elapsed_ms=7),self.event("reply",tokens=0),self.event("check",passed=True)]})
        self.put(ways.record(home,"parts-writer-2"),{"events":[self.event("joined",elapsed_ms=8),self.event("reply")]})
        self.put(ways.record(home),{"events":[self.event("joined",elapsed_ms=2),self.event("check",passed=True)]})
        self.assertEqual(ways.saved_attempt(self.args,home,"base&new")["state"],"inconclusive")
        self.put(home/"result.json",{"passed":True,"seconds":999,"tokens":999})
        self.assertEqual(ways.saved_attempt(self.args,home,"base&new")["state"],"invalid")
        self.put(ways.record(home,"parts-writer-2"),{"events":[self.event("joined",elapsed_ms=8),self.event("reply"),self.event("check",passed=True)]})
        a=ways.saved_attempt(self.args,home,"base&new")
        self.assertEqual((a["state"],a["observed_joined_ms"],a["observed_tokens"]),("conclusive",17,0))
        self.assertFalse(a["usage_complete"])
        self.put(ways.record(home,"parts-writer-2"),{"events":[self.event("check",passed=False)]})
        self.assertEqual(ways.saved_attempt(self.args,home,"base&new")["state"],"invalid")
        ways.record(home).unlink()
        self.assertEqual(ways.saved_attempt(self.args,home,"base&new")["state"],"invalid")
        self.put(home/"result.json",{"passed":False})
        self.put(ways.record(home,"parts-writer-2"),{"events":[self.event("check",passed=True)]})
        self.assertEqual(ways.saved_attempt(self.args,home,"base&new")["state"],"invalid")
        self.put(ways.record(home,"parts-writer-2"),{"events":[self.event("check",passed=False)]})
        self.assertEqual(ways.saved_attempt(self.args,home,"base&new")["passed"],False)

    def test_unsupported_has_no_pathname_fallback(self):
        with patch.object(ways,"SAVED_DESCRIPTOR_IO",False), patch.object(os,"open",side_effect=AssertionError("opened")):
            self.assertEqual(ways.saved_json(self.args.out,self.file(0,"base")),("unsupported",None))
            with self.assertRaisesRegex(ValueError,"descriptor-relative"):
                ways.saved_report(self.args,self.tasks)

    def test_hardlink_and_fifo_never_opened(self):
        path = self.file(0,"base")
        path.parent.mkdir(parents=True)
        outside = self.root/"synthetic-other"
        self.put(outside, {"events":[self.event("check",passed=True)]})
        os.link(outside,path)
        real_open = os.open
        def opened(name,*a,**k):
            if name == path.name:
                raise AssertionError("opening multiply linked file")
            return real_open(name,*a,**k)
        with patch.object(os,"open",opened):
            self.assertEqual(ways.saved_json(self.args.out,path),("invalid",None))
        path.unlink()
        os.mkfifo(path)
        with patch.object(os,"open",opened):
            self.assertEqual(ways.saved_json(self.args.out,path),("invalid",None))

    def test_swap_file_before_open_no_bytes_read(self):
        path = self.file(0,"base")
        outside = self.root/"synthetic-other"
        self.put(outside, {"events":[self.event("check",passed=True)]})
        for kind in ("symlink","fifo","regular","hardlink"):
            with self.subTest(kind=kind):
                self.put(path, {"events":[]})
                real_open = os.open
                def opened(name,*a,**k):
                    if name == path.name:
                        path.rename(path.with_name("held-original"))
                        if kind == "symlink":
                            path.symlink_to(outside)
                        elif kind == "fifo":
                            os.mkfifo(path)
                        elif kind == "hardlink":
                            os.link(outside,path)
                        else:
                            # Rename distinct extant file to avoid inode reuse in fixture.
                            other = self.root/"replacement"
                            self.put(other, {"events":[self.event("check",passed=True)]})
                            other.replace(path)
                    return real_open(name,*a,**k)
                with patch.object(os,"open",opened), patch.object(os,"read",side_effect=AssertionError("read swapped file")):
                    state, data = ways.saved_json(self.args.out,path)
                self.assertEqual((state,data),("invalid",None))
                path.unlink()
                path.with_name("held-original").unlink()

    def test_swap_directory_before_open_no_bytes_read(self):
        path = self.file(0,"base")
        self.put(path, {"events":[]})
        outside = self.root/"synthetic-other-dir"
        self.put(outside/"1"/".spool"/"runs"/"way"/"record.json", {"events":[self.event("check",passed=True)]})
        parent = path.parents[4]  # <prefix>/base
        self.assertEqual(parent.name,"base")
        held = parent.with_name("held-base")
        real_open = os.open
        def opened(name,*a,**k):
            if name == parent.name:
                parent.rename(held)
                parent.symlink_to(outside,target_is_directory=True)
            return real_open(name,*a,**k)
        with patch.object(os,"open",opened), patch.object(os,"read",side_effect=AssertionError("read swapped directory")):
            self.assertEqual(ways.saved_json(self.args.out,path),("invalid",None))

    def test_file_mutated_during_read_rejected(self):
        path = self.file(0,"base")
        self.put(path, {"events":[]})
        real_read = os.read
        changed = False
        def read(fd, num):
            nonlocal changed
            data = real_read(fd,num)
            if data and not changed:
                changed = True
                self.put(path, {"events":[self.event("check",passed=True)]})
            return data
        with patch.object(os,"read",read):
            self.assertEqual(ways.saved_json(self.args.out,path),("invalid",None))
        self.assertTrue(changed)


if __name__ == "__main__":
    unittest.main()
