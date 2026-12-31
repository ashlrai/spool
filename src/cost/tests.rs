use super::*;
use crate::spec::{digest, hash};
use std::fs;

const NOW: u64 = 1_797_900_000;
const MINUTE: u64 = 60;

/// Accounts as `holdings::list` tells them, after these readings, jobs and samples.
struct Desk {
    state: tempfile::TempDir,
    pool: Pool,
}

impl Desk {
    fn new() -> Self {
        let state = tempfile::tempdir().unwrap();
        for dir in ["queue", "inventory"] {
            fs::create_dir(state.path().join(dir)).unwrap();
        }
        let worker = |group: &str| {
            json!({"group":group,"units":1,"context_bytes":4096,
                "command":["python3","worker.py","--model","m"]})
        };
        let group = |billing: &str| json!({"slots":1,"limit":1000,"billing":billing});
        let window = json!({"kind":"observed","limit":100,"max_age_seconds":300});
        let pool = serde_json::from_value(json!({"version":1,"default":"plan","actions":{},
            "groups":{"claude":group("subscription"),"key":group("api"),"mac":group("local")},
            "resources":{"plan":worker("claude"),"key":worker("key"),"own":worker("mac")},
            "windows":{"claude-short":window,"claude-week":window,"claude-opus-week":window}}));
        Self {
            state,
            pool: pool.unwrap(),
        }
    }

    fn write(&self, name: &str, lines: impl Iterator<Item = Value>) {
        let text: String = lines.map(|line| format!("{line}\n")).collect();
        fs::write(self.state.path().join(name), text).unwrap();
    }

    /// What was left of Claude's week so many minutes ago, in hundredths of a percent.
    fn read(&self, levels: &[(u64, u64)]) {
        let line = |(ago, left): &(u64, u64)| {
            json!({"window":"claude-week","at":NOW - ago * MINUTE,"left_bps":left,
                "ends_at":NOW + 1000 * MINUTE})
        };
        // The others went down much more, but they are not the plan.
        let other = |(ago, id): (u64, &str)| {
            json!({"window":id,"at":NOW - ago * MINUTE,"left_bps":ago * 100,
                "ends_at":NOW + 1000 * MINUTE})
        };
        let others = [90, 0].map(|ago| [(ago, "claude-short"), (ago, "claude-opus-week")]);
        let others = others.into_iter().flatten().map(other);
        self.write("usage.jsonl", levels.iter().map(line).chain(others));
    }

    /// Jobs of a worker that ended so many minutes ago, each after ten, and their cost.
    fn did(&self, worker: &str, jobs: &[(u64, Option<u64>)]) {
        let line = |(n, (ago, cost)): (usize, &(u64, Option<u64>))| {
            json!({"job":format!("job-{n}"),"family":"fix","way":format!("{worker} m high"),
                "at":NOW - ago * MINUTE,"ms":10 * MINUTE * 1000,"passed":true,"micro_usd":cost})
        };
        self.write("queue/results.jsonl", jobs.iter().enumerate().map(line));
    }

    /// The model servers of this computer in each sample, with their gigabytes.
    fn sampled(&self, samples: &[&[(&str, u64)]]) {
        let sample = |servers: &&[(&str, u64)]| {
            let server = |(name, held): &(&str, u64)| json!({"name":name,"memory_bytes":held * 1_000_000_000,"cpu_ms":1});
            json!({"version":1,"platform":"linux","observed_at":NOW,"sample_ms":225,
                "cpu_threads":8,"ram_total_bytes":1u64 << 40,"ram_available_bytes":1 << 19,
                "memory_pressure":"normal","pressure":"normal",
                "model_servers":servers.iter().map(server).collect::<Vec<_>>()})
        };
        let trend: Vec<_> = samples.iter().map(sample).collect();
        let name = format!("inventory/compute-{}.json", hash(&self.pool).unwrap());
        let machines = json!({"machines":{"local":{"scan_failed":false,"trend":trend}}});
        self.write(&name, [machines].into_iter());
    }

    fn cost(&self, row: Value) -> Value {
        let mut rows = json!([row]);
        add(&self.pool, self.state.path(), NOW, &mut rows);
        rows[0]["cost"].take()
    }

    fn plan(&self) -> Value {
        let limits = json!([{"id":"claude-short"},{"id":"claude-week"},{"id":"claude-opus-week"},
            {"id":"fable","only_for":["plan"]},{"id":"own"}]);
        self.cost(json!({"kind":"Subscription","workers":["plan"],"limits":limits}))
    }

    fn own(&self) -> Value {
        self.cost(json!({"kind":"Local model","workers":["own"],"limits":[]}))
    }
}

