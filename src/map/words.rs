//! The words of the map: what there is, what is known about it, and how one thing
//! belongs to another. They stand only here. `spool schema map`, the page in `docs/`
//! and what the leader is told come from these tables.
use serde_json::{Value, json};
use std::fmt::Write;

/// Who may read a fact. Only what says `Model` leaves this computer with a question,
/// so a new fact stays here until somebody decides otherwise.
#[derive(Clone, Copy, PartialEq)]
pub enum For {
    Model,
    Person,
}
use For::{Model, Person};

pub struct Kind {
    pub one: &'static str,
    pub many: &'static str,
    /// What else people and older commands call it.
    pub also: &'static [&'static str],
    pub about: &'static str,
    pub facts: &'static [(&'static str, For, &'static str)],
}

/// What each thing has.
pub const COMMON: &[(&str, For, &str)] = &[
    ("name", Model, "What people call it."),
    ("state", Model, "How it is now, in one word."),
    ("at", Model, "From when this is, as Unix time."),
    ("from", Model, "Which record says so."),
];

pub const KINDS: &[Kind] = &[
    Kind {
        one: "change",
        many: "changes",
        also: &[],
        about: "What became of a change in the improvement loop.",
        facts: &[
            ("area", Model, "The area named by the job."),
            ("angle", Model, "The kind of work it set out to do."),
            ("commit", Model, "The commit recorded for it."),
            (
                "outcome",
                Model,
                "Whether it is faulty, repaired or taken back.",
            ),
            ("outcome_at", Model, "When a repair or reversal landed."),
            (
                "approved_at",
                Model,
                "When a judge approved it, if recorded.",
            ),
            ("issue", Model, "The number of the issue it came from."),
            (
                "milestone",
                Model,
                "The milestone that this issue says it belongs to, such as 3 of #12.",
            ),
            ("pull", Model, "The number of its pull request."),
            ("title", For::Person, "The title of the change."),
            ("why", For::Person, "The recorded reason."),
            ("fault", For::Person, "What a judge found wrong."),
            (
                "outside_writer",
                For::Person,
                "The writer is not an agent in this pool.",
            ),
            (
                "outside_reviewer",
                For::Person,
                "The reviewer is not an agent in this pool.",
            ),
            ("took_ms", Model, "Time spent on the writer's job."),
            ("tokens", Model, "Tokens spent on the writer's job."),
            (
                "cost_micro_usd",
                Model,
                "The cost of the writer's job at API prices.",
            ),
            (
                "unpriced_calls",
                Model,
                "Calls of the writer's job with no known price.",
            ),
        ],
    },
    Kind {
        one: "decision",
        many: "decisions",
        also: &[],
        about: "A step the leader offered or took.",
        facts: &[
            ("action", Model, "The known step the leader tried to take."),
            (
                "said",
                For::Person,
                "Words from a turn that read what others wrote.",
            ),
            ("text", For::Person, "What the leader wrote."),
            ("why", For::Person, "Why the leader proposed it."),
            ("expect", For::Person, "What the leader expected."),
            (
                "as_expected",
                For::Model,
                "Whether that is what came of it.",
            ),
            (
                "came",
                For::Person,
                "What came of it, as the leader saw it later.",
            ),
            ("failed", For::Person, "What went wrong carrying it out."),
        ],
    },
    Kind {
        one: "account",
        many: "accounts",
        also: &["group", "plan", "subscription", "credit"],
        about: "What pays for the work: a subscription, a credit, a key or a computer of your own.",
        facts: &[
            (
                "type",
                Model,
                "Subscription, Persistent agent, API credit, API key, Local model or Computer.",
            ),
            (
                "percent_left",
                Model,
                "What is left of the limit that runs out first.",
            ),
            ("resets_at", Model, "When that limit starts over."),
            (
                "runs_out_at",
                Model,
                "When it is used up if work goes on like this.",
            ),
            ("paused_until", Model, "Until when Spool gives it no work."),
            ("note", Model, "What is in its way."),
        ],
    },
    Kind {
        one: "limit",
        many: "limits",
        also: &["window", "meter", "allowance"],
        about: "What runs out on an account, and when it starts over.",
        facts: &[
            ("percent_left", Model, "What is left of it."),
            (
                "units_left",
                Model,
                "The same in calls, where Spool counts it.",
            ),
            ("resets_at", Model, "When it starts over."),
            ("ends_at", Model, "When it is over for good."),
            (
                "runs_out_at",
                Model,
                "When it is used up if work goes on like this.",
            ),
            (
                "lasts_until_reset",
                Model,
                "Whether it lasts until then if work goes on like this.",
            ),
            ("note", Model, "What to know about the number."),
        ],
    },
    Kind {
        one: "maker",
        many: "makers",
        also: &["provider", "vendor", "company"],
        about: "Who makes a model or sells an account.",
        facts: &[],
    },
    Kind {
        one: "model",
        many: "models",
        also: &[],
        about: "What an agent thinks with.",
        facts: &[
            (
                "efforts",
                Model,
                "How hard it can think, as its tool lists it.",
            ),
            (
                "in_use",
                Model,
                "How hard it thinks for the agents that use it now.",
            ),
        ],
    },
    Kind {
        one: "tool",
        many: "tools",
        also: &["program"],
        about: "The program an agent works through.",
        facts: &[],
    },
    Kind {
        one: "computer",
        many: "computers",
        also: &["host", "machine", "peer"],
        about: "Where agents and checks run.",
        facts: &[
            ("system", Model, "macos, linux or windows."),
            ("cores", Model, "How many threads its processor has."),
            ("busy_percent", Model, "How busy its processor is."),
            (
                "load",
                Model,
                "How many programs wanted the processor in the last minute.",
            ),
            ("memory_bytes", Model, "How much memory it has."),
            ("memory_free_bytes", Model, "How much of it is free."),
            ("disk_free_bytes", Model, "How much room its disk has."),
            (
                "disk_full_at",
                Model,
                "When the disk is full if it goes on like this.",
            ),
            ("on_battery", Model, "Whether it runs on its battery."),
        ],
    },
    Kind {
        one: "agent",
        many: "agents",
        also: &["worker", "resource", "writer", "teammate"],
        about: "Who does the work: a model in a tool, on a computer, paid by an account.",
        facts: &[
            (
                "type",
                Model,
                "What a persistent agent is, such as claude-duet.",
            ),
            ("effort", Model, "How hard its model thinks."),
            ("fast", Model, "Whether its model runs in fast mode."),
            ("blocked", Model, "Why it gets no work now."),
            (
                "free_places",
                Model,
                "How many more calls its account takes now.",
            ),
            (
                "can",
                Person,
                "What it is allowed to do, as the pool names it.",
            ),
            (
                "seen_at",
                Model,
                "When a persistent agent last did something.",
            ),
            ("seen", Person, "What that was, in its own words."),
            ("asks", Person, "What it waits for, in its own words."),
        ],
    },
    Kind {
        one: "job",
        many: "jobs",
        also: &["run", "task", "mission"],
        about: "A piece of work with a check that says when it is done.",
        facts: &[
            (
                "type",
                Person,
                "What kind of job it is, such as improve-rs.",
            ),
            (
                "area",
                Model,
                "Which part of a project it is about, if the improvement loop made it.",
            ),
            ("why", Model, "Why this agent got it, or what it waits for."),
            ("cause", Model, "Why it failed."),
            ("reason", Model, "What holds it, in one word."),
            ("added_at", Model, "When it was given out."),
            ("took_ms", Model, "How long its calls took together."),
            ("tokens", Model, "What its calls used."),
            (
                "cost_micro_usd",
                Model,
                "What that costs at API prices, whoever paid.",
            ),
            ("unpriced_calls", Model, "Calls whose cost nobody knows."),
            (
                "calls",
                Model,
                "Each call: agent, model, how it ended, why, how long and what it cost.",
            ),
            ("handoffs", Model, "How often another agent took over."),
            ("again_from", Model, "The job it does once more."),
        ],
    },
    Kind {
        one: "fault",
        many: "faults",
        also: &["problem", "error", "breakdown"],
        about: "Something that goes wrong again and again, with its reason as far as it is known.",
        facts: &[
            ("why", Model, "What is known of the reason."),
            ("calls", Model, "How many calls it cost so far."),
            (
                "pool_changed",
                Model,
                "Whether it began when the pool changed.",
            ),
            (
                "shares",
                Model,
                "What these agents have in common and nobody has who answered since.",
            ),
        ],
    },
];

