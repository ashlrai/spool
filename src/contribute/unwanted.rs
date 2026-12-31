//! Whether a project says in its rules that it wants no agents. People say that in many
//! ways, so this reads sentences. In doubt a project gets nothing, because a job that is
//! left out does less harm than a pull request that nobody wanted.

/// The first sentence with which these rules turn agents away. `to_agents` is for a page
/// that is written to them. Most of what they may not do there is about one step of their
/// work, so a sentence with a condition or a place in it does not count.
pub(super) fn said(rules: &str, to_agents: bool) -> Option<String> {
    let turns_away = |sentence: &String| {
        let words: Vec<_> = sentence.split(' ').collect();
        let part = to_agents && partly(&words);
        !part && (none(&words) || unused(&words) || refused(&words, to_agents) || by_people(&words))
    };
    sentences(rules).into_iter().find(turns_away)
}

const PARTLY: &[&str] = &[
    "against", "before", "directly", "except", "if", "into", "more", "on", "outside", "that", "to",
    "unless", "until", "when", "which", "while", "without",
];

/// Whether it is about one step. "Not allowed to contribute" is about all of them.
fn partly(words: &[&str]) -> bool {
    const ALL: &[&str] = &["contribute", "open", "send", "submit"];
    (0..words.len()).any(|at| {
        let all = words[at] == "to" && words.get(at + 1).is_some_and(|next| ALL.contains(next));
        PARTLY.contains(&words[at]) && !all
    })
}

/// In small letters and with one space between two words. What is shown as code is left out.
fn sentences(rules: &str) -> Vec<String> {
    let rules = rules.to_lowercase().replace('’', "'");
    let mut parts = vec![String::new()];
    let mut code = false;
    for line in rules.lines().map(str::trim) {
        if line.starts_with("```") || line.starts_with("~~~") {
            code = !code;
        } else if !code {
            let number = line.trim_start_matches(|c: char| c.is_ascii_digit());
            // Without a space behind it, a star begins a word in bold.
            let point = ["- ", "* ", "+ ", "#", "|", ">"]
                .iter()
                .any(|mark| line.starts_with(mark))
                || number.len() < line.len() && number.starts_with(['.', ')']);
            if line.is_empty() || point {
                parts.push(String::new());
            }
            let last = parts.last_mut().expect("there is one");
            last.push_str(line);
            last.push(' ');
        }
    }
    let mut all = vec![];
    for part in parts {
        let mut words: Vec<&str> = vec![];
        for word in part.split_whitespace() {
            let marks = |c: char| !c.is_alphanumeric();
            let plain = word.trim_matches(marks);
            words.extend(plain.split('/').filter(|word| !word.is_empty()));
            if word
                .trim_end_matches([')', '*', '_', '"'])
                .ends_with(['.', '!', '?', ';', ':'])
            {
                all.push(words.join(" "));
                words.clear();
            }
        }
        all.push(words.join(" "));
    }
    all
}

/// Agents that people call by their names.
const NAMES: &[&str] = &["claude", "codex", "copilot", "gemini"];

/// What writes for somebody. One "agent" alone can be a person or a program of the project.
fn agent(words: &[&str], at: usize) -> bool {
    let Some(word) = words.get(at) else {
        return false;
    };
    let before = at.checked_sub(1).map_or("", |at| words[at]);
    match *word {
        "agents" | "ai" | "llm" | "llms" | "chatgpt" | "vibe-coded" => true,
        "agent" => ["ai", "an", "coding", "llm"].contains(&before),
        "model" | "models" => before == "language",
        "intelligence" => before == "artificial",
        "generated" | "written" => before == "machine",
        word => ["ai-", "llm-", "machine-"]
            .iter()
            .any(|start| word.starts_with(start)),
    }
}

/// What somebody sends to a project.
fn work(word: &str) -> bool {
    const WORK: &[&str] = &[
        "change",
        "changes",
        "code",
        "comments",
        "commits",
        "content",
        "contribute",
        "contribution",
        "contributions",
        "issues",
        "patches",
        "pr",
        "prs",
        "pull",
        "submission",
        "submissions",
        "submit",
        "text",
        "work",
    ];
    WORK.contains(&word)
}

fn denies(word: &str) -> bool {
    ["no", "not", "never", "cannot", "nor"].contains(&word) || word.ends_with("n't")
}

/// "No agents, please."
fn none(words: &[&str]) -> bool {
    const KINDS: &[&str] = &["autonomous", "coding", "fully", "generative", "automated"];
    (0..words.len()).filter(|at| words[*at] == "no").any(|at| {
        let mut next = at + 1;
        let mut automated = false;
        while let Some(kind) = words.get(next).filter(|word| KINDS.contains(word)) {
            automated |= *kind == "automated";
            next += 1;
        }
        let one = words.get(next) == Some(&"agent");
        agent(words, next) && !one || automated && words.get(next).is_some_and(|w| work(w))
    })
}

/// "Please do not use an LLM to write your change."
fn unused(words: &[&str]) -> bool {
    const TOOLS: &[&str] = &["claude", "codex", "copilot", "cursor", "gemini", "gpt"];
    let uses = |at: &usize| {
        ["use", "using"].contains(&words[*at])
            && words[at.saturating_sub(3)..*at]
                .iter()
                .any(|word| denies(word))
            || words[*at] == "using" && at.checked_sub(1).is_some_and(|at| words[at] == "avoid")
    };
    (0..words.len()).filter(uses).any(|at| {
        (at + 1..words.len().min(at + 5)).any(|at| agent(words, at) || TOOLS.contains(&words[at]))
    })
}

