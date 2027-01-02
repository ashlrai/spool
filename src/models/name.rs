//! What an agent thinks with, in words. This is the only place that turns the ID
//! of a model into a name, so the app, the phone and the terminal say the same.
//! Nothing is guessed: an ID nobody knows stays as it is, and an alias such as
//! `opus` says that its version is not known.
use super::clean_id;
use crate::{
    spec::{Map, Pool, Resource, is_false},
    store::Ledger,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The model of a call, how hard it thinks, and whether it runs in fast mode.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Use {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast: Option<bool>,
}

/// Who said so. The first one counts most.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum From {
    /// The tool, during the call.
    #[default]
    Tool,
    /// The worker's command in the pool file.
    Command,
    /// The tool's own settings, where the call reads them.
    Settings,
    /// The tool's list of models, as last read with its usage.
    List,
    /// The default that the maker documents, when nobody named a level.
    Default,
}

/// One line of a worker about its model.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Said {
    #[serde(default)]
    pub from: From,
    #[serde(flatten)]
    pub what: Use,
}

/// What a worker last said, and what its command asked for at that time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Last {
    pub at: u64,
    pub asked: Use,
    pub said: Vec<Said>,
}

/// What a tool's list says each alias stands for, and `default` without one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listed {
    pub at: u64,
    pub models: Map<Offer>,
}

/// A model of such a list: what it does by itself, and what else one can ask of it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offer {
    #[serde(flatten)]
    pub usual: Use,
    /// How hard it can think, in the words of its tool.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub efforts: Vec<String>,
    /// Whether it has a fast mode that is not on by itself.
    #[serde(default, skip_serializing_if = "is_false")]
    pub faster: bool,
    /// Its place in the list, which starts with what the tool likes best.
    #[serde(default)]
    pub place: u32,
    /// What it costs of the plan, where the tool says so: `free`, `low`, `medium`,
    /// `high`, or `unknown`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<String>,
}

impl Offer {
    /// Without what a person could not read or a command would not take.
    pub fn shown(self, plain: impl Fn(&str) -> Option<String>) -> Self {
        let word =
            |s: &String| (1..=16).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_lowercase());
        Self {
            usual: self.usual.shown(plain),
            efforts: self.efforts.into_iter().filter(word).take(16).collect(),
            price: self.price.filter(word),
            ..self
        }
    }
}

impl Use {
    /// Without what a person could not read.
    pub fn shown(self, plain: impl Fn(&str) -> Option<String>) -> Self {
        Self {
            model: self.model.and_then(|text| plain(&text)),
            effort: self.effort.and_then(|text| plain(&text)),
            fast: self.fast,
        }
    }
}

/// What a worker's own command asks for, or what somebody picked for one call
/// instead. All after `--` belongs to another program and stays private.
pub fn asked(r: &Resource) -> Use {
    if let Some(pick) = &r.pick {
        return pick.uses.clone();
    }
    let own = |flag: &str| r.argument(|a| a == flag).map(str::to_owned);
    Use {
        model: own("--model"),
        effort: own("--effort"),
        fast: r.own().iter().any(|a| a == "--fast").then_some(true),
    }
}

/// What every worker of a pool works with, and a name of one line for it that no
/// other one has.
pub fn fleet(pool: &Pool, ledger: &Ledger) -> Map<Value> {
    crate::io_counts::walked(pool.resources.len());
    let mut all: Map<Value> = pool
        .resources
        .iter()
        .map(|(id, r)| {
            let mut row = works(id, &asked(r), listed(r, ledger), ledger);
            row["title"] = match &row["model"] {
                Value::Null => Value::Null,
                _ => row["words"].clone(),
            };
            (id.clone(), row)
        })
        .collect();
    // First the computer tells them apart, then their own names in the pool. One that
    // is off never makes the name of another one longer.
    let off = |id: &str| pool.resources[id].disabled;
    let host = |id: &str| pool.resources[id].host.as_ref().map(|h| format!(" on {h}"));
    let own = |id: &str| Some(format!(" ({id})"));
    for more in [&host as &dyn Fn(&str) -> Option<String>, &own] {
        // How many have each title, and how many of them are on.
        let mut titles: Map<(usize, usize)> = Map::new();
        for (id, row) in &all {
            if let Some(title) = row["title"].as_str() {
                let (all, on) = titles.entry(title.to_owned()).or_default();
                *all += 1;
                *on += usize::from(!off(id));
            }
        }
        for (id, row) in &mut all {
            let same = |title: &&str| {
                let (all, on) = titles[*title];
                (if off(id) { all } else { on }) > 1
            };
            let title = row["title"].as_str().filter(same);
            if let (Some(title), Some(more)) = (title, more(id)) {
                row["title"] = json!(title.to_owned() + &more);
            }
        }
    }
    all
}

