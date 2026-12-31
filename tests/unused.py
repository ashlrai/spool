"""Nothing stays that nobody uses: a style, a function or a type of the app, a function of a script.

The compiler finds these in Rust. A name counts as used if it stands anywhere else outside
the tests, so this finds what is certainly left over and never asks for more.
"""

import ast
from collections import Counter
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[1]
# A step that waits for its caller, with the issue that asks for it.
WAITS = {"codex_execution_proof": 704, "stop_idle": 1176}

APP = "desktop/src/**/*.ts desktop/src/**/*.tsx".split()
PAGES = "desktop/*.html desktop/*.ts desktop/scripts/*.mjs desktop/src/**/*.mjs site/*.html site/*.mjs brand/*.py brand/*.mjs".split()
SCRIPTS = "action/*.py adapters/**/*.py bench/**/*.py brand/*.py examples/**/*.py release/*.py training/*.py".split()
CALLERS = "src/**/*.rs *.json action.yml .github/workflows/*.yml adapters/*.json examples/**/*.json site/install.* release/*.sh".split()


def texts(forms):
    """Every file of these forms that is not a test."""
    paths = {path for form in forms for path in ROOT.glob(form) if path.is_file()}
    return [path.read_text(encoding="utf-8") for path in sorted(paths)
            if not re.search(r"^test_|\.(test|spec)\.", path.name) and "node_modules" not in path.parts]


def words(found):
    return Counter(word for text in found for word in re.findall(r"[A-Za-z_$][\w$]*", text))


def unused_styles(sheets, code):
    """The classes and variables of these style sheets that this code never names."""
    sheets = re.sub(r"/\*.*?\*/|url\([^)]*\)", "", sheets, flags=re.S)
    named = set(re.findall(r"[A-Za-z_][\w-]*", code))
    # `'tp-'+state` names every class that begins so, and the library names an icon like its component.
    begun = tuple(set(re.findall(r"((?:--)?[A-Za-z_][\w-]*-)(?:['\"`]|\$\{)", code)))
    icons = {"lucide", *("lucide" + re.sub("([A-Z])", r"-\1", word).lower() for word in named if word[0].isupper())}
    classes = set(re.findall(r"\.([A-Za-z_][\w-]*)", sheets)) - named - icons
    kept = set(re.findall(r"var\((--[\w-]+)", sheets)) | set(re.findall(r"--[\w-]+", code))
    variables = set(re.findall(r"(?<![\w-])(--[\w-]+)\s*:", sheets)) - kept
    return sorted(name for name in classes | variables if not name.startswith(begun or ("\0",)))


def unused_names(defined, everywhere):
    """What is defined here and named only there."""
    return sorted(name for name in defined if everywhere[name] < 2)


def of_typescript(text):
    return re.findall(r"^export (?:default )?(?:async )?(?:function\*?|const|let|class|type|interface|enum) ([\w$]+)", text, re.M)


def of_python(text):
    """The functions, classes and constants of a module."""
    module = ast.parse(text)
    # What a class was made from calls some of its methods, and Python those with underscores.
    called = {method for node in ast.walk(module) if isinstance(node, ast.ClassDef) and node.bases for method in node.body}
    for node in ast.walk(module):
        if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
            if node not in called and not node.name.startswith("__"):
                yield node.name
        elif isinstance(node, ast.Assign) and node in module.body:
            yield from (target.id for target in node.targets if isinstance(target, ast.Name))


class UnusedTests(unittest.TestCase):
    def test_every_style_of_the_app_has_a_use(self):
        sheets = "\n".join(texts(["desktop/src/**/*.css"]))
        self.assertEqual(unused_styles(sheets, "\n".join(texts([*APP, *PAGES]))), [])

    def test_every_part_of_the_app_has_a_use(self):
        defined = [name for text in texts(APP) for name in of_typescript(text)]
        self.assertGreater(len(defined), 300)
        self.assertEqual(unused_names(defined, words(texts([*APP, *PAGES]))), [])

    def test_every_function_of_a_script_has_a_use(self):
        defined = [name for text in texts(SCRIPTS) for name in of_python(text)]
        self.assertGreater(len(defined), 1000)
        self.assertEqual(unused_names(defined, words(texts([*SCRIPTS, *CALLERS]))), sorted(WAITS))


class FindTests(unittest.TestCase):
    def test_a_style_counts_as_used_by_its_name_its_beginning_or_its_icon(self):
        sheets = ".card,.gone:hover{color:var(--ink)} .tp-off{} .lucide-arrow-up{} .lucide-x{} /* .old */ :root{--ink:#000;--left:1px;--step-one:2px}"
        code = "<ArrowUp className={'card tp-'+state} style={{background:`var(--step-${kind})`}}/>"
        self.assertEqual(unused_styles(sheets, code), ["--left", "gone", "lucide-x"])

    def test_a_name_that_stands_only_where_it_is_defined_has_no_use(self):
        script = "export function used(){}\nexport const gone=1\nused()\n"
        self.assertEqual(unused_names(of_typescript(script), words([script])), ["gone"])
        script = ("GONE = 1\ndef used():\n    pass\nclass Left:\n    def __init__(self):\n        used()\n"
                  "    def nobody(self):\n        pass\nclass Page(Left):\n    def do_GET(self):\n        pass\nPage()\n")
        self.assertEqual(unused_names(of_python(script), words([script])), ["GONE", "nobody"])


if __name__ == "__main__":
    unittest.main()
