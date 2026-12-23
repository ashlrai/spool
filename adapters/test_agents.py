"""Replay sanitized recordings of real agent sessions. No network and no account."""
import json
from pathlib import Path
import unittest

HERE = Path(__file__).resolve().parent
RECORDINGS = HERE / "agents"
IDS = ("aider", "goose", "opencode", "pi")


def load(name):
    return json.loads((RECORDINGS / f"{name}.json").read_text(encoding="utf-8"))


def events(text):
    found = []
    for line in (text or "").splitlines():
        try:
            event = json.loads(line)
        except ValueError:
            continue
        if isinstance(event, dict):
            found.append(event)
    return found


def model_from_text(text, prefix):
    for line in (text or "").splitlines():
        if line.startswith(prefix):
            rest = line[len(prefix):].strip()
            return rest.split(" with ")[0].strip() or None
    return None


def model_from_argv(argv, flag):
    words = list(argv or [])
    if flag in words and words.index(flag) + 1 < len(words):
        value = words[words.index(flag) + 1]
        return value if value and not str(value).startswith("-") else None
    return None


def model_from_events(blobs):
    for blob in blobs:
        message = blob.get("message")
        if isinstance(message, dict) and isinstance(message.get("model"), str) and message["model"].strip():
            return message["model"].strip()
        value = blob.get("model")
        if isinstance(value, str) and value.strip():
            return value.strip()
    return None


def answered(recording):
    """The model that answered, from the recording itself."""
    agent = recording["agent"]
    stdout, stderr = recording.get("stdout") or "", recording.get("stderr") or ""
    if agent == "aider":
        return model_from_text(stdout, "Model:")
    if agent == "pi":
        return model_from_events(events(stdout))
    if agent == "opencode":
        # The JSON events of this run do not name the model.
        return model_from_argv(recording.get("argv"), "-m")
    if agent == "goose":
        # The quiet output of this run does not name the model.
        value = (recording.get("env") or {}).get("GOOSE_MODEL")
        return value.strip() if isinstance(value, str) and value.strip() else None
    return None


class RecordingTests(unittest.TestCase):
    def test_four_recordings_are_there_and_sanitized(self):
        found = sorted(path.stem for path in RECORDINGS.glob("*.json"))
        self.assertEqual(found, sorted(IDS))
        for name in IDS:
            path = RECORDINGS / f"{name}.json"
            blob = path.read_text(encoding="utf-8")
            recorded = json.loads(blob)
            self.assertEqual(recorded["agent"], name)
            self.assertEqual(recorded["kind"], "command")
            self.assertEqual(recorded["exit_code"], 0)
            self.assertEqual(recorded["program"], recorded["argv"][0])
            for private in ("/Users/", "/home/", "/tmp/", "sk-", "Bearer ", "OPENAI_API_KEY"):
                self.assertNotIn(private, blob, path)
            self.assertNotIn("\u2014", blob)

    def test_replay_reads_the_model_that_answered(self):
        expect = {
            "aider": "openai/qwen2.5-coder-1.5b-instruct",
            "opencode": "local/qwen2.5-coder-1.5b-instruct",
            "goose": "qwen2.5-coder-1.5b-instruct",
            "pi": "qwen2.5-coder-1.5b-instruct",
        }
        for name, model in expect.items():
            recorded = load(name)
            self.assertEqual(answered(recorded), model, name)
            self.assertEqual(recorded["expect"]["model"], model, name)

    def test_opencode_and_goose_do_not_take_the_model_from_quiet_output(self):
        opencode, goose = load("opencode"), load("goose")
        self.assertIsNone(model_from_events(events(opencode["stdout"])))
        self.assertIsNone(model_from_text(opencode["stdout"], "Model:"))
        self.assertEqual(answered(opencode), "local/qwen2.5-coder-1.5b-instruct")
        self.assertEqual(goose["stdout"].strip(), "OK")
        self.assertIsNone(model_from_events(events(goose["stdout"] + goose["stderr"])))
        self.assertEqual(answered(goose), "qwen2.5-coder-1.5b-instruct")
        bare = dict(goose, env={})
        self.assertIsNone(answered(bare))


if __name__ == "__main__":
    unittest.main()
