"""Runs one test many times on Windows and prints what stood in its way when it fails."""
import io, os, sys, time, traceback, unittest

sys.path.insert(0, "adapters")
import storage, test_storage

said = []


def watch(frame, event, arg):
    if frame.f_code.co_filename != storage.__file__ or frame.f_code.co_name not in ("removal", "clear", "measure", "patiently"):
        return None
    def line(frame, event, arg):
        if event == "exception":
            said.append(f"{frame.f_code.co_name}:{frame.f_lineno} {arg[0].__name__} {arg[1]}")
        if event == "return" and frame.f_code.co_name == "measure":
            own = frame.f_locals
            row = own["row"]
            said.append(f"measure:{frame.f_lineno} moved={own['moved']} used={getattr(row, 'used', None)!r} since={own['since']!r} "
                        f"active={getattr(row, 'active', None)} last={getattr(own.get('item'), 'path', None)}")
        return line
    return line


bad = 0
end = time.time() + 400
n = 0
while time.time() < end and bad < 6:
    n += 1
    said.clear()
    suite = unittest.defaultTestLoader.loadTestsFromName("StorageTests.test_a_junction_leads_nowhere", test_storage)
    sys.settrace(watch)
    result = unittest.TextTestRunner(stream=io.StringIO()).run(suite)
    sys.settrace(None)
    if not result.wasSuccessful():
        bad += 1
        print("FAILED", n, *said, sep="\n   ", flush=True)
    elif n == 1:
        print("passed", *said, sep="\n   ", flush=True)
print(n, "runs", bad, "failed")