/// What is counted for the last hour, day and week, and for the day before.
pub const NUMBERS: &[(&str, &str)] = &[
    ("jobs", "Jobs that ended."),
    ("good", "Those whose change passed the check."),
    ("failed", "Those that no attempt solved."),
    ("calls", "How often an agent was asked."),
    ("tokens", "What those calls used."),
    (
        "cost_micro_usd",
        "What that costs at API prices, whoever paid.",
    ),
    ("unpriced_calls", "Calls whose cost nobody knows."),
    (
        "uncounted_jobs",
        "Older jobs whose calls are missing in these sums.",
    ),
];

/// How one thing belongs to another.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Relation {
    Made,
    PaysFor,
    Limits,
    Uses,
    Offers,
    RunsOn,
    WorksOn,
    Did,
    Stops,
    Brought,
    Wrote,
    Judged,
    Repaired,
    TookBack,
    About,
}

/// Each from both ends, and what it means.
pub const RELATIONS: &[(Relation, [&str; 2], &str)] = &[
    (
        Relation::Brought,
        ["brought", "brought by"],
        "A job brought a change.",
    ),
    (
        Relation::Wrote,
        ["wrote", "written by"],
        "An agent wrote a change.",
    ),
    (
        Relation::Judged,
        ["judged", "judged by"],
        "An agent judged a change.",
    ),
    (
        Relation::Repaired,
        ["repaired", "repaired by"],
        "A landed change repaired another.",
    ),
    (
        Relation::TookBack,
        ["took back", "taken back by"],
        "A landed change reversed another.",
    ),
    (
        Relation::About,
        ["about", "subject of"],
        "A leader decision names a job or agent.",
    ),
    (
        Relation::Made,
        ["made", "made by"],
        "A maker made a model, or sells an account.",
    ),
    (
        Relation::PaysFor,
        ["pays for", "paid by"],
        "An account pays for the calls of an agent.",
    ),
    (
        Relation::Limits,
        ["limits", "limited by"],
        "A limit holds for an account, or for some of its agents.",
    ),
    (
        Relation::Uses,
        ["uses", "used by"],
        "An agent uses a model and a tool.",
    ),
    (
        Relation::Offers,
        ["offers", "offered by"],
        "A tool lists a model that one can ask for.",
    ),
    (
        Relation::RunsOn,
        ["runs on", "runs"],
        "An agent runs on a computer.",
    ),
    (
        Relation::WorksOn,
        ["works on", "worked on by"],
        "An agent works on a job at this moment.",
    ),
    (
        Relation::Did,
        ["did", "done by"],
        "An agent did a job, well or not.",
    ),
    (
        Relation::Stops,
        ["stops", "stopped by"],
        "A fault keeps an agent from its work.",
    ),
];

