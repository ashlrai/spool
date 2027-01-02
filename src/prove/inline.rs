//! In Rust, most tests stand in the source file, below `#[cfg(test)]`. To see whether they fail
//! without the change, only they may come from the changed file.
use std::ops::Range;

/// The file as it was, with the tests that it has now. None if the whole file counts as the test:
/// there are no such tests in it, or this cannot tell them from the code.
pub(super) fn with_tests_of(name: &str, was: &str, is: &str) -> Option<String> {
    if !is_source(name) {
        return None;
    }
    let (old, new) = (Tests::find(was)?, Tests::find(is)?);
    // One inside the code belongs to it, such as a method for tests alone. A test that needs it
    // would not even build without it, which says nothing about the change.
    if new.apart.is_empty() || old.within(was) != new.within(is) {
        return None;
    }
    let mut text = old.without(was);
    for tests in &new.apart {
        text.push('\n');
        text.push_str(&is[tests.clone()]);
        text.push('\n');
    }
    Some(text)
}

/// Whether this is a file of Rust with code in it, as far as its name can tell.
pub(super) fn is_source(name: &str) -> bool {
    let all_tests = |part: &str| matches!(part, "tests" | "test" | "benches" | "examples");
    let path = name.strip_suffix(".rs");
    path.is_some_and(|path| !path.split('/').any(all_tests))
}

/// Where its tests stand, if it has any.
pub(super) fn apart(text: &str) -> Vec<Range<usize>> {
    let found = Tests::find(text).unwrap_or_default();
    [found.apart, found.inside].concat()
}

/// Where a file says `#[cfg(test)]`.
#[derive(Default)]
struct Tests {
    /// Whole items of the file, with their attributes and comments.
    apart: Vec<Range<usize>>,
    /// Inside another item.
    inside: Vec<Range<usize>>,
}

impl Tests {
    fn find(text: &str) -> Option<Self> {
        let mut found = Self::default();
        let mut read = Reader { text, at: 0 };
        found.block(&mut read, 0)?;
        Some(found)
    }

    fn within<'a>(&self, text: &'a str) -> Vec<&'a str> {
        self.inside.iter().map(|part| &text[part.clone()]).collect()
    }

    fn without(&self, text: &str) -> String {
        let (mut left, mut at) = (String::new(), 0);
        for part in &self.apart {
            left.push_str(&text[at..part.start]);
            at = part.end;
        }
        left + &text[at..]
    }

    /// Reads items until the end of the text or of the braces around them.
    fn block(&mut self, read: &mut Reader, depth: usize) -> Option<()> {
        // Where the present item begins, and whether it is for tests alone.
        let (mut start, mut tests) = (None, false);
        while let Some((at, token)) = read.next()? {
            let begins = *start.get_or_insert(at);
            let mut ends = false;
            match token {
                Token::Attribute(text) => {
                    tests |= only_tests(text);
                    ends = text.starts_with("#!");
                }
                Token::Sign('}') => return (depth > 0).then_some(()),
                Token::Sign(')' | ']') => return None,
                _ if tests => {
                    read.item(at, token)?;
                    let part = begins..read.at;
                    if depth == 0 {
                        self.apart.push(part);
                    } else {
                        self.inside.push(part);
                    }
                    ends = true;
                }
                Token::Sign('{') => {
                    self.block(read, depth + 1)?;
                    ends = true;
                }
                Token::Sign('(' | '[') => read.group()?,
                Token::Sign(';' | ',') => ends = true,
                Token::Sign(_) | Token::Word(_) => {}
            }
            if ends {
                (start, tests) = (None, false);
            }
        }
        (depth == 0).then_some(())
    }
}

fn only_tests(attribute: &str) -> bool {
    let text: String = attribute.split_whitespace().collect();
    text == "#[cfg(test)]" || text.starts_with("#[cfg(all(test,")
}

enum Token<'a> {
    /// `#[…]` or `#![…]`. A comment is one too, as it goes with what follows it.
    Attribute(&'a str),
    Word(&'a str),
    Sign(char),
}

/// Reads what the compiler would see, so no brace in a comment or a string counts.
struct Reader<'a> {
    text: &'a str,
    at: usize,
}

