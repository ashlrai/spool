/// Whoever reads the messages may leave, as `2>&1 | head -1` does. The one of the standard
/// library then panics, which ends the thread that still runs checks or agents while others
/// wait for it. Tests keep that one, because it keeps their messages apart.
#[cfg(not(test))]
macro_rules! eprintln {
    ($($said:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($said)*);
    }};
}

mod access;
mod accounts;
mod activity;
mod again;
mod agents;
mod analytics;
mod awake;
mod batch;
mod browser;
mod characters;
mod checks;
mod cloud;
mod community;
mod compute;
mod contribute;
mod cores;
mod cost;
mod crashes;
mod credit;
mod docs;
mod engine;
mod extra;
mod factories;
mod feedback;
mod fleet;
mod flow;
mod hands;
mod health;
mod help;
mod holdings;
mod hosted;
mod inbox;
mod init;
mod integrations;
mod io_counts;
mod kit;
mod lab;
mod lead;
mod lease;
mod leftover;
mod live;
mod map;
mod mcp;
mod meter;
mod models;
mod news;
mod numbers;
#[cfg(test)]
mod odd;
mod offers;
mod outcome;
mod outcomes;
mod outside;
mod overview;
mod pace;
mod patch;
mod peer;
mod prices;
mod prove;
mod providers;
mod queue;
mod quota;
mod rehearsal;
mod remote;
mod report;
mod requests;
mod rests;
mod roster;
mod sandbox;
mod service;
mod share;
mod show;
mod sign_ins;
mod spec;
mod still;
mod storage;
mod store;
mod team;
mod teammates;
mod terminal;
mod topology;
mod trace;
mod transport;
mod upkeep;
mod vault;
mod words;

use anyhow::{Context, Result, ensure};
use clap::{Args, Parser, Subcommand};
use engine::Engine;
use serde_json::{Value, json};
use spec::*;
use std::path::PathBuf;
use store::*;

#[derive(Parser)]
#[command(
    name = "spool",
    version,
    about = "Turns the coding agents, models and computers you have into one team"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    /// Pool file of the factory to use.
    #[arg(long, global = true, default_value = "pool.json")]
    pool: PathBuf,
    /// Let computers sleep while agents work.
    #[arg(long, global = true)]
    allow_sleep: bool,
    /// Print JSON, also in a terminal.
    #[arg(long, global = true)]
    json: bool,
    /// For `spool service`. Finish what runs and end once stdin closes.
    #[arg(long, global = true, hide = true)]
    kept: bool,
}

#[derive(Args)]
struct Route {
    /// Use this action only.
    #[arg(long,conflicts_with_all=["policy","planner"])]
    action: Option<String>,
    /// Apply a policy bound to this pool.
    #[arg(long, conflicts_with = "planner")]
    policy: Option<PathBuf>,
    /// Ask the configured local planner for a decision.
    #[arg(long)]
    planner: bool,
}

#[derive(Clone, Args, Default)]
struct Permissions {
    /// Use enabled subscriptions, credit grants and SSH peers, with automatic quota handoffs.
    #[arg(long)]
    all_in: bool,
    /// Explicitly allow additional resource classes (comma-separated).
    #[arg(long,value_delimiter=',',value_parser=["subscription","api","credit","ssh"])]
    allow: Vec<String>,
    /// Require fresh positive probes from opted-in workers.
    #[arg(long)]
    live: bool,
}

// Experiments compare fixed routes, so automatic handoffs are not offered.
#[derive(Args)]
struct FixedPermissions {
    /// Explicitly allow additional resource classes (comma-separated).
    #[arg(long,value_delimiter=',',value_parser=["subscription","api","credit","ssh"])]
    allow: Vec<String>,
    /// Require fresh positive probes from opted-in workers.
    #[arg(long)]
    live: bool,
}

impl From<FixedPermissions> for Permissions {
    fn from(fixed: FixedPermissions) -> Self {
        Self {
            all_in: false,
            allow: fixed.allow,
            live: fixed.live,
        }
    }
}

