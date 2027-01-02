//! How people and agents find the right command: help in groups, an example
//! for every command, and answers to mistakes that say what to type instead.
use crate::spec::{Pool, read};
use crate::{Cli, Permissions, docs, factories, overview, service, show};
use anyhow::Result;
use clap::builder::styling::{Style, Styles};
use clap::error::{ContextKind, ErrorKind};
use clap::{Command, CommandFactory, FromArgMatches};
use serde_json::{Value, json};
use std::{
    env,
    ffi::OsString,
    io::{IsTerminal, Write},
    path::Path,
    process::ExitCode,
};

/// What people want to do, and the commands for it. What is used most comes
/// first. Clap has one heading for all commands.
const GROUPS: [(&str, &str); 9] = [
    ("Start", "up init docs access doctor"),
    (
        "Work",
        "queue requests service run plan patch batch resume settle",
    ),
    (
        "Watch",
        "status map inbox activity outside factories trace analytics numbers remote",
    ),
    ("Talk", "lead team teammates ask wiki words"),
    (
        "Resources",
        "usage credit pool providers models integrations offers topology browser hands",
    ),
    (
        "Improve",
        "improve check prove news upkeep changelog experiment cycle community contribute receive",
    ),
    ("Keys and accounts", "vault account as cloud"),
    ("Computers", "compute storage peer lease"),
    ("For programs", "schema mcp observe bus"),
];

/// Changes every command below this one, which it gets with its full name.
fn each(cmd: Command, path: &str, change: &impl Fn(Command, &str) -> Command) -> Command {
    cmd.mut_subcommands(|sub| {
        let path = format!("{path} {}", sub.get_name());
        each(change(sub, &path), &path, change)
    })
}

/// The examples of a command, or of the commands below it.
fn examples(path: &str) -> Vec<&'static str> {
    let fits = |line: &&str| {
        let line = &line[line.find("spool ").unwrap_or(0)..];
        let mut words = line.split(' ').filter(|word| !word.starts_with('-'));
        path.split(' ').all(|name| words.next() == Some(name))
    };
    EXAMPLES.lines().filter(fits).collect()
}

/// How a heading looks in a terminal, and a word to type.
pub fn styles() -> (Style, Style) {
    let styles = Styles::styled();
    (*styles.get_header(), *styles.get_literal())
}

/// The command line with groups and examples. Making it takes longer than
/// most commands do, so it waits until somebody needs help.
fn helpful(person: bool) -> Command {
    let cmd = Cli::command();
    let (head, bold) = styles();
    let cmd = each(cmd, "spool", &|cmd, path| {
        let more = cmd.get_after_help().map(|text| format!("{text}\n\n"));
        let more = more.unwrap_or_default();
        let mut lines = examples(path);
        lines.truncate(3);
        let lines = lines.join("\n  ");
        // In a pipe a missing command is a mistake like any other.
        let help = person && cmd.is_arg_required_else_help_set();
        cmd.after_help(format!("{more}{head}For example:{head:#}\n  {lines}"))
            .arg_required_else_help(help)
    });
    let mut list = String::new();
    for (group, names) in GROUPS {
        list += &format!("{head}{group}:{head:#}\n");
        for sub in names
            .split(' ')
            .filter_map(|name| cmd.find_subcommand(name))
        {
            let about = sub.get_about().cloned().unwrap_or_default();
            list += &format!("  {bold}{:12}{bold:#}  {about}\n", sub.get_name());
        }
        list += "\n";
    }
    cmd.help_template(format!(
        "{{about-with-newline}}\n{{usage-heading}} {{usage}}\n\n{list}\
         {head}Options:{head:#}\n{{options}}{{after-help}}"
    ))
    .after_help(
        "spool COMMAND --help shows examples and options.\n\
         spool docs --find WORDS shows how to do something.\n\
         In a pipe the answer is JSON, from docs and changelog Markdown.\n\
         Exit code 0 means the command worked, \
         1 that its run failed or has to wait, and 2 an error.",
    )
}

/// Every command people can see below this one, with its full name.
fn all<'a>(cmd: &'a Command, path: &str) -> Vec<(String, &'a Command)> {
    let shown = cmd.get_subcommands().filter(|sub| !sub.is_hide_set());
    shown
        .flat_map(|sub| {
            let path = format!("{path} {}", sub.get_name());
            let below = all(sub, &path);
            [(path, sub)].into_iter().chain(below)
        })
        .collect()
}

