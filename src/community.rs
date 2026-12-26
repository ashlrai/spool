//! Public challenges are built into Spool. Accept only fixed-shape numerical
//! contributions. Contributors supply their own trusted workers and tools.
mod cases;
use self::cases::{Challenge, Evidence, Numbers, challenges, offered};
use crate::{
    Permissions,
    engine::Engine,
    patch, queue,
    spec::{Map, Mission, Pool, hash, read},
    store::save,
    transport::object,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

const CASES: &str = "examples/community/cases.json";
const INCLUDED: &str = include_str!("../examples/community/cases.json");
const LIMIT: u64 = 4096;
const OUTPUT_EXISTS: &str =
    "Output already exists. Choose a new filename for --out or omit --out to print the result.";
const OUTPUT_FAILED: &str =
    "Could not save output. Choose a new filename in an existing writable directory for --out.";

const COVERED: &str =
    "challenge is already covered in this build. Run `spool community list` to find an open one.";

#[derive(clap::Subcommand)]
pub enum Command {
    /// Show the challenges and coverage in this build. Runs offline.
    List {
        /// Show a compact table instead of JSON.
        #[arg(long)]
        table: bool,
        /// Include the goal and prompt of every challenge.
        #[arg(long, conflicts_with = "table")]
        all: bool,
    },
    /// Print a public task for a person or chat assistant. Never sends a message.
    Prompt { challenge: String },
    /// Run an isolated demo with the bundled local search worker.
    Demo {
        challenge: Option<String>,
        /// Save the portable case in a new file.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Create an offline pool or a mission for selected resources. Does not dispatch.
    Prepare {
        challenge: String,
        /// A fresh private directory.
        dir: PathBuf,
        /// Existing resources from --pool, including required readers.
        #[arg(long, value_delimiter = ',')]
        resource: Vec<String>,
        /// Allow an already covered challenge with the bundled offline worker only.
        #[arg(long, conflicts_with = "resource")]
        practice: bool,
        /// Maximum total units, including retries. The default is three.
        #[arg(long,default_value_t=3,value_parser=clap::value_parser!(u32).range(1..))]
        budget: u32,
    },
    /// Reproduce a numerical case and its control without running supplied code.
    Check {
        file: PathBuf,
        #[command(flatten)]
        output: Output,
    },
    /// Recheck one verified result and omit all private run metadata.
    Export {
        job: String,
        /// For a direct spool run, supply its original mission. Defaults to a queue job.
        #[arg(long)]
        mission: Option<PathBuf>,
        #[command(flatten)]
        output: Output,
    },
    #[command(hide = true)]
    Verify { challenge: String, contract: String },
    #[command(hide = true)]
    Search {
        challenge: String,
        #[arg(long)]
        probe: bool,
    },
}

#[derive(clap::Args)]
pub struct Output {
    /// Generate a Git diff for an uncovered challenge.
    #[arg(long)]
    patch: bool,
    /// Save the case or patch in a new file and print the portable case.
    #[arg(long)]
    out: Option<PathBuf>,
}

fn challenge(id: &str) -> Result<Challenge> {
    challenges()
        .find(|item| item.id() == id)
        .context("unknown community challenge. Run `spool community list` to see the IDs.")
}

/// The solved challenges with their numbers, and the open ones without.
type Catalog = BTreeMap<Challenge, Option<Numbers>>;

/// The case file. It holds what is solved. What is open follows from that.
fn render(catalog: &Catalog) -> String {
    let mut solved: Vec<_> = catalog
        .iter()
        .filter_map(|(c, v)| Some((c, (*v)?)))
        .collect();
    solved.sort_by_key(|(c, _)| c.position());
    use std::fmt::Write as _;
    let mut text = String::from("{\n");
    for (i, (c, values)) in solved.into_iter().enumerate() {
        if i != 0 {
            text.push_str(",\n");
        }
        write!(text, "  \"{}\": {values:?}", c.id()).unwrap();
    }
    text.push_str("\n}\n");
    text
}

fn parse(text: &str) -> Result<Catalog> {
    let solved: Map<Numbers> = serde_json::from_str(text)?;
    let data = offered(|c| solved.contains_key(&c.id()))
        .into_iter()
        .map(|c| (c, solved.get(&c.id()).copied()))
        .collect();
    // This also refuses a name that is unknown or not open yet.
    ensure!(
        render(&data) == text.replace("\r\n", "\n"),
        "invalid community case index"
    );
    Ok(data)
}

fn catalog() -> Result<Catalog> {
    parse(INCLUDED)
}

fn require_open(catalog: &Catalog, c: Challenge) -> Result<()> {
    match catalog.get(&c) {
        Some(None) => Ok(()),
        Some(_) => bail!(COVERED),
        None => bail!(
            "challenge opens when the smaller sizes are covered. Run `spool community list` to find an open one."
        ),
    }
}

fn list(table: bool, all: bool) -> Result<Value> {
    let data = catalog()?;
    let open = data.values().filter(|v| v.is_none()).count();
    if table {
        let mut out = io::stdout().lock();
        writeln!(out, "{open} open · {} covered\n", data.len() - open)?;
        writeln!(out, "{:<12} {:<10} CHALLENGE", "ID", "STATUS")?;
        for (covered, status) in [(false, "open"), (true, "covered")] {
            for (c, _) in data.iter().filter(|(_, v)| v.is_some() == covered) {
                writeln!(out, "{:<12} {:<10} {}", c.id(), status, c.title())?;
            }
        }
        if open != 0 {
            writeln!(out, "\nRead one task with `spool community prompt ID`.")?;
        }
        return Ok(Value::Null);
    }
    let rows: Vec<_> = if all {
        data.iter().map(|(c, v)| c.summary(v.is_some())).collect()
    } else {
        data.iter()
            .map(|(c, v)| {
                let status = if v.is_some() { "covered" } else { "open" };
                json!({"id": c.id(), "status": status, "title": c.title()})
            })
            .collect()
    };
    let mut report = json!({"version":1,"open":open,"covered":data.len()-open});
    if !all {
        report["more"] = json!("spool community prompt ID");
    }
    report["challenges"] = Value::Array(rows);
    Ok(report)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Packet {
    version: u8,
    challenge: String,
    values: Numbers,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    case_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    evidence: Option<Evidence>,
}

impl Packet {
    fn checked(c: Challenge, values: Numbers) -> Result<Self> {
        let evidence = c
            .replay(values)?
            .context("numbers do not meet the challenge")?;
        let mut record = Self {
            version: 1,
            challenge: c.id(),
            values,
            case_sha256: None,
            evidence: None,
        };
        record.case_sha256 = Some(hash(&record)?);
        record.evidence = Some(evidence);
        Ok(record)
    }

    fn inspect(file: &Path) -> Result<Self> {
        let meta = file.symlink_metadata().map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                anyhow::anyhow!("community case file not found")
            } else {
                anyhow::anyhow!("could not read community case file")
            }
        })?;
        ensure!(
            meta.is_file(),
            "expected a regular case file. Pass the file itself instead of a link or directory."
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            ensure!(
                meta.nlink() == 1,
                "case file has multiple hard links. Make a separate copy and check that copy."
            );
        }
        ensure!(
            meta.len() <= LIMIT,
            "case exceeds 4096 bytes. Remove extra whitespace and try again."
        );
        let mut input = Vec::new();
        let f = fs::File::open(file)
            .ok()
            .context("could not read community case file")?;
        f.take(LIMIT + 1)
            .read_to_end(&mut input)
            .ok()
            .context("could not read community case file")?;
        ensure!(
            input.len() as u64 <= LIMIT,
            "case exceeds 4096 bytes. Remove extra whitespace and try again."
        );
        // Some editors start a UTF-8 file with a byte order mark.
        let body = input.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&input);
        ensure!(
            !body.iter().all(u8::is_ascii_whitespace),
            "community case file is empty. Run `spool community list` to choose an ID, then `spool community prompt ID`; fill its JSON template, save it in the file, and retry."
        );
        let claims: Value = object(body).context("expected a community case object")?;
        ensure!(
            ["case_sha256", "evidence"]
                .iter()
                .all(|key| !claims.get(*key).is_some_and(Value::is_null)),
            "case digest or evidence disagrees with replay"
        );
        let submitted: Self = object(body).context("expected a community case object")?;
        ensure!(submitted.version == 1, "expected case version 1");
        ensure!(
            submitted.case_sha256.is_some() == submitted.evidence.is_some(),
            "provide both case_sha256 and evidence or omit both"
        );
        let c = challenge(&submitted.challenge)?;
        let actual = Self::checked(c, submitted.values)?;
        ensure!(
            (submitted.evidence.is_none() && submitted.case_sha256.is_none())
                || (submitted.case_sha256 == actual.case_sha256
                    && submitted.evidence == actual.evidence),
            "case digest or evidence disagrees with replay"
        );
        Ok(actual)
    }

    fn diff(&self) -> Result<Vec<u8>> {
        let mut data = catalog()?;
        let c = challenge(&self.challenge)?;
        require_open(&data, c)?;
        let before = Map::from([(CASES.into(), INCLUDED.replace("\r\n", "\n"))]);
        data.insert(c, Some(self.values));
        let after = Map::from([(CASES.into(), render(&data))]);
        patch::diff(&before, &after)
    }

    fn emit(self, Output { patch, out }: Output) -> Result<Value> {
        let record = serde_json::to_value(&self)?;
        let diff = if patch { Some(self.diff()?) } else { None };
        if let Some(path) = out {
            // Keep JSON and patch bytes independent of shell redirection and
            // platform encoding. A retry never overwrites a reviewed file.
            // Errors from tempfile can include private workspace paths.
            let mut tmp = tempfile::NamedTempFile::new_in(folder(&path))
                .ok()
                .context(OUTPUT_FAILED)?;
            if let Some(diff) = diff {
                tmp.as_file_mut()
                    .write_all(&diff)
                    .ok()
                    .context(OUTPUT_FAILED)?;
            } else {
                writeln!(tmp.as_file_mut(), "{record}")
                    .ok()
                    .context(OUTPUT_FAILED)?;
            }
            tmp.as_file().sync_all().ok().context(OUTPUT_FAILED)?;
            tmp.persist_noclobber(&path).map_err(|e| {
                if e.error.kind() == io::ErrorKind::AlreadyExists || path.symlink_metadata().is_ok()
                {
                    anyhow::anyhow!(OUTPUT_EXISTS)
                } else {
                    anyhow::anyhow!(OUTPUT_FAILED)
                }
            })?;
        } else if let Some(diff) = diff {
            io::stdout().lock().write_all(&diff)?;
            return Ok(Value::Null);
        }
        Ok(record)
    }
}