#[derive(Subcommand)]
enum Command {
    /// See how busy each computer is.
    Compute(compute::Options),
    /// Sign in to Spool Cloud, link this factory, and show the link.
    Cloud(cloud::Options),
    /// See what fills the disk of each computer, and free space.
    Storage(storage::Options),
    /// Read how to do something. Works offline and fits this version.
    Docs(docs::Options),
    /// See on which computers your agents are signed in.
    Access(access::Options),
    /// Check or set up the worker on a computer you reach by SSH.
    Peer(peer::Options),
    /// See the connectors, plugins, tools and APIs your agents have.
    Integrations(integrations::Options),
    /// Share messages and context between agents.
    Team(team::Options),
    /// See the agents that work on their own, and their last sign.
    Teammates(teammates::Options),
    /// See the sessions you have with agents outside Spool.
    Outside(outside::Options),
    /// Connect an MCP client to the team of this factory.
    Mcp(mcp::Options),
    /// Let agents use the apps you list, in the background.
    Hands(hands::Options),
    /// Follow agent events and track messages sent elsewhere.
    Bus(team::bus::Options),
    /// See how agents, accounts, computers and models fit together.
    Topology(topology::Options),
    /// See the plans, meters and models of each provider.
    Providers(providers::Options),
    /// See each account's models, and which of them does what best.
    Models,
    /// See what makers offer you, and watch for a free Claude reset.
    Offers(offers::Options),
    /// Hold the writer lease between the laptop and the standby.
    Lease(lease::Options),
    /// Keep Spool and your agents up to date.
    Upkeep {
        #[command(subcommand)]
        command: upkeep::Action,
    },
    /// See what is new in Spool since the version you had before.
    Changelog(docs::Changes),
    /// Read your tools' changelogs and find vulnerable npm packages.
    News {
        #[command(subcommand)]
        action: news::Action,
    },
    /// Ask DeepWiki how a public project on GitHub works.
    Wiki(news::Wiki),
    /// Run only the checks and tests a change needs, and none twice.
    Check(checks::Options),
    /// Keep improving a project on a branch of its own.
    Improve {
        #[command(subcommand)]
        action: queue::improve::Action,
    },
    /// Check that a change brings a test that fails without it.
    Prove(prove::Options),
    /// Compare workers and models by results, usage and speed.
    Analytics(analytics::Options),
    /// Watch and steer this factory from your phone.
    Remote {
        #[command(subcommand)]
        action: remote::Action,
    },
    /// Keep keys and other secrets that agents can use but never see.
    Vault {
        #[command(subcommand)]
        action: vault::Action,
    },
    /// Give each organization its own sign-ins.
    Account {
        #[command(subcommand)]
        action: accounts::Action,
    },
    /// Run a program as the right account for this repository.
    As(accounts::As),
    /// See what waits for you, and answer it.
    Inbox(inbox::Options),
    /// Ask whoever runs this factory, and go on meanwhile.
    Ask(inbox::Asked),
    /// See what every agent is doing and how its recent calls ended.
    Activity(activity::Options),
    /// Solve a public challenge, or check an answer offline.
    Community {
        #[command(subcommand)]
        command: community::Command,
    },
    /// Lend your agents to an open project that has jobs for them.
    Contribute(contribute::Options),
    /// Let safe changes from strangers land in your project.
    Receive(contribute::receive::Options),
    /// Take work that people want on GitHub, Linear, Jira or Slack.
    Requests(requests::Options),
    /// Count what a project on GitHub has proven, and who wrote it.
    Numbers(numbers::Options),
    /// Print the JSON Schema of a pool, a mission or another file.
    Schema {
        #[arg(value_parser=["pool","mission","plan","discovery","request","reply","experiment","cycle","policy","batch","observation","browser","improvement","checks","map"])]
        kind: String,
    },
    /// Read usage from a provider's page in Chrome.
    Browser {
        #[command(subcommand)]
        command: browser::Command,
    },
    /// Make a factory with the agents and models you have.
    Init(init::Options),
    /// Start here: a small example that works offline.
    Up {
        #[arg(default_value = "spool-demo")]
        dir: PathBuf,
        /// Compare the quick writer with a local model, using exact text checks.
        #[arg(long)]
        model: Option<String>,
        /// Local OpenAI-compatible server port. Without a port use Ollama.
        #[arg(long,requires="model",value_parser=clap::value_parser!(u16).range(1..))]
        port: Option<u16>,
        /// Require fresh positive probes for all workers in the comparison.
        #[arg(long)]
        live: bool,
    },
    /// See workers and their limits, or switch one off and on.
    Pool {
        /// Automatically trust safe edits in the desktop, after approving this pool there.
        /// Use `--trust manual` to ask about them again.
        #[arg(long, num_args = 0..=1, default_missing_value = "safe", value_parser = ["safe", "manual"],
            conflicts_with_all = ["off", "on", "uses", "connect", "trust_policy"])]
        trust: Option<String>,
        #[arg(long, hide = true)]
        trust_policy: bool,
        /// Give this worker no new jobs. The leader may still ask it. Repeat for more.
        #[arg(long, value_name = "WORKER", value_delimiter = ',')]
        off: Vec<String>,
        /// Give this worker calls again. Repeat for more.
        #[arg(long, value_name = "WORKER", value_delimiter = ',')]
        on: Vec<String>,
        /// How much Spool may use: all, up to a share such as 80%, or leftover, which is
        /// only what would be lost. claude=80% is for one account. Repeat for more.
        #[arg(long = "use", value_name = "HOW", value_delimiter = ',')]
        uses: Vec<share::Order>,
        /// Go back after that, such as 18:00 or 6h.
        #[arg(long, requires = "uses", value_name = "TIME")]
        until: Option<String>,
        /// Connect one more agent, or a session in the cloud of its maker. Repeat for more agents.
        #[arg(long, value_delimiter = ',', value_parser = agents::names_there(), conflicts_with_all = ["off", "on", "uses"])]
        connect: Vec<String>,
        /// Take a session in the cloud out of the pool again.
        #[arg(long, value_name = "WORKER", conflicts_with_all = ["off", "on", "uses", "connect", "trust", "trust_policy"])]
        disconnect: Option<String>,
        /// Git repository it works in, in a copy of it.
        #[arg(long, requires = "connect", value_name = "PATH")]
        project: Option<PathBuf>,
        /// Let it work although it may cost money, where Spool cannot see who pays. Without it, a terminal asks.
        #[arg(long, requires = "connect")]
        may_cost_money: bool,
        /// Read what is left of its plan, and give it work only then. Repeat for more.
        #[arg(long, requires = "connect", value_delimiter = ',', value_parser = ["muse", "codex", "claude-cli", "claude-web", "fable", "grok", "grok-cli", "agy"])]
        track: Vec<String>,
        /// Pin a model for --connect claude-console.
        #[arg(long, requires = "connect", conflicts_with_all = ["project", "track", "may_cost_money"])]
        anthropic_model: Option<String>,
        /// Write the new place of this factory into its file, after you moved its folder.
        #[arg(long, conflicts_with_all = ["off", "on", "uses", "connect", "trust", "trust_policy"])]
        moved: bool,
        #[command(flatten)]
        cloud: hosted::Settings,
    },
    /// See which workers can take work now, and why others cannot.
    Doctor {
        #[command(flatten)]
        permissions: Permissions,
    },
    /// See which worker would get a mission, without starting it.
    Plan {
        /// Mission file.
        mission: PathBuf,
        /// Compare recent verified durations and, with --all-in, forecast writer handoffs.
        #[arg(long, conflicts_with_all = ["action", "policy", "planner"])]
        forecast: bool,
        #[command(flatten)]
        route: Route,
        #[command(flatten)]
        permissions: Permissions,
    },
    /// Run several missions from one file, side by side.
    Batch(batch::Options),
    /// Add jobs, have them done and see how each one ended.
    Queue {
        #[command(subcommand)]
        command: queue::Command,
    },
    /// Keep commands going until you stop them, also after a restart.
    Service {
        #[command(subcommand)]
        action: service::Action,
    },
    /// See how much of each plan is left and when it resets.
    Usage {
        /// Show provider percentages, local reservations and time to reset.
        #[arg(long)]
        table: bool,
        /// Show funded calls, joint constraints and the next hour's spend-down targets.
        #[arg(long)]
        pace: bool,
        /// List each account by what starts over or ends next, the soonest first.
        #[arg(long)]
        resets: bool,
        /// Repeat reports until stopped. Pair with --refresh for automatic reads.
        #[arg(long,value_name="SECONDS",value_parser=clap::value_parser!(u64).range(60..=86400))]
        watch: Option<u64>,
        /// Poll configured read-only usage collectors before reporting.
        #[arg(long)]
        refresh: bool,
        /// Poll only these collectors, retaining other readings. Repeat per source.
        #[arg(long, requires = "refresh", value_name = "NAME", value_delimiter = ',')]
        collector: Vec<String>,
    },
    /// Say what is left of a credit that ends, as its page shows it.
    Credit(credit::Options),
    /// Take a usage reading as JSON on stdin.
    Observe {
        /// Reject the input if the pool changed since a collector was provisioned.
        #[arg(long)]
        pool_sha256: Option<String>,
        /// Invalidate a failed passive source immediately without erasing charges.
        #[arg(long)]
        unavailable: bool,
        /// Withdraw a passive source atomically on a conflicting fresh reading.
        #[arg(long, requires = "pool_sha256", conflicts_with = "unavailable")]
        withdraw_on_conflict: bool,
    },
    /// Run one mission you trust, in a folder of its own.
    Run {
        /// Poll the pool’s read-only usage collectors before selecting a route.
        #[arg(long)]
        refresh: bool,
        /// Mission file. Its checks run on this computer, so trust it first.
        mission: PathBuf,
        /// Name for this run.
        #[arg(long)]
        id: String,
        #[command(flatten)]
        route: Route,
        #[command(flatten)]
        permissions: Permissions,
    },
    /// Continue an interrupted run from a confirmed checkpoint.
    Resume {
        /// Mission file of the run.
        mission: PathBuf,
        /// Name of the run.
        #[arg(long)]
        id: String,
        #[command(flatten)]
        permissions: Permissions,
    },
    /// Print what a run changed as a Git diff.
    Patch {
        /// Mission file of the run.
        mission: PathBuf,
        /// Name of the run.
        #[arg(long)]
        id: String,
    },
    /// List workers, jobs and what is left of each plan.
    Status(overview::Options),
    /// Ask what there is, how it hangs together and how it goes.
    Map(map::Options),
    /// List the factories of this computer, the one at work first.
    Factories(factories::Options),
    /// Ask a worker you choose about this factory. Reads JSON on stdin.
    Lead(lead::Options),
    /// Teach Spool names, so they come out right when you dictate.
    Words {
        #[command(subcommand)]
        action: Option<words::Action>,
    },
    #[command(hide = true)]
    CheckLead,
    #[command(hide = true)]
    CheckReading,
    #[command(hide = true)]
    CheckOffer { original: PathBuf },
    #[command(hide = true)]
    CheckVerdict,
    #[command(hide = true)]
    CheckDelivery,
    /// Runs checks for the Spool on another computer, which starts it over SSH.
    #[command(hide = true)]
    Away,
    /// Count the pull requests whose checks passed and that stayed. Does not charge.
    #[command(hide = true)]
    Outcome,
    /// Read the log of one run, or see where recent time was spent.
    Trace(trace::Options),
    /// Give up an unclear run after its workers have stopped.
    Settle {
        /// Name of the run.
        id: String,
        /// You checked that every worker of this run has stopped.
        #[arg(long, required = true)]
        workers_stopped: bool,
    },
    /// Repeat experiments and use the winner on new work.
    Cycle {
        spec: PathBuf,
        #[arg(long)]
        out: PathBuf,
        #[arg(long)]
        incumbent: Option<PathBuf>,
        #[command(flatten)]
        permissions: FixedPermissions,
    },
    /// Compare ways to choose workers on the same tasks.
    Experiment {
        spec: PathBuf,
        #[arg(long)]
        out: PathBuf,
        #[arg(long)]
        incumbent: Option<PathBuf>,
        #[command(flatten)]
        permissions: FixedPermissions,
    },
}

