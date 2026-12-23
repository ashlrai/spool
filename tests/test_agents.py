"""Replay sanitized recordings of real agent sessions. No network and no account."""
import json
from pathlib import Path
import re
import unittest

HERE = Path(__file__).resolve().parent
RECORDINGS = HERE / "agents"
IDS = (
    "continue",
    "crush",
    "goose-acp",
    "kilo",
    "openhands",
    "opencode-acp",
    "qwen-code",
    "qwen-code-acp",
    "vibe",
)
COMMAND = ("continue", "crush", "kilo", "openhands", "qwen-code", "vibe")
ACP = ("goose-acp", "opencode-acp", "qwen-code-acp")
MODEL = {
    "continue": "qwen2.5-coder-1.5b-instruct",
    "crush": "llamacpp/qwen2.5-coder-1.5b-instruct",
    "goose-acp": "qwen2.5-coder-1.5b-instruct",
    "kilo": "local/qwen2.5-coder-1.5b-instruct",
    "openhands": "openai/qwen2.5-coder-1.5b-instruct",
    "opencode-acp": "local/qwen2.5-coder-1.5b-instruct",
    "qwen-code": "qwen2.5-coder-1.5b-instruct",
    "qwen-code-acp": "qwen2.5-coder-1.5b-instruct",
    "vibe": "qwen2.5-coder-1.5b-instruct",
}
PRIVATE = ("/Users/", "/home/", "/tmp/", "127.0.0.1", "sk-", "Bearer ")


def load(name):
    return json.loads((RECORDINGS / f"{name}.json").read_text(encoding="utf-8"))


def json_lines(text):
    found = []
    for line in (text or "").splitlines():
        try:
            event = json.loads(line)
        except ValueError:
            continue
        if isinstance(event, dict):
            found.append(event)
    return found


def model_from_argv(argv, flag):
    words = list(argv or [])
    if flag in words and words.index(flag) + 1 < len(words):
        value = words[words.index(flag) + 1]
        return value if value and not str(value).startswith("-") else None
    return None


def named_model(value):
    if not isinstance(value, str) or not value.strip():
        return None
    text = value.strip()
    if "qwen2.5-coder-1.5b-instruct" in text and not text.startswith("local/") and not text.startswith("llamacpp/") and not text.startswith("openai/"):
        return "qwen2.5-coder-1.5b-instruct"
    return text


def command_answer(recording):
    agent = recording["agent"]
    stdout = recording.get("stdout") or ""
    if agent == "crush":
        return stdout.strip()
    if agent == "continue":
        return json.loads(stdout).get("response")
    if agent == "qwen-code":
        for event in json.loads(stdout):
            if event.get("type") == "result" and event.get("result"):
                return event["result"]
            message = event.get("message") or {}
            for part in message.get("content") or []:
                if part.get("type") == "text" and part.get("text"):
                    return part["text"]
        return None
    if agent == "kilo":
        texts = []
        for event in json_lines(stdout):
            part = event.get("part") or {}
            if part.get("type") == "text" and part.get("text"):
                texts.append(part["text"])
        return "".join(texts)
    if agent == "vibe":
        for item in json.loads(stdout):
            if item.get("role") == "assistant":
                return "".join(part.get("text") or "" for part in item.get("content") or [])
        return None
    if agent == "openhands":
        texts = []
        for event in json_lines(stdout):
            message = event.get("llm_message") or {}
            if message.get("role") == "assistant":
                texts.append("".join(part.get("text") or "" for part in message.get("content") or []))
        return "".join(texts)
    return None


def command_model(recording):
    agent = recording["agent"]
    stdout = recording.get("stdout") or ""
    if agent == "qwen-code":
        for event in json.loads(stdout):
            found = named_model(event.get("model"))
            if found:
                return found
            found = named_model((event.get("message") or {}).get("model"))
            if found:
                return found
        return None
    if agent in ("kilo", "crush"):
        return model_from_argv(recording.get("argv"), "-m")
    if agent == "openhands":
        for line in stdout.splitlines():
            if "initialized with model:" in line:
                return line.split("initialized with model:", 1)[1].strip()
        return None
    if agent in ("continue", "vibe"):
        # The command output of these two runs does not name the model.
        match = re.search(r"qwen2\.5-coder-1\.5b-instruct", recording.get("setup") or "")
        return match.group(0) if match else None
    return None


def acp_rows(recording):
    rows = []
    for line in (recording.get("stdout") or "").splitlines():
        if line.strip():
            rows.append(json.loads(line))
    return rows


def acp_answer(rows):
    chunks = []
    for row in rows:
        message = row.get("msg") or {}
        if message.get("method") != "session/update":
            continue
        update = (message.get("params") or {}).get("update") or {}
        if update.get("sessionUpdate") != "agent_message_chunk":
            continue
        text = (update.get("content") or {}).get("text") or ""
        if text:
            chunks.append(text)
    return "".join(chunks)