/// Where a new path goes. A bare name goes in the current directory.
fn folder(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

/// Whether `path` ends in a `.` segment, which `Path::file_name` and `Path::parent` strip.
fn current_dir_leaf(path: &Path) -> bool {
    path.to_string_lossy()
        .rsplit(std::path::is_separator)
        .find(|part| !part.is_empty())
        == Some(".")
}

fn filename(c: Challenge) -> String {
    format!("case-{}.json", c.id())
}

fn contract(c: Challenge) -> Result<String> {
    hash(&("community-pace-v1", c.id(), c.goal()))
}

fn numbers(data: &[u8]) -> Option<Numbers> {
    if data.len() > 128 {
        return None;
    }
    serde_json::from_slice(data).ok()
}

fn export(job: String, pool: &Path, mission: Option<PathBuf>) -> Result<Packet> {
    // Reuse Spool's locked, settled reconstruction, then require a single
    // known fixture and replay it. Only canonical numbers leave this function.
    // No path in a message. What someone types here is about to be shared.
    let path = pool.canonicalize().ok().context("cannot find the pool")?;
    ensure!(path.is_file(), "expected a pool file");
    let state = path.parent().unwrap().join(".spool");
    let edits: Map<String> = if let Some(file) = mission {
        let file = file
            .canonicalize()
            .ok()
            .context("cannot find the mission")?;
        ensure!(file.is_file(), "expected a mission file");
        let (before, after) = patch::verified(&state, &file, &job)?;
        ensure!(
            before.len() == 1 && before.values().all(|v| v == "[]\n"),
            "expected one fresh community fixture"
        );
        after
    } else {
        let mut result = queue::run(
            queue::Command::Patch {
                id: job,
                json: true,
            },
            &state,
            &path,
        )?;
        serde_json::from_value(result["edits"].take())?
    };
    ensure!(edits.len() == 1, "expected one community fixture");
    let (name, body) = edits.iter().next().unwrap();
    let c = name
        .strip_prefix("case-")
        .and_then(|id| id.strip_suffix(".json"))
        .and_then(|id| challenge(id).ok())
        .context("unrecognized community fixture")?;
    let values = numbers(body.as_bytes()).context("expected four small integers")?;
    Packet::checked(c, values)
}

fn verify(c: Challenge, expected: &str) -> Result<Value> {
    ensure!(contract(c)? == expected, "community challenge changed");
    let path = filename(c);
    let meta = match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(json!({"status":"failed"}));
        }
        Ok(meta) => meta,
        Err(_) => bail!("could not inspect community answer"),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        ensure!(
            !meta.file_type().is_socket(),
            "expected a regular case file"
        );
    }
    ensure!(meta.is_file(), "expected a regular case file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(meta.nlink() == 1, "expected a regular case file");
    }
    let valid = if meta.len() > 128 {
        false
    } else {
        // One byte over the limit is enough for `numbers` to refuse the file.
        let mut data = Vec::new();
        fs::File::open(&path)
            .ok()
            .context("could not read community answer")?
            .take(129)
            .read_to_end(&mut data)
            .ok()
            .context("could not read community answer")?;
        if let Some(values) = numbers(&data) {
            c.replay(values)?.is_some()
        } else {
            false
        }
    };
    Ok(json!({"status": if valid { "ok" } else { "failed" }}))
}

