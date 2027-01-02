//! Change one entry of a JSON file that a person writes too, and keep every other letter.
//! Written again from what Spool read, the file would lose the person's order and lines.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, de::IgnoredAny};
use serde_json::{Deserializer, Value, json};
use std::ops::Range;

struct Entry {
    key: String,
    whole: Range<usize>,
    /// Where its value begins.
    value: usize,
}

/// The entries of the object that begins at `at`, and where it ends.
fn object(text: &str, at: usize) -> Result<(Vec<Entry>, usize)> {
    fn item<'a, T: Deserialize<'a>>(text: &'a str, at: usize) -> Result<(T, usize)> {
        let mut rest = Deserializer::from_str(&text[at..]).into_iter();
        let item = rest.next().context("the file ends too early")??;
        Ok((item, at + rest.byte_offset()))
    }
    let next = |at: usize| text.len() - text[at..].trim_start().len();
    let after = |at: usize, sign: char| {
        ensure!(text[at..].starts_with(sign), "expected {sign}");
        Ok(next(at + 1))
    };
    let mut at = after(at, '{')?;
    let mut entries = vec![];
    while !text[at..].starts_with('}') {
        let (key, end) = item(text, at)?;
        let value = after(next(end), ':')?;
        let (IgnoredAny, end) = item(text, value)?;
        let whole = at..end;
        entries.push(Entry { key, whole, value });
        at = next(end);
        if text[at..].starts_with(',') {
            at = next(at + 1);
        }
    }
    Ok((entries, at))
}

/// Where the file itself begins, behind the mark that Windows can put before it.
fn root(text: &str) -> Result<usize> {
    text.find('{').context("expected a JSON object")
}

/// Put an entry behind the others of an object, in lines like theirs.
fn put(text: &mut String, at: usize, key: &str, value: &Value) -> Result<()> {
    let (entries, end) = object(text, at)?;
    let line = |at: usize| text[..at].rsplit_once('\n').map(|(_, line)| line);
    let step = |line: &str| line[..line.len() - line.trim_start().len()].to_owned();
    let new = match entries.last() {
        // The others stand in one line.
        Some(last) if line(last.whole.start).is_none_or(|l| !l.trim().is_empty()) => None,
        Some(last) => line(last.whole.start).map(|line| (step(line), None)),
        None => line(at).map(|line| (step(line) + "  ", Some(step(line)))),
    };
    let from = entries.last().map_or(at + 1, |last| last.whole.end);
    let comma = if entries.is_empty() { "" } else { "," };
    let key = json!(key);
    let new = match new {
        None if entries.is_empty() => format!("{key}: {value}"),
        None => format!(", {key}: {value}"),
        Some((step, close)) => {
            let value = format!("{value:#}").replace('\n', &format!("\n{step}"));
            let close = close.map(|step| format!("\n{step}")).unwrap_or_default();
            let new = format!("{comma}\n{step}{key}: {value}{close}");
            match text.contains("\r\n") {
                true => new.replace('\n', "\r\n"),
                false => new,
            }
        }
    };
    let to = if entries.is_empty() { end } else { from };
    text.replace_range(from..to, &new);
    Ok(())
}

/// Add what `new` has and the file has not. Both have parts, and those have entries by name.
pub(crate) fn add(text: &str, new: &Value) -> Result<String> {
    let mut text = text.to_owned();
    for (part, entries) in new.as_object().context("expected an object")? {
        for (id, entry) in entries.as_object().into_iter().flatten() {
            let start = root(&text)?;
            let (parts, _) = object(&text, start)?;
            let Some(there) = parts.iter().find(|entry| entry.key == *part) else {
                put(&mut text, start, part, &json!({id: entry}))?;
                continue;
            };
            let (old, _) = object(&text, there.value)?;
            if old.iter().all(|entry| entry.key != *id) {
                put(&mut text, there.value, id, entry)?;
            }
        }
    }
    Ok(text)
}

/// Give one value of an entry another one.
pub(crate) fn set(text: &str, at: [&str; 3], value: &Value) -> Result<String> {
    let mut start = root(text)?;
    for key in &at[..2] {
        let (entries, _) = object(text, start)?;
        let entry = entries.iter().find(|entry| entry.key == *key);
        start = entry
            .with_context(|| format!("the file has no {key}"))?
            .value;
    }
    let (entries, _) = object(text, start)?;
    let Some(entry) = entries.iter().find(|entry| entry.key == at[2]) else {
        let mut text = text.to_owned();
        put(&mut text, start, at[2], value)?;
        return Ok(text);
    };
    let (before, after) = (&text[..entry.value], &text[entry.whole.end..]);
    Ok([before, &value.to_string(), after].concat())
}