impl Relation {
    pub fn words(self) -> [&'static str; 2] {
        let mut all = RELATIONS.iter();
        all.find(|(own, ..)| *own == self).expect("relation").1
    }
}

/// The kind somebody means, in any of its words.
pub fn kind(word: &str) -> Option<&'static Kind> {
    let one = word.trim_end_matches('s');
    let is = |k: &&Kind| k.one == one || k.many == word || k.also.contains(&one);
    KINDS.iter().find(is)
}

/// What is known about a thing of this kind.
pub fn facts(kind: &Kind) -> impl Iterator<Item = &'static (&'static str, For, &'static str)> {
    COMMON.iter().chain(kind.facts)
}

/// All of it for programs. `leaves` says what may go to a model.
pub fn schema() -> Value {
    let kinds = KINDS.iter().map(|k| {
        let facts = facts(k)
            .map(|(name, whom, about)| json!({"name":name,"about":about,"leaves":*whom == Model}));
        json!({"kind":k.one,"also":k.also,"about":k.about,"facts":facts.collect::<Vec<_>>()})
    });
    let relations = RELATIONS
        .iter()
        .map(|(_, [there, back], about)| json!({"relation":there,"back":back,"about":about}));
    let numbers = NUMBERS
        .iter()
        .map(|(name, about)| json!({"name":name,"about":about}));
    json!({
        "kinds":kinds.collect::<Vec<_>>(),
        "relations":relations.collect::<Vec<_>>(),
        "numbers":numbers.collect::<Vec<_>>(),
    })
}

/// How to ask, for a model that is about to. Every question pays for each word of it.
pub fn told() -> String {
    let mut text = String::from("The map knows these kinds of things:\n");
    for k in KINDS {
        writeln!(text, "- {}: {}", k.many, k.about).unwrap();
    }
    let words: Vec<_> = RELATIONS.iter().map(|(_, [there, _], _)| *there).collect();
    write!(
        text,
        "They hang together by: {}.\n\
         A question is one line:\n\
         - nothing: everything in short\n\
         - a kind: a list of it, such as `accounts`, or `jobs --failed --since 1h --by grok`\n\
         - a name: that thing and what hangs on it, such as `account:claude` or `job:ID`\n\
         - two names: how they hang together, such as `job:ID account:devin`\n\
         A list takes --failed, --state WORD, --since 30m, 6h or 2d, --by AGENT, ACCOUNT or \
         MODEL, --on COMPUTER, --area AREA for jobs and changes, and --limit N.\n\
         Money is in millionths of a dollar at API prices. What is missing is not known.\n",
        words.join(", ")
    )
    .unwrap();
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The page that explains the words has them from here.
    #[test]
    fn the_page_says_what_the_words_say() {
        let mut page = String::from("| Kind | What it is |\n| --- | --- |\n");
        for k in KINDS {
            writeln!(page, "| `{}` | {} |", k.one, k.about).unwrap();
        }
        page += "\n| From here | From there | What it means |\n| --- | --- | --- |\n";
        for (_, [there, back], about) in RELATIONS {
            writeln!(page, "| {there} | {back} | {about} |").unwrap();
        }
        let docs = include_str!("../../docs/map.md").replace("\r\n", "\n");
        assert!(docs.contains(&page), "docs/map.md has to say:\n\n{page}");
    }

    #[test]
    fn a_word_means_one_kind_and_a_question_costs_few_of_them() {
        let mut seen = std::collections::BTreeSet::new();
        for k in KINDS {
            for word in [k.one, k.many].iter().chain(k.also) {
                assert!(seen.insert(*word), "{word} means two kinds");
                assert_eq!(kind(word).unwrap().one, k.one, "{word}");
            }
        }
        assert!(told().len() < 2048, "{} bytes", told().len());
    }
}
