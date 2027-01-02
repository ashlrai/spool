//! In Rust, most tests stand in the source file, below `#[cfg(test)]`. To see whether they fail
//! without the change, only they may come from the changed file.
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

/// A source file as it was, with the tests that it has now.
pub(super) struct Mixed {
    pub text: String,
    /// The same with the names that only the new code imports, if a test speaks of one. A test
    /// gets them from there with `use super::*`, so without them it fails whatever it says.
    pub named: Option<String>,
    /// The first without what is new in the modules of the tests. If that fails too, it is not
    /// for what they say.
    pub bare: String,
    /// Whether that is another file than before. If not, its tests are known to pass.
    pub stirred: bool,
}

/// What else a file has to name for the tests in new files, such as `mod slug`, and whether there
/// is code in that one, too. Then it comes without.
pub(super) type Modules = BTreeMap<String, bool>;

/// The file as it was, with the tests that it has now. None if the whole file counts as the test:
/// there are no such tests in it, or this cannot tell them from the code.
pub(super) fn with_tests_of(name: &str, was: &str, is: &str) -> Option<Mixed> {
    mixed(name, was, is, true, &Modules::new())
}

/// The same with these modules, and only with them if the file is not `named` for its tests.
pub(super) fn mixed(
    name: &str,
    was: &str,
    is: &str,
    named: bool,
    modules: &Modules,
) -> Option<Mixed> {
    if !is_source(name) {
        return None;
    }
    let (old, new) = (Tests::find(was)?, Tests::find(is)?);
    let wanted = |item: &Item| named && item.tests || modules.contains_key(&item.name(is));
    // One inside the code belongs to it, such as a method for tests alone. A test that needs it
    // would not even build without it, which says nothing about the change.
    let among = named && !was.is_empty() && old.within(was) != new.within(is);
    if among || !new.items.iter().any(wanted) {
        return None;
    }
    let text = old.with(was, (&new, is), &wanted, false);
    let beside = |own: &Tests, of: &str| {
        // The test in a file of its own goes, and what names it. That of a file that is missing
        // without the change stays, because that is no fault of the code.
        let take = |item: &Item| match modules.get(&item.name(of)) {
            Some(code) => *code,
            None => named && item.tests && !item.is_module(of),
        };
        old.with(was, (own, of), &take, true)
    };
    let (bare, own) = (beside(&new, is), beside(&old, was));
    let brought = new.brings(is, &old, was).filter(|_| named);
    Some(Mixed {
        stirred: bare.split_whitespace().ne(own.split_whitespace()),
        named: brought.map(|names| text.clone() + &names),
        text,
        bare,
    })
}

/// The module of this file, and the files that can name it.
pub(super) fn above(name: &str) -> Option<(String, [String; 4])> {
    let path = name.strip_suffix(".rs")?;
    let (at, module) = path.strip_suffix("/mod").unwrap_or(path).rsplit_once('/')?;
    let files = ["/lib.rs", "/main.rs", "/mod.rs", ".rs"];
    Some((
        format!("mod {module}"),
        files.map(|file| format!("{at}{file}")),
    ))
}

/// Whether this text names that module as a file, and if so whether for tests alone.
pub(super) fn names(text: &str, module: &str) -> Option<bool> {
    let items = Tests::find(text)?.items;
    let item = items
        .iter()
        .find(|item| !item.is_module(text) && item.name(text) == module);
    item.map(|item| item.tests)
}

/// Whether something inside the code is for tests alone and another one than before.
pub(super) fn among_code(name: &str, was: &str, is: &str) -> bool {
    let find = |text| Tests::find(text).filter(|_| is_source(name));
    let both = find(was).zip(find(is));
    both.is_some_and(|(old, new)| old.within(was) != new.within(is))
}

/// Whether the code is the same but for its tests and empty lines.
pub(super) fn same_code(was: &str, is: &str) -> bool {
    let code = |text: &str| {
        let code = Tests::find(text)?.without(text);
        let lines = code.lines().filter(|line| !line.trim().is_empty());
        Some(lines.map(str::to_owned).collect::<Vec<_>>())
    };
    code(was) == code(is)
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
    let apart = found.items.into_iter().filter(|item| item.tests);
    apart.map(|item| item.all).chain(found.inside).collect()
}

