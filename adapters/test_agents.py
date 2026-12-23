"""Replay a recorded session and read the catalog. No network and no account."""
import json
from pathlib import Path
import unittest

import worker

ROOT = Path(__file__).resolve().parent.parent
TABLE = json.loads((Path(__file__).with_name("agents.json")).read_text(encoding="utf-8"))
FIXTURES = ROOT / "tests" / "agents"


def fixture_paths():
    if not FIXTURES.is_dir():
        return []
    return sorted(FIXTURES.glob("*.json"))


class CatalogTests(unittest.TestCase):
    def test_one_row_is_enough_to_describe_an_agent(self):
        ids = [row["id"] for row in TABLE["agents"]]
        self.assertEqual(len(ids), len(set(ids)))
        for row in TABLE["agents"]:
            self.assertIn(row["kind"], ("builtin", "acp", "command"))
            if row["kind"] != "builtin":
                self.assertEqual(row["add"], "agent")
                self.assertTrue(row["program"])
                self.assertIn("tried", row)

    def test_a_tried_agent_has_a_sanitized_recording(self):
        for row in TABLE["agents"]:
            if row["kind"] == "builtin" or not row["tried"]:
                continue
            path = FIXTURES / f"{row['id']}.json"
            self.assertTrue(path.is_file(), path)
            recorded = json.loads(path.read_text(encoding="utf-8"))
            self.assertEqual(recorded["agent"], row["id"])
            blob = path.read_text(encoding="utf-8")
            for private in ("/Users/", "/home/", "/tmp/", "sk-", "Bearer ", "OPENAI_API_KEY"):
                self.assertNotIn(private, blob, path)
            self.assertNotIn("\u2014", blob)

    def test_the_model_comes_from_the_session_the_catalog_names(self):
        row = next(item for item in TABLE["agents"] if item["id"] == "cursor")
        session = {"models": {"currentModelId": "composer-2"}}
        self.assertEqual(worker.answered_model(row, session), "composer-2")
        self.assertIsNone(worker.answered_model(row, {"models": {}}))

    def test_plan_left_is_read_only_when_the_catalog_names_a_path(self):
        self.assertIsNone(worker.plan_left({"plan": None}, {"left": 3}))
        self.assertEqual(worker.plan_left({"plan": {"path": ["left"]}}, {"left": 3}), 3)

    def test_recordings_replay_without_a_network(self):
        rows = {row["id"]: row for row in TABLE["agents"]}
        found = []
        for path in fixture_paths():
            recorded = json.loads(path.read_text(encoding="utf-8"))
            row = rows[recorded["agent"]]
            self.assertTrue(row["tried"], path)
            self.assertEqual(recorded["kind"], row["kind"])
            self.assertEqual(recorded["program"], row["program"])
            model = worker.recorded_model(
                row,
                recorded.get("stdout") or "",
                recorded.get("stderr") or "",
                recorded.get("argv") or [],
                recorded.get("env") or {},
            )
            self.assertEqual(model, recorded["expect"]["model"], path)
            self.assertEqual(row.get("mark"), recorded["expect"]["mark"], path)
            command = [
                "python3", "-I", "worker.py", row["kind"], "--allow-remote",
                "--project", "/tmp/project",
            ]
            for folder in row.get("keep") or []:
                command += ["--keep", folder]
            command += ["--", row["program"], *(row.get("args") or [])]
            self.assertEqual(command[3], row["kind"])
            self.assertIn(row["program"], command)
            found.append(row["id"])
        self.assertEqual(found, ["aider", "goose", "opencode", "pi"])

    def test_opencode_and_goose_take_the_model_from_argv_or_env(self):
        rows = {row["id"]: row for row in TABLE["agents"]}
        opencode = json.loads((FIXTURES / "opencode.json").read_text(encoding="utf-8"))
        goose = json.loads((FIXTURES / "goose.json").read_text(encoding="utf-8"))
        self.assertIsNone(worker.recorded_model(rows["opencode"], opencode["stdout"], "", ["opencode", "run"], {}))
        self.assertEqual(
            worker.recorded_model(rows["opencode"], opencode["stdout"], "", opencode["argv"], {}),
            "local/qwen2.5-coder-1.5b-instruct",
        )
        self.assertIsNone(worker.recorded_model(rows["goose"], goose["stdout"], goose["stderr"], goose["argv"], {}))
        self.assertEqual(
            worker.recorded_model(rows["goose"], goose["stdout"], goose["stderr"], goose["argv"], goose["env"]),
            "qwen2.5-coder-1.5b-instruct",
        )


if __name__ == "__main__":
    unittest.main()
