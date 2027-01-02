use super::*;
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
};

pub(super) enum Audience {
    Worker,
    Leader,
    FocusedLeader,
}

pub(super) struct Contribution {
    pub id: String,
    pub author: String,
    pub source: String,
    pub text: String,
    pub expires_at: Option<u64>,
    pub expect: Option<String>,
}

/// Whether the writing of this letter has no space between words, as Chinese, Japanese, Thai,
/// Lao, Burmese and Khmer. Korean has spaces, but what is said of a word hangs on to it.
fn runs_on(c: char) -> bool {
    matches!(c,
        '\u{e00}'..='\u{eff}' | '\u{1000}'..='\u{109f}' | '\u{1780}'..='\u{17ff}'
        | '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}'
        | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{3ffff}')
}

/// What a question and a note can have in common: each word, or each two letters in a row where
/// nobody can see a word. Two of Hiragana are mostly the end of some other word.
fn tokens(s: &str, most: usize) -> BTreeSet<String> {
    let ending = |c: &char| ('\u{3040}'..='\u{309f}').contains(c);
    let words = s.split(|c: char| !c.is_alphanumeric()).flat_map(|word| {
        let letters: Vec<_> = word.chars().collect();
        let parts = letters.chunk_by(|a, b| runs_on(*a) == runs_on(*b));
        let parts = parts.flat_map(|part| {
            let size = if runs_on(part[0]) { 2 } else { part.len() };
            part.windows(size.min(part.len()))
        });
        let parts = parts.filter(|part| !part.iter().all(ending));
        parts.map(String::from_iter).collect::<Vec<_>>()
    });
    words
        .filter(|s| s.len() >= 3)
        .take(most)
        .map(|s| s.to_lowercase())
        .collect()
}

impl Team {
    pub fn remember(&mut self, c: Contribution, at: u64) -> Result<bool> {
        let Contribution {
            id,
            author,
            source,
            text,
            expect,
            mut expires_at,
        } = c;
        self.agent(&author)?;
        ensure!(
            key(&id) && text_ok(&text) && expires_at.is_none_or(|t| t > at),
            "invalid memory id, text or expiry"
        );
        if let Some(old) = self.memories.get(&id) {
            ensure!(
                old.active(at),
                "expired memory, forget it before replacing it"
            );
            expires_at = expires_at.or(old.expires_at);
            ensure!(
                author == OPERATOR || old.author == author,
                "only the author or operator may revise a memory"
            );
            let current = digest(old.text.as_bytes());
            if old.author == author
                && old.text == text
                && old.expires_at == expires_at
                && old.source == source
                && expect.as_deref().is_none_or(|e| e == current.as_str())
            {
                return Ok(false);
            }
            ensure!(
                expect.as_deref() == Some(current.as_str()),
                "memory changed (current digest {current}), run `spool team read --kind memory --id {id}` and supply the current digest to update it"
            );
        } else {
            ensure!(expect.is_none(), "expected memory is missing");
        }
        ensure!(
            !state::reorders(&text),
            "memory text contains hidden direction overrides"
        );
        self.memories.insert(
            id,
            Memory {
                author,
                source,
                project: None,
                revision: self.revision,
                updated_at: at,
                expires_at,
                text,
            },
        );
        Ok(true)
    }

    pub fn send(
        &mut self,
        id: String,
        from: String,
        to: String,
        reply_to: Option<String>,
        text: String,
        mut at: u64,
    ) -> Result<bool> {
        ensure!(
            !id.starts_with("reply-") && !id.starts_with("inbound-") && !bus::relay::reserved(&id),
            "Spool keeps message IDs that begin with reply- or inbound-, and relay-<digest>, for itself, choose another one"
        );
        self.agent(&from)?;
        self.agent(&to)?;
        ensure!(
            self.agents.contains_key(&to) && to != from && key(&id) && text_ok(&text),
            "invalid handoff"
        );
        if let Some(prev) = self.messages.get(&id) {
            ensure!(
                prev.from == from
                    && prev.to == to
                    && prev.text == text
                    && prev.reply_to == reply_to,
                "message ID already used with different fields; run `spool team read --kind message --id {id}` to inspect it, then choose a different ID"
            );
            return Ok(false);
        }
        if let Some(parent) = &reply_to {
            let parent = self
                .messages
                .get(parent)
                .filter(|p| p.from == to && p.to == from)
                .context("wrong reply thread")?;
            // The clock may have moved back since the parent was sent.
            at = at.max(parent.at);
        }
        ensure!(
            !state::reorders(&text),
            "message text contains hidden direction overrides"
        );
        let msg = Message {
            from,
            to,
            reply_to,
            at,
            acknowledged_at: None,
            text,
            receipt: None,
            relay: None,
        };
        bus::can_go_out(self, &msg)?;
        self.messages.insert(id, msg);
        Ok(true)
    }
    pub fn ack(&mut self, agent: &str, id: &str, at: u64) -> Result<bool> {
        self.agent(agent)?;
        let msg = self.messages.get_mut(id).context("unknown message")?;
        ensure!(
            msg.to == agent,
            "only the recipient can acknowledge this message"
        );
        if msg.acknowledged_at.is_some() {
            return Ok(false);
        }
        // The clock may have moved back since the message was sent.
        msg.acknowledged_at = Some(at.max(msg.at));
        Ok(true)
    }
    fn pending(&self, actor: &str) -> Vec<(&String, &Message)> {
        self.bus
            .ordered(&self.messages)
            .into_iter()
            .filter(|(_, m)| m.to == actor && m.acknowledged_at.is_none())
            .collect()
    }

    /// Messages that were done so many seconds ago. One stays while another one that stays
    /// answers it or is a copy of it, or while a job knows it. What went out through a channel
    /// stays, because its thread hangs on it. Of what came back the channel keeps the ID.
    pub fn done(&self, seconds: u64, now: u64) -> BTreeSet<String> {
        let done = |id: &str, m: &Message| {
            m.acknowledged_at
                .is_some_and(|at| crate::store::went_by(at, seconds, now))
                && !self.bus.outgoing(id)
                && !self.promoted.contains_key(id)
        };
        let all = self.messages.iter();
        let mut out: BTreeSet<String> = all
            .clone()
            .filter(|(id, m)| done(id, m))
            .map(|(id, _)| id.clone())
            .collect();
        loop {
            let stay = all.clone().filter(|(id, _)| !out.contains(*id));
            let needed: BTreeSet<_> = stay
                .flat_map(|(_, m)| [m.reply_to.as_deref(), m.relay.as_ref().map(|r| r.source())])
                .flatten()
                .collect();
            let count = out.len();
            out.retain(|id| !needed.contains(id.as_str()));
            if out.len() == count {
                return out;
            }
        }
    }

    pub fn inbox(&self, actor: &str, offset: usize) -> Result<Value> {
        self.agent(actor)?;
        let pending = self.pending(actor);
        let corrected: BTreeMap<_, _> = self.bus.corrected().collect();
        let messages: Vec<_> = pending
            .iter()
            .skip(offset)
            .take(16)
            .map(|(id, m)| {
                let mut msg = m.metadata(id);
                msg["text"] = json!(m.text);
                if let Some(at) = corrected.get(id) {
                    msg["corrected_at"] = json!(at);
                }
                msg
            })
            .collect();
        let end = offset + messages.len();
        Ok(
            json!({"version":1,"pool_sha256":self.pool_sha256,"revision":self.revision,
            "agent":actor,"messages":messages,"total":pending.len(),
            "next_offset":(end<pending.len()).then_some(end)}),
        )
    }

    fn ranked(&self, query: &str, at: u64) -> Vec<(&String, &Memory)> {
        let terms = tokens(query, 128);
        let mut rows: Vec<_> = self.memories.iter().filter(|(_, n)| n.active(at)).collect();
        rows.sort_by_cached_key(|(id, n)| {
            let count = |text| tokens(text, usize::MAX).intersection(&terms).count();
            let (title, body) = (count(id), count(&n.text));
            (
                Reverse(3 * title + body),
                Reverse(n.revision),
                Reverse(n.updated_at),
            )
        });
        rows
    }

    pub fn brief(&self, actor: &str, query: &str, offset: usize, at: u64) -> Result<Value> {
        self.agent(actor)?;
        ensure!(
            query.len() <= 512 && offset <= 512,
            "invalid query or offset"
        );
        let rows = self.ranked(query, at);
        let memories: Vec<_> = rows
            .iter()
            .skip(offset)
            .take(12)
            .map(|(id, n)| {
                let mut v = n.metadata(id);
                v["text"] = json!(n.text);
                v
            })
            .collect();
        let end = offset + memories.len();
        Ok(
            json!({"version":1,"pool_sha256":self.pool_sha256,"revision":self.revision,
            "agent":actor,"agents":self.profiles(),"memories":memories,"total":rows.len(),
            "next_offset":(end<rows.len()).then_some(end)}),
        )
    }

    // Rank the whole active collection first, then fit complete records.
    // Freezing this projection in the leader input also freezes its provenance.
    pub(super) fn leader_packet(
        &self,
        query: &str,
        at: u64,
        limit: usize,
        audience: Audience,
    ) -> Result<Value> {
        let leader = !matches!(audience, Audience::Worker);
        let notes = self.ranked(query, at);
        let mut pending = if leader { self.pending(LEADER) } else { vec![] };
        pending.retain(|(_, m)| m.relay.is_none());
        let mut packet = json!({"members":self.agents.len(),
            "active_memories":notes.len(),"pending":pending.len(),"memories":[],"handoffs":[]});
        if matches!(audience, Audience::FocusedLeader) {
            // One reviewed message travels in request.json. No incidental mail.
            pending.clear();
        } else {
            packet["revision"] = json!(self.revision);
        }
        if leader && let Some(network) = bus::briefing(self, query, at)? {
            packet["network"] = network;
        }
        let mut left = limit.saturating_sub(serde_json::to_vec(&packet)?.len());
        let mut push = |name: &str, row: Value| -> Result<()> {
            let bytes = serde_json::to_vec(&row)?.len() + 1;
            if bytes <= left {
                left -= bytes;
                packet[name].as_array_mut().unwrap().push(row);
            }
            Ok(())
        };
        // The newest first, because most answer what happened just now.
        for (id, m) in pending.iter().rev().take(4) {
            push(
                "handoffs",
                json!({"id":id,"from":m.from,"at":m.at,"text":m.text}),
            )?;
        }
        for (id, m) in notes.iter().take(32) {
            push(
                "memories",
                json!({"id":id,"author":m.author,"source":m.source,"revision":m.revision,"text":m.text}),
            )?;
        }
        Ok(packet)
    }

    pub(super) fn shares_with(&self, writers: &[String]) -> bool {
        self.share_all
            && writers
                .iter()
                .all(|id| self.agents.values().any(|a| a.worker.as_ref() == Some(id)))
    }
}

pub(crate) fn for_leader(
    pool: &Pool,
    state: &Path,
    query: &str,
    writers: &[String],
    leader: bool,
) -> Result<Option<Value>> {
    let Some(team) = load(pool, state)? else {
        return Ok(None);
    };
    // No cross-pool routing or newly added writer gets a private snapshot.
    if !team.shares_with(writers) {
        return Ok(None);
    }
    let audience = if leader {
        Audience::Leader
    } else {
        Audience::Worker
    };
    Ok(Some(team.leader_packet(query, now(), 6144, audience)?))
}