/// What a worker works with when it is asked for this, as far as anybody knows before
/// the call.
pub(super) fn works(id: &str, asked: &Use, list: Option<&Listed>, ledger: &Ledger) -> Value {
    // Another command makes what was said before worthless.
    let last = ledger.models.get(id).filter(|last| last.asked == *asked);
    describe(asked, last.map_or(&[][..], |last| &last.said), list)
}

/// Which tool's list holds for a worker. It was read on this computer, and only a
/// bundled worker is sure to use the account it belongs to.
pub fn tool(r: &Resource) -> Option<&str> {
    r.tool().filter(|_| r.host.is_none())
}

/// The name of that list. Each account of a tool has its own.
pub fn list(r: &Resource) -> Option<String> {
    let tool = tool(r)?;
    let tool = match r.own().iter().any(|word| word == "--console") {
        true => "claude-console",
        false => tool,
    };
    Some(crate::sign_ins::list(&r.command, &r.env, tool))
}

pub(super) fn listed<'a>(r: &Resource, ledger: &'a Ledger) -> Option<&'a Listed> {
    ledger.listed.get(&list(r)?)
}

/// Write down with a call what it worked with.
pub fn note(detail: &mut Value, r: &Resource, said: &[Said], ledger: &Ledger) {
    let used = describe(&asked(r), said, listed(r, ledger));
    for part in ["model", "effort", "fast"] {
        if !used[part].is_null() && used[part] != false {
            detail[part] = used[part].clone();
        }
    }
}

/// The same for a call that is still open, by what its worker said in it so far. Before its first
/// word that is what it said last.
pub fn open(id: &str, r: &Resource, said: &[Said], ledger: &Ledger) -> Value {
    let last = ledger.models.get(id).filter(|last| last.asked == asked(r));
    let last = last.filter(|_| said.is_empty()).map(|last| &last.said[..]);
    let mut used = json!({});
    note(&mut used, r, last.unwrap_or(said), ledger);
    used
}

/// One name for a worker together with what it works with, such as `opus
/// claude-opus-5-6 high fast`. By it a result counts for the same in the chat, in the
/// queue and in what was learned. What nobody knows is left out.
pub fn way(worker: &str, used: &Value) -> String {
    let fast = (used["fast"] == true).then_some("fast");
    let parts = [
        Some(worker),
        used["model"].as_str().map(bare),
        used["effort"].as_str(),
        fast,
    ];
    parts.into_iter().flatten().collect::<Vec<_>>().join(" ")
}

/// What `way` wrote, for a person: the worker, and what it worked with in words.
pub fn told(way: &str) -> (&str, Option<String>) {
    let mut parts: Vec<_> = way.split(' ').collect();
    let worker = parts.remove(0);
    // Some tools say "Grok 4.7 Fast", so it is read from its end. An effort is one small word.
    let small = |word: &str| word.bytes().all(|b| matches!(b, b'a'..=b'z' | b'_' | b'-'));
    // What is left alone is the model, which can be such a word too.
    let mut end = |is: &dyn Fn(&str) -> bool| {
        let more = parts.len() > 1;
        parts.pop_if(|last| more && is(last))
    };
    let fast = end(&|last| last == "fast").map(|_| true);
    // It stands alone where nobody knows the model.
    let effort = end(&small).or_else(|| parts.pop_if(|last| EFFORTS.contains(last)));
    let model = Some(parts.join(" ")).filter(|model| !model.is_empty());
    let known = model.is_some() || effort.is_some();
    let used = Use {
        model,
        effort: effort.map(str::to_owned),
        fast,
    };
    let words = in_words(&used).filter(|_| known);
    let words = words.and_then(|row| Some(row["words"].as_str()?.to_owned()));
    (worker, words)
}

/// What `note` wrote down, in words. Who said it is not in the record.
pub fn noted(detail: &Value) -> Option<Value> {
    in_words(&used(detail)?)
}

/// What `note` wrote down.
pub fn used(detail: &Value) -> Option<Use> {
    let text = |part: &str| detail[part].as_str().map(str::to_owned);
    Some(Use {
        model: Some(text("model")?),
        effort: text("effort"),
        fast: detail["fast"].as_bool(),
    })
}

pub fn in_words(used: &Use) -> Option<Value> {
    let mut row = describe(used, &[], None);
    row.as_object_mut()?.remove("from");
    Some(row)
}

/// What an agent works with in a call that it was sent off to. An older record has only what
/// somebody picked for the call, or the model that its worker followed then.
pub fn sent(call: &Value, id: &str) -> Option<Value> {
    noted(&call["uses"][id])
        .or_else(|| noted(&call["picked"][id]))
        .or_else(|| noted(&json!({"model":call["models"][id]})))
}

