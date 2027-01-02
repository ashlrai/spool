//! Tests that stand beside the code they are for. A change that only makes code shorter has to
//! leave them as they are.
use crate::queue::improve::called_test;
use std::{collections::BTreeMap, path::Path};

/// Whether a line begins such a test, or something that only tests use.
fn begins(kind: &str, line: &str) -> bool {
    let starts = |words: &[&str]| words.iter().any(|word| line.starts_with(word));
    match kind {
        "rs" => {
            let mut words = line.split(|c: char| !c.is_alphanumeric());
            // `not(test)` is code, and so is what only has one more attribute in a test.
            let code = ["not(", "any(", "cfg_attr("]
                .iter()
                .any(|w| line.contains(w));
            line.starts_with("#[") && !code && words.any(|w| w == "test" || w == "rstest")
        }
        "py" | "pyi" => {
            let class = line.starts_with("class ") && line.contains("TestCase");
            class || starts(&["def test", "async def test", "class Test"])
        }
        "go" => starts(&["func Test", "func Benchmark", "func Example", "func Fuzz"]),
        "c" | "cc" | "cpp" | "cxx" | "h" | "hpp" | "m" | "mm" => {
            starts(&["TEST(", "TEST_F(", "TEST_P(", "TEST_CASE(", "- (void)test"])
        }
        "bats" | "cs" | "groovy" | "java" | "jl" | "kt" | "kts" | "php" | "scala" | "swift" => {
            let named = ["function test", "public function test", "func test"];
            let marked = [
                "@Test",
                "@test",
                "@ParameterizedTest",
                "[Test",
                "[Fact",
                "[Theory",
            ];
            starts(&named) || starts(&marked) || line.starts_with("#[Test")
        }
        "cjs" | "cts" | "dart" | "js" | "jsx" | "lua" | "mjs" | "mts" | "svelte" | "ts" | "tsx"
        | "vue" => {
            let calls = [
                "test(",
                "test.",
                "it(",
                "it.",
                "describe(",
                "describe.",
                "suite(",
            ];
            starts(&calls) || starts(&["group(", "if (import.meta.vitest"])
        }
        "cr" | "d" | "ex" | "exs" | "rb" | "zig" => {
            let words = [
                "def test_",
                "test \"",
                "test '",
                "it \"",
                "it '",
                "describe ",
            ];
            starts(&words) || starts(&["context ", "unittest"])
        }
        _ => false,
    }
}

/// What begins and ends a text that can go on over lines without their space before them.
fn texts(kind: &str) -> &'static [(&'static str, &'static str)] {
    match kind {
        "rs" => &[("r##\"", "\"##"), ("r#\"", "\"#")],
        "py" | "pyi" => &[("\"\"\"", "\"\"\""), ("'''", "'''")],
        "go" | "js" | "jsx" | "mjs" | "mts" | "svelte" | "ts" | "tsx" | "vue" => &[("`", "`")],
        "java" | "kt" | "scala" | "swift" => &[("\"\"\"", "\"\"\"")],
        _ => &[],
    }
}

/// What ends the text that this line leaves open for the next one.
fn open(kind: &str, line: &str, mut within: Option<&'static str>) -> Option<&'static str> {
    let mut rest = line;
    loop {
        if let Some(end) = within {
            let Some(at) = rest.find(end) else {
                return within;
            };
            (rest, within) = (&rest[at + end.len()..], None);
        } else {
            let found = |(begins, ends): &(&str, &'static str)| {
                Some((rest.find(begins)?, begins.len(), *ends))
            };
            let (at, long, ends) = texts(kind).iter().filter_map(found).min()?;
            (rest, within) = (&rest[at + long..], Some(ends));
        }
    }
}

/// A file by its lines.
struct Lines<'a> {
    kind: String,
    all: Vec<&'a str>,
    /// Whether each begins within a text.
    within: Vec<bool>,
}

impl<'a> Lines<'a> {
    fn of(name: &str, text: &'a str) -> Self {
        let kind = Path::new(name).extension().unwrap_or_default();
        let kind = kind.to_string_lossy().to_ascii_lowercase();
        let all: Vec<_> = text.lines().collect();
        let mut left = None;
        let each = all.iter().map(|line| {
            let within = left.is_some();
            left = open(&kind, line, left);
            within
        });
        let within = each.collect();
        Self { kind, all, within }
    }

    fn space(&self, at: usize) -> usize {
        self.all[at].len() - self.all[at].trim_start().len()
    }

