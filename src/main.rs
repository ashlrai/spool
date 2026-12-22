mod access;
mod accounts;
mod activity;
mod analytics;
mod awake;
mod batch;
mod browser;
mod checks;
mod community;
mod compute;
mod engine;
mod feedback;
mod fleet;
mod health;
mod init;
mod integrations;
mod lab;
mod lead;
mod mcp;
mod meter;
mod models;
mod news;
#[cfg(test)]
mod odd;
mod offers;
mod outcomes;
mod overview;
mod pace;
mod patch;
mod peer;
mod prove;
mod providers;
mod queue;
mod quota;
mod remote;
mod report;
mod show;
mod spec;
mod storage;
mod store;
mod team;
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
    about = "Coordinate engineering workers and learn from verified changes"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
    /// Operator-owned pool. State lives in .spool beside this file.
    #[arg(long, global = true, default_value = "pool.json")]
    pool: PathBuf,
    /// Let computers sleep while agents work. Spool keeps them awake by default.
    #[arg(long, global = true)]
    allow_sleep: bool,
    /// Print JSON in a terminal too. Everywhere else it is always JSON.
    #[arg(long, global = true)]
    json: bool,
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

#[derive(Subcommand)]
enum Command {
    /// Inspect CPU, memory and swap pressure across approved machines.
    Compute(compute::Options),
    /// Preview or reclaim expired Spool caches on approved machines.
    Storage(storage::Options),
    /// Check which machines already have a signed-in CLI without transferring logins.
    Access(access::Options),
    /// Inspect or install the bundled worker on one configured SSH peer.
    Peer(peer::Options),
    /// Map provider workers, connectors, plugins, MCP servers, APIs and SDKs.
    Integrations(integrations::Options),
    /// Coordinate a private roster, versioned project context and local handoffs.
    Team(team::Options),
    /// Serve a private team member over MCP stdio or print a client configuration.
    Mcp(mcp::Options),
    /// Follow agent events, link hosted computers and track external delivery.
    Bus(team::bus::Options),
    /// Trace the relationships between agents, accounts, machines, models and tools.
    Topology(topology::Options),
    /// Inspect shared plans, account meters, provider models and access paths.
    Providers(providers::Options),
    /// Inspect observed offers and watch eligible free Claude resets.
    Offers(offers::Options),
    /// Inspect installed software and manage verified idle updates.
    Upkeep {
        #[command(subcommand)]
        command: upkeep::Action,
    },
    /// Follow the changelogs of the tools you use and act on what matters.
    News {
        #[command(subcommand)]
        action: news::Action,
    },
    /// Run only the checks a change needs, side by side, and never one twice.
    Check(checks::Options),
    /// Keep improving a project: propose, judge, test and commit to a branch of its own.
    Improve {
        #[command(subcommand)]
        action: queue::improve::Action,
    },
    /// Check that a change brings a test that fails without it.
    Prove(prove::Options),
    /// Summarize verified outcomes, usage and latency by worker and model.
    Analytics(analytics::Options),
    /// Watch and steer this factory from a paired phone.
    Remote {
        #[command(subcommand)]
        action: remote::Action,
    },
    /// Keep keys that agents can use but never see.
    Vault {
        #[command(subcommand)]
        action: vault::Action,
    },
    /// Give each organization its own sign-ins.
    Account {
        #[command(subcommand)]
        action: accounts::Action,
    },
    /// Run a program as the right account for this repository, and no other.
    As(accounts::As),
    /// Show what every agent is doing and how its recent calls ended.
    Activity(activity::Options),
    /// Inspect provider catalogs and qualify new models with an isolated repair.
    Models(models::Options),
    /// Solve a public regression challenge or replay a contribution offline.
    Community {
        #[command(subcommand)]
        command: community::Command,
    },
    /// Emit a JSON Schema for agents and editors.
    Schema {
        #[arg(value_parser=["pool","mission","plan","discovery","request","reply","experiment","cycle","policy","batch","observation","browser","improvement","checks"])]
        kind: String,
    },
    /// Prepare or connect an optional Chrome dashboard reader.
    Browser {
        #[command(subcommand)]
        command: browser::Command,
    },
    /// Generate a starter pool, provider adapter and first mission.
    Init(init::Options),
    /// Compare routes and run a follow-up repair. Offline unless --model is set.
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
    /// Show configured capacity and outstanding reservations without contacting workers.
    Pool {
        /// Give this worker no new calls. One that already runs finishes. Repeat for more.
        #[arg(long, value_name = "WORKER")]
        off: Vec<String>,
        /// Give this worker calls again. Repeat for more.
        #[arg(long, value_name = "WORKER")]
        on: Vec<String>,
    },
    /// Inspect resource configuration and limits. --live runs read-only worker probes.
    Doctor {
        #[command(flatten)]
        permissions: Permissions,
    },
    /// Resolve a route without dispatching. --planner runs the configured planner.
    Plan {
        mission: PathBuf,
        /// Compare recent verified durations and, with --all-in, forecast writer handoffs.
        #[arg(long, conflicts_with_all = ["action", "policy", "planner"])]
        forecast: bool,
        #[command(flatten)]
        route: Route,
        #[command(flatten)]
        permissions: Permissions,
    },
    /// Schedule independent repairs against one shared ledger.
    Batch(batch::Options),
    /// Submit immutable engineering jobs and run a persistent local work queue.
    Queue {
        #[command(subcommand)]
        command: queue::Command,
    },
    /// Show usage windows and the next reset without starting work.
    Usage {
        /// Show provider percentages, local reservations and time to reset.
        #[arg(long)]
        table: bool,
        /// Show funded calls, joint constraints and the next hour's spend-down targets.
        #[arg(long)]
        pace: bool,
        /// Repeat reports until stopped. Pair with --refresh for automatic reads.
        #[arg(long,value_name="SECONDS",value_parser=clap::value_parser!(u64).range(60..=86400))]
        watch: Option<u64>,
        /// Poll configured read-only usage collectors before reporting.
        #[arg(long)]
        refresh: bool,
        /// Poll only these collectors, retaining other readings. Repeat per source.
        #[arg(long, requires = "refresh", value_name = "NAME")]
        collector: Vec<String>,
        /// Confirm one return per subscription period across two fresh polls. Repeat per window.
        #[arg(long, requires = "refresh", value_name = "ID")]
        recover_window: Vec<String>,
        /// Confirm each return after exhaustion in the same subscription period. Repeat per window.
        #[arg(long, requires = "refresh", value_name = "ID")]
        rolling_return: Vec<String>,
    },
    /// Accept a fresh normalized usage snapshot on stdin.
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
    /// Execute a trusted mission in fresh directories.
    Run {
        /// Poll the pool’s read-only usage collectors before selecting a route.
        #[arg(long)]
        refresh: bool,
        mission: PathBuf,
        #[arg(long)]
        id: String,
        #[command(flatten)]
        route: Route,
        #[command(flatten)]
        permissions: Permissions,
    },
    /// Continue an interrupted run only at a confirmed checkpoint.
    Resume {
        mission: PathBuf,
        #[arg(long)]
        id: String,
        #[command(flatten)]
        permissions: Permissions,
    },
    /// Print a verified Git patch against the original mission inputs.
    Patch {
        mission: PathBuf,
        #[arg(long)]
        id: String,
    },
    /// Inspect pool capacity and queue activity, or read one run's outcome.
    Status(overview::Options),
    /// Ask a preferred worker about this fleet using a private JSON request on stdin.
    Lead(lead::Options),
    /// Names that come out right when you dictate, and what is heard instead.
    Words {
        #[command(subcommand)]
        action: Option<words::Action>,
    },
    #[command(hide = true)]
    CheckLead,
    #[command(hide = true)]
    CheckReading,
    #[command(hide = true)]
    CheckVerdict,
    /// Print metadata-only JSONL for one run, or sum up where recent work spent its time.
    Trace(trace::Options),
    /// Abandon an uncertain run after independently confirming all workers stopped.
    Settle {
        id: String,
        #[arg(long, required = true)]
        workers_stopped: bool,
    },
    /// Carry the winning policy through successive experiments and use it on new work.
    Cycle {
        spec: PathBuf,
        #[arg(long)]
        out: PathBuf,
        #[arg(long)]
        incumbent: Option<PathBuf>,
        #[command(flatten)]
        permissions: Permissions,
    },
    /// Fit and compare policies using paired tasks, writing a new result directory.
    Experiment {
        spec: PathBuf,
        #[arg(long)]
        out: PathBuf,
        #[arg(long)]
        incumbent: Option<PathBuf>,
        #[command(flatten)]
        permissions: Permissions,
    },
}