/// "Pull requests from AI agents are not accepted."
fn refused(words: &[&str], to_agents: bool) -> bool {
    const TAKES: &[&str] = &[
        "accept",
        "accepted",
        "accepting",
        "allow",
        "allowed",
        "permit",
        "permitted",
        "take",
        "want",
        "wanted",
        "welcome",
    ];
    const SENDS: &[&str] = &[
        "be",
        "contain",
        "contribute",
        "create",
        "file",
        "include",
        "make",
        "merged",
        "open",
        "opened",
        "post",
        "reviewed",
        "send",
        "submit",
        "submitted",
    ];
    const OUT: &[&str] = &[
        "ban",
        "banned",
        "bans",
        "closed",
        "decline",
        "declined",
        "disallowed",
        "forbidden",
        "prohibited",
        "refuse",
        "refused",
        "reject",
        "rejected",
        "unwelcome",
    ];
    let sent = words.iter().any(|word| work(word));
    let denied = |list: &[&str]| {
        (0..words.len()).filter(|at| denies(words[*at])).any(|at| {
            let next = words[at + 1..].iter().take(3);
            next.into_iter().any(|word| list.contains(word))
        })
    };
    // A page to agents often says what one of them leaves to others.
    let named = words.iter().any(|word| NAMES.contains(word)) && (!to_agents || denied(TAKES));
    let about = named || (0..words.len()).any(|at| agent(words, at));
    // To agents, these say what they leave to others.
    let ours = !to_agents && denied(&["merge", "review"]);
    about
        && (denied(TAKES)
            || sent && (ours || denied(SENDS) || words.iter().any(|word| OUT.contains(word))))
}

/// "All pull requests must be written by a human."
fn by_people(words: &[&str]) -> bool {
    const MADE: &[&str] = &["authored", "created", "made", "written"];
    const PEOPLE: &[&str] = &["human", "humans", "people", "person"];
    let must = words.iter().any(|word| ["must", "only"].contains(word));
    let made = (0..words.len()).filter(|at| MADE.contains(&words[*at]));
    let mut by = made.filter(|at| words.get(at + 1) == Some(&"by"));
    must && words.iter().any(|word| work(word))
        && by.any(|at| {
            let next = words[at + 2..].iter();
            let mut next = next.take(2);
            next.any(|word| PEOPLE.contains(word))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_turns_agents_away_in_many_words() {
        for rules in [
            "No agents, please.",
            "We do not accept pull requests from AI agents.",
            "AI-generated pull requests are not welcome and will be closed.",
            "Please do not use an LLM or an AI agent to write your change.",
            "No LLMs for issues. No LLMs for pull requests.",
            "Contributions must not include content generated by AI tools or agents.",
            "This project does not want agents.",
            "# AI policy\n\nWe don’t take\n**machine-generated** code.",
            "- Tests pass\n- No generative AI",
            "No automated contributions.",
            "Any PR written by an LLM will be rejected.",
            "Avoid using Copilot here.",
            "Use of AI is prohibited for all contributions.",
            "No AI-generated text/code.",
            "We never merge code from an LLM.",
            "We decline any contributions that are believed to include or derive from AI generated content.",
            "It is expressly forbidden to contribute any content that has been created with the assistance of artificial intelligence tools.",
            "This policy bans agents that open pull requests without a person.",
            "All pull requests must be written by a human. AI slop gets you blocked.",
            "Claude, Copilot and Codex are not allowed here.",
        ] {
            assert!(said(rules, false).is_some(), "{rules}");
        }
        for rules in [
            "Agents may not open pull requests in this repository.",
            "AI agents are not allowed.",
            "Agents are not allowed to contribute here.",
            "Do not use agents.",
            "Claude and Codex are not allowed here.",
        ] {
            assert!(said(rules, true).is_some(), "{rules}");
        }
    }

    #[test]
    fn rules_about_the_work_turn_nobody_away() {
        for rules in [
            "Agents are welcome. Pull requests that fail automated checks are closed.",
            "Say which agent wrote it. Do not add a dependency.",
            "We use an AI to sort issues.\n\nWe do not accept changes to the changelog.",
            "```\nno agents\n```",
            "There is no user agent in the request, and no agent field.",
            "Do not use agents.toml for secrets.",
            "Describe your change. Small pull requests are not a problem.",
            "Every pull request is reviewed by a human before it lands.",
            "The changelog is written by people. Say what changed.",
            "Our bank decline codes are in src/codes.py.",
            include_str!("../../CONTRIBUTING.md"),
        ] {
            assert_eq!(said(rules, false), None, "{rules}");
        }
        for rules in [
            "Agents must not push to main.",
            "Agents must not open a pull request before the tests pass.",
            "Never open pull requests that change generated files, agents.",
            // As Spool's own rules say it.
            "Agents must never merge, close or approve a change of another agent.",
            "Do not start agents or use accounts in a test.",
            "Claude must not make unrelated changes.",
            include_str!("../../AGENTS.md"),
        ] {
            assert_eq!(said(rules, true), None, "{rules}");
        }
    }
}
