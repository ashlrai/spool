//! What people ask for in the places where they work: a comment on GitHub, a label in
//! Linear or Jira, a message in one channel of Slack. Each becomes a draft, made from a
//! mission that the owner wrote, and waits in the inbox until a person makes a job of
//! it. Whoever asks adds words to its goal and nothing else: no command, no file and no
//! check. Spool only reads there.
use crate::{
    contribute, inbox, queue,
    queue::improve::Hub,
    spec::{Mission, digest, find, read},
    store::{lock, now, save},
    team::bus::slack_next,
    transport, vault,
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    env, fs,
    path::{Path, PathBuf},
    sync::atomic::Ordering,
    thread,
    time::{Duration, Instant, UNIX_EPOCH},
};

const FOLDER: &str = "requests";
const GITHUB: &str = include_str!("../adapters/github_requests.py");
const TRACKER: &str = include_str!("../adapters/tracker_tasks.py");
const SLACK: &str = include_str!("../adapters/slack_requests.py");
const SLACK_KEY: &str = "SPOOL_SLACK_TOKEN";
/// Slack lets most apps read a channel once a minute, and one look asks several times.
const PAUSE: Duration = Duration::from_secs(300);
/// More than this in one look is left for the next one.
const AT_ONCE: u8 = 16;

#[derive(clap::Args)]
pub struct Options {
    #[command(subcommand)]
    from: Place,
    /// Look again every five minutes for so long. `spool service start requests` keeps it going.
    #[arg(long, global = true, default_value_t = 0, value_name = "SECONDS", value_parser = clap::value_parser!(u64).range(0..=31_536_000))]
    for_seconds: u64,
}

#[derive(clap::Subcommand)]
enum Place {
    /// Comments of maintainers that mention Spool, and pull requests they open.
    Github {
        /// Your project on GitHub.
        #[arg(value_name = "PROJECT", value_parser = contribute::repository)]
        repo: String,
        /// Mission for a comment that mentions Spool. Its goal gets the words of the comment.
        #[arg(long, value_name = "MISSION", required_unless_present = "pull_request")]
        mention: Option<PathBuf>,
        /// Mission for a new pull request from the project itself, not from a fork.
        #[arg(long, value_name = "MISSION")]
        pull_request: Option<PathBuf>,
        /// The name that a comment has to mention.
        #[arg(long, default_value = "spool")]
        name: String,
    },
    /// Open issues of one Linear team that have a label.
    Linear {
        /// Key of the team, such as ENG.
        #[arg(long)]
        team: String,
        #[command(flatten)]
        with: Labelled,
        /// Name of the key for Linear, as a variable or in the vault.
        #[arg(long, default_value = "LINEAR_API_KEY")]
        key: String,
    },
    /// Open issues of one Jira project that have a label.
    Jira {
        /// Such as example.atlassian.net.
        #[arg(long, value_parser = host)]
        site: String,
        /// Key of the project, such as APP.
        #[arg(long)]
        project: String,
        /// The address you sign in to Jira with.
        #[arg(long)]
        email: String,
        #[command(flatten)]
        with: Labelled,
        /// Name of the key for Jira, as a variable or in the vault.
        #[arg(long, default_value = "JIRA_API_TOKEN")]
        key: String,
    },
    /// Messages in one Slack channel that mention Spool and name a mission.
    Slack {
        /// ID of the workspace. It starts with T.
        #[arg(long)]
        workspace: String,
        /// ID of the channel. It starts with C or G.
        #[arg(long)]
        channel: String,
        /// Member ID of somebody who may ask. Repeat for more.
        #[arg(long, required = true, value_delimiter = ',')]
        person: Vec<String>,
        /// Folder with your missions. `@Spool fix …` uses fix.json.
        #[arg(long, value_name = "FOLDER")]
        missions: PathBuf,
    },
}

/// The host of an address, as somebody copies it from a browser.
fn host(address: &str) -> Result<String> {
    let address = address.trim().to_lowercase();
    let host = address
        .split_once("://")
        .map_or(&*address, |(_, rest)| rest);
    Ok(host.split('/').next().unwrap_or_default().into())
}