/// A command for those who look for one.
pub struct One {
    pub path: String,
    pub about: String,
    pub example: &'static str,
    /// All else its help has to say.
    pub more: String,
}

pub fn every() -> Vec<One> {
    let root = Cli::command();
    let one = |(path, cmd): (String, &Command)| {
        let mut more = examples(&path).join(" ");
        for arg in cmd.get_arguments() {
            let help = arg.get_help().cloned().unwrap_or_default();
            more += &format!(" {} {help}", arg.get_id());
        }
        One {
            about: cmd.get_about().cloned().unwrap_or_default().to_string(),
            example: examples(&path).first().copied().unwrap_or_default(),
            more,
            path,
        }
    };
    all(&root, "spool").into_iter().map(one).collect()
}

/// The command that was typed, without what belongs to it.
fn typed(args: &[OsString]) -> String {
    let (mut cmd, mut path) = (&Cli::command(), "spool".to_owned());
    for name in args.iter().skip(1).filter_map(|arg| arg.to_str()) {
        if let Some(sub) = cmd.find_subcommand(name) {
            path = format!("{path} {name}");
            cmd = sub;
        }
    }
    path
}

/// What to type to read about it.
fn page(command: &str) -> Option<String> {
    Some(format!("spool docs {}", docs::about(command)?))
}

/// The page for whoever ran into an error.
pub fn after_error() -> Option<String> {
    page(&typed(&env::args_os().collect::<Vec<_>>()))
}

/// First words of many people, where the closest name or description is about something else.
const SAID: [(&str, &str); 9] = [
    ("connect", "spool pool --connect"),
    ("login", "spool access --sign-in"),
    ("signin", "spool access --sign-in"),
    ("auth", "spool access --sign-in"),
    ("version", "spool --version"),
    ("update", "spool upkeep self update"),
    ("upgrade", "spool upkeep self update"),
    ("work", "spool queue work"),
    ("add", "spool queue add"),
];

/// The command a word stands for although none is called that: one that is
/// about it, or one of that name further down.
fn meant(cmd: &Command, path: &str, typed: &str) -> Option<String> {
    let said = typed.to_lowercase().replace('-', "");
    let known = SAID.iter().find(|(word, _)| *word == said);
    if let Some((_, near)) = known.filter(|_| path == "spool") {
        return Some((*near).to_owned());
    }
    let one = |word: &str| word.to_lowercase().trim_end_matches('s').to_owned();
    // A shorter word is in too many descriptions to say anything.
    let is = |word: &str| typed.len() > 2 && one(word) == one(typed);
    let depth = |path: &str| path.matches(' ').count();
    let found = all(cmd, path).into_iter().filter_map(|(name, sub)| {
        let about = sub.get_about().cloned().unwrap_or_default().to_string();
        let mut words = about.split(|c: char| !c.is_alphanumeric());
        let named = is(sub.get_name());
        let fits = named || depth(&name) == depth(path) + 1 && words.any(is);
        fits.then(|| (depth(&name), !named, EXAMPLES.find(&name), name))
    });
    found.min().map(|(.., name)| name)
}

/// Whether two letters at most are missing, wrong or too many. Clap also
/// offers names that only sound a little like it.
pub fn typo(name: &str, typed: &str) -> bool {
    let mut left = name.to_owned();
    let extra = typed.chars().filter(|letter| {
        let at = left.find(*letter);
        at.map(|at| left.remove(at)).is_none()
    });
    extra.count().max(left.len()) <= 2
}

