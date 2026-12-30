//! A style can load something from elsewhere, and it can hide a question or a warning. So a
//! stranger may change colors, letters and spacing, within bounds, and nothing else.
use super::{Part, groups, kept};
use crate::queue::improve::code;

const FINE: [&str; 29] = [
    "align-content",
    "align-items",
    "align-self",
    "background",
    "background-color",
    "color",
    "column-gap",
    "flex-wrap",
    "font-family",
    "font-size",
    "font-style",
    "font-weight",
    "gap",
    "justify-content",
    "justify-items",
    "justify-self",
    "letter-spacing",
    "line-height",
    "list-style-type",
    "row-gap",
    "text-align",
    "text-decoration",
    "text-decoration-color",
    "text-decoration-line",
    "text-decoration-style",
    "text-decoration-thickness",
    "text-underline-offset",
    "vertical-align",
    "word-spacing",
];

fn fine(name: &str) -> bool {
    let side = |of: &str| {
        name.strip_prefix(of)
            .is_some_and(|s| s.is_empty() || s.starts_with('-'))
    };
    FINE.contains(&name)
        || ["border", "margin", "padding"].into_iter().any(side) && !name.contains("image")
}

/// Each line without its comments, and whether it begins in one.
fn bare(text: &str) -> Vec<(bool, String)> {
    let mut inside = false;
    let one = |line: &str| {
        let (began, mut out, mut quote) = (inside, String::new(), None);
        let mut rest = line;
        while let Some(c) = rest.chars().next() {
            let mut long = c.len_utf8();
            if inside {
                if rest.starts_with("*/") {
                    (inside, long) = (false, 2);
                    out.push(' ');
                }
            } else if quote.is_none() && rest.starts_with("/*") {
                (inside, long) = (true, 2);
            } else {
                out.push(c);
                quote = match quote {
                    Some(q) if q == c => None,
                    None if "\"'".contains(c) => Some(c),
                    other => other,
                };
            }
            rest = &rest[long..];
        }
        (began, out)
    };
    text.split('\n').map(one).collect()
}

/// Whether these lines are whole on their own: what they open they close, and neither they
/// nor what stands before them stops in the middle of something.
fn whole(lines: &[(bool, String)], from: usize, to: usize) -> bool {
    let ends = |text: Option<String>| text.is_none_or(|text| text.ends_with(['{', '}', ';']));
    let last = |lines: &[(bool, String)]| {
        let mut all = lines.iter().rev().map(|(_, line)| line.trim().to_owned());
        all.find(|line| !line.is_empty())
    };
    let mut depth = 0_i32;
    let all = lines[from..to].iter().flat_map(|(_, line)| line.chars());
    let closed = all.fold(true, |fine, c| {
        depth += i32::from(c == '{') - i32::from(c == '}');
        fine && depth >= 0
    });
    // The last declaration of a block needs no `;`.
    let next = lines[to..].iter().map(|(_, line)| line.trim());
    let block = next.into_iter().find(|line| !line.is_empty());
    let over = block.is_some_and(|line| line.starts_with('}')) || ends(last(&lines[from..to]));
    closed && depth == 0 && ends(last(&lines[..from])) && over
}

pub(super) fn style(part: &Part) -> Option<String> {
    let (was, is) = (bare(&part.was), bare(&part.is));
    let torn = kept(part).any(|(old, new)| was[old].0 != is[new].0);
    let new = groups(&part.added, &part.is, |from, to| whole(&is, from, to));
    let old = groups(&part.removed, &part.was, |from, to| whole(&was, from, to));
    let (Some(new), Some(_), false) = (new, old, torn) else {
        return Some("it changes more of a style than whole lines of it.".into());
    };
    for (from, to) in new {
        let lines: Vec<_> = is[from..to].iter().map(|(_, line)| line.as_str()).collect();
        let text = lines.join(" ").to_ascii_lowercase();
        if text.contains('\\') {
            return Some("a backslash can hide a word there.".into());
        }
        for piece in text.split_inclusive(['{', '}', ';']) {
            let said = piece.trim_end_matches(['{', '}', ';']).trim();
            if said.is_empty() {
                continue;
            }
            if piece.ends_with('{') {
                if said.starts_with('@') && !said.starts_with("@media") {
                    return Some(format!("{} can load something.", code(said)));
                }
                continue;
            }
            let (name, value) = said.split_once(':').unwrap_or((said, ""));
            let (name, value) = (name.trim(), value.trim());
            if !fine(name) || !bounds(name, value, &part.was) {
                return Some(format!(
                    "{} can hide something or load it from elsewhere.",
                    code(said)
                ));
            }
        }
    }
    None
}

/// Whether a value keeps a text where it is, and large enough to read.
fn bounds(name: &str, value: &str, was: &str) -> bool {
    let words = value.split([' ', '\t', ',', '/', '!']);
    let plain = |c: char| c.is_ascii_alphanumeric() || "#._-%()'\"".contains(c);
    !value.is_empty()
        && words.filter(|word| !word.is_empty()).all(|word| {
            if let Some(color) = word.strip_prefix('#') {
                // With 4 or 8 the last ones say how much of it shows.
                return matches!(color.len(), 3 | 6)
                    && color.bytes().all(|b| b.is_ascii_hexdigit());
            }
            if word.starts_with("var(") {
                return word.ends_with(')') && was.contains(word);
            }
            if !word.chars().all(plain)
                || word.contains(['(', ')'])
                || ["transparent", "currentcolor"].contains(&word)
            {
                return false;
            }
            let digit = |c: char| c.is_ascii_digit() || c == '.';
            if !word.contains(digit) {
                return true;
            }
            let unit = word.trim_start_matches(digit);
            let Ok(number) = word[..word.len() - unit.len()].parse::<f64>() else {
                return false;
            };
            let most = match unit {
                "" => 1000.0,
                "px" => 200.0,
                "em" | "rem" => 12.0,
                "%" => 200.0,
                _ => return false,
            };
            let least = match (name, unit) {
                ("font-size", "px") => 9.0,
                ("font-size" | "line-height", "%") => 60.0,
                ("font-size", _) => 0.6,
                ("line-height", "px") => 9.0,
                ("line-height", _) => 0.9,
                _ => 0.0,
            };
            number >= least && number <= most
        })
}