#[derive(clap::Args)]
struct Labelled {
    /// Only issues with this label.
    #[arg(long)]
    label: String,
    /// Your mission for them. Its goal gets the title and the text of the issue.
    #[arg(long)]
    mission: PathBuf,
}

/// Whether a job can be made of this mission. Otherwise only the yes to a request would show it.
fn usable(path: &Path) -> Result<()> {
    let file = find(path)?;
    let parent = file.parent().context("missing parent")?;
    let mut mission: Mission = read(&file)?;
    // As `spool queue add` does, which takes a project beside the folder of the mission.
    mission.root = mission.home(parent)?;
    mission.snapshot(parent)?;
    mission.verifier(parent)?;
    Ok(())
}

/// How to ask once: the script, its arguments and the key it needs.
struct Ask {
    /// Nobody else asks the same place at the same time.
    name: String,
    script: &'static str,
    args: Vec<String>,
    key: Option<(String, String)>,
    /// The file that the script reads. Whoever holds the lock writes it.
    settings: Option<(PathBuf, Value)>,
}

/// An older Spool had one file for each project on GitHub, whatever a reader looked for there. One
/// that looks for the same goes on where that one was.
fn carry(old: &Path, file: &Path, settings: &Value) {
    let cursor = |file: &Path| file.with_extension("json.cursor");
    let looks_for = |settings: &Value| {
        let words = [&settings["repository"], &settings["name"]].map(|word| {
            let word = word.as_str().unwrap_or_default();
            word.to_lowercase()
        });
        let kinds = settings["templates"].as_object();
        (
            words,
            kinds.map(|kinds| kinds.keys().cloned().collect::<Vec<_>>()),
        )
    };
    let same = || read(old).is_ok_and(|old: Value| looks_for(&old) == looks_for(settings));
    if !cursor(file).exists() && same() {
        let _ = crate::store::rename(&cursor(old), &cursor(file));
    }
}

pub fn run(options: &Options, state: &Path) -> Result<Value> {
    let folder = state.join(FOLDER);
    fs::create_dir_all(&folder)?;
    // Python begins in the folder of the person, and what it writes belongs here.
    let folder = transport::for_git(&folder.canonicalize()?);
    let end = Instant::now() + Duration::from_secs(options.for_seconds);
    let ask = options.from.ask(&folder)?;
    options.from.usable()?;
    let _alone = lock(&folder.join(format!(".{}.lock", ask.name)))?;
    if let Some((file, settings)) = &ask.settings {
        if let Place::Github { repo, .. } = &options.from {
            let old = format!(".github-{}.json", repo.to_lowercase().replace('/', "-"));
            carry(&folder.join(old), file, settings);
        }
        save(file, settings)?;
    }
    let mut good = false;
    loop {
        let began = Instant::now();
        let out = ask.once(state).map_err(|error| options.from.refused(error));
        if let (Ok(report), Place::Github { repo, .. }) = (&out, &options.from)
            && let Some(why) = cut(report)
        {
            let (repo, at) = (repo.clone(), now());
            save(
                &folder.join(format!(".{}.gap", ask.name)),
                &Gap { repo, why, at },
            )?;
        }
        let over = || Instant::now() >= end || queue::ENDED.load(Ordering::Acquire) > 0;
        if over() {
            return out;
        }
        // Nobody reads what a kept one prints. It ends when a look fails and the last one did not
        // go well either, so that its status and the inbox say why. The service starts it again.
        if out.is_err() && !good && crate::service::kept() {
            return out;
        }
        good = out.is_ok();
        // The other side or the network can be gone for a while.
        match out {
            Err(error) => eprintln!("{error:#}"),
            // Whoever wrote that hears nothing, so this says it at least here.
            Ok(report) => {
                for missed in missed(&report) {
                    eprintln!("{missed}");
                }
            }
        }
        while !over() && began.elapsed() < PAUSE {
            thread::sleep(Duration::from_millis(200));
        }
    }
}

