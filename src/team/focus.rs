//! Bind one operator-selected local message to an explicit leader turn.
//! Only the projected item crosses the worker boundary. Checksums and
//! the team revision belong to the private checkpoint.
use super::*;
use std::fs::File;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Focus {
    id: String,
    revision: u64,
    sha256: String,
    pool_sha256: String,
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Focused {
    pub item: Value,
    provenance: String,
}

impl Focus {
    fn read_lock(pool: &Pool, state: &Path) -> Result<File> {
        let dir = state::directory(state, pool, false)?;
        ensure!(dir.is_dir(), "team is not initialized for this pool");
        let path = dir.join("team.lock");
        let meta = path
            .symlink_metadata()
            .context("cannot read team.lock, restore it in the team folder and retry")?;
        ensure!(meta.is_file(), "invalid team lock");
        let file = File::open(path)?;
        // Mailbox edits are brief. Callers revalidate the message once locked.
        let mut tries = 0;
        while let Err(error) = crate::store::share(&file) {
            if tries == 500 {
                return Err(error).context("team is being edited, review again");
            }
            tries += 1;
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        Ok(file)
    }

    // Option alone would also accept explicit null; deriving Deserialize
    // on a nested struct permits arrays. Require exactly one named map.
    pub fn parse<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> std::result::Result<Option<Self>, D::Error> {
        let fields = crate::spec::unique_map::<D, Value>(d)?;
        serde_json::from_value(Value::Object(fields.into_iter().collect()))
            .map(Some)
            .map_err(serde::de::Error::custom)
    }

    pub fn freeze(
        &self,
        pool: &Pool,
        state: &Path,
        writers: &[String],
        query: &str,
    ) -> Result<(Focused, Value)> {
        ensure!(
            self.pool_sha256 == hash(pool)?,
            "pool changed, review the selected team message again"
        );
        let (_guard, team, selected) = self.select(pool, state, writers, true, true)?;
        let packet = team.leader_packet(query, now(), 6144, context::Audience::FocusedLeader)?;
        Ok((selected, packet))
    }

    pub fn recheck(
        &self,
        pool: &Pool,
        state: &Path,
        writers: &[String],
        saved: &Focused,
        fresh: bool,
    ) -> Result<File> {
        let (guard, _, focused) = self.select(pool, state, writers, fresh, false)?;
        ensure!(focused == *saved, "selected team message changed");
        Ok(guard)
    }

    // The returned lock keeps the team unchanged while the caller uses it.
    fn select(
        &self,
        pool: &Pool,
        state: &Path,
        writers: &[String],
        fresh: bool,
        confirm: bool,
    ) -> Result<(File, Team, Focused)> {
        let guard = Self::read_lock(pool, state)?;
        let team = get(pool, state)?;
        ensure!(
            self.pool_sha256 == team.pool_sha256
                && self.revision > 0
                && self.revision <= team.revision
                && (!fresh || self.revision == team.revision)
                && team.shares_with(writers),
            "team or sharing changed, review this message again"
        );
        let msg = team
            .messages
            .get(&self.id)
            .context("unknown focus message")?;
        ensure!(
            msg.relay.is_none() && digest(msg.text.as_bytes()) == self.sha256,
            "review a pending local message"
        );
        let author = team.agent(&msg.from)?;
        let mcp = author.channel == "mcp" && author.worker.is_none();
        match msg.to.as_str() {
            LEADER => ensure!(
                msg.from == OPERATOR || mcp || author.worker.is_some(),
                "select a local leader handoff"
            ),
            OPERATOR => {
                ensure!(msg.reply_to.is_some(), "select a teammate reply");
                ensure!(
                    mcp || msg.receipt.is_some(),
                    "select a local MCP or verified worker reply"
                );
            }
            _ => anyhow::bail!("message is outside the leader or operator inbox"),
        }

        // A local draft in reply to an external message is still part of
        // that external thread. An MCP answer to a reviewed relay is the
        // exception. It carries a warning, never the forwarded body.
        let mut chain = Vec::new();
        let mut current = Some(&self.id);
        let mut external_copy = false;
        while let Some(id) = current {
            let row = &team.messages[id];
            // Parent acknowledgments can advance without changing authorship.
            chain.push((
                id,
                &row.from,
                &row.to,
                row.at,
                &row.text,
                &row.receipt,
                &row.relay,
            ));
            ensure!(
                chain[..chain.len() - 1]
                    .iter()
                    .all(|(prev, ..)| *prev != id)
                    && !id.starts_with("inbound-")
                    && !team.bus.outgoing(id),
                "cannot focus an external thread, select a local message"
            );
            if row.relay.is_some() {
                ensure!(mcp && msg.to == OPERATOR, "invalid relay reply");
                external_copy = true;
            }
            current = row.reply_to.as_ref();
        }
        // Each lookup reads the disk, so only a thread that passed gets them.
        let queue = crate::queue::Queue::new(state);
        for (id, ..) in &chain {
            ensure!(
                !team.promoted.contains_key(*id)
                    && !queue.has_job(&promote::job_id(&team.pool_sha256, id))?,
                "cannot focus an external thread or linked job"
            );
        }
        ensure!(
            msg.acknowledged_at.is_none(),
            "message {} was already acknowledged, select a pending one or ask {} to resend",
            self.id,
            msg.from
        );
        // Confirming a receipt rereads its saved run, so do it only once on
        // freeze for a reply that passed every other check.
        if let (true, OPERATOR, Some(receipt), Some(parent)) =
            (confirm, msg.to.as_str(), &msg.receipt, &msg.reply_to)
        {
            let worker = author.worker.as_deref().context("unbound worker reply")?;
            receipt.confirm(pool, state, &team.messages[parent], worker, msg)?;
        }
        let mut item = json!({"id":self.id,"from":msg.from,"to":msg.to,"at":msg.at,
            "text":msg.text,"untrusted":true});
        if let Some(parent) = &msg.reply_to {
            item["reply_to"] = json!(parent);
        }
        if external_copy {
            item["reply_to_external_copy"] = json!(true);
        }
        let provenance = hash(&(
            "lead-focus-v1",
            &team.pool_sha256,
            &author.channel,
            &author.provider,
            &author.worker,
            chain,
        ))?;
        Ok((guard, team, Focused { item, provenance }))
    }
}