/// The best of what is known about each part, in words for people and with the
/// exact ID for agents.
fn describe(asked: &Use, said: &[Said], list: Option<&Listed>) -> Value {
    let mut all: Vec<(From, &Use)> = said.iter().map(|s| (s.from, &s.what)).collect();
    all.push((From::Command, asked));
    // What was said last replaces what was said before by the same.
    all.reverse();
    all.sort_by_key(|(from, _)| *from);
    let named = all
        .iter()
        .find_map(|(from, u)| Some((*from, u.model.as_deref()?)));
    // An alias stands for a model of the list, and a model has a usual effort.
    let key = named.map_or("default", |(_, id)| id);
    let found = list
        .and_then(|list| list.models.get(key).or_else(|| list.models.get(bare(key))))
        .map(|offer| &offer.usual);
    all.extend(found.map(|found| (From::List, found)));
    let model = named
        .filter(|(_, id)| read(id).exact)
        .or_else(|| Some((From::List, found?.model.as_deref()?)))
        .or(named);
    let mut name = model.map(|(_, id)| read(id)).unwrap_or_default();
    // What the list names as a model is one, even without a version.
    name.exact |= found.is_some_and(|found| found.model.as_deref() == model.map(|(_, id)| id));
    let effort = all
        .iter()
        .find_map(|(from, u)| Some((*from, u.effort.as_deref()?)))
        .or_else(|| Some((model?.0, name.effort.as_deref()?)))
        .or_else(|| Some((From::Default, documented(model?.1)?)));
    let fast = all
        .iter()
        .find_map(|(from, u)| Some((*from, u.fast?)))
        .filter(|(_, fast)| *fast || !name.fast)
        .or_else(|| Some((model?.0, name.fast)));
    let mut more = vec![];
    let text = match (model, name.mark) {
        (None, _) => "Model not known yet".to_owned(),
        // What a server calls a model says nothing about it.
        (_, None) if !name.exact => format!("Model \"{}\"", name.text),
        _ => name.text,
    };
    if model.is_some() && !name.exact && name.mark.is_some() {
        more.push("version not known yet");
    }
    more.extend(effort.map(|(_, effort)| level(effort)));
    more.extend(fast.filter(|(_, fast)| *fast).map(|_| "fast"));
    let more = more.join(", ");
    let words = match (more.is_empty(), name.exact) {
        (true, _) => text.clone(),
        (_, true) => format!("{text} {more}"),
        _ => format!("{text}, {more}"),
    };
    json!({
        "words":words,"name":text,"more":Some(more).filter(|more| !more.is_empty()),
        "exact":name.exact,"mark":name.mark,
        "model":model.map(|m| m.1),"effort":effort.map(|e| e.1),"fast":fast.is_some_and(|f| f.1),
        "from":{"model":model.map(|m| m.0),"effort":effort.map(|e| e.0),"fast":fast.map(|f| f.0)},
    })
}

/// The effort a maker documents when nobody names one. Only what an official
/// page says: a model that no page names has none.
///
/// Claude Code: https://code.claude.com/docs/en/model-config
/// (`medium` for Fable 5.2, Opus 5.5 and later, Sonnet 5.5 and later, and
/// Haiku 5.5; `xhigh` for Opus 4.7; `high` for the other models in that table).
/// Z.ai, GLM-5.4 in Claude Code: https://docs.z.ai/devpack/latest-model (`max`).
/// Grok: https://docs.grok.com/developers/model-capabilities/text/reasoning
/// (`high` on grok-4.7, grok-4.6 and grok-4.5; `low` on grok-4.3).
/// OpenAI: https://developers.openai.com/api/docs/guides/reasoning
/// (`medium` for gpt-6.3-astra, GPT-6.1 Sol, GPT-6 Sol, GPT-6 Luna, GPT-5.6
/// and gpt-5.5). gpt-6.2-sol is not named there, so it has none.
/// Antigravity: https://antigravity.google/docs/models/
/// (Gemini Neon and Gemini Helium default to High; most others to Medium).
/// Devin: https://docs.devin.ai/desktop/models (SWE-2.1, Medium).
fn documented(id: &str) -> Option<&'static str> {
    let name = read(id);
    if !name.exact || name.effort.is_some() {
        return None;
    }
    Some(match name.text.as_str() {
        "Opus 5.6" | "Opus 5.5" | "Sonnet 5.6" | "Sonnet 5.5" | "Haiku 5.5" | "Fable 5.2" => {
            "medium"
        }
        "Opus 4.7" => "xhigh",
        "Opus 4.6" | "Opus 4.8" | "Opus 5" | "Sonnet 4.6" | "Sonnet 5" | "Fable 5"
        | "Fable 5.1" => "high",
        "GLM 5.4" => "max",
        "Grok 4.7" | "Grok 4.6" | "Grok 4.5" => "high",
        "Grok 4.3" => "low",
        "GPT-6.3-Astra" | "GPT-6.1-Sol" | "GPT-6-Sol" | "GPT-6-Luna" | "GPT-5.6" | "GPT-5.5" => {
            "medium"
        }
        // The models page says Neon and Helium default to High, and most others to Medium.
        // Gemini 3.1 Pro is not named in that sentence, so it has none.
        "Gemini 4 Neon" | "Gemini Helium" => "high",
        "Gemini 4 Carbon" | "Gemini 4 Hydrogen" | "Gemini 4 Argon" | "Gemini 3.8 Flash"
        | "Gemini 3.7 Flash" | "Gemini 3.6 Flash" => "medium",
        "SWE 2.1" => "medium",
        _ => return None,
    })
}