/// From the environment, or from the vault when Spool starts by itself.
fn key(name: &str, host: &str) -> Result<(String, String)> {
    let value = env::var(name).ok();
    let value = value.filter(|value| vault::real(value.as_ref()));
    let value = value.or_else(|| vault::variable(name));
    let value = value.with_context(|| {
        format!("there is no key called {name}. Keep it with: spool vault set {name} --for {host}")
    })?;
    Ok((name.into(), value))
}

fn absolute(path: &Path) -> Result<String> {
    let path = path
        .canonicalize()
        .with_context(|| format!("cannot find {}", path.display()))?;
    let path = transport::for_git(&path);
    Ok(path.to_str().context("expected a UTF-8 path")?.into())
}

const MISSIONS: &str =
    "The folder has to hold missions and no other JSON, each with a name such as fix.json.";

impl Place {
    /// A mistake in a mission is named before anybody asks for anything.
    fn usable(&self) -> Result<()> {
        let of = |path: &Path| {
            usable(path).with_context(|| format!("{} cannot become a job", path.display()))
        };
        match self {
            Self::Github {
                mention,
                pull_request,
                ..
            } => mention.iter().chain(pull_request).try_for_each(|m| of(m)),
            Self::Linear { with, .. } | Self::Jira { with, .. } => of(&with.mission),
            Self::Slack { missions, .. } => {
                let mut files: Vec<_> = fs::read_dir(missions)?
                    .flatten()
                    .map(|file| file.path())
                    .filter(|file| file.extension().is_some_and(|end| end == "json"))
                    .collect();
                files.sort();
                files.iter().try_for_each(|m| of(m)).context(MISSIONS)
            }
        }
    }

    /// What the number of a refusal means here and what to do. Spool never repeats the words of
    /// the other side, since the key can be in them.
    fn refused(&self, error: anyhow::Error) -> anyhow::Error {
        let (who, host, key, jira) = match self {
            Self::Linear { key, .. } => ("Linear", "api.linear.app", key, None),
            Self::Jira {
                site, project, key, ..
            } => ("Jira", &**site, key, Some(project)),
            _ => return error,
        };
        let said = error.to_string();
        let number = said.strip_prefix("fetch failed with HTTP ");
        let new = format!("Make a new one and keep it with: spool vault set {key} --for {host}");
        let why = match (number.and_then(|number| number.parse().ok()), jira) {
            (None, _) if said == "fetch failed" => format!(
                "{host} gives no answer. Look at the connection, and in a company at HTTPS_PROXY"
            ),
            (None, _) => return error,
            (Some(400), Some(project)) => format!(
                "Jira knows no project {project} that this account can see (HTTP 400). Look at \
                 --project and --email. The key {key} can have ended, too. {new}"
            ),
            (Some(404), Some(_)) => format!(
                "there is no Jira at {host} that Spool can read (HTTP 404). It reads Jira in the \
                 cloud of Atlassian, at an address such as example.atlassian.net"
            ),
            (Some(number @ (400 | 401)), _) => format!(
                "{who} does not accept the key {key} (HTTP {number}). It can have ended. {new}"
            ),
            (Some(403), _) => format!(
                "{who} does not let the key {key} read this (HTTP 403). Give its account the \
                 right to, or take the key of another one"
            ),
            (Some(429), _) => {
                format!("{who} asks for a pause (HTTP 429). Look again in some minutes")
            }
            (Some(number @ 500..), _) => {
                format!("{who} itself has trouble (HTTP {number}). Look again later")
            }
            (Some(number), _) => {
                format!("{who} gave an answer that Spool does not know (HTTP {number})")
            }
        };
        anyhow::anyhow!(why)
    }