/// What is wrong, the closest thing that is right, and an example that works.
fn mistake(err: &clap::Error, args: &[OsString]) -> Value {
    let root = helpful(false);
    let partly = root.clone().ignore_errors(true);
    let right = partly.try_get_matches_from(args).unwrap_or_default();
    let (mut cmd, mut path, mut at) = (&root, "spool".to_owned(), &right);
    while let Some((name, below)) = at.subcommand()
        && let Some(sub) = cmd.find_subcommand(name)
    {
        path = format!("{path} {name}");
        (cmd, at) = (sub, below);
    }
    let said = |kind| err.get(kind).map(ToString::to_string);
    let text = err.to_string();
    let text = text.split("\n\n").next().unwrap_or_default();
    let words: Vec<_> = text.split_whitespace().skip(1).collect();
    let (error, near) = if err.kind() == ErrorKind::InvalidSubcommand {
        let typed = said(ContextKind::InvalidSubcommand).unwrap_or_default();
        let near = meant(cmd, &path, &typed).or_else(|| {
            // The most similar name comes last.
            let names = said(ContextKind::SuggestedSubcommand)?;
            let name = names.rsplit(", ").find(|name| typo(name, &typed))?;
            Some(format!("{path} {name}"))
        });
        (format!("there is no command {typed}"), near)
    } else {
        // Clap also offers those that only Spool itself uses, which can end a shift at once.
        let hidden = |near: &String| {
            let mut all = root.get_arguments().chain(cmd.get_arguments());
            let name = near.trim_start_matches('-').split(['=', ' ']).next();
            all.any(|arg| arg.is_hide_set() && arg.get_long() == name)
        };
        let near = said(ContextKind::SuggestedArg).filter(|near| !hidden(near));
        let near = near.or(said(ContextKind::SuggestedValue));
        let below = said(ContextKind::Suggested).and_then(|tip| {
            let below = tip.strip_suffix("' exists")?.trim_start_matches('\'');
            Some(format!("{path} {below}"))
        });
        (words.join(" "), near.or(below))
    };
    if let Some(near) = near.as_deref().filter(|near| near.starts_with("spool ")) {
        path = near.split(" --").next().unwrap_or(near).to_owned();
    }
    // An example of that very option is best. None of Spool as a whole helps.
    let about = near.clone().or(said(ContextKind::InvalidArg));
    let about = about.unwrap_or_default().replace(&path, "");
    let about = about.split_whitespace().next().unwrap_or_default();
    let lines = if path == "spool" {
        Vec::new()
    } else {
        examples(&path)
    };
    let example = lines.iter().find(|line| line.contains(about));
    json!({
        "error": error, "closest": near, "example": example.or(lines.first()),
        "help": format!("{path} --help"), "docs": page(&path),
    })
}

/// The command line. Help and mistakes are answered right here and leave only
/// an exit code.
pub fn parse() -> Result<Cli, ExitCode> {
    let args: Vec<_> = env::args_os().collect();
    let person = std::io::stdout().is_terminal() && !args.iter().any(|arg| arg == "--json");
    let cli = understand(&args, person)?;
    // This one is run later, when nobody is there to read what is wrong with it.
    if let Some(crate::Command::Service {
        action: service::Action::Start { command, .. },
    }) = &cli.command
    {
        understand(&service::typed(command), person)?;
    }
    Ok(cli)
}

fn understand(args: &[OsString], person: bool) -> Result<Cli, ExitCode> {
    use ErrorKind::{DisplayHelp, DisplayHelpOnMissingArgumentOrSubcommand, DisplayVersion};
    let read = |cmd: Command| Cli::from_arg_matches(&cmd.try_get_matches_from(args)?);
    let err = match read(Cli::command()).or_else(|_| read(helpful(person))) {
        Ok(cli) => return Ok(cli),
        Err(err) => err,
    };
    if let DisplayHelp | DisplayVersion | DisplayHelpOnMissingArgumentOrSubcommand = err.kind() {
        let mut text = err.render().ansi().to_string();
        if let Some(page) = page(&typed(args)).filter(|_| err.kind() != DisplayVersion) {
            let head = styles().0;
            text += &format!("\n{head}Read more:{head:#}\n  {page}\n");
        }
        let text = if person { show::wrap(&text) } else { text };
        // This leaves the colors out where nobody would see them.
        let _ = Command::new("spool").override_help(text).print_help();
    } else {
        let wrong = mistake(&err, args);
        let text = if person {
            show::wrap(&answer(&wrong))
        } else {
            format!("{wrong}\n")
        };
        // The exit code still counts when nobody reads this.
        let _ = std::io::stderr().write_all(text.as_bytes());
    }
    Err((err.exit_code() as u8).into())
}

fn answer(wrong: &Value) -> String {
    // A pasted word can hold codes that steer the terminal.
    let safe = |c: char| match c {
        '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => '\u{fffd}',
        _ if c.is_control() => '\u{fffd}',
        _ => c,
    };
    let said = |key: &str| Some(wrong[key].as_str()?.chars().map(safe).collect::<String>());
    let mut text = format!("spool: {}", said("error").unwrap_or_default());
    if let Some(near) = said("closest") {
        text += &format!(". The closest is {near}.");
    }
    if let Some(example) = said("example") {
        text += &format!("\n\n  {example}\n");
    }
    text += &format!("\nMore with {}", said("help").unwrap_or_default());
    text + &said("docs").map_or(String::new(), |page| format!(" and {page}"))
}