def acp_model(rows):
    model = None
    for row in rows:
        message = row.get("msg") or {}
        result = message.get("result") or {}
        models = result.get("models") or {}
        found = named_model(models.get("currentModelId"))
        if found:
            model = found
        for option in result.get("configOptions") or []:
            if option.get("id") == "model":
                found = named_model(option.get("currentValue"))
                if found:
                    model = found
        if message.get("method") == "session/set_config_option":
            params = message.get("params") or {}
            if params.get("configId") == "model":
                found = named_model(params.get("value"))
                if found:
                    model = found
        if message.get("method") == "session/update":
            update = (message.get("params") or {}).get("update") or {}
            if update.get("sessionUpdate") == "config_option_update":
                for option in update.get("configOptions") or []:
                    if option.get("id") == "model":
                        found = named_model(option.get("currentValue"))
                        if found:
                            model = found
            meta = update.get("_meta") or {}
            found = named_model((meta.get("executionLifecycle") or {}).get("model"))
            if found:
                model = found
            found = named_model(((meta.get("goose") or {}).get("inference") or {}).get("requestedModel"))
            if found:
                model = found
    return model


def acp_methods(rows):
    methods = []
    for row in rows:
        method = (row.get("msg") or {}).get("method")
        if method:
            methods.append(method)
    return methods


class RecordingTests(unittest.TestCase):
    def test_nine_recordings_are_there_and_sanitized(self):
        found = sorted(path.stem for path in RECORDINGS.glob("*.json"))
        self.assertEqual(found, sorted(IDS))
        for name in IDS:
            path = RECORDINGS / f"{name}.json"
            blob = path.read_text(encoding="utf-8")
            recorded = json.loads(blob)
            self.assertEqual(recorded["agent"], name)
            self.assertIn(recorded["worker_kind"], ("command", "acp"))
            self.assertEqual(recorded["exit_code"], 0)
            self.assertTrue(recorded["argv"])
            self.assertIsInstance(recorded["argv"][0], str)
            self.assertEqual(recorded["prompt"], "Reply with exactly OK")
            for private in PRIVATE:
                self.assertNotIn(private, blob, path)
            self.assertNotIn("\u2014", blob)

    def test_command_recordings_replay_the_answer_and_the_model(self):
        for name in COMMAND:
            recorded = load(name)
            self.assertEqual(recorded["worker_kind"], "command", name)
            answer = command_answer(recorded)
            self.assertIsNotNone(answer, name)
            self.assertIn("OK", answer, name)
            self.assertEqual(command_model(recorded), MODEL[name], name)
            self.assertTrue(recorded["model_answered"].startswith(MODEL[name]), name)

    def test_kilo_answer_is_a_json_block_that_holds_ok(self):
        recorded = load("kilo")
        answer = command_answer(recorded)
        self.assertNotEqual(answer.strip(), "OK")
        self.assertIn("OK", answer)
        self.assertEqual(command_model(recorded), "local/qwen2.5-coder-1.5b-instruct")

    def test_continue_and_vibe_do_not_take_the_model_from_quiet_output(self):
        for name in ("continue", "vibe"):
            recorded = load(name)
            self.assertNotIn("qwen2.5-coder-1.5b-instruct", recorded["stdout"])
            self.assertEqual(command_model(recorded), "qwen2.5-coder-1.5b-instruct")
            bare = dict(recorded, setup="")
            self.assertIsNone(command_model(bare))

    def test_acp_recordings_replay_the_transcript(self):
        for name in ACP:
            recorded = load(name)
            self.assertEqual(recorded["worker_kind"], "acp", name)
            rows = acp_rows(recorded)
            self.assertGreaterEqual(len(rows), 4, name)
            for row in rows:
                self.assertIn(row.get("dir"), ("client", "agent"), name)
                self.assertEqual((row.get("msg") or {}).get("jsonrpc"), "2.0", name)
            methods = acp_methods(rows)
            self.assertIn("initialize", methods, name)
            self.assertIn("session/new", methods, name)
            self.assertIn("session/prompt", methods, name)
            self.assertEqual(acp_answer(rows), "OK", name)
            self.assertEqual(acp_model(rows), MODEL[name], name)
            self.assertTrue(recorded["model_answered"].startswith(MODEL[name]), name)
            prompt = recorded.get("prompt_result") or {}
            self.assertEqual((prompt.get("result") or {}).get("stopReason"), "end_turn", name)

    def test_opencode_acp_selects_the_local_model_before_the_prompt(self):
        rows = acp_rows(load("opencode-acp"))
        started = None
        selected = None
        prompted = False
        for row in rows:
            message = row.get("msg") or {}
            result = message.get("result") or {}
            if started is None:
                for option in result.get("configOptions") or []:
                    if option.get("id") == "model":
                        started = option.get("currentValue")
            if message.get("method") == "session/set_config_option":
                selected = (message.get("params") or {}).get("value")
                self.assertFalse(prompted)
            if message.get("method") == "session/prompt":
                prompted = True
        self.assertEqual(started, "opencode/big-pickle")
        self.assertEqual(selected, "local/qwen2.5-coder-1.5b-instruct")
        self.assertTrue(prompted)
        self.assertEqual(acp_model(rows), "local/qwen2.5-coder-1.5b-instruct")


if __name__ == "__main__":
    unittest.main()
