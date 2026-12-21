mod batch;
mod browser;
mod engine;
mod feedback;
mod health;
mod init;
mod lab;
mod meter;
mod outcomes;
mod pace;
mod patch;
mod queue;
mod quota;
mod report;
mod spec;
mod store;
mod transport;

use anyhow::{Result, ensure};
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

#[derive(Args, Default)]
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
    /// Emit a JSON Schema for agents and editors.
    Schema {
        #[arg(value_parser=["pool","mission","plan","discovery","request","reply","experiment","cycle","policy","batch","observation","browser"])]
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
    Pool,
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
    /// Read one run's outcome.
    Status { id: String },
    /// Print metadata-only JSONL for one run.
    Trace { id: String },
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
    let cmd = cli.command;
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
    let path = cli.pool.canonicalize()?;
    ensure!(path.is_file(), "expected a pool file");
    let state = &path.parent().unwrap().join(".spool");
    match &cmd {
        Command::Patch { mission, id } => {
            patch::emit(state, mission, id)?;
            return Ok(Value::Null);
        }
        Command::Status { id } | Command::Trace { id } => {
            let dir = run_dir(state, id)?;
            let rec: Record = read(&dir.join("record.json"))?;
            if matches!(cmd, Command::Trace { .. }) {
                for event in rec.events {
                    println!("{event}");
                }
                return Ok(Value::Null);
            }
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
    if let Command::Queue { command } = cmd {
        return queue::run(command, state, &path);
    }
    let pool: Pool = read(&path)?;
    pool.validate()?;
    let forecast = matches!(cmd, Command::Plan { forecast: true, .. });
    let refresh = matches!(cmd, Command::Run { refresh: true, .. });
    let (path, route, permissions, id) = match cmd {
        Command::Doctor { permissions } => {
            return health::doctor(&pool, state, &permissions);
        }
        Command::Batch(options) => return batch::run(&pool, state, &options),
        Command::Usage {
            refresh,
            recover_window,
            rolling_return,
            watch,
            table,
            pace,
        } => {
            let snapshot = || -> Result<Value> {
                let mut value =
                    meter::usage(&pool, state, refresh, &recover_window, &rolling_return)?;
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
        Command::Pool => {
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
        if let Some(pace) = &c.pace {
            report["pace"] = json!(pace);
        }
        if let Some((ledger, at)) = snapshot {
            report["forecast"] = queue::forecast(&e, &c, &ledger, at)?;
        }
        Ok(report)
    }
}

fn main() -> std::process::ExitCode {
    // State includes private inputs and handoffs. New files belong to this user.
    // SAFETY: called once at startup before any worker threads.
    unsafe {
        libc::umask(0o077);
    }
    let cli = Cli::parse();
    let queue = matches!(cli.command, Command::Queue { .. });
    let table = matches!(cli.command, Command::Usage { table: true, .. });
    match app(cli) {
        Ok(result) => {
            if table {
                println!("{}", report::table(&result));
            } else if !result.is_null() {
                println!("{result}");
            }
            if !queue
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
        Err(err) => {
            eprintln!("{}", json!({"error":format!("{err:#}")}));
            2.into()
        }
    }
}