/// Which of these are installed on this computer.
fn here(programs: &mut dyn Iterator<Item = (&'static str, &'static str)>) -> String {
    let found = programs.filter(|(_, program)| crate::transport::program(program).is_some());
    found.map(|(id, _)| id).collect::<Vec<_>>().join(",")
}

/// The agents of this computer whose plans Spool can read, with what reads them.
pub(crate) fn planned() -> Option<String> {
    let mut agents = ["claude", "codex", "agy", "grok"].map(|name| (name, name));
    let found = here(&mut agents.iter_mut().map(|agent| *agent));
    (!found.is_empty()).then(|| tracked(&found.split(',').collect::<Vec<_>>()))
}

/// The command that makes a factory with what is installed on this computer.
pub(crate) fn command() -> Option<String> {
    if let Some(agents) = planned() {
        return Some(format!("spool init factory --all-in {agents}"));
    }
    let agents = here(&mut programs());
    (!agents.is_empty()).then(|| format!("spool init factory --connect {agents} --project PATH"))
}

/// The command that gives this factory an agent it does not have yet, for this project. One
/// that is installed here comes first.
pub(crate) fn another(pool: &crate::spec::Pool, project: &std::path::Path) -> Option<String> {
    let installed = |program: &str| crate::transport::program(program).is_some();
    let later = |id: &str| crate::init::later(pool, id);
    let plans = ["codex", "claude", "grok", "agy"].into_iter();
    let new = programs().filter(|(id, _)| !pool.resources.contains_key(*id));
    let mut new = new.filter(|(_, program)| installed(program));
    let project = project.to_string_lossy();
    let connect = |id| {
        let project = crate::service::quote(&project);
        format!("spool pool --connect {id} --project {project}")
    };
    plans
        .filter(|id| installed(id))
        .find_map(later)
        .or_else(|| new.next().map(|(id, _)| connect(id)))
        .or_else(|| ["codex", "claude"].into_iter().find_map(later))
}

/// The agents that a factory can have with `--project`, and the program of each.
fn programs() -> impl Iterator<Item = (&'static str, &'static str)> {
    crate::agents::programs().filter(|(id, _)| {
        let agent = crate::agents::get(id);
        agent.is_some_and(|agent| agent.kind.is_some() && !agent.persistent())
    })
}

/// How to make a factory with what is installed on this computer.
pub fn make() -> String {
    match command() {
        Some(run) if run.ends_with("PATH") => format!(
            "Make a factory with the agents you have, and name the folder of your project:\n  {run}"
        ),
        Some(run) => format!("Make a factory with the agents you have:\n  {run}"),
        None if crate::transport::program("devin").is_some() => {
            "Spool found Devin. How to make a factory with it:\n  spool docs providers#devin".into()
        }
        None => "Spool found no claude, codex, agy or grok on your PATH, and none of the others \
                 that it knows.\n\
                 Install one and run spool again, or use a local model:\n  \
                 spool init factory --model qwen3:4b"
            .into(),
    }
}

fn tracked(agents: &[&str]) -> String {
    let connect = agents.join(",");
    let track = agents.iter().map(|id| crate::init::reads(id));
    let track = track.collect::<Vec<_>>().join(",");
    format!("--track {track} --connect {connect}")
}

