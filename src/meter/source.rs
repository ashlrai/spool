//! One call of a usage source. It brings a reading, or says why there is none.
use super::*;
use crate::transport;

/// How a source says that it only took too long.
const LATE: i32 = 75;

/// What a source prints in place of a reading, for the person. Nothing else it
/// writes is shown, because that can quote something private.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Refusal {
    version: u8,
    reason: String,
}

pub(super) fn refusal(bytes: &[u8]) -> Option<String> {
    let said: Refusal = parse(bytes).ok()?;
    (said.version == 1).then_some(said.reason)
}

const NO_REASON: &str = "It did not say why. See who is signed in with spool access --refresh, \
                         or run its command from pool.json yourself.";

pub(super) struct Missed {
    /// It only took too long, which says nothing about the account.
    pub(super) late: bool,
    pub(super) why: String,
}

impl From<anyhow::Error> for Missed {
    fn from(error: anyhow::Error) -> Self {
        Self {
            late: false,
            why: format!("{error:#}"),
        }
    }
}

pub(super) fn fetch(c: &Collector, limit: Duration) -> Result<Collected, Missed> {
    if let Some(variable) = transport::unnamed_account(&c.env, &c.command) {
        return Err(anyhow::anyhow!("{}.", transport::name_account(variable)).into());
    }
    crate::kit::stays(&c.command)?;
    let wd = tempfile::tempdir_in(crate::storage::temp()).context("make a temporary folder")?;
    let (start, began) = (now(), Instant::now());
    let ms = limit.as_millis() as u64;
    let result = match transport::reader(&c.command, wd.path(), ms, MAX_BYTES, &c.env) {
        Err(_) if began.elapsed() >= limit => {
            let why = format!(
                "It did not answer in {} seconds. Try again, or run its command from pool.json \
                 yourself.",
                limit.as_secs()
            );
            return Err(Missed { late: true, why });
        }
        result => result?,
    };
    if !result.success {
        return Err(Missed {
            late: result.code == Some(LATE),
            why: refusal(&result.stdout).unwrap_or_else(|| NO_REASON.into()),
        });
    }
    // A network that wants a sign-in, or a proxy, answers every program with its own page.
    if result.stdout.trim_ascii_start().starts_with(b"<") {
        let why = "It printed a web page in place of a reading. Networks that want a sign-in \
                   first answer like that. Open a page in a browser here and see.";
        return Err(anyhow::anyhow!(why).into());
    }
    let mut sample: Collected = parse(&result.stdout)?;
    sample.validate(c, start)?;
    let lists = sample.models.into_iter();
    let name = |tool: String| crate::sign_ins::list(&c.command, &c.env, &tool);
    sample.models = lists.map(|(tool, list)| (name(tool), list)).collect();
    Ok(sample)
}