/// One of the file itself, such as a function or a module.
struct Item {
    /// With its attributes and comments.
    all: Range<usize>,
    /// Where it begins without them.
    at: usize,
    tests: bool,
}

impl Item {
    /// Whether it is a module that stands here, and not in a file of its own.
    fn is_module(&self, text: &str) -> bool {
        self.name(text).starts_with("mod ") && text[..self.all.end].ends_with('}')
    }

    /// What no other item beside it has, whoever may see it. An import has nothing but itself.
    fn name(&self, text: &str) -> String {
        let text = &text[self.at..self.all.end];
        let seen = text.strip_prefix("pub").map(str::trim_start);
        let seen = seen.map(|rest| match rest.starts_with('(') {
            true => rest.split_once(')').map_or("", |(_, rest)| rest),
            false => rest,
        });
        let text = seen.unwrap_or(text).trim_start();
        let most = if text.starts_with("use ") { ";" } else { "{;=" };
        let name = text.split(|c| most.contains(c)).next().unwrap_or_default();
        name.split_whitespace().collect::<Vec<_>>().join(" ")
    }
}

/// The words of a text that can be names.
fn words(text: &str) -> BTreeSet<&str> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .collect()
}

/// Where a file says `#[cfg(test)]`.
#[derive(Default)]
struct Tests {
    items: Vec<Item>,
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
        for item in self.items.iter().filter(|item| item.tests) {
            left.push_str(&text[at..item.all.start]);
            at = item.all.end;
        }
        left + &text[at..]
    }

    /// This file with some items of a later one. Each goes where the item of its name stood, or
    /// before what it stands before now: a macro has to be above what uses it. Its own tests
    /// stay only if they are wanted `beside` these.
    fn with(
        &self,
        was: &str,
        (new, is): (&Self, &str),
        take: &dyn Fn(&Item) -> bool,
        beside: bool,
    ) -> String {
        let old: Vec<_> = self.items.iter().map(|item| item.name(was)).collect();
        // What was for tests alone and is code now is no test.
        let code = new.items.iter().filter(|item| !item.tests);
        let code: BTreeSet<_> = code.map(|item| item.name(is)).collect();
        let stays = |(item, name): (&Item, _)| beside || !item.tests || code.contains(name);
        let mut stay: Vec<_> = self.items.iter().zip(&old).map(stays).collect();
        let mut hidden = BTreeSet::new();
        let (mut at, mut put) = (old.len(), vec![]);
        for item in new.items.iter().rev() {
            let name = item.name(is);
            let like =
                |tests| (0..old.len()).rfind(|i| old[*i] == name && self.items[*i].tests == tests);
            let like = like(item.tests).or_else(|| like(!item.tests));
            at = like.map_or(at, |like| at.min(like));
            if !take(item) {
                continue;
            }
            put.push((at, &is[item.all.clone()]));
            match like {
                Some(like) if self.items[like].tests => stay[like] = false,
                // A type can have more than one `impl`. Of all else there would be two.
                Some(like) if !name.starts_with("impl") => _ = hidden.insert(like),
                _ => {}
            }
        }
        let (mut text, mut from) = (String::new(), 0);
        for (i, item) in self.items.iter().enumerate() {
            text.push_str(&was[from..item.all.start]);
            while let Some((_, part)) = put.pop_if(|(at, _)| *at == i) {
                text.extend(["\n", part, "\n"]);
            }
            if hidden.contains(&i) {
                text.push_str("#[cfg(not(test))]\n");
            }
            from = if stay[i] {
                item.all.start
            } else {
                item.all.end
            };
        }
        text.push_str(&was[from..]);
        for (_, part) in put.iter().rev() {
            text.extend(["\n", part, "\n"]);
        }
        text
    }

    /// The names that only this later file imports for its code, for the tests that speak of one.
    fn brings(&self, is: &str, old: &Self, was: &str) -> Option<String> {
        let imports = |own: &Self, text: &str| {
            let all = own.items.iter().filter(|item| !item.tests);
            let all = all.map(|item| (item.all.start..item.at, item.name(text)));
            all.filter(|(_, name)| name.starts_with("use "))
                .collect::<Vec<_>>()
        };
        let known: BTreeSet<_> = imports(old, was)
            .into_iter()
            .map(|(_, name)| name)
            .collect();
        let common = ["", "as", "crate", "self", "std", "super", "use"];
        let tests = self.items.iter().filter(|item| item.tests);
        let asked: BTreeSet<_> = tests
            .flat_map(|item| words(&is[item.all.clone()]))
            .collect();
        let speaks = |name: &str| {
            let mut words = words(name)
                .into_iter()
                .filter(|word| !common.contains(word));
            name.ends_with('*') || words.any(|word| asked.contains(word))
        };
        let new = imports(self, is)
            .into_iter()
            .filter(|(_, name)| !known.contains(name));
        let new = new.filter(|(_, name)| speaks(name)).map(|(above, name)| {
            // It stands one module deeper there.
            let name = name.replacen("use super::", "use super::super::", 1);
            format!("{}pub(super) {name};\n", &is[above])
        });
        let new: String = new.collect();
        // What a file gets in this way gives way to its own names.
        (!new.is_empty()).then(|| {
            format!(
                "\n#[cfg(test)]\nmod names_of_the_change {{\n#![allow(unused_imports)]\n\
                 use super::*;\n{new}}}\n#[cfg(test)]\n#[allow(unused_imports)]\n\
                 use names_of_the_change::*;\n"
            )
        })
    }

    /// Reads items until the end of the text or of the braces around them.
    fn block(&mut self, read: &mut Reader, depth: usize) -> Option<()> {
        // Where the present item begins, with and without what stands above it, and whether it is
        // for tests alone.
        let (mut start, mut own, mut tests) = (None, None, false);
        while let Some((at, token)) = read.next()? {
            let begins = *start.get_or_insert(at);
            if !matches!(token, Token::Attribute(_)) {
                own.get_or_insert(at);
            }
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
                    if depth > 0 {
                        self.inside.push(begins..read.at);
                    }
                    ends = true;
                }
                Token::Sign('{') => {
                    self.block(read, depth + 1)?;
                    // As behind `use a::{b}`.
                    ends = !read.rest().trim_start().starts_with(';');
                }
                Token::Sign('(' | '[') => read.group()?,
                Token::Sign(';' | ',') => ends = true,
                Token::Sign(_) | Token::Word(_) => {}
            }
            if ends {
                let all = begins..read.at;
                let item = own.filter(|_| depth == 0);
                self.items.extend(item.map(|at| Item { all, at, tests }));
                (start, own, tests) = (None, None, false);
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
        let (mut first, mut to_the_sign, mut typed) = (None, false, false);
        loop {
            match token {
                Token::Word("pub") if first.is_none() => {}
                Token::Word(word) => {
                    let first = *first.get_or_insert(word);
                    let long = matches!(first, "use" | "const" | "static" | "type" | "let");
                    // `const fn` is a function, and `const A: fn()` only has one.
                    to_the_sign = long && (to_the_sign || word == first) && (typed || word != "fn");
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
                Token::Sign(':') => typed = true,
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
        with_tests_of("src/lib.rs", was, is).map(|mixed| words(&mixed.text))
    }

    fn words(text: &str) -> String {
        text.split_whitespace().collect::<Vec<_>>().join(" ")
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
    fn a_test_goes_where_it_was_and_nothing_is_there_twice() {
        const TESTS: &str = "#[cfg(test)] mod tests { two() }";
        for (was, is, text, stirred) in [
            // A macro has to stand above what uses it, also a new one.
            (
                "#[cfg(test)] #[macro_use] mod m {} mod b; fn a() { 1 } #[cfg(test)] mod tests {}",
                "#[cfg(test)] #[macro_use] mod m {} mod b; fn a() { 2 } TESTS",
                "#[cfg(test)] #[macro_use] mod m {} mod b; fn a() { 1 } TESTS",
                false,
            ),
            (
                "mod b; fn a() { 1 }",
                "#[cfg(test)] #[macro_use] mod m {} mod b; fn a() { 2 } TESTS",
                "#[cfg(test)] #[macro_use] mod m {} mod b; fn a() { 1 } TESTS",
                false,
            ),
            // Only tests need it now.
            (
                "use a::{b, c}; pub(crate) fn two() {} fn a() { two() }",
                "#[cfg(test)] use a::{b, c}; #[cfg(test)] fn two() {} fn a() { 2 } TESTS",
                "#[cfg(test)] use a::{b, c}; #[cfg(not(test))] use a::{b, c}; \
                 #[cfg(test)] fn two() {} #[cfg(not(test))] pub(crate) fn two() {} \
                 fn a() { two() } TESTS",
                true,
            ),
            // And here the code does.
            (
                "#[cfg(test)] fn two() {} fn a() { 1 }",
                "fn two() {} fn a() { two() } TESTS",
                "#[cfg(test)] fn two() {} fn a() { 1 } TESTS",
                false,
            ),
            (
                "#[cfg(not(test))] fn now() {} #[cfg(test)] fn now() { 1 } impl A {}",
                "#[cfg(not(test))] fn now() {} #[cfg(test)] fn now() { 2 } impl A {} \
                 #[cfg(test)] impl A { fn b() {} } TESTS",
                "#[cfg(not(test))] fn now() {} #[cfg(test)] fn now() { 2 } \
                 #[cfg(test)] impl A { fn b() {} } impl A {} TESTS",
                true,
            ),
            (
                "#[cfg(test)] const A: fn() -> u8 = || { 1 }; #[cfg(test)] const fn b() {} fn c() {}",
                "#[cfg(test)] const A: fn() -> u8 = || { 1 }; #[cfg(test)] const fn b() {} TESTS",
                "#[cfg(test)] const A: fn() -> u8 = || { 1 }; #[cfg(test)] const fn b() {} fn c() {} TESTS",
                false,
            ),
        ] {
            let [is, text] = [is, text].map(|text| text.replace("TESTS", TESTS));
            let mixed = with_tests_of("src/a.rs", was, &is).unwrap();
            assert_eq!(words(&mixed.text), text);
            assert_eq!(mixed.stirred, stirred, "{is}");
            // What a test says is not in it, and what stands beside the tests is.
            assert!(!mixed.bare.contains("two() }") || was.contains("two() }"));
            let beside = is.contains("fn now() { 2 }");
            assert_eq!(mixed.bare.contains("fn now() { 2 }"), beside);
        }
    }

    #[test]
    fn a_name_that_only_the_new_code_imports_is_there_for_a_test_that_speaks_of_it() {
        let tests = "#[cfg(test)] mod tests { use super::*; fn a() { Set::new() } }";
        let named = |was: &str, is: &str| {
            let mixed = with_tests_of("src/a.rs", was, &format!("{is} {tests}")).unwrap();
            mixed.named.map(|text| words(&text))
        };
        let text = named("use a::B;", "use a::B; #[a] pub use super::c::{Set, D};").unwrap();
        assert!(
            text.contains("use super::*; #[a] pub(super) use super::super::c::{Set, D}; }"),
            "{text}"
        );
        assert_eq!(named("use a::Set;", "use a::Set;"), None);
        assert_eq!(named("", "use b::B;"), None);
        assert!(named("", "use a::*;").is_some());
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
                with_tests_of("src/a.rs", code, &is).unwrap().text,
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
            assert!(with_tests_of(name, was, is).is_none(), "{name}");
        }
        assert_eq!(mixed(was, "fn help() { 2 } #[test] fn one() {}"), None);
        // It is in the code for more than tests.
        assert_eq!(
            mixed(was, "#[cfg(any(test, feature = \"a\"))] mod b {}"),
            None
        );
    }
}