#[test]
fn a_job_of_a_plan_takes_a_share_of_its_week() {
    let desk = Desk::new();
    let unknown = json!({"says":"What a job takes of Claude's week is not known yet."});
    assert_eq!(desk.plan(), unknown);
    // In the first hour, and for ten minutes more, only a person used the plan.
    desk.read(&[(90, 9000), (30, 7000), (20, 6990), (10, 6980), (0, 6955)]);
    // Then these worked, and 0.35 percent of the week was gone at their end.
    let jobs = [10, 10, 5, 0, 0].map(|ago| (ago, None));
    desk.did("plan", &jobs);
    let says = "A job takes at most about 0.07% of Claude's week, from 5 jobs.";
    let known = json!({"says":says,"jobs":5,"limit":"claude-week","percent_per_job":0.07,
        "seconds_per_job":600});
    assert_eq!(desk.plan(), known);
    // One that nobody saw to the end counts in part, and four and a half are not enough.
    let part = [10, 10, 5, 0, 85].map(|ago| (ago, None));
    desk.did("plan", &part);
    desk.read(&[(90, 7000), (30, 7000), (20, 6990), (10, 6980), (0, 6955)]);
    let few = desk.plan();
    assert_eq!(few["says"], unknown["says"]);
    assert_eq!(few["seconds_per_job"], 600);
    // Some makers tell whole percents only.
    desk.did("plan", &jobs);
    desk.read(&[(30, 7000), (0, 7000)]);
    let unseen = desk.plan();
    let says = "5 jobs took too little of Claude's week to see it in its readings.";
    assert_eq!(
        (&unseen["says"], &unseen["limit"]),
        (&json!(says), &Value::Null)
    );
    // Spool's own count of calls is not the plan.
    let row = json!({"kind":"Subscription","workers":["plan"],"limits":[{"id":"own"}]});
    let says = "What a job takes of this plan is not known yet.";
    assert_eq!(desk.cost(row)["says"], says);
}

#[test]
fn a_check_that_takes_longer_than_the_agent_takes_nothing_of_the_plan() {
    let desk = Desk::new();
    // One after the other. The agent takes a percent in ten minutes, then its check runs for
    // twenty.
    let levels = (0..=15).map(|n| {
        let calls = u64::div_ceil(n, 3);
        (150 - 10 * n, 9000 - 100 * calls)
    });
    desk.read(&levels.collect::<Vec<_>>());
    let job = |n: u64, ended: Option<u64>| {
        json!({"job":format!("job-{n}"),"family":"fix","way":"plan m high","passed":true,
            "at":NOW - (120 - 30 * n) * MINUTE,"ms":10 * MINUTE * 1000,"ended":ended})
    };
    let ended = |n| Some(NOW - (140 - 30 * n) * MINUTE);
    desk.write("queue/results.jsonl", (0..5).map(|n| job(n, ended(n))));
    let says = "A job takes at most about 1.0% of Claude's week, from 5 jobs.";
    assert_eq!(desk.plan()["says"], says);
    // An older Spool did not write down when the agent was done.
    desk.write("queue/results.jsonl", (0..5).map(|n| job(n, None)));
    let says = "5 jobs took too little of Claude's week to see it in its readings.";
    assert_eq!(desk.plan()["says"], says);
}

#[test]
fn a_job_with_a_key_costs_money() {
    let desk = Desk::new();
    let row = || json!({"kind":"API key","workers":["key"],"limits":[]});
    assert_eq!(
        desk.cost(row())["says"],
        "What a job costs is not known yet."
    );
    desk.did("key", &[(3, Some(200_000)), (2, None), (1, Some(40_000))]);
    let known = json!({"says":"A job costs about $0.12, from 2 jobs.","jobs":2,
        "micro_usd_per_job":120_000,"seconds_per_job":600});
    assert_eq!(desk.cost(row()), known);
}

#[test]
fn a_job_on_an_own_computer_takes_its_time_and_memory() {
    let desk = Desk::new();
    let says = "How long a job keeps the computer busy is not known yet. How much memory \
        and disk its model takes is not known.";
    assert_eq!(desk.own(), json!({"says":says}));
    desk.did("own", &[(1, None)]);
    desk.sampled(&[&[("Ollama", 18)], &[], &[("Ollama", 3)]]);
    let says = "A job keeps the computer busy for about 10 min, from 1 job. Its model \
        server held 18.0 GB of memory. The size on disk is not known.";
    let known =
        json!({"says":says,"jobs":1,"seconds_per_job":600,"memory_bytes":18_000_000_000u64});
    assert_eq!(desk.own(), known);
    // A plan does its work elsewhere, whatever its worker runs on.
    assert!(desk.plan()["memory_bytes"].is_null());
    // Nobody can tell which of two has the model.
    desk.sampled(&[&[("Ollama", 18), ("oMLX", 9)]]);
    assert!(desk.own()["memory_bytes"].is_null());
    // One that runs a program has no model.
    let program = desk.cost(json!({"kind":"Computer","workers":["own"],"limits":[]}));
    let says = "A job keeps the computer busy for about 10 min, from 1 job.";
    assert_eq!(program["says"], says);
}

