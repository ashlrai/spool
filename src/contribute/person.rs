//! Whether the words of somebody who looks after a project are for the person whose request it
//! is. An agent can change code. It cannot say what that person wants, take a no, or sign
//! something. In doubt the person speaks, because a wrong answer in their name does more harm
//! than a late one.
use super::unwanted;

pub(super) const NO: &str = "says no to it";

/// What these words do that only the person can answer.
pub(super) fn said(text: &str) -> Option<&'static str> {
    let all = sentences(text);
    let says = |test: &dyn Fn(&Sentence) -> bool| all.iter().any(test);
    if says(&no) || unwanted::said(text, false).is_some() {
        Some(NO)
    } else if says(&|s| signs(&s.words)) {
        Some("speaks of a licence or of something to sign")
    } else if says(&|s| s.asks && !polite(&s.words)) {
        Some("asks a question")
    } else {
        None
    }
}

/// Whether a name or a sentence is about a licence or an agreement.
pub(super) fn signs(words: &[String]) -> bool {
    const SIGNS: &[&str] = &[
        "agreement",
        "cla",
        "copyright",
        "dco",
        "easycla",
        "licence",
        "licences",
        "licensed",
        "license",
        "licenses",
        "licensing",
        "sign-off",
        "signed-off-by",
        "signoff",
    ];
    const WHAT: &[&str] = &["a", "it", "off", "our", "the", "this", "your"];
    let one = |word: &String| SIGNS.contains(&word.as_str());
    let two = |pair: &[String]| pair[0] == "sign" && WHAT.contains(&pair[1].as_str());
    words.iter().any(one) || words.windows(2).any(two)
}

/// The words of a name such as `license/cla`.
pub(super) fn parts(name: &str) -> Vec<String> {
    let name = name.to_lowercase();
    let parts = name.split(|c: char| !c.is_alphanumeric() && c != '-');
    parts.map(String::from).collect()
}

struct Sentence {
    words: Vec<String>,
    asks: bool,
}

/// In small letters. Code and what is quoted from somebody else is left out.
fn sentences(text: &str) -> Vec<Sentence> {
    let text = text.to_lowercase().replace('’', "'");
    let (mut all, mut words, mut fence) = (vec![], vec![], false);
    let mut end = |words: &mut Vec<String>, asks| {
        if !words.is_empty() {
            let words = std::mem::take(words);
            all.push(Sentence { words, asks });
        }
    };
    for line in text.lines().map(str::trim) {
        if line.starts_with("```") || line.starts_with("~~~") {
            fence = !fence;
            end(&mut words, false);
            continue;
        }
        if fence || line.starts_with('>') {
            continue;
        }
        if line.is_empty() {
            end(&mut words, false);
        }
        // Every other part stands between two of these marks.
        for (at, part) in line.split('`').enumerate() {
            if at % 2 == 1 {
                words.push("code".into());
                continue;
            }
            for word in part.split_whitespace() {
                let bare = word.trim_matches(|c: char| !c.is_alphanumeric());
                push(&mut words, bare);
                let last = word.trim_end_matches([')', '*', '_', '"', '\'']);
                if last.ends_with(['.', '!', '?', ';', ':']) {
                    end(&mut words, last.trim_end_matches(['!', '.']).ends_with('?'));
                }
            }
        }
    }
    end(&mut words, false);
    all
}

/// "Won't" and "will not" say the same.
fn push(words: &mut Vec<String>, word: &str) {
    let both = match word {
        "" => return,
        "won't" => ["will", "not"],
        "can't" | "cannot" => ["can", "not"],
        word => match word.strip_suffix("n't") {
            Some(verb) => [verb, "not"],
            None => return words.push(word.into()),
        },
    };
    words.extend(both.map(String::from));
}

fn no(sentence: &Sentence) -> bool {
    // The dot is the end of the sentence. "Will not accept an empty name" is about code.
    const NO: &[&str] = &[
        "can not accept this",
        "can not merge",
        "can not take this",
        "close the pr",
        "close this .",
        "close this pr",
        "close this pull",
        "closing this",
        "decline this",
        "declining",
        "duplicate of",
        "no thank you",
        "no thanks",
        "not a fit",
        "not a good fit",
        "not going to accept",
        "not going to merge",
        "not going to take",
        "not interested",
        "not planned",
        "not the right fit",
        "not want it .",
        "not want such",
        "not want that .",
        "not want this .",
        "not want this change",
        "not want this feature",
        "not want this in",
        "out of scope",
        "pass on this",
        "please stop",
        "rather not",
        "stop opening",
        "stop sending",
        "will not accept this",
        "will not land",
        "will not merge",
        "will not take this",
        "wontfix",
    ];
    let words = format!(" {} . ", sentence.words.join(" "));
    NO.iter().any(|no| words.contains(&format!(" {no} ")))
}

/// "Could you rename it?" asks for a change, and "could you explain it?" does not.
fn polite(words: &[String]) -> bool {
    const FIRST: &[&str] = &["and", "but", "ok", "okay", "please", "so", "then"];
    const BETWEEN: &[&str] = &[
        "also", "instead", "just", "maybe", "perhaps", "please", "simply",
    ];
    const CHANGES: &[&str] = &[
        "add", "avoid", "call", "change", "cover", "delete", "document", "drop", "extract", "fix",
        "handle", "inline", "keep", "make", "mention", "move", "put", "remove", "rename",
        "replace", "restore", "return", "reuse", "revert", "simplify", "sort", "split", "test",
        "turn", "undo", "update", "use", "wrap", "write",
    ];
    let mut words = words.iter().map(String::as_str);
    let mut next = |skip: &[&str]| words.by_ref().find(|word| !skip.contains(word));
    let can = next(FIRST).is_some_and(|word| ["can", "could", "will", "would"].contains(&word));
    can && next(&[]).is_some_and(|word| ["we", "you"].contains(&word))
        && next(BETWEEN).is_some_and(|word| CHANGES.contains(&word))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_that_is_asked_for_is_told_from_what_only_a_person_can_say() {
        for (text, expected) in [
            ("Please rename this.", None),
            ("Could you please also rename this?", None),
            ("Can we use `None?` here instead? Thanks!", None),
            ("So can we just use a set here?", None),
            (
                "Isn't this wrong when it is empty? Handle that.",
                Some("asks a question"),
            ),
            (
                "Could you explain why this is needed?",
                Some("asks a question"),
            ),
            (
                "What do you want to do with the old name?",
                Some("asks a question"),
            ),
            ("> Why?\nBecause it is slow. Use a map.", None),
            ("```suggestion\nlet a = b?;\n```", None),
            ("Return early here, and don't clone.", None),
            ("This won't compile on Windows. Use a path.", None),
            ("Sorry, but we won't merge this.", Some("says no to it")),
            ("I don’t want this in the core.", Some("says no to it")),
            ("I will close this.", Some("says no to it")),
            (
                "The closing brace is missing, and it has to reject an empty name.",
                None,
            ),
            (
                "We do not accept pull requests from AI agents.",
                Some("says no to it"),
            ),
            (
                "Please sign the CLA first.",
                Some("speaks of a licence or of something to sign"),
            ),
            (
                "Add a Signed-off-by line.",
                Some("speaks of a licence or of something to sign"),
            ),
            ("The sign is wrong here. Use minus.", None),
        ] {
            assert_eq!(said(text), expected, "{text}");
        }
        assert!(signs(&parts("license/cla")) && signs(&parts("DCO")));
        assert!(!signs(&parts("build (clang)")));
    }
}