/// Who makes the models that get this mark.
pub fn maker(mark: &str) -> Option<&'static str> {
    Some(match mark {
        "claude" => "Anthropic",
        "openai" => "OpenAI",
        "gemini" => "Google",
        "grok" => "xAI",
        "devin" => "Cognition",
        "zai" => "Z.ai",
        "qwen" => "Alibaba",
        "meta" => "Meta",
        _ => return None,
    })
}

/// The makers' own words for how hard a model thinks.
pub(super) fn level(effort: &str) -> &str {
    match effort {
        "xhigh" | "extra_high" | "extra-high" => "extra high",
        "none" => "without thinking",
        other => other,
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Name {
    pub text: String,
    /// Whose mark it gets in the app.
    pub mark: Option<&'static str>,
    pub effort: Option<String>,
    pub fast: bool,
    /// Not just an alias, which stands for another model tomorrow.
    pub exact: bool,
    /// How its file was made smaller and the like. Nobody calls a model by that.
    pub packed: String,
}

/// An ID without its folder, the size of its context and the day it was made.
pub fn bare(id: &str) -> &str {
    let id = id.strip_suffix("[1m]").unwrap_or(id);
    let id = id
        .rsplit_once('-')
        .filter(|(_, day)| is_day(day))
        .map_or(id, |(id, _)| id);
    // Hugging Face keeps each version in a folder that only has the name of a commit.
    let folder = id
        .split(['/', '\\'])
        .find_map(|part| part.strip_prefix("models--"));
    let last = || id.split(['/', '\\']).rfind(|part| !part.is_empty());
    let named = folder.map(|name| name.rsplit("--").next().unwrap_or(name));
    named.or_else(last).unwrap_or(id)
}

/// The ID in what a tool called its model, without the size of its context. Some say
/// "Grok 4.7 Fast", as people do. Any other text with spaces is no model.
pub fn id(said: &str) -> Option<String> {
    let said = said.strip_suffix("[1m]").unwrap_or(said);
    let apart = [' ', '(', ')', ','];
    let id = if said.contains(apart) {
        let name = read(said);
        name.mark.filter(|_| name.exact)?;
        let parts = said.split(apart).filter(|part| !part.is_empty());
        parts.collect::<Vec<_>>().join("-").to_lowercase()
    } else {
        said.to_owned()
    };
    clean_id(&id).then_some(id)
}

/// What all ways to write the ID of one model have in common, and whether it is the
/// model's fast mode.
pub fn key(id: &str) -> (String, bool) {
    let name = read(id);
    // Gemini CLI asks for the same model at another address, `-customtools`, for the same price.
    let text = name
        .text
        .replace(" Preview", "")
        .replace(" Customtools", "");
    ((text + " " + &name.packed).trim_end().to_owned(), name.fast)
}

fn is_day(part: &str) -> bool {
    part.len() == 8 && part.starts_with("20") && part.bytes().all(|b| b.is_ascii_digit())
}

/// Whether a part of an ID tells how the file was packed, how many experts of the model work at
/// once, or that it takes instructions. In `q4_k_m` the first part says so for those behind it.
fn is_packing(part: &str) -> bool {
    let between = |start: &str, end: &str| {
        let n = part.strip_prefix(start).and_then(|p| p.strip_suffix(end));
        n.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    matches!(part, "it" | "instruct" | "gguf" | "mlx" | "awq" | "gptq")
        || [
            ("a", "b"),
            ("", "bit"),
            ("q", ""),
            ("iq", ""),
            ("fp", ""),
            ("bf", ""),
        ]
        .iter()
        .any(|(start, end)| between(start, end))
}

const CLAUDE: &[&str] = &["opus", "sonnet", "haiku", "fable"];
pub(super) const EFFORTS: &[&str] = &["none", "minimal", "low", "medium", "high", "xhigh", "max"];

pub(super) fn read(id: &str) -> Name {
    let id = bare(id);
    let lower = id.to_ascii_lowercase();
    let mut parts: Vec<&str> = lower
        .split(['-', '_', ' ', ':', '(', ')', ','])
        .filter(|part| !part.is_empty() && *part != "latest")
        .collect();
    let as_is = |exact| Name {
        text: id.to_owned(),
        exact,
        ..Name::default()
    };
    // Some write the version right behind the name.
    let first = parts.first().copied().unwrap_or_default();
    let letters = first.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    if letters.len() < first.len() && matches!(letters, "qwen" | "glm" | "gemini" | "grok") {
        parts.splice(..1, [letters, &first[letters.len()..]]);
    }
    let (family, mark) = match parts.first().copied().unwrap_or_default() {
        "claude" => ("", "claude"),
        name if CLAUDE.contains(&name) => ("", "claude"),
        "gpt" => ("GPT", "openai"),
        "gemini" => ("Gemini", "gemini"),
        "grok" => ("Grok", "grok"),
        "muse" => ("Muse", "muse"),
        "swe" => ("SWE", "devin"),
        "glm" => ("GLM", "zai"),
        "qwen" => ("Qwen", "qwen"),
        // A server may call its models whatever it likes.
        _ => return as_is(id.contains(|c: char| c.is_ascii_digit())),
    };
    let claude = mark == "claude";
    if !(claude && parts[0] != "claude") {
        parts.remove(0);
    }

    // In these families an ID can end with how hard and how fast the model
    // thinks. Elsewhere such a word belongs to the name, as in Qwen Max.
    let mut name = Name {
        mark: Some(mark),
        ..Name::default()
    };
    if !matches!(mark, "qwen" | "zai") {
        while let Some(last) = parts.last().copied() {
            if last == "fast" && !name.fast {
                name.fast = true;
            } else if EFFORTS.contains(&last) && name.effort.is_none() {
                name.effort = Some(last.to_owned());
            } else {
                break;
            }
            parts.pop();
        }
    }
    // Grok Build is the tool. Its fast mode is a model of its own with that name.
    if mark == "grok" && parts.len() > 1 && parts.last() == Some(&"build") {
        parts.pop();
    }

    let (mut packed, mut deeper): (Vec<&str>, bool) = (Vec::new(), false);
    parts.retain(|part| {
        let more = deeper && matches!(*part, "k" | "xs" | "s" | "m" | "l" | "xl" | "0" | "1");
        let gone = more || is_packing(part);
        deeper = more || gone && part.trim_start_matches('i').starts_with('q');
        if gone {
            packed.push(part);
        }
        !gone
    });
    name.packed = packed.join(" ");

    // `5-6` is version 5.6. The day an ID was made says nothing to people.
    if let [.., year, month, day] = parts[..]
        && year.starts_with("20")
        && [year, month, day].map(str::len) == [4, 2, 2]
    {
        parts.truncate(parts.len() - 3);
    }
    let number = |part: &&str| part.starts_with(|c: char| c.is_ascii_digit());
    let small = |part: &&str| part.len() < 3 && part.bytes().all(|b| b.is_ascii_digit());
    let mut words: Vec<String> = Vec::new();
    let mut joins = false;
    for part in &parts {
        if is_day(part) {
            continue;
        }
        let version = small(part);
        match words.last_mut() {
            Some(last) if version && joins => *last += &format!(".{part}"),
            _ => words.push(part.to_string()),
        }
        joins = version;
    }
    name.exact = words.iter().any(|word| number(&word.as_str()));
    let title = |word: &String| {
        let mut letters = word.chars();
        match letters.next() {
            // 27b is a size.
            Some(c) if c.is_ascii_digit() => word
                .strip_suffix('b')
                .map_or(word.clone(), |n| format!("{n}B")),
            Some(c) => c.to_ascii_uppercase().to_string() + letters.as_str(),
            None => String::new(),
        }
    };
    if claude {
        // Older IDs have the version first.
        let tier = words
            .iter()
            .position(|word| CLAUDE.contains(&word.as_str()));
        match tier {
            Some(at) => {
                let tier = words.remove(at);
                words.insert(0, tier);
            }
            None => words.insert(0, "claude".into()),
        }
    }
    let words: Vec<String> = words.iter().map(title).collect();
    name.text = match (family, mark) {
        ("", _) => words.join(" "),
        // OpenAI writes GPT-6.3-Astra, but GPT-6.1 Terra.
        ("GPT", _) => [&["GPT".to_owned()][..], &words]
            .concat()
            .join("-")
            .replace("-Terra", " Terra"),
        _ => [&[family.to_owned()][..], &words].concat().join(" "),
    };
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(id: &str) -> String {
        let used = Use {
            model: Some(id.into()),
            ..Use::default()
        };
        describe(&used, &[], None)["words"].as_str().unwrap().into()
    }

    #[test]
    fn a_model_has_its_full_name_with_version_effort_and_speed() {
        for (id, text) in [
            ("claude-opus-5-6", "Opus 5.6 medium"),
            ("claude-opus-5-6[1m]", "Opus 5.6 medium"),
            ("claude-sonnet-5", "Sonnet 5 high"),
            ("claude-fable-5-2", "Fable 5.2 medium"),
            ("claude-haiku-4-5-20251001", "Haiku 4.5"),
            ("claude-3-5-sonnet-20241022", "Sonnet 3.5"),
            ("anthropic/claude-opus-5.6", "Opus 5.6 medium"),
            ("claude-opus-5-6-high", "Opus 5.6 high"),
            ("gpt-6.3-astra", "GPT-6.3-Astra medium"),
            ("gpt-6-3-astra-xhigh-fast", "GPT-6.3-Astra extra high, fast"),
            ("gpt-5.5-2026-04-23", "GPT-5.5 medium"),
            ("gpt-6.1-terra", "GPT-6.1 Terra"),
            ("gpt-6.2-sol", "GPT-6.2-Sol"),
            ("gemini-4-neon-low", "Gemini 4 Neon low"),
            ("gemini-4-neon", "Gemini 4 Neon high"),
            ("gemini-3.1-pro", "Gemini 3.1 Pro"),
            ("grok-4.7", "Grok 4.7 high"),
            ("muse-spark-1.3", "Muse Spark 1.3"),
            ("grok-4.7-fast", "Grok 4.7 high, fast"),
            ("Grok 4.7 Fast", "Grok 4.7 high, fast"),
            ("grok-4.7-build-fast", "Grok 4.7 high, fast"),
            ("grok-build", "Grok Build, version not known yet"),
            ("swe-2-1-max", "SWE 2.1 max"),
            ("swe-2-1", "SWE 2.1 medium"),
            ("swe-2-1-flash-high", "SWE 2.1 Flash high"),
            ("glm-5.4", "GLM 5.4 max"),
            ("glm-5.4-air", "GLM 5.4 Air"),
            ("qwen3.8:27b", "Qwen 3.8 27B"),
            ("mlx-community/Qwen3.8-27B-4bit", "Qwen 3.8 27B"),
            ("/models/models--Qwen--Qwen3-8B/snapshots/0a1b", "Qwen 3 8B"),
            ("qwen3-max", "Qwen 3 Max"),
            ("qwen4:35b-a3b-q4_K_M", "Qwen 4 35B"),
            ("Qwen4-35B-A3B-Instruct-GGUF:Q8_0", "Qwen 4 35B"),
            // These end in three words like the day above.
            ("qwen3-20b-a3b-it", "Qwen 3 20B"),
            ("qwen2.5-math-7b-it", "Qwen 2.5 Math 7B"),
            // Nobody here knows these, so they stay as they are.
            ("o4-mini", "o4-mini"),
            ("deepseek-v3.2", "deepseek-v3.2"),
            ("org/Model_7b:q4", "Model_7b:q4"),
        ] {
            assert_eq!(words(id), text, "{id}");
        }
    }

    #[test]
    fn one_model_has_one_key_however_its_id_is_written() {
        for (id, other) in [
            ("claude-opus-5-6[1m]", "anthropic/Claude-Opus-5.6-high"),
            ("gpt-6-3-astra-xhigh-fast", "gpt-6.3-astra-fast"),
            ("gemini-3.1-pro-preview", "gemini-3.1-pro"),
            ("gemini-3.1-pro-preview-customtools", "gemini-3.1-pro"),
        ] {
            assert_eq!(key(id), key(other));
        }
        assert_ne!(key("gpt-6.3-astra-fast"), key("gpt-6.3-astra"));
        assert_ne!(key("gpt-5.4-mini"), key("gpt-5.4"));
        // Two files of one model share its name, and are still two.
        assert_ne!(key("qwen4:35b-a3b-q4_K_M"), key("qwen4:35b-a3b-q8_0"));
    }

    #[test]
    fn a_way_names_the_worker_and_what_is_known_of_its_model() {
        for (used, name) in [
            (
                json!({"model":"claude-opus-5-6[1m]","effort":"high","fast":true}),
                "opus claude-opus-5-6 high fast",
            ),
            (
                json!({"model":"claude-opus-5-6","fast":false}),
                "opus claude-opus-5-6",
            ),
            // The tool says the day of a model, its list may not.
            (
                json!({"model":"claude-haiku-4-5-20251001"}),
                "opus claude-haiku-4-5",
            ),
            (json!({"effort":"max"}), "opus max"),
            (Value::Null, "opus"),
        ] {
            assert_eq!(way("opus", &used), name);
        }
    }

    #[test]
    fn what_a_way_says_of_a_model_with_spaces_is_read_back_whole() {
        for (used, text) in [
            (
                json!({"model":"Grok 4.7 Fast","effort":"high","fast":true}),
                "Grok 4.7 high, fast",
            ),
            (
                json!({"model":"grok-4.7-fast","effort":"high","fast":true}),
                "Grok 4.7 high, fast",
            ),
            (json!({"model":"Grok 4.7"}), "Grok 4.7 high"),
            (
                json!({"model":"opus","fast":true}),
                "Opus, version not known yet, fast",
            ),
            (
                json!({"model":"Gemini 4 Neon (Low)","effort":"low"}),
                "Gemini 4 Neon low",
            ),
            (
                json!({"model":"gpt-6.3-astra","effort":"xhigh"}),
                "GPT-6.3-Astra extra high",
            ),
            // A word for the effort that nobody here knows is still no part of the name.
            (
                json!({"model":"claude-opus-5-6[1m]","effort":"deep","fast":true}),
                "Opus 5.6 deep, fast",
            ),
        ] {
            let way = way("one", &used);
            assert_eq!(told(&way), ("one", Some(text.into())), "{way}");
        }
        assert_eq!(told("one"), ("one", None));
        // An effort without a model is no model of that name.
        for (used, text) in [
            (json!({"effort":"max"}), "Model not known yet, max"),
            (
                json!({"effort":"xhigh","fast":true}),
                "Model not known yet, extra high, fast",
            ),
        ] {
            assert_eq!(told(&way("one", &used)), ("one", Some(text.into())));
        }
    }

    #[test]
    fn an_alias_alone_never_passes_for_a_model() {
        for (id, text) in [
            ("opus", "Opus, version not known yet"),
            ("sonnet[1m]", "Sonnet, version not known yet"),
            ("fast", "Model \"fast\""),
        ] {
            assert_eq!(words(id), text);
        }
        let nothing = describe(&Use::default(), &[], None);
        assert_eq!(nothing["words"], "Model not known yet");
        assert_eq!(
            (&nothing["model"], &nothing["exact"]),
            (&Value::Null, &json!(false))
        );
    }

    #[test]
    fn what_the_tool_says_counts_before_its_command_settings_and_list() {
        let used = |model: &str, effort: &str, fast| Use {
            model: (!model.is_empty()).then(|| model.into()),
            effort: (!effort.is_empty()).then(|| effort.into()),
            fast,
        };
        let said = |from, what| Said { from, what };
        let offer = |usual| Offer {
            usual,
            ..Offer::default()
        };
        let list = Listed {
            at: 1,
            models: Map::from([
                (
                    "default".into(),
                    offer(used("gpt-6.3-astra", "medium", None)),
                ),
                ("opus".into(), offer(used("claude-opus-5-5", "", None))),
                (
                    "gemini-helium-low".into(),
                    offer(used("gemini-helium-low", "", None)),
                ),
            ]),
        };
        let show = |asked: &Use, said: &[Said]| {
            let row = describe(asked, said, Some(&list));
            (
                row["words"].as_str().unwrap().to_owned(),
                row["from"]["model"].clone(),
            )
        };
        let (opus, none) = (used("opus", "", None), Use::default());
        assert_eq!(show(&opus, &[]), ("Opus 5.5 medium".into(), json!("list")));
        assert_eq!(
            show(&none, &[]),
            ("GPT-6.3-Astra medium".into(), json!("list"))
        );
        // A model without a version is no alias if the tool lists it like this.
        let helium = used("gemini-helium-low", "", None);
        assert_eq!(
            show(&helium, &[]),
            ("Gemini Helium low".into(), json!("list"))
        );
        let settings = said(From::Settings, used("", "high", Some(true)));
        let tool = said(From::Tool, used("claude-opus-5-6", "", Some(false)));
        assert_eq!(
            show(&opus, &[settings.clone(), tool.clone()]),
            ("Opus 5.6 high".into(), json!("tool"))
        );
        // The model can change during a call. What was said last is true now.
        let later = said(From::Tool, used("claude-sonnet-5-6", "", None));
        assert_eq!(
            show(&opus, &[settings, tool, later]),
            ("Sonnet 5.6 high".into(), json!("tool"))
        );
        // The command asks for less than the list, but it counts more.
        let asked = used("gpt-6.3-astra", "xhigh", Some(true));
        assert_eq!(
            show(&asked, &[]),
            ("GPT-6.3-Astra extra high, fast".into(), json!("command"))
        );
    }

    #[test]
    fn every_agent_of_a_pool_has_a_name_of_its_own() {
        let worker = |model: &str, host: Option<&str>| json!({"group":"g","units":1,"context_bytes":1024,"command":["worker.py","claude","--model",model],"host":host});
        let pool: Pool = serde_json::from_value(json!({
            "version":1,"default":"opus","groups":{"g":{"billing":"subscription","limit":9,"slots":1}},
            "resources":{
                "opus":worker("claude-opus-5-6", None),"deep":{"group":"g","units":1,"context_bytes":1024,
                    "command":["worker.py","claude","--model","claude-opus-5-6","--effort","max"]},
                "rest":{"group":"g","units":1,"context_bytes":1024,"disabled":true,
                    "command":["worker.py","claude","--model","claude-opus-5-6","--effort","max"]},"far":worker("claude-opus-5-6", Some("studio")),
                "one":worker("claude-sonnet-5-6", None),"two":worker("claude-sonnet-5-6", None),
                "old":{"group":"g","units":1,"context_bytes":1024,"command":["worker.py","codex"]}
            },"actions":{}
        }))
        .unwrap();
        let mut ledger = Ledger::default();
        let title = |ledger: &Ledger, id: &str| fleet(&pool, ledger)[id]["title"].clone();
        for (id, name) in [
            ("opus", json!("Opus 5.6 medium")),
            ("deep", json!("Opus 5.6 max")),
            ("rest", json!("Opus 5.6 max (rest)")),
            ("far", json!("Opus 5.6 medium on studio")),
            ("one", json!("Sonnet 5.6 medium (one)")),
            ("two", json!("Sonnet 5.6 medium (two)")),
            ("old", Value::Null),
        ] {
            assert_eq!(title(&ledger, id), name, "{id}");
        }
        // What it said counts for as long as its command asks for the same.
        let last = |asked: &str| Last {
            at: 1,
            asked: Use {
                model: Some(asked.into()),
                ..Use::default()
            },
            said: vec![Said {
                from: From::Tool,
                what: Use {
                    model: Some("claude-opus-5-7".into()),
                    effort: Some("high".into()),
                    fast: None,
                },
            }],
        };
        ledger.models.insert("opus".into(), last("claude-opus-5-6"));
        assert_eq!(title(&ledger, "opus"), "Opus 5.7 high");
        ledger.models.insert("opus".into(), last("claude-opus-5-5"));
        assert_eq!(title(&ledger, "opus"), "Opus 5.6 medium");
    }

    #[test]
    fn a_model_always_has_the_thinking_level_that_applies() {
        let row = |model: &str, effort: &str, said: &[Said]| {
            let asked = Use {
                model: Some(model.into()),
                effort: (!effort.is_empty()).then(|| effort.into()),
                fast: None,
            };
            describe(&asked, said, None)
        };
        let settings = [Said {
            from: From::Settings,
            what: Use {
                effort: Some("low".into()),
                ..Use::default()
            },
        }];
        // A given level, one from the settings, and none: the documented default.
        for (model, given, words, from) in [
            ("claude-opus-5-6", "max", "Opus 5.6 max", "command"),
            ("claude-opus-5-6", "", "Opus 5.6 low", "settings"),
            ("claude-sonnet-5-6", "", "Sonnet 5.6 low", "settings"),
            ("glm-5.4", "high", "GLM 5.4 high", "command"),
            ("glm-5.4", "", "GLM 5.4 low", "settings"),
            ("grok-4.7", "low", "Grok 4.7 low", "command"),
            ("grok-4.7", "", "Grok 4.7 low", "settings"),
            (
                "gpt-6.3-astra",
                "xhigh",
                "GPT-6.3-Astra extra high",
                "command",
            ),
            ("gpt-6.3-astra", "", "GPT-6.3-Astra low", "settings"),
            ("gemini-4-neon", "low", "Gemini 4 Neon low", "command"),
            ("gemini-4-neon", "", "Gemini 4 Neon low", "settings"),
            ("swe-2-1", "high", "SWE 2.1 high", "command"),
            ("swe-2-1", "", "SWE 2.1 low", "settings"),
        ] {
            let got = row(model, given, if given.is_empty() { &settings } else { &[] });
            assert_eq!(got["words"], words, "{model} {given}");
            assert_eq!(got["from"]["effort"], from, "{model} {given}");
        }
        for (model, words, effort) in [
            ("claude-opus-5-6", "Opus 5.6 medium", Some("medium")),
            ("claude-sonnet-5-6", "Sonnet 5.6 medium", Some("medium")),
            ("claude-fable-5-2", "Fable 5.2 medium", Some("medium")),
            ("glm-5.4", "GLM 5.4 max", Some("max")),
            ("grok-4.7", "Grok 4.7 high", Some("high")),
            ("gpt-6.3-astra", "GPT-6.3-Astra medium", Some("medium")),
            ("gemini-4-neon", "Gemini 4 Neon high", Some("high")),
            ("swe-2-1", "SWE 2.1 medium", Some("medium")),
            // No official page names these, so they stay without a level.
            ("gpt-6.2-sol", "GPT-6.2-Sol", None),
            ("gpt-6.1-terra", "GPT-6.1 Terra", None),
            ("gemini-3.1-pro", "Gemini 3.1 Pro", None),
            ("glm-5.4-air", "GLM 5.4 Air", None),
            ("opus", "Opus, version not known yet", None),
        ] {
            let got = row(model, "", &[]);
            assert_eq!(got["words"], words, "{model}");
            assert_eq!(got["effort"].as_str(), effort, "{model}");
            assert_eq!(
                got["from"]["effort"].as_str(),
                effort.map(|_| "default"),
                "{model}"
            );
        }
    }
}