#[test]
fn a_model_that_was_seen_on_the_disk_says_what_it_takes_there() {
    let mut desk = Desk::new();
    let own = desk.pool.resources.get_mut("own").unwrap();
    own.command = ["python3", "worker.py", "ollama", "--model", "m"]
        .map(String::from)
        .into();
    let seen = |memory: Option<u64>| {
        let name = format!(
            "inventory/models-{}-{}.json",
            hash(&desk.pool).unwrap(),
            digest(b"local")
        );
        let model = json!({"name":"m:latest","keeper":"Ollama","bytes":37_000_000_000u64,"memory_bytes":memory,
            "ids":[["Ollama","m:latest"]],"used_at":null,"folder":null,"prompts":false});
        let shelf = json!({"version":1,"observed_at":NOW,"models":[model]});
        desk.write(&name, [shelf].into_iter());
        desk.own()
    };
    let cost = seen(None);
    let says = "How much memory its model takes is not known. The model takes 37.0 GB on disk.";
    assert!(cost["says"].as_str().unwrap().ends_with(says), "{cost}");
    // What Ollama tells of the model counts more than what its server took in all.
    desk.sampled(&[&[("Ollama", 3)]]);
    let cost = seen(Some(22_000_000_000));
    let says = "Its model server held 22.0 GB of memory. The model takes 37.0 GB on disk.";
    assert!(cost["says"].as_str().unwrap().ends_with(says), "{cost}");
    let known = (&cost["memory_bytes"], &cost["disk_bytes"]);
    assert_eq!(
        known,
        (&json!(22_000_000_000u64), &json!(37_000_000_000u64))
    );
}

#[test]
fn each_model_of_a_computer_says_its_own_size() {
    let mut desk = Desk::new();
    let ask = |model: &str| -> Vec<String> {
        let argv = ["python3", "worker.py", "ollama", "--model", model];
        argv.map(String::from).into()
    };
    let own = desk.pool.resources.get_mut("own").unwrap();
    own.command = ask("small");
    for (name, model) in [("large", "large"), ("lost", "nobody-has-it")] {
        let mut other = desk.pool.resources["own"].clone();
        other.command = ask(model);
        desk.pool.resources.insert(name.into(), other);
    }
    let row = |workers: &[&str]| {
        let mut rows = json!([{"kind":"Local model","workers":workers,"limits":[]}]);
        add(&desk.pool, desk.state.path(), NOW, &mut rows);
        rows[0]["sizes"].take()
    };
    // Nobody looked yet.
    assert_eq!(row(&["large", "lost", "own"]), Value::Null);
    let model = |name: &str, bytes: u64, memory: Option<u64>| {
        let name = format!("{name}:latest");
        json!({"name":name,"keeper":"Ollama","bytes":bytes,"memory_bytes":memory,
            "ids":[["Ollama",name]],"used_at":null,"folder":null,"prompts":false})
    };
    let models = [
        model("large", 37_000_000_000, Some(41_000_000_000)),
        model("small", 5_000_000_000, None),
        model("unused", 9_000_000_000, None),
    ];
    let name = format!(
        "inventory/models-{}-{}.json",
        hash(&desk.pool).unwrap(),
        digest(b"local")
    );
    let shelf = json!({"version":1,"observed_at":NOW,"models":models});
    desk.write(&name, [shelf].into_iter());
    // What the server held in all says nothing about one of several.
    desk.sampled(&[&[("Ollama", 41)]]);
    assert_eq!(
        row(&["large", "lost", "own"]),
        json!({"large":{"disk_bytes":37_000_000_000u64,"memory_bytes":41_000_000_000u64},
            "own":{"disk_bytes":5_000_000_000u64}})
    );
    assert_eq!(
        row(&["own"]),
        json!({"own":{"disk_bytes":5_000_000_000u64,"memory_bytes":41_000_000_000u64}})
    );
    // A plan has its models elsewhere, and a program has none.
    for kind in ["Subscription", "Computer"] {
        let mut rows = json!([{"kind":kind,"workers":["own"],"limits":[]}]);
        add(&desk.pool, desk.state.path(), NOW, &mut rows);
        assert!(rows[0]["sizes"].is_null(), "{rows}");
    }
}

#[test]
fn an_agent_in_the_cloud_says_what_it_draws_on() {
    let desk = Desk::new();
    for (mark, draws) in [
        ("claude-duet", "from the Claude plan"),
        ("chatgpt-dot", "at OpenAI"),
    ] {
        let row = json!({"kind":"Persistent agent","mark":mark,"workers":[],"limits":[]});
        let cost = desk.cost(row);
        let says = cost["says"].as_str().unwrap();
        assert!(
            says.contains(draws) && says.ends_with("is not known."),
            "{says}"
        );
    }
}