/// End with this report. Or it is only a pause: this process goes on as the version of
/// Spool that is there after it.
fn go_on<T>(
    report: Value,
    pool: &std::path::Path,
    state: &std::path::Path,
    shift: bool,
    lease: T,
) -> Result<Value> {
    let Some(rest) = report.get("goes_on") else {
        return Ok(report);
    };
    drop(lease);
    let rest: Vec<String> = serde_json::from_value(rest.clone())?;
    let next = queue::improve::newest::change_over(state, shift);
    again::pause(next.as_deref());
    upkeep::go_on(pool, next, &rest)
}

/// Whether an all-in plan would choose from a reading the shift will replace.
fn stale_reading(pool: &Pool, state: &std::path::Path) -> Result<bool> {
    if pool.collectors.is_empty() {
        return Ok(false);
    }
    let ledger = Ledger::load(state)?;
    let at = now();
    Ok(pool.windows.iter().any(|(id, window)| {
        matches!(
            window,
            quota::Window::Observed {
                estimate: false,
                ..
            }
        ) && ledger.usage.remaining(pool, id, at).is_err()
    }))
}

fn app(mut cli: Cli) -> Result<Value> {
    awake::allow_sleep(cli.allow_sleep);
    let Some(cmd) = cli.command else {
        return help::hello(&cli.pool);
    };
    if let Command::Community { command } = cmd {
        return community::run(command, &cli.pool);
    }
    if matches!(cmd, Command::CheckLead) {
        return lead::check();
    }
    if matches!(cmd, Command::CheckReading) {
        return news::check_reading();
    }
    if let Command::CheckOffer { original } = &cmd {
        return offers::check(original);
    }
    let cmd = match cmd {
        Command::Check(options) => {
            let person = std::io::IsTerminal::is_terminal(&std::io::stdout()) && !cli.json;
            return checks::run(options, &cli.pool, person);
        }
        Command::Hands(ref options) if options.computer_only()? => return options.run_computer(),
        Command::Hands(options) if options.anywhere() => {
            return hands::run(options, &cli.pool, std::path::Path::new(""));
        }
        Command::Away => return checks::serve(),
        Command::Lease(options) if options.serves().is_some() => {
            return lease::over_ssh::serve(options.serves().unwrap_or_default());
        }
        Command::Outcome => return outcome::run(&cli.pool),
        Command::Vault { action } => return vault::run(action, &cli.pool),
        Command::Account { action } => return accounts::run(action),
        Command::As(options) => return accounts::act(options),
        Command::Factories(options) => return factories::run(options, &cli.pool),
        Command::Docs(options) => return docs::run(&options, cli.json),
        Command::Numbers(options) => return numbers::run(&options),
        Command::Integrations(options) if options.colab_stdin => {
            use std::io::{IsTerminal, Read, stdin};
            const LIMIT: usize = 64 * 1024;
            ensure!(!stdin().is_terminal(), "pipe saved Colab JSON to stdin");
            let mut input = Vec::new();
            stdin().take(LIMIT as u64 + 1).read_to_end(&mut input)?;
            ensure!(input.len() <= LIMIT, "Colab input exceeds 64 KiB");
            let script = transport::with_runtime(include_str!("../adapters/colab_inventory.py"));
            let child =
                transport::isolated_python(&script).context("Python 3.9 or later is required")?;
            let out = transport::run(child, &input, 5000, LIMIT)?;
            ensure!(out.success, "invalid or unsupported Colab metadata");
            return transport::object(&out.stdout).context("invalid Colab inventory");
        }
        Command::Changelog(options) => return docs::changes(&options, cli.json),
        Command::Wiki(options) => return options.ask(),
        Command::News {
            action: news::Action::Advisories { lockfile, fixes },
        } => return news::advisories(&lockfile, fixes),
        Command::News {
            action: news::Action::Repair(options),
        } => return news::repair(&options),
        Command::Improve {
            action: queue::improve::Action::Repairs { program },
        } => return queue::improve::repairs::run(&program),
        Command::Improve {
            action: queue::improve::Action::Draft(options),
        } => return queue::improve::draft::write(&options, &cli.pool),
        other => other,
    };
    if matches!(cmd, Command::CheckVerdict) {
        return queue::improve::check_verdict();
    }
    if matches!(cmd, Command::CheckDelivery) {
        return queue::improve::check_delivery();
    }
    if let Command::Prove(options) = &cmd {
        return prove::run(options);
    }
    if let Command::Schema { kind } = cmd {
        use schemars::schema_for;
        if kind == "map" {
            let mut words = map::schema();
            words["how"] = json!(map::words());
            return Ok(words);
        }
        let schema = match kind.as_str() {
            "pool" => schema_for!(Pool),
            "mission" => schema_for!(Mission),
            "plan" => schema_for!(queue::Plan),
            "discovery" => schema_for!(queue::Discovery),
            "batch" => schema_for!(batch::Batch),
            "browser" => schema_for!(browser::Profile),
            "observation" => schema_for!(meter::Sample),
            "request" => schema_for!(Request),
            "reply" => schema_for!(Reply),
            "experiment" => schema_for!(lab::Experiment),
            "cycle" => schema_for!(lab::Cycle),
            "policy" => schema_for!(Policy),
            "checks" => schema_for!(checks::Plan),
            "improvement" => schema_for!(queue::improve::Program),
            _ => unreachable!(),
        };
        return Ok(serde_json::to_value(schema)?);
    }
    if let Command::Init(options) = cmd {
        return init::init(options);
    }
    if let Command::Up {
        dir,
        model,
        port,
        live,
    } = cmd
    {
        return lab::up(&dir, model.as_deref(), port, live);
    }
    if let Command::Browser { command } = cmd {
        return browser::run(command, &cli.pool);
    }
    if let Command::Outside(options) = cmd {
        return outside::run(&options);
    }
    if let Command::Mcp(options) = cmd {
        return mcp::run(&cli.pool, options);
    }
    let cmd = match cmd {
        Command::Upkeep { command } if command.alone(&cli.pool) => {
            return upkeep::standalone(command, &cli.pool);
        }
        other => other,
    };
    if let Command::Analytics(options) = &cmd
        && options.check_run_enrollment
    {
        return Ok(analytics::check_run_enrollment(&cli.pool));
    }
    let wakes = matches!(
        cmd,
        Command::Service {
            action: service::Action::Run { .. }
        }
    );
    if wakes {
        let Some(pool) = service::await_pool(&cli.pool) else {
            return Ok(Value::Null);
        };
        cli.pool = pool;
    }
    let path = cli.pool.canonicalize().with_context(|| {
        format!(
            "cannot open {}. {}",
            cli.pool.display(),
            factories::instead()
        )
    })?;
    ensure!(path.is_file(), "expected a pool file");
    let state = &path.parent().unwrap().join(".spool");
    hands::ready(&path);
    if cli.kept {
        service::follow(&cmd, state);
    }
    let cmd = match cmd {
        Command::Hands(options) => return hands::run(options, &path, state),
        other => other,
    };
    match &cmd {
        Command::Patch { mission, id } => {
            // Name what was typed. A file inside the mission can be private.
            spec::find(mission)?;
            let base = mission.parent().unwrap_or(std::path::Path::new(""));
            let root = read::<spec::Mission>(mission).and_then(|mission| mission.home(base));
            let root = root.unwrap_or_else(|_| ".".into());
            patch::emit(state, mission, id, &root)?;
            return Ok(Value::Null);
        }
        Command::Trace(trace::Options {
            id: Some(id),
            hands_outcomes,
            ..
        }) => {
            let person = std::io::IsTerminal::is_terminal(&std::io::stdout()) && !cli.json;
            trace::print(state, id, *hands_outcomes, person)?;
            return Ok(Value::Null);
        }
        Command::Status(overview::Options { id: Some(id), .. }) => {
            let dir = past_run(state, id)?;
            let rec: Record = read(&dir.join("record.json"))?;
            let mut summary = rec.summary(&dir)?;
            // A job of the queue goes by its own name too.
            let call = Ledger::load(state)?.pending.remove(&rec.id);
            let alive = activity::alive(&dir);
            summary["status"] = json!(rec.state(alive));
            summary["pending"] = json!(call.is_some());
            if let Some(call) = call.filter(|_| !alive && rec.unclear()) {
                summary["until"] = json!(call.end(&rec));
            }
            return Ok(summary);
        }
        Command::Settle {
            id,
            workers_stopped,
        } => {
            ensure!(*workers_stopped, "must confirm workers stopped");
            settle(state, id)?;
            return Ok(json!({"settled":true,"outcome":"abandoned","run":id}));
        }
        _ => {}
    }
    let uses_tools = match &cmd {
        Command::Usage { refresh, .. } => *refresh,
        Command::Queue { command } => matches!(
            command,
            queue::Command::Work(_)
                | queue::Command::Advance(_)
                | queue::Command::Discover(_)
                | queue::Command::Repair(_)
        ),
        Command::Access(opts) => opts.refresh,
        Command::Integrations(opts) => opts.refresh,
        Command::Providers(opts) => opts.refresh,
        Command::Topology(opts) => opts.refresh,
        Command::Offers(opts) => opts.refresh,
        Command::Status(opts) => opts.online(),
        Command::Lead(opts) => opts.asks(),
        Command::Plan { .. }
        | Command::Doctor { .. }
        | Command::Run { .. }
        | Command::Batch(_)
        | Command::Experiment { .. }
        | Command::Cycle { .. }
        | Command::Contribute(_)
        | Command::Receive(_)
        | Command::Resume { .. } => true,
        _ => false,
    };
    // Previews and rejected admissions must leave a fresh checkout untouched.
    // Execution also takes a lease at the dispatch boundary on a new pool.
    // A shift takes this lock itself, so it can let go while it holds new jobs
    // back for an update.
    let shift = matches!(
        &cmd,
        Command::Queue {
            command: queue::Command::Work(_)
        }
    );
    let lease = if uses_tools {
        kit::renew(path.parent().unwrap(), state);
        if shift {
            None
        } else {
            upkeep::existing_lease(state)?
        }
    } else {
        None
    };
    // A shift also looks after its SSH peers, so it takes its own locks.
    let _awake = matches!(
        &cmd,
        Command::Queue {
            command: queue::Command::Advance(_)
                | queue::Command::Discover(_)
                | queue::Command::Repair(_)
        } | Command::Lead(lead::Options { history: false, .. })
            | Command::Run { .. }
            | Command::Batch(_)
            | Command::Experiment { .. }
            | Command::Cycle { .. }
            | Command::Contribute(_)
        | Command::Receive(_)
            | Command::Resume { .. }
            // A sleeping computer would drop off the phone's network.
            | Command::Remote {
                action: remote::Action::Serve(_)
            }
    )
    .then(awake::Awake::here);
    if let Command::Queue { command } = cmd {
        let report = queue::run(command, state, &path)?;
        return go_on(report, &path, state, true, lease);
    }
    if let Command::Remote { action } = cmd {
        return remote::run(action, state, &path);
    }
    if let Command::Service { action } = cmd {
        return service::run(action, state, &path, cli.allow_sleep);
    }
    if let Command::Activity(options) = cmd {
        if options.still {
            live::still(state, &path, options.minutes)?;
            return Ok(Value::Null);
        }
        // Whoever leaves the picture finds the list of it below the command.
        if !options.all && !cli.json && live::watched() {
            live::watch(state, &path, options.minutes);
        }
        let mut report = activity::run(state, &options)?;
        report["hands_stopped"] = json!(hands::stopped(&hands::shared()?)?);
        return Ok(report);
    }
    if let Command::Words { action } = cmd {
        return words::run(action, state);
    }
    if let Command::Ask(asked) = cmd {
        return inbox::ask(state, asked);
    }
    let cmd = match cmd {
        // Otherwise nobody hears of a mistake in the file while they look at something else.
        Command::Inbox(options)
            if options.shows_next()
                && read::<Pool>(&path)
                    .and_then(|pool| pool.validate())
                    .is_err() =>
        {
            return options.without_pool(state);
        }
        cmd => cmd,
    };
    let mut pool: Pool = read(&path)?;
    if matches!(cmd, Command::Contribute(_))
        && pool.check_inside.as_ref().is_some_and(Vec::is_empty)
    {
        Pool {
            check_inside: None,
            ..pool.clone()
        }
        .validate()?;
    } else {
        pool.validate()?;
    }
    if let Command::Bus(options) = cmd {
        return team::bus::run(&pool, state, options, &path);
    }
    if let Command::Team(options) = cmd {
        return team::run(&pool, state, options, &path);
    }
    if let Command::Analytics(options) = cmd {
        return analytics::run(&pool, state, options);
    }
    if let Command::Trace(options) = cmd {
        return trace::summary(&pool, state, &options);
    }
    if let Command::Teammates(options) = cmd {
        return teammates::run(&pool, state, &options);
    }
    if let Command::Compute(options) = cmd {
        return compute::run(&pool, state, options);
    }
    if let Command::Storage(options) = cmd {
        return storage::run(&pool, state, options);
    }
    if let Command::Upkeep { command } = cmd {
        return upkeep::run(&pool, state, command);
    }
    if let Command::Inbox(options) = cmd {
        return inbox::run(&pool, state, &path, options);
    }
    if let Command::News { action } = cmd {
        return news::run(&pool, state, action);
    }
    if let Command::Improve { action } = cmd {
        let report = queue::improve::run(&pool, state, action)?;
        return go_on(report, &path, state, false, lease);
    }
    if let Command::Requests(options) = cmd {
        return requests::run(&options, state);
    }
    if let Command::Receive(options) = cmd {
        return contribute::receive::run(&options, &pool, state);
    }
    if let Command::Contribute(options) = cmd {
        if pool.check_inside.as_ref().is_none_or(Vec::is_empty) {
            pool.check_inside = sandbox::default_fence();
        }
        let keep = |action| service::run(action, state, &path, cli.allow_sleep);
        return contribute::run(&options, &pool, state, keep);
    }
    let forecast = matches!(cmd, Command::Plan { forecast: true, .. });
    let refresh = matches!(cmd, Command::Run { refresh: true, .. });
    let (path, route, permissions, id) = match cmd {
        Command::Access(options) => return sign_ins::run(&pool, state, options),
        Command::Peer(options) => return peer::run(&pool, &path, state, options),
        Command::Integrations(options) => return integrations::run(&pool, state, options),
        Command::Topology(options) => return topology::run(&pool, state, options),
        Command::Providers(options) => return providers::run(&pool, state, options),
        Command::Models => return models::run(&pool, state),
        Command::Offers(options) => return offers::run(&pool, state, options),
        Command::Cloud(options) => return cloud::run(&pool, state, options),
        Command::Lease(options) => return lease::run(state, options),
        Command::Credit(options) => return credit::run(options, &pool, state),
        Command::Status(options) => return overview::run(&pool, state, options),
        Command::Map(options) => return map::run(&pool, state, &options),
        Command::Lead(options) => return lead::run(&pool, state, &path, options),
        Command::Doctor { permissions } => {
            return health::doctor(&pool, state, &permissions);
        }
        Command::Batch(options) => return batch::run(&pool, state, &options),
        Command::Usage {
            refresh,
            collector,
            watch,
            table,
            pace,
            resets,
        } => {
            let snapshot = || -> Result<Value> {
                let mut value = meter::usage(&pool, state, refresh, &collector)?;
                if pace {
                    pace::add_report(&pool, &mut value);
                }
                if resets {
                    value["resets"] = holdings::by_reset(&value);
                }
                Ok(value)
            };
            if let Some(interval) = watch {
                use std::io::Write;
                loop {
                    let value = snapshot()?;
                    let text = if table {
                        format!("{}\n\n", report::table(&value))
                    } else {
                        format!("{value}\n")
                    };
                    match write!(std::io::stdout().lock(), "{text}") {
                        // A reader such as `head` may leave early. The reports so far count.
                        Err(err) if err.kind() == std::io::ErrorKind::BrokenPipe => {
                            return Ok(Value::Null);
                        }
                        Err(err) => return Err(err).context("cannot print the result"),
                        _ => {}
                    }
                    std::thread::sleep(std::time::Duration::from_secs(interval));
                }
            }
            return snapshot();
        }
        Command::Observe {
            pool_sha256,
            unavailable,
            withdraw_on_conflict,
        } => {
            if let Some(expected) = pool_sha256 {
                ensure!(
                    hash(&pool)? == expected,
                    "usage source belongs to a different pool"
                );
            }
            return if unavailable {
                meter::unavailable(&pool, state)
            } else {
                meter::observe(&pool, state, withdraw_on_conflict)
            };
        }
        Command::Pool {
            trust,
            trust_policy,
            off,
            on,
            uses,
            until,
            connect,
            disconnect,
            project,
            may_cost_money,
            track,
            anthropic_model,
            moved,
            cloud,
        } => {
            if trust.is_some() || trust_policy {
                let file = spec::find(&path)?;
                let dir = home()?.join("pool-trust");
                let policy = dir.join(spec::digest(file.as_os_str().as_encoded_bytes()));
                if let Some(trust) = trust {
                    inbox::by_a_person("trust updates")?;
                    let safe = trust == "safe";
                    std::fs::create_dir_all(dir)?;
                    store::save(&policy, &safe)?;
                    return Ok(json!({"version":1,"auto_trust_safe_updates":safe}));
                }
                let safe = policy.try_exists()? && read::<bool>(&policy)?;
                return Ok(json!({"version":1,"auto_trust_safe_updates":safe}));
            }
            // Switching one off stops something, and that anybody can do.
            if !connect.is_empty() || !on.is_empty() || !uses.is_empty() {
                inbox::by_a_person("choose the workers")?;
            }
            // What they start is not there, and what a new one needs would go to the old folder.
            if !connect.is_empty() || !on.is_empty() {
                kit::all_stay(&pool)?;
            }
            if moved {
                inbox::by_a_person("write where a factory is")?;
                let _one = agents::one_edit(state)?;
                return kit::settle(&path, state, &pool);
            }
            if let Some(id) = disconnect {
                return hosted::remove(&path, state, &id);
            }
            if cloud.mean(&connect) {
                let local = project.is_some() || may_cost_money || !track.is_empty();
                let local = local || anthropic_model.is_some();
                return hosted::add(&path, state, &connect, &cloud, local);
            }
            if let Some(model) = anthropic_model {
                ensure!(
                    connect == [init::CONSOLE],
                    "--anthropic-model needs --connect claude-console"
                );
                return init::add_console(&path, state, pool, &model);
            }
            ensure!(
                !connect.iter().any(|id| id == init::CONSOLE),
                "--connect claude-console needs --anthropic-model MODEL"
            );
            if let Some(project) = project {
                return agents::add(&path, state, &connect, &project, &track, may_cost_money);
            }
            if may_cost_money && track.is_empty() {
                return agents::allow_cost(&path, state, &connect);
            }
            if !connect.is_empty() {
                ensure!(
                    agents::described(&connect).is_empty(),
                    "--connect needs --project REPOSITORY"
                );
                let _one = agents::one_edit(state)?;
                return init::join(&path, &connect, &track);
            }
            let chose = !uses.is_empty();
            if !off.is_empty() || !on.is_empty() || chose {
                let until = until.map(|time| share::end(&time, now())).transpose()?;
                for id in off.iter().chain(&on) {
                    let r = pool
                        .resources
                        .get(id)
                        .with_context(|| format!("unknown worker {id}"))?;
                    if r.disabled {
                        let how =
                            init::later(&pool, id).map(|run| format!(". `{run}` connects it"));
                        anyhow::bail!(
                            "{id} is disabled in the pool file{}",
                            how.unwrap_or_default()
                        );
                    }
                    ensure!(
                        !(off.contains(id) && on.contains(id)),
                        "cannot switch {id} both off and on"
                    );
                }
                std::fs::create_dir_all(state)?;
                change(state, |l| {
                    l.off
                        .retain(|id| pool.resources.contains_key(id) && !on.contains(id));
                    l.off.extend(off);
                    // Whoever switches one on wants it to work now.
                    l.rests.retain(|id, _| !on.contains(id));
                    share::choose(&pool, l, &uses, until)
                })?;
            }
            let (l, at) = (Ledger::load(state)?, now());
            let uses: Map<_> = pool
                .groups
                .keys()
                .filter_map(|id| Some((id.clone(), l.told(&pool, id, at)?)))
                .collect();
            if chose {
                // One that nobody connected gives nothing, unless somebody just named it.
                let connected = |id: &String| {
                    let mut workers = pool.resources.values();
                    workers.any(|r| r.group == *id && !r.disabled)
                };
                let shown = uses
                    .iter()
                    .filter(|(id, told)| connected(id) || told["own"] == true);
                let shown: Vec<_> = shown.collect();
                let width = shown.iter().map(|(id, _)| id.len()).max().unwrap_or(0);
                let rows = shown.iter().map(|(id, told)| {
                    format!("{id:width$}  {}", told["says"].as_str().unwrap_or(""))
                });
                let rows = rows.collect::<Vec<_>>().join("\n");
                return Ok(json!({"version":1,"may_use":l.for_all(at),"accounts":uses,
                    "summary":format!("How much Spool may use of each account, from its next call on:\n{rows}")}));
            }
            let workers:Map<_>=pool.resources.iter().map(|(id,r)| (id.clone(),
                json!({"group":r.group,"units":r.units,"context_bytes":r.context_bytes,"host":r.host,
                    "windows":r.windows,"disabled":r.disabled,"probe":r.probe,"capabilities":r.capabilities,
                    "cloud":hosted::is(r),"own_bill":r.own_settings() && r.windows.is_empty()}))).collect();
            return Ok(
                json!({"version":1,"pool_sha256":hash(&pool)?,"groups":pool.groups,"windows":pool.windows,
                "resources":workers,"actions":pool.actions,"default":pool.default,"may_use":l.for_all(at),"accounts":uses,"strays":l.strays(&pool, at),"ledger":l}),
            );
        }
        Command::Cycle {
            spec,
            out,
            incumbent,
            permissions,
        } => {
            return lab::cycle(
                &pool,
                state,
                &permissions.into(),
                &spec,
                &out,
                incumbent.as_deref().map(read).transpose()?,
            );
        }
        Command::Experiment {
            spec,
            out,
            incumbent,
            permissions,
        } => {
            return lab::experiment(
                &pool,
                state,
                &permissions.into(),
                &spec,
                &out,
                incumbent.as_deref().map(read).transpose()?,
            );
        }
        Command::Run {
            refresh: _,
            mission,
            id,
            route,
            permissions,
        } => (mission, Some(route), permissions, Some(id)),
        Command::Plan {
            forecast: _,
            mission,
            route,
            permissions,
        } => (mission, Some(route), permissions, None),
        Command::Resume {
            mission,
            id,
            permissions,
        } => (mission, None, permissions, Some(id)),
        _ => unreachable!(),
    };
    let m: Mission = read(&path)?;
    m.check_public(path.parent().unwrap())?;
    let e = Engine {
        pool: &pool,
        state,
        permissions: &permissions,
        mission: &m,
        files: m.snapshot(path.parent().unwrap())?,
        verifier: m.verifier(path.parent().unwrap())?,
        plans: Default::default(),
    };
    if permissions.all_in
        && let Some(route) = &route
    {
        ensure!(
            route.action.is_none() && !route.planner && route.policy.is_none(),
            "--all-in needs automatic routing"
        );
    }
    // The shift reads the meters again before it chooses, and it probes a worker
    // whose last calls broke off. A plan whose reading is still good leaves the
    // meters alone. A stale one is read again, or the plan names another agent
    // than the shift then takes.
    if refresh || permissions.all_in && (id.is_some() || stale_reading(&pool, state)?) {
        meter::refresh(&pool, state)?;
    }
    // A probe can span a debit or reset. The preview must describe the same
    // capacity and instant that selected its primary route.
    let at = now();
    let mut snapshot = match id {
        None => Some(e.ledger(at)?),
        Some(_) => None,
    };
    let choice = route
        .map(|r| {
            let policy: Option<Policy> = r.policy.as_deref().map(read).transpose()?;
            let (action, policy) = (r.action.as_deref(), policy.as_ref());
            match &snapshot {
                Some(ledger) => e.preview(action, policy, r.planner, (ledger, at), true),
                None => e.choose(action, policy, r.planner),
            }
        })
        .transpose()?;
    if let Some(id) = id {
        let record = e.execute(&id, choice)?;
        record.summary(&run_dir(state, &id)?)
    } else {
        let c = choice.unwrap();
        let action = &pool.actions[&c.action];
        let attempts = action.funded_attempts(&pool, &m);
        let ceiling = if permissions.all_in {
            u64::from(m.budget)
        } else {
            attempts * action.units(&pool)
        };
        let mut report = json!({"action":c.action,"why":c.why,"all_in":permissions.all_in,"next_reset":c.next_reset,"policy_sha256":c.policy,"pool_sha256":hash(&pool)?,
            "resources":action,"max_attempts":attempts,"max_units":ceiling,"excluded":engine::left_out(&pool, &m, c.excluded.clone()),"observations":c.observations,"live":permissions.live,"dispatched":false});
        models::annotate(
            &pool,
            action.readers.iter().chain([&action.writer]),
            &mut report,
        );
        if let Some(pace) = &c.pace {
            report["pace"] = json!(pace);
        }
        if let Some(ledger) = snapshot.as_mut().filter(|_| forecast) {
            // Who answered a probe meanwhile no longer rests.
            ledger.rests = Ledger::load(state)?.rests;
            report["forecast"] = queue::forecast(&e, &c, ledger, at)?;
        }
        report["cloud"] = flow::requests::cloud(&pool, state, &m, &e.files)?;
        Ok(report)
    }
}

