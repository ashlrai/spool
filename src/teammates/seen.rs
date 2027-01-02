//! What Spool saw of an agent, and when.
use super::{DAY, Teammate, WEEK};
use crate::{accounts::Whose, queue::improve::Hub, store::now};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Something it did itself.
#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Sign {
    pub at: u64,
    pub what: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// What it waits for, in its own words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asks: Option<String>,
    /// Whether whoever left it chose the time, as with a commit.
    #[serde(skip)]
    pub chosen: bool,
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Seen {
    /// Whose signs these are. They say nothing about one that is declared otherwise.
    pub of: Teammate,
    #[serde(default)]
    pub last: Option<Sign>,
    /// When Spool first saw what a clock that is ahead put into the future, by that time.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub ahead: BTreeMap<u64, u64>,
    /// The pull requests and issues it works on.
    #[serde(default)]
    pub open: Vec<Value>,
    #[serde(default)]
    pub checked_at: Option<u64>,
    #[serde(default)]
    pub failed: Option<String>,
    /// Whether Spool could not read its answers in Messages, for whatever reason.
    #[serde(default, skip_serializing_if = "crate::spec::is_false")]
    pub closed: bool,
}

impl Seen {
    /// `looked` is the time of the look before this one.
    pub fn heard(&mut self, looked: u64, signs: impl IntoIterator<Item = Sign>) {
        let now = now();
        // Put the prior sign first so a newer observation from the same channel wins
        // same-second ties, while another channel's non-asking sign cannot hide a question.
        let prev = self.last.take();
        let prev_asked = prev
            .as_ref()
            .filter(|sign| sign.asks.is_some())
            .map(|sign| sign.what.clone());
        let mut signs: Vec<_> = prev.into_iter().chain(signs).collect();
        self.ahead.retain(|said, _| said + WEEK > now);
        for sign in signs.iter_mut().filter(|sign| sign.chosen) {
            if let Some(first) = self.ahead.get(&sign.at) {
                (sign.at, sign.chosen) = (*first, false);
            }
        }
        // Nobody knows whether it is older than a question that came since the last look,
        // and a person has to hear that.
        let early = |sign: &Sign| sign.chosen && sign.at > now;
        let others = signs.iter().filter(|sign| !early(sign));
        let newest = others.max_by_key(|sign| sign.at);
        let asked = newest.filter(|sign| sign.asks.is_some() && sign.at > looked);
        let first = asked.map_or(now, |sign| sign.at.min(now) - 1);
        for sign in &mut signs {
            if early(sign) {
                self.ahead.insert(sign.at, first);
                sign.at = first;
            }
            sign.at = sign.at.min(now);
        }
        self.last = signs
            .into_iter()
            .enumerate()
            .max_by_key(|(i, sign)| {
                let hidden = *i > 0
                    && sign.asks.is_none()
                    && prev_asked.as_deref().is_some_and(|what| what != sign.what);
                (sign.at, !hidden)
            })
            .map(|(_, sign)| sign);
        self.checked_at = Some(now);
        self.failed = None;
    }

    /// Verified is whoever left something in the last week. Nothing else counts.
    pub fn state(&self, at: u64) -> &'static str {
        let since = |age| self.last.as_ref().is_some_and(|sign| sign.at + age > at);
        match &self.last {
            _ if !since(WEEK) => "unseen",
            Some(sign) if sign.asks.is_some() => "waits",
            _ if !self.open.is_empty() && since(DAY) => "working",
            _ => "idle",
        }
    }

    /// It left a sign once, and none for a day. One that never reported is not this.
    pub fn quiet(&self, at: u64) -> bool {
        self.last.as_ref().is_some_and(|sign| sign.at + DAY <= at)
    }
}

/// The page of a project, where GitHub said that it is. A company can have GitHub on a host of
/// its own, and `gh` asks that one.
pub(super) fn page(project: &str, said: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b".-".contains(&b);
    let own = said
        .strip_prefix("https://")
        .and_then(|rest| rest.split_once('/'));
    match own.filter(|(_, name)| name.eq_ignore_ascii_case(project)) {
        Some((host, _)) if host.bytes().all(plain) => format!("https://{host}/{project}"),
        _ => format!("https://github.com/{project}"),
    }
}

/// The same, where nobody has asked GitHub about the project yet.
pub(super) fn page_of(project: &str) -> String {
    let path = format!("repos/{project}");
    let ask = ["gh", "api", &path, "--jq", ".html_url"];
    let said = Hub::call(Whose::Project(project), &ask, &[]).ok();
    let said = said.filter(|out| out.success).map(|out| out.stdout);
    page(
        project,
        String::from_utf8_lossy(&said.unwrap_or_default()).trim(),
    )
}