    fn ask(&self, folder: &Path) -> Result<Ask> {
        let out = folder.to_str().context("expected a UTF-8 path")?;
        let jobs = folder.with_file_name("queue").join("jobs");
        let jobs = jobs.to_str().context("expected a UTF-8 path")?;
        let tracker = |tool: &str, own: &[&str], with: &Labelled, key: (String, String)| {
            let mission = absolute(&with.mission)?;
            // Several labels, sites and keys can go on side by side. The same label of the same
            // place cannot, whatever the mission and the address, as each look would undo what
            // the other did.
            let place = own.iter().take(4).copied();
            let place: Vec<_> = place.chain([with.label.trim(), &key.0]).collect();
            let place = digest(place.join(" ").to_lowercase().as_bytes());
            let shared = [
                ["--fetch", tool],
                ["--label", &with.label],
                ["--template", &mission],
                ["--out", out],
                ["--jobs", jobs],
                ["--token-env", &key.0],
            ];
            Ok(Ask {
                name: format!("{tool}-{}", &place[..12]),
                script: TRACKER,
                args: shared
                    .concat()
                    .iter()
                    .chain(own)
                    .map(ToString::to_string)
                    .collect(),
                key: Some(key),
                settings: None,
            })
        };
        match self {
            Self::Github {
                repo,
                mention,
                pull_request,
                name,
            } => {
                // Several can go on side by side for one project, and each has its own place in
                // the list of events.
                let (mut missions, mut place) = (json!({}), format!("{repo} {name}"));
                for (kind, path) in [("mention", mention), ("pull_request", pull_request)] {
                    if let Some(path) = path {
                        missions[kind] = absolute(path)?.into();
                        place += &format!(" {kind}");
                    }
                }
                let place = digest(place.to_lowercase().as_bytes());
                let place = format!("github-{}", &place[..12]);
                let file = folder.join(format!(".{place}.json"));
                let settings = json!({"repository":repo,"name":name,"limit":AT_ONCE,
                    "templates":missions,"drafts":out});
                let path = file.to_str().context("expected a UTF-8 path")?;
                Ok(Ask {
                    name: place,
                    script: GITHUB,
                    args: vec![path.into(), "--fetch".into(), "--waiting".into()],
                    key: None,
                    settings: Some((file, settings)),
                })
            }
            Self::Linear { team, with, key: k } => {
                tracker("linear", &["--team", team], with, key(k, "api.linear.app")?)
            }
            Self::Jira {
                site,
                project,
                email,
                with,
                key: k,
            } => {
                let own = ["--project", project, "--site", site, "--email", email];
                tracker("jira", &own, with, key(k, site)?)
            }
            Self::Slack {
                workspace,
                channel,
                person,
                missions,
            } => {
                let missions = absolute(missions)?;
                let own = [
                    ["--workspace", workspace],
                    ["--channel", channel],
                    ["--templates", &missions],
                    ["--drafts", out],
                ];
                let state = folder.join(format!(".slack-{channel}.json"));
                let state = state.to_str().context("expected a UTF-8 path")?;
                let mut args: Vec<_> = own.concat().iter().map(ToString::to_string).collect();
                args.extend(["--fetch".into(), "--waiting".into()]);
                args.extend(["--state".into(), state.into()]);
                args.extend(person.iter().flat_map(|id| ["--person".into(), id.clone()]));
                Ok(Ask {
                    name: format!("slack-{}", channel.to_lowercase()),
                    script: SLACK,
                    args,
                    key: Some(key(SLACK_KEY, "slack.com")?),
                    settings: None,
                })
            }
        }
    }
}

/// What Python runs. On Windows all of it has to fit into the command line.
fn code(script: &str) -> String {
    transport::uncommented(&transport::with_runtime(script))
}

impl Ask {
    fn once(&self, state: &Path) -> Result<Value> {
        let script = code(self.script);
        // Those without an answer follow the mission that they were made from.
        let gone = inbox::gone(state);
        let mut open = waiting(state);
        open.retain(|draft| !draft.declined(gone.iter()));
        let open: Vec<_> = open.iter().filter_map(|d| d.mission.file_name()).collect();
        let open = open.iter().map(|name| name.to_string_lossy());
        let open = json!(open.collect::<Vec<_>>()).to_string();
        let mut argv = vec![transport::PYTHON, "-I", "-S", "-B", "-X", "utf8", "-c"];
        argv.push(&script);
        argv.extend(self.args.iter().map(String::as_str));
        let mut child = Hub::command(&env::current_dir()?, &argv)?;
        child.envs(self.key.clone());
        let out = transport::run(child, open.as_bytes(), 600_000, 16 << 20)
            .context("there was no answer after ten minutes")?;
        let mut report: Value = transport::object(&out.stdout).context(
            "the program that looks there ended without an answer. It needs Python 3.9 or later",
        )?;
        if let Some(error) = report["error"].as_str() {
            bail!("{error}");
        }
        // Slack's reader has a word for each reason.
        if let Some(why) = report["state"]
            .as_str()
            .filter(|state| *state != "recorded")
        {
            let next = match why {
                "invalid_template" | "invalid_templates" => MISSIONS,
                "invalid_workspace" | "invalid_channel" | "invalid_person" => {
                    "IDs in Slack look like T0123456789, C0123456789 and U0123456789."
                }
                _ => slack_next(why),
            };
            bail!("{next} ({why})");
        }
        report["summary"] = summary(&report).into();
        Ok(report)
    }
}