/// What `spool` alone says: what it is, and what to do next in this folder.
pub fn hello(path: &Path) -> Result<Value> {
    let about = "Spool turns the coding agents, models and computers you have into one team.";
    let missing = matches!(
        path.symlink_metadata(),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound
    );
    if path == Path::new("pool.json") && missing {
        let (known, next) = if factories::known(None).is_empty() {
            ("", "spool up")
        } else {
            let known = "See the factories of this computer:\n  spool factories\n\n";
            (known, "spool factories")
        };
        let summary = format!(
            "{about}\nThere is no factory in this folder yet.\n\n\
             {known}See how one works, offline:\n  spool up\n\n\
             {}\n\n\
             See every command:\n  spool --help",
            make()
        );
        return Ok(json!({"summary": summary, "next": next}));
    }
    let pool: Pool = read(path)?;
    pool.validate()?;
    let path = path.canonicalize()?;
    let state = path.with_file_name(".spool");
    crate::hands::ready(&path);
    let allowed = Permissions {
        all_in: true,
        ..Permissions::default()
    };
    let now = overview::cached(&pool, &state, &allowed)?;
    let jobs = overview::jobs(&now["queue"]).into_iter();
    let jobs: Vec<_> = jobs
        .filter(|(count, _)| *count > 0)
        .map(|(count, state)| format!("{count} {state}"))
        .collect();
    let summary = format!(
        "{about}\n\nWorkers: {}. Jobs: {}.\n{}\n\nSee more:\n  spool status\n  spool --help",
        now["workers"].as_object().map_or(0, |all| all.len()),
        if jobs.is_empty() {
            "none yet".into()
        } else {
            jobs.join(", ")
        },
        now["message"].as_str().unwrap_or_default(),
    );
    Ok(json!({"summary": summary, "next": "spool status"}))
}

