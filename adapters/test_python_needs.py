"""What a project in Python says that it needs, from files that look like those of real ones."""

from importlib import metadata
from pathlib import Path
import tempfile
import unittest

import python_needs

TO = "packages"


class NeedsTests(unittest.TestCase):
    def needs(self, files):
        with tempfile.TemporaryDirectory() as root:
            for name, text in files.items():
                file = Path(root, name)
                file.parent.mkdir(exist_ok=True)
                file.write_text(text, encoding="utf-8")
            found = python_needs.needs(Path(root), Path(root, TO))
            self.told = list(metadata.distributions(path=[str(Path(root, TO))]))
            self.told = [(one.metadata["Name"], one.version) for one in self.told]
            return found

    def test_the_project_and_its_tests_say_what_they_need(self):
        project = """
            [project]
            name = "My.Tool"
            dependencies = ["click>=8", 'tomli; python_version < "3.11"']
            [project.optional-dependencies]
            test = ["responses[all] ~= 0.25", "my-tool[fast]"]
            fast = ["orjson"]
            docs = ["sphinx"]
            [dependency-groups]
            dev = [{include-group = "lint"}, "pytest-cov", {include-group = "dev"}]
            lint = ["ruff==0.5.0"]
            """
        self.assertEqual(
            self.needs({"pyproject.toml": project, "requirements.txt": "click==7.0\n"}),
            [
                "click>=8",
                'tomli; python_version < "3.11"',
                "responses[all] ~= 0.25",
                "orjson",
                "ruff==0.5.0",
                "pytest-cov",
            ],
        )

    def test_files_with_requirements_count_without_a_list_in_the_project(self):
        files = {
            "requirements.txt": "# What it needs\n--require-hashes\nattrs==23.1.0 \\\n    --hash=sha256:ab\nidna # why\n",
            "requirements-dev.txt": "-r requirements.txt\n-e .\npytest-mock\n",
            "requirements/tests.txt": "-c limits.txt\nfreezegun\n",
            "requirements/docs.txt": "sphinx\n",
            "pyproject.toml": "[tool.pytest.ini_options]\n",
        }
        found = self.needs(files)
        self.assertCountEqual(found, ["attrs==23.1.0", "idna", "pytest-mock", "freezegun"])

    def test_the_older_settings_count_too(self):
        settings = """
[options]
install_requires =
    attrs>=22 ; python_version > "3.7"
    idna
[options.extras_require]
testing = pytest-xdist
docs = sphinx
"""
        found = self.needs({"setup.cfg": settings, "requirements.txt": "idna==2\n"})
        self.assertEqual(found, ['attrs>=22 ; python_version > "3.7"', "idna", "pytest-xdist"])
        settings = "[options]\ninstall_requires = file: requirements.txt\n"
        found = self.needs({"setup.cfg": settings, "requirements.txt": "idna==2\n"})
        self.assertEqual(found, ["idna==2"])

    def test_what_the_registry_does_not_have_is_not_loaded(self):
        for line in [
            "a @ https://x/a.whl",
            "a@file:///etc",
            "git+https://x/a",
            "./a",
            "../a",
            "a/b",
            "--index-url https://x",
            "--extra-index-url=https://x",
            "-f https://x",
            "-e ./libs/a",
            "$(a)",
        ]:
            with self.subTest(line=line), self.assertRaises(python_needs.Elsewhere):
                self.needs({"requirements.txt": f"idna\n{line}\n"})

    def test_a_project_without_needs_says_none(self):
        self.assertEqual(self.needs({"pyproject.toml": '[project]\nname = "a"\n'}), [])

    def test_a_project_can_ask_python_for_its_own_version(self):
        for files, told in [
            ({"pyproject.toml": '[project]\nname = "My.Tool"\nversion = "1.2"\n'}, ("My.Tool", "1.2")),
            # Only building it would tell.
            ({"pyproject.toml": '[project]\nname = "a"\ndynamic = ["version"]\n'}, ("a", "0")),
            ({"setup.cfg": "[metadata]\nname = a\nversion = attr: a.version\n"}, ("a", "0")),
            ({"setup.cfg": "[metadata]\nname = a\nversion = 3.1\n"}, ("a", "3.1")),
        ]:
            self.needs(files)
            self.assertEqual(self.told, [told])
        for name in ["../a", "", "a\\nb"]:
            self.needs({"pyproject.toml": f'[project]\nname = "{name}"\n'})
            self.assertEqual(self.told, [])


if __name__ == "__main__":
    unittest.main()
