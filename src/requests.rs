//! What people ask for in the places where they work: a comment on GitHub, a label in
//! Linear or Jira, a message in one channel of Slack. Each becomes a draft, made from a
//! mission that the owner wrote, and waits in the inbox until a person makes a job of
//! it. Whoever asks adds words to its goal and nothing else: no command, no file and no
//! check. Spool only reads there.
use crate::{
    contribute, queue,
    queue::improve::Hub,
    spec::read,
    store::{lock, save},
    team::bus::slack_next,
    transport, vault,
};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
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
    #[arg(long, global = true, default_value_t = 0, value_name = "SECONDS")]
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
        #[arg(long)]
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

#[derive(clap::Args)]
struct Labelled {
    /// Only issues with this label.
    #[arg(long)]
    label: String,
    /// Your mission for them. Its goal gets the title and the text of the issue.
    #[arg(long)]
    mission: PathBuf,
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

pub fn run(options: &Options, state: &Path) -> Result<Value> {
    let folder = state.join(FOLDER);
    fs::create_dir_all(&folder)?;
    // Python begins in the folder of the person, and what it writes belongs here.
    let folder = transport::for_git(&folder.canonicalize()?);
    let end = Instant::now() + Duration::from_secs(options.for_seconds);
    let ask = options.from.ask(&folder)?;
    let _alone = lock(&folder.join(format!(".{}.lock", ask.name)))?;
    if let Some((file, settings)) = &ask.settings {
        save(file, settings)?;
    }
    loop {
        let began = Instant::now();
        let out = ask.once();
        let over = || Instant::now() >= end || queue::ENDED.load(Ordering::Acquire) > 0;
        if over() {
            return out;
        }
        // The other side or the network can be gone for a while.
        match out {
            Err(error) => eprintln!("{error:#}"),
            // Whoever wrote that hears nothing, so this says it at least here.
            Ok(report) => {
                if let Some(missed) = missed(&report) {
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

impl Place {
    fn ask(&self, folder: &Path) -> Result<Ask> {
        let out = folder.to_str().context("expected a UTF-8 path")?;
        let tracker = |tool: &str, own: &[&str], with: &Labelled, key: (String, String)| {
            let mission = absolute(&with.mission)?;
            let shared = [
                ["--fetch", tool],
                ["--label", &with.label],
                ["--template", &mission],
                ["--out", out],
                ["--token-env", &key.0],
            ];
            Ok(Ask {
                name: format!("{tool}-{}", own[1].to_lowercase()),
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
                let place = format!("github-{}", repo.to_lowercase().replace('/', "-"));
                let mut missions = json!({});
                for (kind, path) in [("mention", mention), ("pull_request", pull_request)] {
                    if let Some(path) = path {
                        missions[kind] = absolute(path)?.into();
                    }
                }
                let file = folder.join(format!(".{place}.json"));
                let settings = json!({"repository":repo,"name":name,"limit":AT_ONCE,
                    "templates":missions,"drafts":out});
                let path = file.to_str().context("expected a UTF-8 path")?;
                Ok(Ask {
                    name: place,
                    script: GITHUB,
                    args: vec![path.into(), "--fetch".into()],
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
                args.extend(["--fetch".into(), "--state".into(), state.into()]);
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

impl Ask {
    fn once(&self) -> Result<Value> {
        let script = transport::with_runtime(self.script);
        let mut argv = vec![transport::PYTHON, "-I", "-S", "-B", "-X", "utf8", "-c"];
        argv.push(&script);
        argv.extend(self.args.iter().map(String::as_str));
        let mut child = Hub::command(&env::current_dir()?, &argv)?;
        child.envs(self.key.clone());
        let out = transport::run(child, b"", 600_000, 16 << 20)
            .context("there was no answer after ten minutes")?;
        let mut report: Value =
            transport::object(&out.stdout).context("Python 3.9 or later is required")?;
        if let Some(error) = report["error"].as_str() {
            bail!("{error}");
        }
        // Slack's reader has a word for each reason.
        if let Some(why) = report["state"]
            .as_str()
            .filter(|state| *state != "recorded")
        {
            let next = match why {
                "invalid_template" | "invalid_templates" => {
                    "The folder has to hold missions and no other JSON, each with a name such as fix.json."
                }
                "invalid_workspace" | "invalid_channel" | "invalid_person" => {
                    "IDs in Slack look like T0123456789, C0123456789 and U0123456789."
                }
                _ => slack_next(why),
            };
            bail!("{next} ({why})");
        }
        let new = report["written"].as_u64();
        let new = new.or_else(|| Some(report["drafts"].as_array()?.len() as u64));
        let summary = match new {
            _ if report["primed"] == true => {
                "Spool asks you about what comes from now on.".to_owned()
            }
            Some(0) | None => "Nobody asked for anything new.".to_owned(),
            Some(1) => "1 new request waits for you. `spool inbox` shows it.".to_owned(),
            Some(n) => format!("{n} new requests wait for you. `spool inbox` shows them."),
        };
        report["summary"] = match (new, missed(&report)) {
            (Some(0) | None, Some(missed)) => missed,
            (_, Some(missed)) => format!("{summary} {missed}"),
            (_, None) => summary,
        }
        .into();
        Ok(report)
    }
}

/// Messages that asked for something and cannot become a job.
fn missed(report: &Value) -> Option<String> {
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
    (!lines.is_empty()).then(|| lines.join(" "))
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
}

pub(crate) fn waiting(state: &Path) -> Vec<Draft> {
    let folder = state.join(FOLDER);
    let files = fs::read_dir(folder.join("from")).into_iter().flatten();
    let draft = |file: fs::DirEntry| {
        let name = file.file_name().into_string().ok()?;
        let id = name.strip_suffix(".json")?.to_lowercase();
        let at = file.metadata().and_then(|meta| meta.modified()).ok();
        let mission = folder.join(&name);
        let open = mission.is_file() && !state.join("queue/jobs").join(&id).exists();
        open.then_some(Draft {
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
            missed(&report).unwrap(),
            "A message asks for “fxi”, and no mission of yours has that name. \
             A message names a mission and says nothing more. \
             A message is too long for the goal of a mission."
        );
        assert_eq!(missed(&json!({"drafts":[], "refused":[]})), None);
    }
}