impl<'a> Reader<'a> {
    fn rest(&self) -> &'a str {
        &self.text[self.at..]
    }

    fn skip(&mut self, more: usize) -> &'a str {
        let from = self.at;
        self.at += more;
        &self.text[from..self.at]
    }

    /// Up to and with the next `end`.
    fn past(&mut self, end: &str) -> Option<&'a str> {
        let more = self.rest().find(end)? + end.len();
        Some(self.skip(more))
    }

    /// The outer None means that the text does not read as Rust, the inner one that it ends.
    #[allow(clippy::option_option)]
    fn next(&mut self) -> Option<Option<(usize, Token<'a>)>> {
        let rest = self.rest();
        self.skip(rest.len() - rest.trim_start().len());
        let (at, rest) = (self.at, self.rest());
        let Some(first) = rest.chars().next() else {
            return Some(None);
        };
        if rest.starts_with("//") || rest.starts_with("/*") {
            if rest.starts_with("//") {
                self.skip(rest.find('\n').unwrap_or(rest.len()));
            } else {
                self.comment()?;
            }
            // These two say something about what they stand in.
            let of_the_file = rest[2..].starts_with('!');
            let kind = if of_the_file { "#!" } else { "//" };
            return Some(Some((at, Token::Attribute(kind))));
        }
        if rest.starts_with("#[") || rest.starts_with("#![") {
            self.skip(rest.find('[')? + 1);
            self.group()?;
            return Some(Some((at, Token::Attribute(&self.text[at..self.at]))));
        }
        if first == '"' {
            self.skip(1);
            self.string()?;
            return Some(Some((at, Token::Sign('"'))));
        }
        if first == '\'' {
            self.quote()?;
            return Some(Some((at, Token::Sign('\''))));
        }
        if first.is_alphanumeric() || first == '_' {
            let word = |c: char| !(c.is_alphanumeric() || c == '_');
            let word = self.skip(rest.find(word).unwrap_or(rest.len()));
            self.prefixed(word)?;
            return Some(Some((at, Token::Word(word))));
        }
        self.skip(first.len_utf8());
        Some(Some((at, Token::Sign(first))))
    }

    /// The string or the raw name that a prefix such as `br` belongs to.
    fn prefixed(&mut self, word: &str) -> Option<()> {
        let rest = self.rest();
        let marks = rest.len() - rest.trim_start_matches('#').len();
        if matches!(word, "r" | "br" | "cr") && rest[marks..].starts_with('"') {
            self.skip(marks + 1);
            self.past(&format!("\"{}", "#".repeat(marks)))?;
        } else if matches!(word, "b" | "c") && rest.starts_with('"') {
            self.skip(1);
            self.string()?;
        } else if word == "b" && rest.starts_with('\'') {
            self.quote()?;
        } else if word == "r" && marks == 1 {
            self.skip(1);
        }
        Some(())
    }

    fn string(&mut self) -> Option<()> {
        loop {
            let more = self.rest().find(['"', '\\'])?;
            let end = self.skip(more + 1).ends_with('"');
            if end {
                return Some(());
            }
            let next = self.rest().chars().next()?;
            self.skip(next.len_utf8());
        }
    }

    /// A character, or the name of a lifetime.
    fn quote(&mut self) -> Option<()> {
        self.skip(1);
        let mut next = self.rest().chars();
        let (first, second) = (next.next()?, next.next());
        if first == '\\' {
            self.skip(1);
            let after = self.rest().chars().next()?;
            self.skip(after.len_utf8());
            self.past("'")?;
        } else if second == Some('\'') {
            self.skip(first.len_utf8() + 1);
        }
        Some(())
    }

    fn comment(&mut self) -> Option<()> {
        self.skip(2);
        let mut open = 1;
        while open > 0 {
            let rest = self.rest();
            let more = rest.find("/*").unwrap_or(rest.len()).min(rest.find("*/")?);
            open = if rest[more..].starts_with("/*") {
                open + 1
            } else {
                open - 1
            };
            self.skip(more + 2);
        }
        Some(())
    }

    /// To the end of the brackets that were just opened.
    fn group(&mut self) -> Option<()> {
        let mut open = 1;
        while open > 0 {
            match self.next()??.1 {
                Token::Sign('(' | '[' | '{') => open += 1,
                Token::Sign(')' | ']' | '}') => open -= 1,
                _ => {}
            }
        }
        Some(())
    }

    /// To the end of the item that begins with this, at this place.
    fn item(&mut self, mut at: usize, mut token: Token<'a>) -> Option<()> {
        // `use a::{b};` and `const A: B = B {};` go on after their braces. A field or a match arm
        // begins with no such word, and ends before a comma or with what it is in.
        let (mut first, mut to_the_sign) = (None, false);
        loop {
            match token {
                Token::Word("pub") if first.is_none() => {}
                Token::Word(word) => {
                    let first = *first.get_or_insert(word);
                    let long = matches!(first, "use" | "const" | "static" | "type" | "let");
                    to_the_sign = long && (to_the_sign || word == first) && word != "fn";
                }
                Token::Sign('{') => {
                    self.group()?;
                    if !to_the_sign {
                        return Some(());
                    }
                }
                Token::Sign('(' | '[') => self.group()?,
                Token::Sign(')' | ']' | '}') => {
                    self.at = at;
                    return Some(());
                }
                Token::Sign(',') if !first.is_some_and(begins_an_item) => return Some(()),
                Token::Sign(';') => return Some(()),
                _ => {}
            }
            (at, token) = self.next()??;
        }
    }
}