/// At least one line for every command, in the order of the groups. A test
/// tries them all. The words without a dash say which command a line is for,
/// so an option before a nested command needs its value after `=`.
const EXAMPLES: &str = r#"spool up
spool up trial --model qwen3:4b
spool init factory --all-in --track claude-cli,codex --connect claude,codex
spool init factory --all-in --connect claude --limit claude=12/5h
spool init factory --model qwen3:4b
spool init factory --connect opencode --project /absolute/path/to/repository
spool init factory --pack ../pack
spool docs
spool docs queue
spool docs --find "use two accounts"
spool access
spool access --refresh --fleet
spool access --sign-in codex
spool doctor --all-in
spool doctor --all-in --live
spool queue add mission.json --id first
spool queue add mission.json --id first --workspace ../try
spool queue add mission.json --id second --after first
spool queue add plan.json --limits limits.json --id big
spool queue add --group change.json
spool queue work --all-in --live
spool queue status
spool queue status first
spool queue patch first > change.patch
spool queue land first urgent --plan
spool queue land first urgent
spool queue add mission.json --id urgent --priority 20
spool queue first fix-1
spool queue work --all-in --live --for-seconds 28800
spool queue inspect mission.json
spool queue inspect plan.json --limits limits.json
spool queue advance plan.json --id bounds --enqueue
spool queue discover profile.json --id checks --plan
spool queue schedule schedules.json
spool queue schedule schedules.json --for-seconds 28800
spool queue repair --write app.py --pin test.py --resource codex --goal "Fix it" --budget 2 --failure-line FAILED -- python3 test.py
spool queue describe first
spool queue pause
spool queue stop
spool queue stop --hand-over
spool queue resume
spool queue again
spool queue cancel first
spool queue cancel-plan bounds
spool queue retry first
spool queue note first "Keep the old name working"
spool queue notes first
spool queue revise first --id first-again "Keep the old name as an alias"
spool service start queue work --all-in --live --learn
spool service start improve run improve.json
spool service status
spool service stop improve
spool service stop
spool run mission.json --id first
spool run mission.json --id first --all-in --live
spool plan mission.json --all-in
spool plan mission.json --all-in --forecast
spool patch mission.json --id first > change.patch
spool batch jobs.json --id night --all-in --plan
spool batch jobs.json --id night --all-in --live --jobs 3
spool resume mission.json --id first --all-in --live
spool settle first --workers-stopped
spool status
spool status --all-in --refresh
spool status first
spool map
spool map account:claude
spool map jobs --failed --since 1h --by codex
spool map job:first account:claude
spool map --ask "jobs --failed --since 1h" --ask accounts
spool inbox
spool inbox answer held-first 1
spool inbox answer question-0a1b2c3d4e5f "Keep the old name"
spool inbox always held
spool inbox always held --off
spool inbox tell --about stops --quiet 22:00-07:00
spool activity
spool activity --minutes 60
spool activity --still
spool factories
spool factories --name "Night shift"
spool factories --everywhere
spool trace first
spool trace --summary --days 7
spool analytics
spool analytics --days 30
spool remote serve --start --leader codex,claude --all-in --live
spool remote pair
spool remote chat add telegram
spool remote chat add slack --person U01ABC2DEF
spool remote connect
spool remote chat link telegram
spool remote chat list
spool remote chat remove telegram
spool remote devices
spool remote revoke --all
spool lead --history
echo '{"version":1,"message":"What needs me?"}' | spool lead --id ask --resource codex --all-in --live
spool team init
spool team status
spool team inbox --agent operator
echo '{"text":"Which test covers this?"}' | spool team send --from operator --to codex --id ask
spool team respond --id ask --all-in --live
spool team work --agent codex,claude --all-in --live
spool team ack --agent operator --id ask
spool team recover
spool team brief --agent codex --query "offline tests"
echo '{"text":"Run the tests offline."}' | spool team remember --agent operator --id tests
spool team forget --id tests --expect DIGEST
spool team prune --days 30
spool team read --kind memory --id tests
spool team project ../app
spool team import members.json
spool team sharing local --revision 1
spool team add-client --id desk --revision 1
spool team sync --grok-bot
spool team --expect-pool=DIGEST promote --id ask --mission mission.json --revision 1
spool teammates
spool teammates --refresh
spool teammates --hand dot --issue 12
spool teammates --resume dot
spool outside
spool outside --brief ID
spool outside --off
spool team proposal offer mission.json --agent desk --id slots
spool team proposal list
spool team proposal review --id slots
spool team proposal request --agent desk --id slots
spool team proposal submit --agent desk --id slots --file return.json
spool team proposal verify --id slots --expect DIGEST
spool team proposal patch --id slots --expect DIGEST
spool team proposal close --id slots --expect DIGEST
spool wiki tauri-apps/tauri "How does a window get its menu?"
spool ask "Which name should the option get? I would take quiet." --choice quiet --choice silent
spool words
spool words add Ashlr.AI --heard "ashley ai"
spool words fix "ask ashley ai about it"
spool words remove Ashlr.AI
spool usage
spool usage --table --refresh
spool usage --refresh --watch 120
spool credit anthropic --left 180 --of 200 --ends 2030-01-20 --monthly
spool pool
spool pool --off codex
spool pool --on codex
spool pool --use 80%
spool pool --use claude=leftover
spool pool --connect codex --track codex
spool pool --moved
spool pool --connect opencode --project /absolute/path/to/repository
spool pool --connect claude-cloud --routine trig_ID
spool pool --connect devin-cloud --organization org-ID --most-acus 5 --limit 20
spool pool --disconnect claude-cloud
spool providers
spool providers --refresh --fleet
spool models
spool integrations
spool integrations --refresh --fleet
spool offers
spool offers --refresh
spool cloud login
spool cloud link
spool cloud unlink
spool cloud logout
spool cloud standby ssh:desk
spool cloud standby --for NAME
spool cloud standby https://spool-cloud-lease.YOU.workers.dev
spool cloud standby --off
spool cloud status
spool lease status
spool lease beat --host laptop
spool lease claim --host standby
spool lease dispatch --host laptop --epoch 1 --job one
spool lease checkpoint
spool lease handback --host laptop
spool topology
spool topology --refresh --fleet
spool browser status
spool browser prepare browser.json --out reader
spool browser register reader --extension-id EXTENSION_ID
spool browser unregister reader --extension-id EXTENSION_ID
spool browser access
spool browser grok
spool browser grants openai
spool hands status
spool hands open Demo --worker maker --in .
spool hands see Demo --worker maker --in .
spool hands see Demo Total --worker maker --in .
spool hands check-path Demo Name Size Add --worker maker --in .
spool hands talk duet Chat "Please look at the failing check." --worker maker
spool hands press Demo Save --worker maker --in .
spool hands press Demo Size Large --worker maker --in .
spool hands type Demo Name "Ada" --worker maker --in .
spool hands wait Demo Saved --seconds 30 --worker maker --in .
spool hands picture Demo --worker maker --in .
spool hands close Demo --worker maker --in .
spool hands stop
spool hands resume
spool hands serve --worker maker --in .
spool improve draft ../my-project --aim "Small, exact sums"
spool improve run improve.json --plan
spool improve repairs improve.json
spool improve status
spool improve idea "Say amount in place of cents everywhere"
spool improve idea parser "Read each file once"
spool improve run improve.json --for-seconds 21600
spool improve pause
spool improve continue
spool improve anew
spool improve ended 41
spool check
spool check --write
spool check --write --list
spool check --only unit,lint
spool check --list
spool prove --original ../before --test-file test_app.py -- python3 -m unittest
spool news check
spool news advisories package-lock.json
spool news repair . example-package GHSA-xxxx-yyyy-zzzz 1.2.3
spool news repair . --all
spool news repair . --ecosystem go --all
spool news repair . --ecosystem cargo --all
spool news repair . --ecosystem pypi --all
spool news repair . --ecosystem rubygems --all
spool news status
spool news read --resource claude --all-in --live
spool news improve FINDING --mission mission.json --test-file test_app.py
spool news dismiss FINDING
spool upkeep status
spool upkeep check
spool upkeep configure --all-tools --integrations
spool upkeep check --tool codex
spool upkeep apply --tool codex --expect-current 1.2.0 --expect-available 1.3.0
spool upkeep maintain --if-due
spool upkeep disable
spool upkeep self update
spool upkeep self off
spool upkeep self rollback
spool changelog
spool changelog 0.1.9
spool changelog --all
spool experiment experiment.json --out results
spool cycle cycle.json --out results
spool community list
spool community demo
spool community prompt alias-3
spool community prepare alias-3 pilot --practice
spool community check case.json
spool community export first --out replay.json
spool contribute OWNER/REPO -- python3 -m unittest
spool receive OWNER/REPO
spool receive OWNER/REPO --list
spool requests github OWNER/REPO --mention fix.json
spool requests linear --team ENG --label spool --mission fix.json
spool requests slack --workspace T0123 --channel C0123 --person U0123 --missions missions
spool requests jira --site example.atlassian.net --project APP --email you@example.com --label spool --mission fix.json
spool requests github OWNER/REPO --pull-request review.json
spool numbers
spool numbers --publish
spool numbers --check "build and test"
spool vault set OPENAI_API_KEY
spool vault run -- claude
spool vault list
spool vault set ACME_API_KEY --for api.acme.dev
spool vault import .env --clean
spool vault send OPENAI_API_KEY --to studio
spool vault remove OPENAI_API_KEY
spool account add work --owner acme --email you@acme.dev
spool account list
spool account remove work
spool as work -- gh auth login
spool as -- gh pr create
spool compute
spool compute --refresh --fleet
spool compute --cores 8
spool storage
spool storage --fleet
spool storage --free
spool peer --host studio
spool peer --host studio --check
spool schema mission
spool schema pool
spool mcp --agent codex --config
spool observe < usage.json
spool observe --pool-sha256 DIGEST --unavailable
spool bus status
spool bus events --after 0 --limit 100
spool bus --expect-pool=DIGEST preview --id ask
echo '{"transport":"slack","workspace":"T000","target":"C000"}' | spool bus bind --agent room
spool bus device --agent room --hosted linux
spool bus share --owner room --agent codex
spool bus --expect-pool=DIGEST relay --source MESSAGE --agent desk
spool bus claim --id ask --expect DIGEST
spool bus unclaim --id ask --expect DIGEST
spool bus pending --id ask
spool bus deliver --id ask --expect DIGEST < receipt.json
spool bus thread --id ask
spool bus receive --id ask --expect DIGEST < reply.json
spool bus --expect-pool=DIGEST receive-page --id ask --expect DIGEST < page.json
spool bus --expect-pool=DIGEST slack --id=ask check
spool bus --expect-pool=DIGEST slack --id=ask replies
spool bus --expect-pool=DIGEST slack --id=ask post --sender SENDER --expect DIGEST
spool bus --expect-pool=DIGEST slack --id=ask reconcile --sender SENDER --expect DIGEST --timestamp TIME"#;

