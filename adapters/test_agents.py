"""Replay sanitized recordings of real agent sessions. No network and no account."""
import json
from pathlib import Path
import unittest

HERE = Path(__file__).resolve().parent
RECORDINGS = HERE / "agents"
IDS = (
    "aider",
    "continue",
    "crush",
    "goose",
    "goose-acp",
    "kilo",
    "opencode",
    "opencode-acp",
    "openhands",
    "pi",
    "qwen-code",
    "qwen-code-acp",
    "vibe",
)
COMMAND = ("continue", "crush", "kilo", "openhands", "qwen-code", "vibe")
ACP = ("goose-acp", "opencode-acp", "qwen-code-acp")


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


def model_from_line(text, marker):
    for line in (text or "").splitlines():
        if marker in line:
            rest = line.split(marker, 1)[1].strip()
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


def named_model(value):
    if not isinstance(value, str) or not value.strip():
        return None
    text = value.strip()
    if "qwen2.5-coder-1.5b-instruct" in text and not text.startswith(("local/", "llamacpp/", "openai/")):
        return "qwen2.5-coder-1.5b-instruct"
    return text


def env_model(recording, key):
    value = (recording.get("env") or {}).get(key)
    return value.strip() if isinstance(value, str) and value.strip() else None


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
        found = named_model((result.get("models") or {}).get("currentModelId"))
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
        return None
    if agent == "kilo":
        texts = []
        for event in events(stdout):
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
        for event in events(stdout):
            message = event.get("llm_message") or {}
            if message.get("role") == "assistant":
                texts.append("".join(part.get("text") or "" for part in message.get("content") or []))
        return "".join(texts)
    return None


def answered(recording):
    """The model that answered, from the recording itself."""
    agent = recording["agent"]
    stdout, stderr = recording.get("stdout") or "", recording.get("stderr") or ""
    if agent == "aider":
        return model_from_text(stdout, "Model:")
    if agent in ("pi", "qwen-code"):
        blobs = json.loads(stdout) if agent == "qwen-code" else events(stdout)
        return model_from_events(blobs)
    if agent in ("opencode", "kilo", "crush"):
        # The JSON events of this run do not name the model.
        return model_from_argv(recording.get("argv"), "-m")
    if agent == "goose":
        # The quiet output of this run does not name the model.
        return env_model(recording, "GOOSE_MODEL")
    if agent == "openhands":
        return model_from_line(stdout, "initialized with model:")
    if agent == "continue":
        # The JSON output of this run does not name the model.
        return env_model(recording, "CONTINUE_MODEL")
    if agent == "vibe":
        # The JSON output of this run does not name the model.
        return env_model(recording, "VIBE_MODEL")
    if agent in ACP:
        return acp_model(acp_rows(recording))
    return None


class RecordingTests(unittest.TestCase):
    def test_recordings_are_there_and_sanitized(self):
        found = sorted(path.stem for path in RECORDINGS.glob("*.json"))
        self.assertEqual(found, sorted(IDS))
        for name in IDS:
            path = RECORDINGS / f"{name}.json"
            blob = path.read_text(encoding="utf-8")
            recorded = json.loads(blob)
            self.assertEqual(recorded["agent"], name)
            self.assertIn(recorded["kind"], ("command", "acp"))
            self.assertEqual(recorded["exit_code"], 0)
            self.assertEqual(recorded["program"], recorded["argv"][0])
            for private in ("/Users/", "/home/", "/tmp/", "sk-", "Bearer ", "OPENAI_API_KEY"):
                self.assertNotIn(private, blob, path)
            self.assertNotIn("\u2014", blob)

    def test_replay_reads_the_model_that_answered(self):
        expect = {
            "aider": "openai/qwen2.5-coder-1.5b-instruct",
            "continue": "qwen2.5-coder-1.5b-instruct",
            "crush": "llamacpp/qwen2.5-coder-1.5b-instruct",
            "goose": "qwen2.5-coder-1.5b-instruct",
            "goose-acp": "qwen2.5-coder-1.5b-instruct",
            "kilo": "local/qwen2.5-coder-1.5b-instruct",
            "opencode": "local/qwen2.5-coder-1.5b-instruct",
            "opencode-acp": "local/qwen2.5-coder-1.5b-instruct",
            "openhands": "openai/qwen2.5-coder-1.5b-instruct",
            "pi": "qwen2.5-coder-1.5b-instruct",
            "qwen-code": "qwen2.5-coder-1.5b-instruct",
            "qwen-code-acp": "qwen2.5-coder-1.5b-instruct",
            "vibe": "qwen2.5-coder-1.5b-instruct",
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

    def test_command_recordings_keep_a_clean_answer(self):
        for name in COMMAND:
            recorded = load(name)
            self.assertEqual(recorded["kind"], "command", name)
            answer = command_answer(recorded)
            self.assertIsNotNone(answer, name)
            self.assertIn("OK", answer, name)

    def test_continue_vibe_kilo_and_crush_do_not_take_the_model_from_quiet_output(self):
        kilo, crush = load("kilo"), load("crush")
        self.assertIsNone(model_from_events(events(kilo["stdout"])))
        self.assertEqual(answered(kilo), "local/qwen2.5-coder-1.5b-instruct")
        self.assertEqual(crush["stdout"].strip(), "OK")
        self.assertEqual(answered(crush), "llamacpp/qwen2.5-coder-1.5b-instruct")
        for name, key in (("continue", "CONTINUE_MODEL"), ("vibe", "VIBE_MODEL")):
            recorded = load(name)
            self.assertNotIn("qwen2.5-coder-1.5b-instruct", recorded["stdout"])
            self.assertEqual(answered(recorded), "qwen2.5-coder-1.5b-instruct")
            bare = dict(recorded, env={})
            self.assertIsNone(answered(bare))
            self.assertEqual(recorded["env"][key], "qwen2.5-coder-1.5b-instruct")

    def test_kilo_answer_holds_ok_inside_a_json_block(self):
        answer = command_answer(load("kilo"))
        self.assertNotEqual(answer.strip(), "OK")
        self.assertIn("OK", answer)

    def test_acp_recordings_replay_the_transcript(self):
        for name in ACP:
            recorded = load(name)
            self.assertEqual(recorded["kind"], "acp", name)
            rows = acp_rows(recorded)
            self.assertGreaterEqual(len(rows), 4, name)
            methods = []
            for row in rows:
                self.assertIn(row.get("dir"), ("client", "agent"), name)
                message = row.get("msg") or {}
                self.assertEqual(message.get("jsonrpc"), "2.0", name)
                if message.get("method"):
                    methods.append(message["method"])
            self.assertIn("initialize", methods, name)
            self.assertIn("session/new", methods, name)
            self.assertIn("session/prompt", methods, name)
            self.assertEqual(acp_answer(rows), "OK", name)
            self.assertEqual(answered(recorded), recorded["expect"]["model"], name)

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
        self.assertEqual(answered(load("opencode-acp")), "local/qwen2.5-coder-1.5b-instruct")


if __name__ == "__main__":
    unittest.main()