fn begins_an_item(word: &str) -> bool {
    #[rustfmt::skip]
    let words = [
        "async", "const", "enum", "extern", "fn", "impl", "let", "macro_rules", "mod", "static", "struct",
        "trait", "type", "union", "unsafe", "use",
    ];
    words.contains(&word)
}

#[cfg(test)]
mod tests {
    use super::with_tests_of;

    fn mixed(was: &str, is: &str) -> Option<String> {
        let words = |text: String| text.split_whitespace().collect::<Vec<_>>().join(" ");
        with_tests_of("src/lib.rs", was, is).map(words)
    }

    #[test]
    fn only_the_tests_come_from_the_changed_file() {
        let was = "//! What it is.\nuse a::B;\n\n/// Adds.\nfn add() { 1 }\n\n\
                   // Its tests.\n#[cfg(test)]\nmod tests { #[test] fn one() {} }\n";
        let is = "//! What it is.\nuse a::B;\n\n/// Adds.\nfn add() { 2 }\n\n\
                  #[cfg(test)]\nuse a::{C, D};\n#[cfg(all(test, unix))]\n#[path = \"b.rs\"]\nmod more;\n\
                  /// Two.\n#[allow(dead_code)]\n#[cfg(test)]\nmod tests { #[test] fn two() {} }\nfn last() {}\n";
        let text = mixed(was, is).unwrap();
        assert_eq!(
            text,
            "//! What it is. use a::B; /// Adds. fn add() { 1 } #[cfg(test)] use a::{C, D}; \
             #[cfg(all(test, unix))] #[path = \"b.rs\"] mod more; /// Two. #[allow(dead_code)] \
             #[cfg(test)] mod tests { #[test] fn two() {} }"
        );
        // The first tests that a file gets.
        assert_eq!(
            mixed(
                "fn a() {}",
                "fn a() { b() } #[cfg(test)] const C: D = D { e: 1 };"
            )
            .unwrap(),
            "fn a() {} #[cfg(test)] const C: D = D { e: 1 };"
        );
    }

    #[test]
    fn a_brace_in_a_text_a_comment_or_a_character_is_none() {
        let odd = [
            r#"fn f() { g("}\\\"", '}', '\'', b'{', '\u{7d}') }"#,
            r##"fn f<'a>(x: &'a str) -> &'static str { r#"}"}"# }"##,
            "fn f() { /* } /* { */ */ g() // }\n }",
            "fn f() -> [u8; 2] { 'a: loop { break 'a r#type(b\"}\") } }",
        ];
        for code in odd {
            let tests = format!("#[cfg(test)] mod tests {{ {code} }}");
            let is = format!("{code} fn new() {{}} {tests} fn last() {{}}");
            assert_eq!(
                with_tests_of("src/a.rs", code, &is).unwrap(),
                format!("{code}\n{tests}\n"),
                "{code}"
            );
        }
        assert_eq!(
            mixed("fn a() {}", "fn a() { \"} #[cfg(test)] mod b {}"),
            None
        );
        assert_eq!(mixed("fn a() {}", "fn a() }{ #[cfg(test)] mod b {}"), None);
    }

    #[test]
    fn what_tests_need_inside_the_code_is_no_change_of_it() {
        let of = |inside: &str, tail: &str| {
            format!("struct A {{ {inside} b: u8 }} #[cfg(test)] mod tests {{ {tail} }}")
        };
        for (inside, other) in [
            ("#[cfg(test)] c: [u8; 2],", "#[cfg(test)] d: u8,"),
            (
                "#[cfg(test)] fn c<D, E>() {}",
                "#[cfg(test)] fn c<D, F>() {}",
            ),
        ] {
            let text = mixed(&of(inside, ""), &of(inside, "x")).unwrap();
            assert_eq!(text, of(inside, "x"));
            assert_eq!(mixed(&of(inside, ""), &of(other, "x")), None);
            assert_eq!(mixed(&of("", ""), &of(other, "x")), None);
        }
    }

    #[test]
    fn a_file_of_tests_counts_as_a_whole() {
        let (was, is) = (
            "fn help() { 1 }",
            "fn help() { 2 } #[cfg(test)] mod tests {}",
        );
        for name in [
            "tests/a.rs",
            "a/tests/b/c.rs",
            "src/tests.rs",
            "src/a.py",
            "benches/a.rs",
        ] {
            assert_eq!(with_tests_of(name, was, is), None, "{name}");
        }
        assert_eq!(mixed(was, "fn help() { 2 } #[test] fn one() {}"), None);
        // It is in the code for more than tests.
        assert_eq!(
            mixed(was, "#[cfg(any(test, feature = \"a\"))] mod b {}"),
            None
        );
    }
}