#[cfg(test)]
mod tests {
    use super::*;
    use clap::{ArgAction, Parser};

    #[test]
    fn the_first_command_connects_what_can_work_at_once() {
        let says = tracked(&["claude", "agy", "grok"]);
        // On Windows nobody can read what Grok shows in a terminal.
        let grok = if cfg!(unix) { "grok-cli" } else { "grok" };
        let track = format!("--track claude-cli,agy,{grok} --connect claude,agy,grok");
        assert!(says.ends_with(&track), "{says}");
    }

    #[test]
    fn every_command_has_a_group_a_short_description_and_an_example() {
        let root = helpful(true);
        root.clone().debug_assert();
        let help = root.clone().render_help().to_string();
        let groups: Vec<_> = GROUPS.iter().flat_map(|(_, all)| all.split(' ')).collect();
        for (path, cmd) in all(&root, "spool") {
            assert!(!examples(&path).is_empty(), "EXAMPLES has none for {path}");
            let page = cmd.clone().render_help().to_string();
            assert!(page.contains("\n\nFor example:\n  "), "{page}");
            if path.matches(' ').count() > 1 {
                continue;
            }
            let (name, about) = (cmd.get_name(), cmd.get_about().unwrap());
            let times = groups.iter().filter(|other| **other == name).count();
            assert_eq!(times, 1, "GROUPS needs {name} once");
            let line = format!("  {name:12}  {about}\n");
            assert!(help.contains(&line), "{help}");
            assert!(line.len() <= 80, "too long for a terminal: {line}");
        }
    }