fn search(c: Challenge, probe: bool) -> Result<Value> {
    if probe {
        return Ok(
            json!({"version":1,"state":"available","evidence":"worker_ready","billing_class":"local"}),
        );
    }
    let mut input = Vec::new();
    io::stdin().take(8193).read_to_end(&mut input)?;
    ensure!(input.len() <= 8192, "expected a fresh community mission");
    let req = object::<Value>(&input).context("invalid community request")?;
    let name = filename(c);
    ensure!(
        req["version"] == 1
            && req["role"] == "writer"
            && req["writable"] == json!([name])
            && req["files"] == json!({&name:"[]\n"})
            && req["goal"] == c.goal(),
        "expected a fresh community mission"
    );
    Ok(json!({"brief":"Found a numerical example.",
        "edits":{name:format!("{:?}\n",c.example()?)}}))
}

struct Prepared {
    mission: Mission,
    path: PathBuf,
    pool: Pool,
    pool_path: PathBuf,
    offline: bool,
}

/// Whether nobody but the stand-in below works here.
pub(crate) fn practice(pool: &Pool) -> bool {
    pool.resources.values().all(|r| {
        r.command
            .get(1..3)
            .is_some_and(|c| c == ["community", "search"])
    })
}

// A directory we cannot create will never hold a mission. Check it before
// reading a pool, which grows every time a resource is added.
fn fresh(dir: &Path) -> Result<()> {
    let Some(name) = dir.file_name() else {
        bail!("choose a new directory for this challenge");
    };
    let parent = folder(dir);
    let leaf = parent.join(name).symlink_metadata();
    if current_dir_leaf(dir) || leaf.is_ok() {
        bail!("choose a new directory for this challenge");
    }
    match parent.metadata() {
        Ok(meta) if meta.is_dir() => {}
        Err(e)
            if e.kind() == io::ErrorKind::NotFound
                && !parent
                    .ancestors()
                    .any(|p| p.is_symlink() && p.metadata().is_err())
                && !parent.ancestors().any(|p| {
                    p.components().next_back() == Some(std::path::Component::ParentDir)
                        && !p.is_dir()
                }) =>
        {
            let mut anchor = parent;
            while !anchor.is_dir() {
                let next = folder(anchor);
                if next == anchor {
                    break;
                }
                anchor = next;
            }
            if let Err(e) = anchor.join(name).symlink_metadata() {
                ensure!(
                    e.kind() == io::ErrorKind::NotFound,
                    "choose a new directory for this challenge"
                );
            }
        }
        _ => bail!("cannot create the parent directory. Choose another path for the challenge."),
    }
    ensure!(
        leaf.is_err_and(|e| e.kind() == io::ErrorKind::NotFound),
        "choose a new directory for this challenge"
    );
    Ok(())
}