/// A time in a project on GitHub that no look has seen. It stays for the inbox, since nobody reads
/// what a kept reader says.
#[derive(Serialize, Deserialize)]
pub(crate) struct Gap {
    pub(crate) repo: String,
    pub(crate) why: String,
    pub(crate) at: u64,
}

pub(crate) fn gaps(state: &Path) -> Vec<Gap> {
    let files = fs::read_dir(state.join(FOLDER)).into_iter().flatten();
    let paths = files.flatten().map(|file| file.path());
    let paths = paths.filter(|path| path.extension().is_some_and(|end| end == "gap"));
    let gaps = paths.filter_map(|path| read(&path).ok());
    gaps.filter(|gap: &Gap| gap.at + inbox::WEEK > now())
        .collect()
}

fn cut(report: &Value) -> Option<String> {
    let [from, to] = report["cut"].as_array()?.as_slice() else {
        return None;
    };
    Some(format!(
        "More happened than GitHub lists, which is the newest 300 events. Spool has not seen what \
         people asked for between {} and {}.",
        from.as_str()?,
        to.as_str()?
    ))
}

/// Messages that asked for something and cannot become a job.
fn missed(report: &Value) -> Vec<String> {
    let rows = |key: &str| report[key].as_array().into_iter().flatten();
    let mut lines: Vec<_> = rows("unknown_templates")
        .filter_map(|row| row["template"].as_str())
        .map(|name| format!("A message asks for “{name}”, and no mission of yours has that name."))
        .collect();
    lines.extend(rows("refused").map(|row| {
        let why = match row["why"].as_str() {
            Some("no_request") => "names a mission and says nothing more",
            _ => "is too long for the goal of a mission",
        };
        format!("A message {why}.")
    }));
    lines.extend(cut(report));
    lines
}

/// What a look came to, in words.
fn summary(report: &Value) -> String {
    if report["primed"] == true {
        return "Spool asks you about what comes from now on.".into();
    }
    let new = report["written"].as_u64();
    let new = new.or_else(|| Some(report["drafts"].as_array()?.len() as u64));
    let count = |name: &str| report[name].as_u64().unwrap_or(0);
    let mut says = vec![];
    match new.unwrap_or(0) {
        0 => {}
        1 => says.push("1 new request waits for you. `spool inbox` shows it.".into()),
        n => says.push(format!(
            "{n} new requests wait for you. `spool inbox` shows them."
        )),
    }
    match count("changed") {
        0 => {}
        1 => says.push("1 request changed with its issue or with your mission.".into()),
        n => says.push(format!(
            "{n} requests changed with their issues or with your mission."
        )),
    }
    match count("removed") {
        0 => {}
        1 => says.push("1 request is gone, because its issue is closed or lost the label.".into()),
        n => says.push(format!(
            "{n} requests are gone, because their issues are closed or lost the label."
        )),
    }
    let kept = report["kept"].as_array().map_or(&[][..], Vec::as_slice);
    if let Some(file) = kept.first().and_then(Value::as_str) {
        let which = match kept.len() {
            1 => format!("{file} no longer says what its issue says."),
            n => format!("{n} drafts no longer say what their issues say, such as {file}."),
        };
        says.push(format!(
            "{which} Spool leaves that, because you may have changed it. Delete the file, and \
             the next look asks you anew if the issue is still open."
        ));
    }
    says.extend(missed(report));
    if says.is_empty() {
        // Where nothing was found, what was there instead shows a wrong name.
        let note = report["note"].as_str();
        says.push(note.unwrap_or("Nobody asked for anything new.").into());
    }
    says.join(" ")
}