    /// Whether this one says something about the next.
    fn marks(&self, at: usize) -> bool {
        let line = self.all[at].trim();
        !self.within[at] && ["@", "#[", "[", "//"].iter().any(|w| line.starts_with(w))
    }

    fn begins(&self, at: usize) -> bool {
        !self.within[at] && begins(&self.kind, self.all[at].trim())
    }

    /// Where what begins here ends: all that stands deeper belongs to it, and what closes it.
    fn end(&self, at: usize) -> usize {
        let own = self.space(at);
        let mut marked = self.marks(at);
        let mut to = at + 1;
        while to < self.all.len() {
            let line = self.all[to].trim();
            let deeper = line.is_empty() || self.within[to] || self.space(to) > own;
            let beside = self.space(to) == own;
            let closes = line.starts_with(['}', ')', ']']) || line == "end";
            if !deeper && !(beside && (marked || closes)) {
                break;
            }
            marked &= deeper || self.marks(to);
            to += 1;
        }
        to
    }

    fn text(&self, from: usize, to: usize) -> String {
        let lines = self.all[from..to].iter().map(|line| line.trim());
        let lines: Vec<_> = lines
            .filter(|line| !line.is_empty() && !line.starts_with("//"))
            .collect();
        lines.join("\n")
    }

    /// Take in what stands here. A new test may come beside the others, so what holds tests is
    /// taken apart, and each part has to stay as it is.
    fn take(&self, from: usize, to: usize, into: &mut Vec<String>) {
        let own = self.space(from);
        let deeper = |at: &usize| !self.all[*at].trim().is_empty() && self.space(*at) > own;
        let mut inner = (from..to).filter(deeper);
        let first = inner
            .next()
            .filter(|_| (from + 1..to).any(|at| self.space(at) > own && self.begins(at)));
        let Some(mut at) = first else {
            return into.push(self.text(from, to));
        };
        into.push(self.text(from, at));
        while at < to {
            if !deeper(&at) {
                at += 1;
                continue;
            }
            let end = self.end(at).min(to);
            self.take(at, end, into);
            at = end;
        }
    }
}

/// The tests in one file and what they use there, each without the space around it.
fn within(name: &str, text: &str) -> Vec<String> {
    let lines = Lines::of(name, text);
    let (mut tests, mut at) = (vec![], 0);
    while at < lines.all.len() {
        let line = lines.all[at].trim();
        let ends = |line: &&str| line.trim().is_empty() || line.contains("\"\"\"");
        if ["py", "pyi"].contains(&&*lines.kind) && line.starts_with(">>> ") {
            // An example in a comment runs, too.
            let long = lines.all[at..].iter().position(ends);
            let end = long.map_or(lines.all.len(), |long| at + long.max(1));
            tests.push(lines.text(at, end));
            at = end;
        } else if lines.begins(at) {
            let mut from = at;
            while from > 0 && lines.space(from - 1) == lines.space(at) && lines.marks(from - 1) {
                from -= 1;
            }
            let end = lines.end(at);
            lines.take(from, end, &mut tests);
            at = end;
        } else {
            at += 1;
        }
    }
    tests
}

/// Whether one of the tests in these files is not there any more, or is another one now.
pub(crate) fn changed(was: &BTreeMap<String, Vec<u8>>, is: &BTreeMap<String, Vec<u8>>) -> bool {
    let of = |files: &BTreeMap<String, Vec<u8>>| {
        let each = files.iter();
        let each = each.flat_map(|(name, text)| within(name, &String::from_utf8_lossy(text)));
        let mut all = BTreeMap::new();
        for test in each {
            *all.entry(test).or_insert(0) += 1;
        }
        all
    };
    let is = of(is);
    of(was).iter().any(|(test, many)| is.get(test) < Some(many))
}

