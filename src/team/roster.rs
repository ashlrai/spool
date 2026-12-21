use super::*;
use crate::transport;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Member {
    id: String,
    kind: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Roster {
    version: u8,
    pub state: String,
    pub observed_at: u64,
    source: String,
    hierarchy: String,
    members: Vec<Member>,
    links: Vec<Value>,
    truncated: bool,
}
pub(super) fn opaque(id: &str) -> bool {
    id.strip_prefix("gb-").is_some_and(|s| {
        s.len() == 32
            && s.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    })
}
impl Roster {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.version == 1
                && self.observed_at > 0
                && self.source == "accessibility"
                && matches!(
                    self.state.as_str(),
                    "ok" | "partial"
                        | "not_running"
                        | "permission_unavailable"
                        | "not_visible"
                        | "unsupported"
                        | "failed"
                )
                && (self.state != "ok" || !self.truncated)
                && self.hierarchy == "unknown"
                && self.links.is_empty()
                && self.members.is_empty() != matches!(self.state.as_str(), "ok" | "partial")
                && self.members.len() <= 256
                && self
                    .members
                    .iter()
                    .all(|m| m.kind == "agent" && opaque(&m.id))
                && self.members.windows(2).all(|p| p[0].id < p[1].id),
            "invalid Grok Bot roster"
        );
        Ok(())
    }
    pub fn metadata(&self) -> Value {
        json!({"observed_at":self.observed_at,"state":self.state,"hierarchy":self.hierarchy,
            "members":self.members.len(),"links":0,"truncated":self.truncated})
    }
    pub fn contains(&self, id: &str) -> bool {
        self.members.iter().any(|m| m.id == id)
    }
    pub fn merge(self, team: &mut Team) -> Result<bool> {
        ensure!(
            now().abs_diff(self.observed_at) <= 30
                && team
                    .roster
                    .as_ref()
                    .is_none_or(|r| r.observed_at <= self.observed_at),
            "stale roster observation"
        );
        self.validate()?;
        // An incomplete or collapsed sidebar cannot revoke a teammate, nor
        // can it create links, change grants, or overwrite a curated role.
        for member in &self.members {
            team.agents
                .entry(member.id.clone())
                .or_insert_with(|| Agent {
                    id: member.id.clone(),
                    role: "agent".into(),
                    provider: "grok".into(),
                    channel: "grok-bot".into(),
                    parent: None,
                    worker: None,
                });
        }
        team.roster = Some(self);
        Ok(true)
    }
}

pub(super) fn observe() -> Result<Roster> {
    ensure!(
        cfg!(target_os = "macos"),
        "the sidebar reader requires macOS"
    );
    let dir = tempfile::tempdir()?;
    let check = transport::invoke(
        &["/usr/bin/xcode-select".into(), "--print-path".into()],
        dir.path(),
        &[],
        2_000,
        4096,
        &[],
    )?;
    ensure!(check.success, "Swift unavailable");
    let out = transport::invoke(
        &["/usr/bin/swift".into(), "-".into()],
        dir.path(),
        include_bytes!("../../adapters/grokbot.swift"),
        35_000,
        65536,
        &["HOME".into(), "TMPDIR".into()],
    )?;
    ensure!(out.success, "Grok Bot inventory unavailable");
    transport::object(&out.stdout).context("invalid Grok Bot roster")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roster_cannot_widen_its_schema() {
        let mut v = json!({"version":1,"observed_at":now(),"state":"partial","source":"accessibility",
            "hierarchy":"unknown","links":[],"members":[{"id":"gb-0123456789abcdef0123456789abcdef","kind":"agent"}],"truncated":true});
        let ok = |v: &Value| {
            serde_json::from_value::<Roster>(v.clone()).is_ok_and(|r| r.validate().is_ok())
        };
        assert!(ok(&v));
        for (key, replacement) in [
            ("links", json!([{}])),
            ("source", json!("browser")),
            ("hierarchy", json!("confirmed")),
            ("messages", json!([])),
            ("state", json!("ok")),
        ] {
            let mut bad = v.clone();
            bad[key] = replacement;
            assert!(!ok(&bad));
        }
        v["members"][0]["id"] = json!("private");
        assert!(!ok(&v));
    }
}