fn app(cli: Cli) -> Result<Value> {
    awake::allow_sleep(cli.allow_sleep);
    let cmd = cli.command;
    if let Command::Community { command } = cmd {
        return community::run(command, &cli.pool);
    }
    if matches!(cmd, Command::CheckLead) {
        return lead::check();
    }
    if matches!(cmd, Command::CheckReading) {
        return news::check_reading();
    }
    let cmd = match cmd {
        Command::Check(options) => return checks::run(options),
        Command::Vault { action } => return vault::run(action),
        Command::Account { action } => return accounts::run(action),
        Command::As(options) => return accounts::act(options),
        other => other,
    };
    if matches!(cmd, Command::CheckVerdict) {
        return queue::improve::check_verdict();
    }
    if let Command::Prove(options) = &cmd {
        return prove::run(options);
    }
    if let Command::Schema { kind } = cmd {
        use schemars::schema_for;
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
    if let Command::Mcp(options) = cmd {
        return mcp::run(&cli.pool, options);
    }
    if let Command::Upkeep {
        command: upkeep::Action::SelfUpdate(opts),
    } = cmd
    {
        return upkeep::standalone(opts, &cli.pool);
    }
    let path = cli.pool.canonicalize().with_context(|| {
        let name = cli.pool.display();
        format!(
            "cannot open {name}. Make a factory with `spool init FOLDER`, or name yours with --pool"
        )
    })?;
    ensure!(path.is_file(), "expected a pool file");
    let state = &path.parent().unwrap().join(".spool");
    match &cmd {
        Command::Patch { mission, id } => {
            // Name what was typed. A file inside the mission can be private.
            spec::find(mission)?;
            patch::emit(state, mission, id)?;
            return Ok(Value::Null);
        }
        Command::Trace(trace::Options { id: Some(id), .. }) => {
            trace::print(state, id)?;
            return Ok(Value::Null);
        }
        Command::Status(overview::Options { id: Some(id), .. }) => {
            let dir = past_run(state, id)?;
            let rec: Record = read(&dir.join("record.json"))?;
            let mut summary = rec.summary(&dir)?;
            let ledger = Ledger::load(state)?;
            let pending = ledger.pending.get(id);
            summary["pending"] = json!(pending.is_some());
            if let Some(hold) = pending {
                summary["units"] = json!(hold.total_units);
                summary["status"] = json!(if hold.confirmed(&rec) {
                    "checkpointed"
                } else {
                    "uncertain"
                });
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
        Command::Models(opts) => opts.online(),
        Command::Access(opts) => opts.refresh,
        Command::Integrations(opts) => opts.refresh,
        Command::Providers(opts) => opts.refresh,
        Command::Topology(opts) => opts.refresh,
        Command::Offers(opts) => opts.refresh,
        Command::Status(opts) => opts.online(),
        Command::Lead(_)
        | Command::Plan { .. }
        | Command::Doctor { .. }
        | Command::Run { .. }
        | Command::Batch(_)
        | Command::Experiment { .. }
        | Command::Cycle { .. }
        | Command::Resume { .. } => true,
        _ => false,
    };
    // Previews and rejected admissions must leave a fresh checkout untouched.
    // Execution also takes a lease at the dispatch boundary on a new pool.
    let _lease = if uses_tools {
        upkeep::existing_lease(state)?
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
        } | Command::Lead(_)
            | Command::Run { .. }
            | Command::Batch(_)
            | Command::Experiment { .. }
            | Command::Cycle { .. }
            | Command::Resume { .. }
            // A sleeping computer would drop off the phone's network.
            | Command::Remote {
                action: remote::Action::Serve(_)
            }
    )
    .then(awake::Awake::here);
    if let Command::Queue { command } = cmd {
        return queue::run(command, state, &path);
    }
    if let Command::Remote { action } = cmd {
        return remote::run(action, state, &path);
    }
    if let Command::Activity(options) = cmd {
        return activity::run(state, &options);
    }
    if let Command::Words { action } = cmd {
        return words::run(action, state);
    }
    let mut pool: Pool = read(&path)?;
    pool.validate()?;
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
    if let Command::Compute(options) = cmd {
        return compute::run(&pool, state, options);
    }
    if let Command::Storage(options) = cmd {
        return storage::run(&pool, state, options);
    }
    if let Command::Upkeep { command } = cmd {
        return upkeep::run(&pool, state, command);
    }
    if let Command::Models(options) = cmd {
        return models::run(&pool, state, options);
    }
    models::attach(&mut pool, state)?;
    if let Command::News { action } = cmd {
        return news::run(&pool, state, action);
    }
    if let Command::Improve { action } = cmd {
        return queue::improve::run(&pool, state, action);
    }
    let forecast = matches!(cmd, Command::Plan { forecast: true, .. });
    let refresh = matches!(cmd, Command::Run { refresh: true, .. });
    let (path, route, permissions, id) = match cmd {
        Command::Access(options) => return access::run(&pool, state, options),
        Command::Peer(options) => return peer::run(&pool, &path, state, options),
        Command::Integrations(options) => return integrations::run(&pool, state, options),
        Command::Topology(options) => return topology::run(&pool, state, options),
        Command::Providers(options) => return providers::run(&pool, state, options),
        Command::Offers(options) => return offers::run(&pool, state, options),
        Command::Status(options) => return overview::run(&pool, state, options),
        Command::Lead(options) => return lead::run(&pool, state, options),
        Command::Doctor { permissions } => {
            return health::doctor(&pool, state, &permissions);
        }
        Command::Batch(options) => return batch::run(&pool, state, &options),
        Command::Usage {
            refresh,
            collector,
            recover_window,
            rolling_return,
            watch,
            table,
            pace,
        } => {
            let snapshot = || -> Result<Value> {
                let mut value = meter::usage(
                    &pool,
                    state,
                    refresh,
                    &recover_window,
                    &rolling_return,
                    &collector,
                )?;
                if pace {
                    pace::add_report(&pool, &mut value);
                }
                Ok(value)
            };
            if let Some(interval) = watch {
                use std::io::Write;
                loop {
                    let value = snapshot()?;
                    if table {
                        writeln!(std::io::stdout().lock(), "{}\n", report::table(&value))?;
                    } else {
                        writeln!(std::io::stdout().lock(), "{value}")?;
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
        Command::Pool { off, on } => {
            if !off.is_empty() || !on.is_empty() {
                for id in off.iter().chain(&on) {
                    let r = pool
                        .resources
                        .get(id)
                        .with_context(|| format!("unknown worker {id}"))?;
                    ensure!(!r.disabled, "{id} is disabled in the pool file");
                }
                std::fs::create_dir_all(state)?;
                change(state, |l| {
                    l.off
                        .retain(|id| pool.resources.contains_key(id) && !on.contains(id));
                    l.off.extend(off);
                    Ok(())
                })?;
            }
            let l = Ledger::load(state)?;
            let workers:Map<_>=pool.resources.iter().map(|(id,r)| (id.clone(),
                json!({"group":r.group,"units":r.units,"context_bytes":r.context_bytes,"host":r.host,
                    "windows":r.windows,"disabled":r.disabled,"probe":r.probe,"capabilities":r.capabilities}))).collect();
            return Ok(
                json!({"version":1,"pool_sha256":hash(&pool)?,"groups":pool.groups,"windows":pool.windows,
                "resources":workers,"actions":pool.actions,"default":pool.default,"ledger":l}),
            );
        }
        Command::Cycle {
            spec,
            out,
            incumbent,
            permissions,
        } => {
            ensure!(
                !permissions.all_in,
                "fixed experiment routes cannot use --all-in"
            );
            return lab::cycle(
                &pool,
                state,
                &permissions,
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
            ensure!(
                !permissions.all_in,
                "fixed experiment routes cannot use --all-in"
            );
            return lab::experiment(
                &pool,
                state,
                &permissions,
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
    let e = Engine {
        pool: &pool,
        state,
        permissions: &permissions,
        mission: &m,
        files: m.snapshot(path.parent().unwrap())?,
        verifier: m.verifier(path.parent().unwrap())?,
    };
    if permissions.all_in
        && let Some(route) = &route
    {
        ensure!(
            route.action.is_none() && !route.planner && route.policy.is_none(),
            "--all-in needs automatic routing"
        );
    }
    if refresh || (permissions.all_in && id.is_some()) {
        meter::refresh(&pool, state)?;
    }
    // A probe can span a debit or reset. The preview must describe the same
    // capacity and instant that selected its primary route.
    let snapshot = if forecast {
        Some((Ledger::load(state)?, now()))
    } else {
        None
    };
    let choice = route
        .map(|r| {
            let policy: Option<Policy> = r.policy.as_deref().map(read).transpose()?;
            if let Some((ledger, at)) = &snapshot {
                e.choose_on(
                    r.action.as_deref(),
                    policy.as_ref(),
                    r.planner,
                    ledger,
                    &mut Map::new(),
                    *at,
                )
            } else {
                e.choose(r.action.as_deref(), policy.as_ref(), r.planner)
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
        let mut report = json!({"action":c.action,"all_in":permissions.all_in,"next_reset":c.next_reset,"policy_sha256":c.policy,"pool_sha256":hash(&pool)?,
            "resources":action,"max_attempts":attempts,"max_units":ceiling,"excluded":c.excluded,"observations":c.observations,"live":permissions.live,"dispatched":false});
        models::annotate(
            &pool,
            action.readers.iter().chain([&action.writer]),
            &mut report,
        );
        if let Some(pace) = &c.pace {
            report["pace"] = json!(pace);
        }
        if let Some(load) = &c.compute {
            report["compute"] = load.clone();
        }
        if let Some((ledger, at)) = snapshot {
            report["forecast"] = queue::forecast(&e, &c, &ledger, at)?;
        }
        Ok(report)
    }
}

/// What a person's own programs should create files with, unlike Spool.
#[cfg(unix)]
static UMASK: std::sync::OnceLock<libc::mode_t> = std::sync::OnceLock::new();

#[cfg(unix)]
fn umask() -> libc::mode_t {
    UMASK.get().copied().unwrap_or(0o022)
}

fn main() -> std::process::ExitCode {
    // State includes private inputs and handoffs. New files belong to this user.
    // SAFETY: called once at startup before any worker threads.
    #[cfg(unix)]
    let _ = UMASK.set(unsafe { libc::umask(0o077) });
    // Windows gives a main thread 1 MB, less than describing every command
    // takes. A thread of our own has the same room on every system.
    std::thread::Builder::new()
        .stack_size(8 << 20)
        .spawn(serve)
        .map(|work| work.join().unwrap_or(101.into()))
        .unwrap_or(1.into())
}

fn serve() -> std::process::ExitCode {
    let mut cli = Cli::parse();
    let bus = matches!(cli.command, Command::Bus(_));
    let queue = matches!(cli.command, Command::Queue { .. });
    // A paused improvement pass finished on purpose. It is not a failed job.
    let improve = matches!(cli.command, Command::Improve { .. });
    let person = std::io::IsTerminal::is_terminal(&std::io::stdout()) && !cli.json;
    let text: Option<fn(&Value) -> String> = match &mut cli.command {
        // These two can be asked for in a pipe too.
        Command::Usage { table, .. } => {
            *table |= person;
            table.then_some(report::table)
        }
        Command::Status(options) => {
            options.table |= person && options.id.is_none() && !options.jobs;
            options.table.then_some(overview::table)
        }
        Command::Activity(_) if person => Some(activity::table),
        _ => None,
    };
    let text = text.or(person.then_some(show::text));
    match app(cli) {
        Ok(result) => {
            if !result.is_null() {
                // Make all of it first. Printed piece by piece, a long report
                // takes thousands of writes.
                let out = text.map_or_else(|| result.to_string(), |text| text(&result));
                println!("{out}");
            }
            if result["status"] == "error" {
                2.into()
            } else if (bus && result["check_local_receipt"] == true)
                || !(queue || improve)
                    && matches!(
                        result["status"].as_str(),
                        Some("blocked" | "paused" | "failed" | "abandoned" | "uncertain")
                    )
            {
                1.into()
            } else {
                0.into()
            }
        }
        Err(err) if person => {
            eprintln!("spool: {err:#}");
            2.into()
        }
        Err(err) => {
            eprintln!("{}", json!({"error":format!("{err:#}")}));
            2.into()
        }
    }
}