#[cfg(unix)]
static UMASK: std::sync::OnceLock<libc::mode_t> = std::sync::OnceLock::new();

impl Command {
    /// Whether an agent or a check may have started this, and no person, or it
    /// is a step of an update itself.
    fn inner(&self) -> bool {
        match self {
            Self::Upkeep { command } => !matches!(command, upkeep::Action::Status(_)),
            Self::Analytics(options) if options.check_run_enrollment => true,
            Self::Integrations(options) if options.colab_stdin => true,
            other => matches!(
                other,
                Self::Prove(_)
                    | Self::CheckLead
                    | Self::CheckReading
                    | Self::CheckOffer { .. }
                    | Self::CheckVerdict
                    | Self::CheckDelivery
                    | Self::Hands(_)
            ),
        }
    }
}

/// How this person's own programs create files.
#[cfg(unix)]
fn umask() -> libc::mode_t {
    UMASK.get().copied().unwrap_or(0o022)
}

/// A person's own program creates files as it would without Spool. This copies
/// the whole process first, so only a process with nothing else to do may use it.
#[cfg(unix)]
fn own_umask(mut command: std::process::Command) -> std::process::Command {
    use std::os::unix::process::CommandExt;
    let mask = umask();
    // SAFETY: umask is async-signal-safe and touches only the new process.
    unsafe {
        command.pre_exec(move || {
            libc::umask(mask);
            Ok(())
        });
    }
    command
}