fn prepare(
    c: Challenge,
    dir: &Path,
    mut resources: Vec<String>,
    budget: u32,
    source: &Path,
) -> Result<Prepared> {
    fresh(dir)?;
    let offline = resources.is_empty();
    if offline {
        resources.push("search".into());
    }
    let keys: BTreeSet<_> = resources.iter().collect();
    ensure!(
        keys.first().is_some_and(|k| !k.is_empty()) && keys.len() == resources.len(),
        "select distinct, enabled resources from --pool"
    );
    let exe = std::env::current_exe()?;
    let pool: Pool = if offline {
        serde_json::from_value(json!({
            "version":1,"default":"local",
            "groups":{"local":{"billing":"local","slots":1,"limit":budget}},
            "resources":{"search":{"group":"local","units":1,"context_bytes":8192,"probe":true,
                "command":[exe,"community","search",c.id()]}},
            "actions":{"local":{"writer":"search"}}
        }))?
    } else {
        read(source)?
    };
    pool.validate()?;
    ensure!(
        keys.iter()
            .all(|k| pool.resources.get(*k).is_some_and(|r| !r.disabled)),
        "select distinct, enabled resources from --pool"
    );
    ensure!(
        pool.actions.values().any(|a| {
            a.readers
                .iter()
                .chain([&a.writer])
                .all(|k| keys.contains(k))
                && a.units(&pool) <= u64::from(budget)
        }),
        "no complete action fits these resources and budget"
    );
    let name = filename(c);
    let mission: Mission = serde_json::from_value(json!({
        "version":1, "family":"community-pace", "goal":c.goal(), "root":".",
        "files":[name], "writable":[name], "allow_resources":resources,
        "budget":budget, "attempts":3, "timeout_ms":150000,
        "verify":[exe,"community","verify",c.id(),contract(c)?],
        "verify_failure_line":json!({"status":"failed"}).to_string(),
        "verify_hints":{"boundary":"Use exactly four integers. Recalculate both sides of the change."}
    }))?;
    // Never reuse a directory, import a pool into the public record or copy
    // the contributor's account configuration into a generated mission.
    fs::create_dir_all(folder(dir))
        .ok()
        .context("cannot create the parent directory. Choose another path for the challenge.")?;
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(dir)
        .context("choose a new directory for this challenge")?;
    let root = dir.canonicalize()?;
    let pool_path = if offline {
        let path = root.join("pool.json");
        save(&path, &pool)?;
        path
    } else {
        source.canonicalize()?
    };
    let path = root.join("mission.json");
    fs::File::create_new(root.join(name))?.write_all(b"[]\n")?;
    save(&path, &mission)?;
    Ok(Prepared {
        mission,
        path,
        pool,
        pool_path,
        offline,
    })
}