/// Something that somebody asked for, and that is no job yet.
#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct Draft {
    /// What its job is called.
    #[serde(skip)]
    pub id: String,
    #[serde(skip)]
    pub mission: PathBuf,
    #[serde(skip)]
    pub at: Option<u64>,
    /// Nobody, where a label says that it is meant.
    #[serde(alias = "sender")]
    pub by: String,
    #[serde(alias = "channel")]
    pub place: String,
    pub link: String,
    pub request: String,
    /// How many words the job gets besides these.
    pub more: usize,
    /// What the job gets of a pull request.
    pub note: String,
    /// Its issue said something else when somebody was asked first.
    edited: bool,
    draft_sha256: String,
}

impl Draft {
    /// What its question is called. A yes to one is none to other words.
    pub(crate) fn key(&self) -> String {
        match self.draft_sha256.get(..8).filter(|_| self.edited) {
            Some(words) => format!("{}-{words}", self.id),
            None => self.id.clone(),
        }
    }

    /// Whether somebody said no to it, also in other words.
    pub(crate) fn declined<'a>(&self, mut gone: impl Iterator<Item = &'a String>) -> bool {
        let asked = format!("request-{}", self.id);
        gone.any(|id| *id == asked || reworded(&asked, id))
    }
}

/// Whether this is the question of that request with other words.
pub(crate) fn reworded(asked: &str, id: &str) -> bool {
    let rest = id
        .strip_prefix(asked)
        .and_then(|rest| rest.strip_prefix('-'));
    rest.is_some_and(|rest| rest.len() == 8 && rest.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub(crate) fn waiting(state: &Path) -> Vec<Draft> {
    let mut all = drafts(state);
    all.retain(|draft| !state.join("queue/jobs").join(&draft.id).exists());
    all
}

/// All that somebody asked for, also what is a job already.
pub(crate) fn drafts(state: &Path) -> Vec<Draft> {
    let folder = state.join(FOLDER);
    let files = fs::read_dir(folder.join("from")).into_iter().flatten();
    let draft = |file: fs::DirEntry| {
        let name = file.file_name().into_string().ok()?;
        let id = name.strip_suffix(".json")?.to_lowercase();
        let at = file.metadata().and_then(|meta| meta.modified()).ok();
        let mission = folder.join(&name);
        let there = mission.is_file();
        there.then_some(Draft {
            id,
            mission,
            at: at.and_then(|at| Some(at.duration_since(UNIX_EPOCH).ok()?.as_secs())),
            ..read(&file.path()).ok()?
        })
    };
    let mut all: Vec<_> = files.flatten().filter_map(draft).collect();
    all.sort_by(|a, b| (a.at, &a.id).cmp(&(b.at, &b.id)));
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_look_fits_into_a_command_line_of_windows() {
        for script in [GITHUB, TRACKER, SLACK] {
            let code = code(script);
            // A quote takes two letters there. This leaves 2,000 of 32,767 for paths and names.
            let letters = code.encode_utf16().count() + code.matches('"').count();
            assert!(letters < 30_700, "{letters} {}", &script[..80]);
        }
    }

    #[test]
    fn what_spool_answers_itself_is_no_request() {
        for (name, words) in [
            ("OWN", contribute::AUTOMATIC),
            ("TAKING", queue::improve::TAKING),
        ] {
            assert!(
                GITHUB.contains(&format!("{name} = \"{words}\"\n")),
                "{words}"
            );
        }
    }

    #[test]
    fn a_message_that_can_become_no_job_is_named() {
        let report = json!({"drafts":[], "unknown_templates":[{"template":"fxi"}],
            "refused":[{"why":"no_request"},{"why":"too_long"}]});
        assert_eq!(
            missed(&report).join(" "),
            "A message asks for “fxi”, and no mission of yours has that name. \
             A message names a mission and says nothing more. \
             A message is too long for the goal of a mission."
        );
        assert!(missed(&json!({"drafts":[], "refused":[]})).is_empty());
    }
}