    #[test]
    fn every_example_is_a_command_that_exists() {
        for line in EXAMPLES.lines() {
            let command = &line[line.find("spool ").unwrap()..];
            let command = command.split(['<', '>']).next().unwrap();
            // Every second part is in quotes.
            let words = command.split('"').enumerate().flat_map(|(at, part)| {
                if at % 2 == 1 {
                    vec![part]
                } else {
                    part.split_whitespace().collect()
                }
            });
            let wrong = Cli::try_parse_from(words).err();
            assert!(wrong.is_none(), "{line}\n{}", wrong.unwrap());
        }
    }

    #[test]
    fn an_option_that_repeats_takes_a_list_with_commas() {
        let only = |line: &str| {
            let found = Cli::command().get_matches_from(line.split(' '));
            let check = found.subcommand_matches("check").unwrap();
            let only = check.get_many::<String>("only").unwrap();
            only.cloned().collect::<Vec<_>>()
        };
        let list = only("spool check --only unit,lint");
        assert_eq!(list, only("spool check --only unit --only lint"));

        // A comma can be part of a sentence or the name of a file.
        let whole = [
            "ask",
            "check",
            "choice",
            "context",
            "feed",
            "find",
            "gone",
            "hint",
            "improve-test",
            "pin",
            "test-file",
            "write",
        ];
        for (path, cmd) in all(&Cli::command(), "spool") {
            for arg in cmd.get_arguments() {
                if let (Some(name), ArgAction::Append) = (arg.get_long(), arg.get_action()) {
                    let list = arg.get_value_delimiter().is_some();
                    assert_eq!(list, !whole.contains(&name), "{path} --{name}");
                }
            }
        }
    }

    #[test]
    fn a_mistake_leads_to_the_closest_command_and_an_example() {
        let ask = |line: &str| {
            let args: Vec<OsString> = line.split(' ').map(Into::into).collect();
            let err = helpful(false).try_get_matches_from(&args).unwrap_err();
            mistake(&err, &args)
        };
        for (line, closest, example) in [
            // Letters are wrong, in a command, an option or a value.
            ("spool statu", "spool status", "spool status"),
            (
                "spool usage --tabel",
                "--table",
                "spool usage --table --refresh",
            ),
            ("spool schema misson", "mission", "spool schema mission"),
            // The word is in the description, or a command further down.
            (
                "spool secrets",
                "spool vault",
                "spool vault set OPENAI_API_KEY",
            ),
            (
                "spool cancel",
                "spool queue cancel",
                "spool queue cancel first",
            ),
            (
                "spool queue list",
                "spool queue status",
                "spool queue status",
            ),
            // The option belongs to the command after it.
            ("spool --live status", "spool status --live", "spool status"),
        ] {
            let wrong = ask(line);
            assert_eq!(wrong["closest"], closest, "{line}");
            assert_eq!(wrong["example"], example, "{line}");
        }

        let wrong = ask("spool run");
        assert_eq!(wrong["example"], "spool run mission.json --id first");
        assert_eq!(wrong["help"], "spool run --help");
        let said = wrong["error"].as_str().unwrap();
        assert!(
            said.ends_with("not provided: --id <ID> <MISSION>"),
            "{said}"
        );
        let wrong = ask("spool check --only");
        assert_eq!(wrong["example"], "spool check --only unit,lint");

        // A wrong guess is worse than none. Clap would say community.
        assert!(ask("spool of")["closest"].is_null());
        assert_eq!(
            ask("spool config"),
            json!({"error": "there is no command config", "closest": null,
                "example": null, "help": "spool --help", "docs": null})
        );
    }
}