fn demo(selected: Option<String>) -> Result<Packet> {
    let cases = catalog()?;
    let c = match selected {
        Some(id) => challenge(&id)?,
        None => {
            *cases
                .iter()
                .find(|(_, values)| values.is_none())
                .or_else(|| cases.iter().next())
                .context("empty community catalog")?
                .0
        }
    };
    // Errors from tempfile can include private workspace paths.
    let tmp = tempfile::tempdir()
        .ok()
        .context("could not create a temporary directory for the demo")?;
    let root = tmp.path().canonicalize()?.join("challenge");
    let task = prepare(c, &root, Vec::new(), 1, Path::new(""))?;
    let state = root.join(".spool");
    let engine = Engine {
        pool: &task.pool,
        state: &state,
        mission: &task.mission,
        permissions: &Permissions {
            live: true,
            ..Permissions::default()
        },
        files: task.mission.snapshot(&root)?,
        verifier: task.mission.verifier(&root)?,
        plans: Default::default(),
    };
    let choice = engine.choose(None, None, false)?;
    let record = engine.execute("demo", Some(choice))?;
    ensure!(
        record.status == "verified" && record.units == 1,
        "offline search did not verify"
    );
    let (_, edits) = patch::verified(&state, &task.path, "demo")?;
    let values = numbers(edits[&filename(c)].as_bytes()).context("invalid offline example")?;
    Packet::checked(c, values)
}