/// Take one entry out of a part.
pub(crate) fn remove(text: &str, part: &str, id: &str) -> Result<String> {
    let (parts, _) = object(text, root(text)?)?;
    let part = parts.iter().find(|entry| entry.key == part);
    let start = part.context("the file has no such part")?.value;
    let (entries, end) = object(text, start)?;
    let n = entries.iter().position(|entry| entry.key == id);
    let n = n.with_context(|| format!("{id} is not in the file"))?;
    let gone = match (n, entries.len()) {
        (0, 1) => start + 1..end,
        (0, _) => entries[0].whole.start..entries[1].whole.start,
        _ => entries[n - 1].whole.end..entries[n].whole.end,
    };
    Ok([&text[..gone.start], &text[gone.end..]].concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_entry_leaves_every_other_letter_and_goes_without_a_trace() {
        let new = json!({"version":9,"b":{"old":0,"new":{"x":[1]}}});
        for (before, after) in [
            // The order, the blank line and the odd number are a person's.
            (
                "{\n  \"b\": {\n\n    \"z\": 1e2,\n    \"old\": {\"}\": \"{\\\"\"}\n  },\n  \"a\": {}\n}\n",
                "{\n  \"b\": {\n\n    \"z\": 1e2,\n    \"old\": {\"}\": \"{\\\"\"},\n    \"new\": {\n      \"x\": [\n        1\n      ]\n    }\n  },\n  \"a\": {}\n}\n",
            ),
            (
                "{\"a\":1,\"b\":{\"old\":2}}",
                "{\"a\":1,\"b\":{\"old\":2, \"new\": {\"x\":[1]}}}",
            ),
            (
                "\u{feff}{\r\n\t\"b\": {\r\n\t\t\"old\": 2\r\n\t}\r\n}\r\n",
                "\u{feff}{\r\n\t\"b\": {\r\n\t\t\"old\": 2,\r\n\t\t\"new\": {\r\n\t\t  \"x\": [\r\n\t\t    1\r\n\t\t  ]\r\n\t\t}\r\n\t}\r\n}\r\n",
            ),
        ] {
            let text = add(before, &new).unwrap();
            assert_eq!(text, after);
            assert_eq!(add(&text, &new).unwrap(), text, "twice is the same as once");
            assert_eq!(remove(&text, "b", "new").unwrap(), before);
        }
    }

    #[test]
    fn another_value_leaves_every_other_letter() {
        let set = |text: &str| set(text, ["b", "x", "y"], &json!("new"));
        for (before, after) in [
            (
                "{\n \"b\": {\"y\": 0, \"x\": {\"z\":1e2, \"y\" : \"}old\" , \"a\":1}}}\n",
                "{\n \"b\": {\"y\": 0, \"x\": {\"z\":1e2, \"y\" : \"new\" , \"a\":1}}}\n",
            ),
            (
                "{\"b\":{\"x\":{\"z\":1}}}",
                "{\"b\":{\"x\":{\"z\":1, \"y\": \"new\"}}}",
            ),
        ] {
            assert_eq!(set(before).unwrap(), after);
        }
        assert!(set("{\"b\":{}}").is_err());
    }

    #[test]
    fn a_part_that_is_empty_or_missing_gets_its_first_entry() {
        let new = json!({"b":{"new":1}});
        for (before, after) in [
            ("{\n  \"b\": {}\n}", "{\n  \"b\": {\n    \"new\": 1\n  }\n}"),
            (
                "{\n  \"a\": 1\n}",
                "{\n  \"a\": 1,\n  \"b\": {\n    \"new\": 1\n  }\n}",
            ),
            ("{\"b\":{ }}", "{\"b\":{\"new\": 1}}"),
        ] {
            assert_eq!(add(before, &new).unwrap(), after);
        }
        let text = "{\"b\": {\"first\": 1, \"last\": 2}}";
        assert_eq!(
            remove(text, "b", "first").unwrap(),
            "{\"b\": {\"last\": 2}}"
        );
        assert_eq!(
            remove(text, "b", "last").unwrap(),
            "{\"b\": {\"first\": 1}}"
        );
        assert_eq!(
            remove("{\"b\": {\"one\": 1}}", "b", "one").unwrap(),
            "{\"b\": {}}"
        );
        assert!(remove(text, "b", "other").is_err());
        assert!(add("{\"b\": {", &new).is_err(), "half a file is no file");
    }
}
