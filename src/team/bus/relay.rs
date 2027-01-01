//! Forward one reviewed Slack reply to a local MCP inbox. The copy is
//! external text even though the operator authorized its local delivery.
use super::*;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::team) struct Relay {
    source: String,
    root: String,
    reviewed_revision: u64,
    expect: String,
}

pub(in crate::team) fn reserved(id: &str) -> bool {
    id.strip_prefix("relay-").is_some_and(|tail| {
        tail.len() == 48
            && tail
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    })
}

fn copy_id(team: &Team, source: &str, agent: &str) -> Result<String> {
    let digest = hash(&("slack-relay-id-v1", &team.pool_sha256, source, agent))?;
    Ok(format!("relay-{}", &digest[..48]))
}

fn eligible(agent: &Agent, original: &Message) -> bool {
    agent.channel == "mcp"
        && agent.worker.is_none()
        && !matches!(agent.id.as_str(), OPERATOR | LEADER)
        && agent.id != original.from
}

// The revision catches profile edits between preview and approval. Bind the
// durable receipt to immutable identity fields so later role edits remain safe.
fn approval(
    team: &Team,
    revision: u64,
    source: &str,
    thread: &delivery::Parent<'_>,
    original: &Message,
    member: &Agent,
) -> Result<String> {
    hash(&(
        "slack-relay-v1",
        &team.pool_sha256,
        revision,
        source,
        thread.local,
        thread.remote,
        original.at,
        &original.from,
        &original.text,
        &member.id,
        &member.provider,
    ))
}

impl Relay {
    pub(in crate::team) fn source(&self) -> &str {
        &self.source
    }

    pub(super) fn of(&self, source: &str) -> bool {
        self.source == source
    }

    pub(in crate::team) fn metadata(&self) -> Value {
        json!({"transport":"slack","source":self.source,"root":self.root,"untrusted":true})
    }

    pub(in crate::team) fn valid(&self, team: &Team, id: &str, copy: &Message) -> bool {
        // A later sharing revocation stops reads. It must not invalidate saved mail.
        let Ok((original, thread)) = delivery::confirmed_inbound(team, &self.source) else {
            return false;
        };
        let Some(member) = team.agents.get(&copy.to) else {
            return false;
        };
        self.root == thread.local
            && thread.transport == "slack"
            && (1..team.revision).contains(&self.reviewed_revision)
            && copy.from == OPERATOR
            && copy.at >= original.at
            && copy.text == original.text
            && copy.reply_to.is_none()
            && copy.receipt.is_none()
            && eligible(member, original)
            && copy_id(team, &self.source, &copy.to).is_ok_and(|expected| id == expected)
            && approval(
                team,
                self.reviewed_revision,
                &self.source,
                &thread,
                original,
                member,
            )
            .is_ok_and(|digest| digest == self.expect)
    }
}

struct Review<'a> {
    id: String,
    root: &'a str,
    original: &'a Message,
    expect: String,
    existing: bool,
}

fn review<'a>(team: &'a Team, revision: u64, source: &str, agent: &str) -> Result<Review<'a>> {
    let member = team
        .agent(agent)
        .with_context(|| format!("{agent} is not a team member, see team status"))?;
    let (original, thread) = delivery::confirmed_inbound(team, source)
        .ok()
        .filter(|(_, thread)| thread.transport == "slack")
        .with_context(|| {
            format!("{source} is not a confirmed Slack reply, see team inbox --agent operator")
        })?;
    ensure!(
        eligible(member, original),
        "{agent} cannot take relays, pick or import another mcp member without a worker"
    );
    let id = copy_id(team, source, agent)?;
    let existing = team.messages.get(&id);
    // An identical retry must survive the commit itself, later acknowledgments
    // and unrelated mailbox changes. A fresh copy needs the reviewed revision.
    let expect = if let Some(m) = existing {
        let relay = m.relay.as_ref().context("relay ID already used")?;
        ensure!(relay.source == source && m.to == agent, "conflicting relay");
        relay.expect.clone()
    } else {
        approval(team, revision, source, &thread, original, member)?
    };
    Ok(Review {
        id,
        root: thread.local,
        original,
        expect,
        existing: existing.is_some(),
    })
}

pub(super) fn run(
    pool: &Pool,
    state: &Path,
    source: &str,
    agent: &str,
    expect: Option<&str>,
) -> Result<Value> {
    let Some(expected) = expect else {
        let team = get(pool, state)?;
        let r = review(&team, team.revision, source, agent)?;
        return Ok(
            json!({"source":source,"root":r.root,"agent":agent,"text":r.original.text,"expect":r.expect}),
        );
    };
    let mut receipt = Value::Null;
    edit(pool, state, None, |team| {
        let revision = team.revision - 1;
        let r = review(team, revision, source, agent)?;
        ensure!(
            r.expect == expected,
            "{}",
            if r.existing {
                format!(
                    "this Slack reply was already relayed to {agent} as {} under another approval, see team read --kind message --id {}",
                    r.id, r.id
                )
            } else {
                "relay changed, review this Slack reply again by running this without --expect"
                    .into()
            }
        );
        receipt = json!({"id":r.id,"source":source,"root":r.root,"agent":agent,
            "state":if r.existing {"existing"} else {"queued"}});
        if r.existing {
            return Ok(false);
        }
        let copy = Message {
            from: OPERATOR.into(),
            to: agent.into(),
            // The clock may step back after the reply arrived.
            at: now().max(r.original.at),
            acknowledged_at: None,
            reply_to: None,
            text: r.original.text.clone(),
            receipt: None,
            relay: Some(Relay {
                source: source.into(),
                root: r.root.into(),
                reviewed_revision: revision,
                expect: r.expect,
            }),
        };
        team.messages.insert(r.id, copy);
        Ok(true)
    })?;
    Ok(receipt)
}