fn main() -> std::process::ExitCode {
    io_counts::start();
    // State includes private inputs and handoffs. New files belong to this user.
    // SAFETY: called once at startup before any worker threads.
    #[cfg(unix)]
    let _ = UMASK.set(unsafe { libc::umask(0o077) });
    // Windows gives a main thread 1 MB, less than describing every command
    // takes. A thread of our own has the same room on every system.
    let code = std::thread::Builder::new()
        .stack_size(8 << 20)
        .spawn(serve)
        .map(|work| work.join().unwrap_or(101.into()))
        .unwrap_or(1.into());
    if let Err(error) = io_counts::finish() {
        eprintln!("cannot write I/O counts: {error}");
        return 1.into();
    }
    code
}

fn serve() -> std::process::ExitCode {
    let mut cli = match help::parse() {
        Ok(cli) => cli,
        Err(code) => return code,
    };
    use queue::{Command as Queue, improve::Action::Run as Improve};
    let shift = matches!(
        &cli.command,
        Some(
            Command::Queue {
                command: Queue::Work(_)
            } | Command::Improve { action: Improve(_) }
        )
    );
    let work = matches!(
        &cli.command,
        Some(
            Command::Check(_)
                | Command::Prove(_)
                | Command::Away
                | Command::Run { .. }
                | Command::Resume { .. }
                | Command::Batch(_)
                | Command::Contribute(_)
                | Command::Experiment { .. }
                | Command::Cycle { .. }
                | Command::Queue {
                    command: Queue::Advance(_)
                        | Queue::Discover(_)
                        | Queue::Repair(_)
                        | Queue::Land(_)
                }
        )
    );
    #[cfg(unix)]
    transport::begin();
    cores::begin(shift, work);
    if cli.command.as_ref().is_some_and(|command| !command.inner()) {
        upkeep::begin(&cli.pool);
    }
    let bus = matches!(cli.command, Some(Command::Bus(_)));
    let team = matches!(cli.command, Some(Command::Team(_)));
    let queue = matches!(cli.command, Some(Command::Queue { .. }));
    let run = matches!(
        cli.command,
        Some(
            Command::Run { .. }
                | Command::Resume { .. }
                | Command::Status(_)
                | Command::Lead(_)
                | Command::Batch(_)
        )
    );
    // A paused improvement pass finished on purpose. It is not a failed job.
    let improve = matches!(cli.command, Some(Command::Improve { .. }));
    // What an agent reads there has many lines, also when something went wrong. Whoever asks
    // for JSON gets that.
    let hands = matches!(cli.command, Some(Command::Hands(_))) && !cli.json;
    let person = std::io::IsTerminal::is_terminal(&std::io::stdout()) && !cli.json;
    let text: Option<fn(&Value) -> String> = match &mut cli.command {
        // These two can be asked for in a pipe too.
        Some(Command::Usage { table, .. }) => {
            *table |= person;
            table.then_some(report::table)
        }
        Some(Command::Status(options)) => {
            options.table |= person && options.id.is_none() && !options.jobs;
            options.table.then_some(overview::table)
        }
        Some(Command::Activity(_)) if person => Some(activity::table),
        Some(Command::Check(_)) if person => Some(checks::text),
        Some(Command::Improve {
            action: queue::improve::Action::Status { .. },
        }) if person => Some(queue::improve::newest::text),
        Some(Command::Map(_)) if person => Some(map::text),
        Some(Command::Doctor { .. }) if person => Some(roster::doctor),
        // Only the view has all of it.
        Some(Command::Pool { .. }) if person => Some(|out| match out["resources"].is_object() {
            true => roster::text(out),
            false => show::text(out),
        }),
        Some(Command::Access(o)) if person && o.sign_in.is_none() => Some(sign_ins::text),
        Some(Command::Upkeep { command }) if person && command.tells() => Some(upkeep::text),
        Some(Command::Inbox(_)) if person => Some(inbox::text),
        Some(Command::Teammates(o)) if person && (o.hand.is_some() || o.talk.is_some()) => {
            Some(teammates::text)
        }
        Some(Command::Numbers(_)) if person => Some(numbers::text),
        Some(Command::Offers(_)) if person => Some(offers::text),
        Some(Command::Remote { .. }) if person => Some(remote::text),
        // These go into a file as they are.
        Some(Command::Schema { .. } | Command::Mcp(_)) if person => Some(|out| format!("{out:#}")),
        Some(Command::Community {
            command: community::Command::List { table, all },
        }) => {
            *table |= person && !*all;
            None
        }
        _ => None,
    };
    let text = text.or(person.then_some(show::text));
    let result = app(cli);
    again::end(&result);
    match result {
        Ok(result) => {
            if !result.is_null() {
                // Make all of it first. Printed piece by piece, a long report
                // takes thousands of writes.
                let out =
                    text.map_or_else(|| result.to_string(), |text| show::plain(&text(&result)));
                use std::io::Write;
                // A reader such as `head` may leave early. The work still counts.
                if let Err(err) = writeln!(std::io::stdout().lock(), "{out}")
                    && err.kind() != std::io::ErrorKind::BrokenPipe
                {
                    let _ = writeln!(
                        std::io::stderr().lock(),
                        "{}",
                        json!({"error":format!("cannot print the result: {err}")})
                    );
                    return 2.into();
                }
            }
            if result["status"] == "error" {
                2.into()
            } else if (bus && result["check_local_receipt"] == true)
                || (run && result["status"] == "held")
                || !(queue || improve)
                    && matches!(
                        result["status"].as_str(),
                        Some(
                            "blocked"
                                | "paused"
                                | "failed"
                                | "abandoned"
                                | "uncertain"
                                | "interrupted"
                        )
                    )
            {
                1.into()
            } else {
                0.into()
            }
        }
        Err(err) if person => {
            use std::io::Write;
            let more = help::after_error().map(|page| format!("\nMore with {page}"));
            let _ = writeln!(
                std::io::stderr().lock(),
                "spool: {}{}",
                show::plain(&format!("{err:#}")),
                more.unwrap_or_default()
            );
            2.into()
        }
        Err(err) => {
            use std::io::Write;
            let why = format!("{err:#}");
            let why = if hands {
                why.trim_end().into()
            } else {
                let mut out = json!({"error":why,"docs":help::after_error()});
                if let Some(told) = team::told(&why).filter(|_| team) {
                    out["tell"] = told.into();
                }
                out.to_string()
            };
            // Only stdout may be a pipe. JSON leaves some hidden characters as they are.
            let why = if std::io::IsTerminal::is_terminal(&std::io::stderr()) {
                show::plain(&why)
            } else {
                why
            };
            let _ = writeln!(std::io::stderr().lock(), "{why}");
            2.into()
        }
    }
}