fn check_out(out: &Option<PathBuf>) -> Result<()> {
    if let Some(path) = out {
        match path.symlink_metadata() {
            Ok(_) => bail!(OUTPUT_EXISTS),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(_) => bail!(OUTPUT_FAILED),
        }
        // A trailing separator or `.` segment names a directory, so no file can be saved there.
        ensure!(
            !path.as_os_str().is_empty()
                && !path.to_string_lossy().ends_with(std::path::is_separator)
                && !current_dir_leaf(path)
                && folder(path).is_dir(),
            OUTPUT_FAILED
        );
    }
    Ok(())
}

pub fn run(command: Command, pool: &Path) -> Result<Value> {
    match command {
        Command::List { table, all } => list(table, all),
        Command::Prompt { challenge: id } => {
            writeln!(io::stdout().lock(), "{}", challenge(&id)?.prompt())?;
            Ok(Value::Null)
        }
        Command::Demo { challenge, out } => {
            // Skip the offline worker on a retry. The final persist still guards against races.
            check_out(&out)?;
            demo(challenge)?.emit(Output { patch: false, out })
        }
        Command::Prepare {
            challenge: id,
            dir,
            resource,
            practice,
            budget,
        } => {
            let c = challenge(&id)?;
            let cases = catalog()?;
            // Practice allows a covered challenge, not one that is still to open.
            if !practice || !cases.contains_key(&c) {
                require_open(&cases, c)?;
            }
            let task = prepare(c, &dir, resource, budget, pool)?;
            Ok(json!({
                "version":1,"status":"prepared","challenge":id,"offline":task.offline,"practice":practice,
                "job":format!("community-{id}"),"mission":task.path,"pool":task.pool_path,
                "budget":budget,"resources":task.mission.allow_resources,"goal":task.mission.goal
            }))
        }
        Command::Check { file, output } => {
            check_out(&output.out)?;
            Packet::inspect(&file)?.emit(output)
        }
        Command::Export {
            job,
            mission,
            output,
        } => {
            check_out(&output.out)?;
            export(job, pool, mission)?.emit(output)
        }
        Command::Verify {
            challenge: id,
            contract,
        } => verify(challenge(&id)?, &contract),
        Command::Search {
            challenge: id,
            probe,
        } => search(challenge(&id)?, probe),
    }
}