/// Whether a file that only tests use is gone or has lost a line. No line of a case in a data
/// file or of a check in a script says that it is a test.
pub(crate) fn lost(was: &BTreeMap<String, Vec<u8>>, is: &BTreeMap<String, Vec<u8>>) -> bool {
    let lines = |text: &[u8]| {
        let mut all = BTreeMap::new();
        for line in String::from_utf8_lossy(text).lines() {
            *all.entry(line.trim().to_owned()).or_insert(0) += 1;
        }
        all.remove("");
        all
    };
    let mut tests = was.iter().filter(|(name, _)| called_test(name));
    tests.any(|(name, text)| {
        let Some(new) = is.get(name) else {
            return true;
        };
        let new = lines(new);
        lines(text)
            .iter()
            .any(|(line, many)| new.get(line) < Some(many))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether to make this of it takes a test out.
    fn takes(name: &str, was: &str, is: &str) -> bool {
        let files = |text: &str| BTreeMap::from([(name.to_owned(), text.as_bytes().to_vec())]);
        changed(&files(was), &files(is))
    }

    #[test]
    fn tests_beside_the_code_are_known_in_other_languages_too() {
        for (name, code, test, less) in [
            (
                "a.rs",
                "#[cfg(test)]\nuse x::Y;\npub fn a() -> u8 {\n    let b = 1;\n    b\n}\n",
                "#[cfg(test)]\nmod tests {\n    #[test]\n    fn a() {\n        one(r#\"\n}\nfn b\n\"#);\n        two();\n    }\n}\n",
                "        two();\n",
            ),
            (
                "a.rs",
                "#[cfg(not(test))]\nfn a() {\n    let b = 1;\n    b\n}\n",
                "#[tokio::test]\n#[ignore]\nasync fn a(\n    b: u8,\n) {\n    one();\n}\n",
                "    one();\n",
            ),
            (
                "a.py",
                "def a():\n    b = 1\n    return b\n",
                "@slow\ndef test_a():\n    one(\"\"\"\nx = 1\n\"\"\")\n\n    two()\n",
                "    two()\n",
            ),
            (
                "a.py",
                "import a\n",
                "class Own(unittest.TestCase):\n    def test_a(self):\n        one()\n\n    def test_b(self):\n        two()\n",
                "        two()\n",
            ),
            (
                "a.py",
                "",
                "def a():\n    \"\"\"One.\n\n    >>> a()\n    1\n    \"\"\"\n    b = 1\n    return b\n",
                "    1\n",
            ),
            (
                "a.ts",
                "export const a = () => {\n  const b = 1;\n  return b;\n};\n",
                "if (import.meta.vitest) {\n  test('a', () => {\n    one();\n  });\n}\n",
                "    one();\n",
            ),
            (
                "a_test.go",
                "func a() int {\n\tb := 1\n\treturn b\n}\n",
                "func TestA(t *testing.T) {\n\tone()\n}\n",
                "\tone()\n",
            ),
            (
                "A.java",
                "class A {\n",
                "  @Test\n  void a() {\n    one();\n  }\n}\n",
                "    one();\n",
            ),
            (
                "a.rb",
                "def a\n  b = 1\n  b\nend\n",
                "describe 'a' do\n  it 'is one' do\n    one\n  end\nend\n",
                "    one\n",
            ),
        ] {
            let both = format!("{code}{test}");
            assert!(both.contains(less), "{name}: {less}");
            assert!(takes(name, &both, code), "{name}: {test}");
            assert!(
                takes(name, &both, &both.replacen(less, "", 1)),
                "{name}: {less}"
            );
            let first = format!("return;\n{less}");
            assert!(
                takes(name, &both, &both.replacen(less, &first, 1)),
                "{name}: {less}"
            );
            // Only the code is another one.
            let shorter = both.replacen("b = 1", "", 1);
            assert!(
                shorter == both || !takes(name, &both, &shorter) || code.is_empty(),
                "{name}"
            );
            assert!(
                !takes(name, &both, &format!("{test}{code}")),
                "{name}: {test}"
            );
        }
        assert!(!takes("a.sh", "test -f a\nb\n", "b\n"));
    }

    #[test]
    fn a_new_test_may_come_beside_the_others() {
        for (name, own, new) in [
            (
                "a.rs",
                "#[cfg(test)]\nmod tests {\n    use super::*;\n\n    fn one() {\n        a();\n    }\n\n    #[test]\n    fn a() {\n        one();\n    }\nMORE}\n",
                "\n    #[test]\n    fn b() {\n        two();\n    }\n",
            ),
            (
                "a.py",
                "class Own(TestCase):\n    def setUp(self):\n        one()\n\n    def test_a(self):\n        self.a()\nMORE",
                "\n    def test_b(self):\n        two()\n",
            ),
            (
                "a.js",
                "describe('a', () => {\n  const b = one();\n  describe('b', () => {\n    it('c', () => {\n      a();\n    });\nMORE  });\n});\n",
                "    it('d', () => {\n      two();\n    });\n",
            ),
        ] {
            let was = own.replace("MORE", "");
            let both = own.replace("MORE", new);
            assert!(!takes(name, &was, &both), "{name}");
            assert!(takes(name, &both, &was), "{name}");
            // Not so for one more line in what they use.
            for line in ["one()", "a();", "self.a()"] {
                let is = was.replacen(line, &format!("return;\n{line}"), 1);
                assert!(is == was || takes(name, &was, &is), "{name}: {line}");
            }
        }
    }
}
