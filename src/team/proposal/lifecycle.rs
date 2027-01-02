//! The submit and verification claims are durable before their receipts
//! become visible. No automatic retry can run an uncertain verifier twice.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Status {
    Offered,
    Submitted,
    Checking,
    Verified,
    Failed,
    Closed,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::team) struct Record {
    pub(in crate::team) agent: String,
    agent_sha256: String,
    pub(in crate::team) created_at: u64,
    request_sha256: String,
    pub(super) status: Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    offer: Option<Offer>,
    #[serde(skip_serializing_if = "Option::is_none")]
    submission: Option<Submission>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    submission_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    review_sha256: Option<String>,
}

impl Record {
    pub(in crate::team) fn event(&self) -> &'static str {
        match self.status {
            Status::Offered => "proposal_offered",
            Status::Submitted => "proposal_submitted",
            Status::Checking => "proposal_checking",
            Status::Verified => "proposal_verified",
            Status::Failed => "proposal_failed",
            Status::Closed => "proposal_closed",
        }
    }
    fn row(&self, id: &str) -> Result<Value> {
        let mut row = json!({"id":id,"agent":self.agent,"created_at":self.created_at,
            "request_sha256":self.request_sha256,"status":self.status,
            "close_sha256":hash(&("close-proposal-v1",id,self))?});
        if let Some(sha) = &self.submission_sha256 {
            row["submission_sha256"] = json!(sha);
            row["source"] = json!(self.source);
        }
        if let Some(pin) = &self.review_sha256 {
            row["review_sha256"] = json!(pin)
        }
        Ok(row)
    }
    fn close(&mut self) {
        self.status = Status::Closed;
        self.offer = None;
        self.submission = None;
    }
}

pub(in crate::team) fn revoke_changed(team: &mut Team) -> Result<()> {
    // Re-enabling sharing or restoring an old profile cannot revive a packet.
    for record in team
        .proposals
        .values_mut()
        .filter(|p| p.status != Status::Closed)
    {
        if !team.share_all
            || team
                .agents
                .get(&record.agent)
                .map(hash)
                .transpose()?
                .as_ref()
                != Some(&record.agent_sha256)
        {
            record.close();
        }
    }
    Ok(())
}

fn pin(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

pub(in crate::team) fn validate(team: &Team) -> Result<()> {
    ensure!(team.proposals.len() <= 2048, "too many proposal receipts");
    let mut active = 0;
    for (id, p) in &team.proposals {
        ensure!(
            key(id)
                && key(&p.agent)
                && pin(&p.request_sha256)
                && pin(&p.agent_sha256)
                && p.created_at > 0
                && p.source.is_some() == p.submission_sha256.is_some()
                && p.source
                    .as_deref()
                    .is_none_or(|s| matches!(s, "mcp" | "file"))
                && p.submission_sha256.as_deref().is_none_or(pin)
                && p.review_sha256.as_deref().is_none_or(pin),
            "invalid proposal receipt"
        );
        if p.status == Status::Closed {
            ensure!(
                p.offer.is_none() && p.submission.is_none(),
                "closed proposal contains files"
            );
            continue;
        }
        active += 1;
        ensure!(
            active <= 16,
            "close an earlier proposal before sharing another"
        );
        let offer = assigned(team, id, &p.agent)?;
        offer.check(&team.pool_sha256, &p.agent_sha256)?;
        ensure!(
            p.submission.is_some() == (p.status != Status::Offered)
                && p.submission_sha256.is_some() == p.submission.is_some()
                && p.review_sha256.is_some()
                    == matches!(
                        p.status,
                        Status::Checking | Status::Verified | Status::Failed
                    ),
            "invalid proposal state"
        );
        if let Some(sub) = &p.submission {
            sub.check(offer)?;
            ensure!(
                p.source.as_ref() == Some(&sub.source)
                    && p.submission_sha256.as_ref() == Some(&hash(sub)?),
                "invalid proposal submission"
            );
        }
    }
    Ok(())
}

pub(super) fn assigned<'a>(team: &'a Team, id: &str, agent: &str) -> Result<&'a Offer> {
    let p = team.proposals.get(id).context("unknown proposal")?;
    let offer = p.offer.as_ref().context("proposal closed")?;
    ensure!(
        team.share_all
            && p.status != Status::Closed
            && offer.id == id
            && agent == p.agent
            && offer.agent == agent
            && p.request_sha256 == offer.request_sha256
            && signature(team, agent)? == p.agent_sha256,
        "assignment changed"
    );
    Ok(offer)
}

fn ensure_ready(status: Status, ready: &[Status]) -> Result<()> {
    if ready.contains(&status) {
        return Ok(());
    }
    anyhow::bail!(match status {
        Status::Offered => "no answer submitted yet; submit an answer first",
        Status::Submitted => "this proposal is not verified yet; review and verify it first",
        Status::Checking => "a check is in progress; wait, or close this proposal if it stopped",
        Status::Verified => "this proposal is already verified; take the patch with proposal patch",
        Status::Failed => "this proposal already failed; close it and use a new ID for another try",
        Status::Closed => "proposal closed",
    })
}

/// The pool of the team from before an edit that has this proposal open. Nothing where the team
/// of this pool has it, or no team does.
pub(super) fn holder(pool: &Pool, state: &Path, id: &str) -> Result<Option<Pool>> {
    let has = |team: &Team| team.proposals.contains_key(id);
    let now = state::load(pool, state)?;
    if now.as_ref().is_some_and(has) {
        return Ok(None);
    }
    let old = open_earlier(pool, state)?.into_iter();
    let old = old
        .map(|(old, team)| (old, has(&team)))
        .find(|(_, has)| *has);
    ensure!(
        old.is_some() || !state::without_pool(pool, state)?,
        "unknown proposal. If it was offered before you edited pool.json, it goes on once that \
         file is as it was"
    );
    Ok(old.map(|(old, _)| old))
}

/// The teams from before an edit of the pool with the proposals that they still have open.
fn open_earlier(pool: &Pool, state: &Path) -> Result<Vec<(Pool, Team)>> {
    let mut all = state::earlier(pool, state)?;
    for (_, team) in &mut all {
        team.proposals.retain(|_, p| p.status != Status::Closed);
    }
    all.retain(|(_, team)| !team.proposals.is_empty());
    Ok(all)
}

/// Closes what the teams from before an edit of the pool still have open.
pub(in crate::team) fn end_earlier(pool: &Pool, state: &Path) -> Result<()> {
    for (old, _) in open_earlier(pool, state)? {
        edit(&old, state, None, |team| {
            team.share_all = false;
            Ok(true)
        })?;
    }
    Ok(())
}

pub(super) struct Hub<'a> {
    /// What checks run with.
    pub pool: &'a Pool,
    /// The one that the team belongs to. That is an earlier one after an edit.
    pub of_team: &'a Pool,
    pub state: &'a Path,
    pub pool_path: &'a Path,
}

impl Hub<'_> {
    fn current(&self) -> Result<()> {
        ensure!(
            hash(&spec::read::<Pool>(self.pool_path)?)? == hash(self.pool)?,
            "pool changed during proposal operation"
        );
        Ok(())
    }

    fn update(&self, f: impl FnOnce(&mut Team) -> Result<(bool, Value)>) -> Result<Value> {
        let mut result = None;
        edit(self.of_team, self.state, None, |team| {
            self.current()?;
            let (changed, receipt) = f(team)?;
            result = Some(receipt);
            Ok(changed)
        })?;
        result.context("missing local proposal receipt")
    }

    pub(super) fn list(&self) -> Result<Value> {
        let old = open_earlier(self.pool, self.state)?;
        let now = match old.is_empty() {
            true => Some(get(self.pool, self.state)?),
            false => state::load(self.pool, self.state)?,
        };
        let all = now.iter().chain(old.iter().map(|(_, team)| team));
        let all = all.flat_map(|team| &team.proposals);
        let proposals = all.map(|(id, p)| p.row(id)).collect::<Result<Vec<_>>>()?;
        Ok(json!({"pool_sha256":hash(self.pool)?,"proposals":proposals}))
    }

    pub(super) fn offer(
        &self,
        path: &Path,
        target: Assignment,
        expect: Option<&str>,
    ) -> Result<Value> {
        let before = get(self.of_team, self.state)?;
        // Never ask for a review of a packet that validate() must refuse.
        ensure!(
            before.share_all,
            "enable team sharing before sharing a proposal"
        );
        ensure!(before.proposals.len() < 2048, "too many proposal receipts");
        ensure!(
            before
                .proposals
                .values()
                .filter(|p| p.status != Status::Closed)
                .count()
                < 16,
            "close an earlier proposal before sharing another"
        );
        let old = open_earlier(self.pool, self.state)?;
        ensure!(
            old.iter()
                .all(|(_, team)| !team.proposals.contains_key(&target.id)),
            "choose a new proposal ID"
        );
        let (offer, pin, packet) = Offer::create(self.pool, &before, path, target)?;
        let Some(expected) = expect else {
            return Ok(
                json!({"pool_sha256":before.pool_sha256,"offer_sha256":pin,"request":packet}),
            );
        };
        ensure!(pin == expected, "packet changed, review the current offer");
        self.update(|team| {
            ensure!(
                team.share_all
                    && before.revision.checked_add(1) == Some(team.revision)
                    && !team.proposals.contains_key(&offer.id),
                "review the assignment again"
            );
            let id = offer.id.clone();
            let p = Record {
                agent: offer.agent.clone(),
                agent_sha256: signature(team, &offer.agent)?,
                request_sha256: offer.request_sha256.clone(),
                created_at: now(),
                status: Status::Offered,
                offer: Some(offer),
                submission: None,
                source: None,
                submission_sha256: None,
                review_sha256: None,
            };
            let row = p.row(&id)?;
            team.proposals.insert(id, p);
            Ok((true, row))
        })
    }

    pub(super) fn submit(&self, target: &Assignment, sub: Submission, mcp: bool) -> Result<Value> {
        let before = get(self.of_team, self.state)?;
        let offer = assigned(&before, &target.id, &target.agent)?;
        // A recorded answer keeps its receipt, even after its patch is applied.
        if before.proposals[&target.id].submission_sha256.is_none() {
            offer.unchanged(self.pool)?;
        }
        self.update(|team| {
            let Assignment { agent, id } = target;
            sub.check(assigned(team, id, agent)?)?;
            let p = team.proposals.get_mut(id).context("proposal not found")?;
            // The same answer may come back another way. Keep the first receipt.
            let replayed = p.submission_sha256.is_some();
            if replayed {
                ensure!(
                    p.submission
                        .as_ref()
                        .is_some_and(|first| first.edits == sub.edits),
                    "the first answer counts; close this proposal and use a new ID for a different answer"
                );
            } else {
                ensure!(p.status == Status::Offered, "proposal already claimed");
                p.status = Status::Submitted;
                p.source = Some(sub.source.clone());
                p.submission_sha256 = Some(hash(&sub)?);
                p.submission = Some(sub);
            }
            let row = if mcp {
                json!({"version":1,"agent":agent,"id":id,"request_sha256":p.request_sha256,
                       "submission_sha256":p.submission_sha256,"status":p.status,"replayed":replayed})
            } else {
                p.row(id)?
            };
            Ok((!replayed, row))
        })
    }

    // Refuse a wrong status or recorded pin before the capture and the diff.
    // Callers rely on a ready status and on a recorded pin matching the review.
    fn inspect(
        &self,
        id: &str,
        ready: &[Status],
        expected: Option<&str>,
    ) -> Result<(Record, review::Review)> {
        let original = get(self.of_team, self.state)?;
        let p = original.proposals.get(id).context("unknown proposal")?;
        let offer = assigned(&original, id, &p.agent)?;
        ensure_ready(p.status, ready)?;
        ensure!(
            expected.is_none() || p.review_sha256.as_deref() == expected,
            "review_sha256 does not match; run proposal review and pass its review_sha256"
        );
        let sub = p.submission.as_ref().context("missing edits")?;
        // A later edit of the pool takes nothing back that was checked before.
        let scope = (self.pool, &*original.pool_sha256);
        let review = review::inspect(scope, self.state, &offer.mission_path, offer, sub)?;
        ensure!(
            p.review_sha256
                .as_deref()
                .is_none_or(|pin| pin == review.digest()),
            "the regenerated review differs from the recorded verification"
        );
        self.current()?;
        let current = get(self.of_team, self.state)?;
        let after = current.proposals.get(id).context("unknown proposal")?;
        ensure!(
            p.row(id)? == after.row(id)?,
            "proposal changed during review"
        );
        Ok((p.clone(), review))
    }

    pub(super) fn review(&self, id: &str) -> Result<Value> {
        let ready = [Status::Submitted, Status::Failed, Status::Verified];
        let (p, review) = self.inspect(id, &ready, None)?;
        let mut view = review.preview();
        view["pool_sha256"] = json!(hash(self.pool)?);
        view["id"] = json!(id);
        view["agent"] = json!(p.agent);
        view["source"] = json!(p.source);
        view["submission_sha256"] = json!(p.submission_sha256);
        view["status"] = json!(p.status);
        Ok(view)
    }

    // The team lock guards atomic transitions, never long-running commands.
    // A separate lease permits closing an interrupted claim only after its
    // verifier process has given up this exact proposal's lock.
    fn lease_path(&self, id: &str) -> Result<PathBuf> {
        let root = state::directory(self.state, self.of_team, false)?;
        Ok(root.join(format!("code-{}.lock", digest(id.as_bytes()))))
    }

    fn lease(&self, id: &str) -> Result<fs::File> {
        ensure!(key(id), "invalid proposal ID");
        let team = get(self.of_team, self.state)?;
        let p = team.proposals.get(id).context("unknown proposal")?;
        ensure!(p.status != Status::Closed, "proposal closed");
        let file = self.lease_path(id)?;
        if let Ok(meta) = file.symlink_metadata() {
            ensure!(meta.is_file(), "invalid proposal lock")
        }
        lock(&file)
    }

    pub(super) fn verify(&self, id: &str, expected: &str) -> Result<Value> {
        ensure!(
            pin(expected),
            "review_sha256 does not match; run proposal review and pass its review_sha256"
        );
        ensure!(key(id), "invalid proposal ID");
        let (before, review) = self.inspect(id, &[Status::Submitted], None)?;
        ensure!(
            review.digest() == expected,
            "review_sha256 does not match; run proposal review and pass its review_sha256"
        );
        let _tools = crate::upkeep::using_tools(self.state)?;
        let _lease = self.lease(id)?;
        // A proposal has one attempt. A broken sandbox must not use it up.
        crate::sandbox::prove(self.pool)?;
        self.update(|t| {
            let p = t.proposals.get_mut(id).context("unknown proposal")?;
            ensure!(
                p.row(id)? == before.row(id)?,
                "submission changed before verification"
            );
            p.status = Status::Checking;
            p.review_sha256 = Some(expected.to_owned());
            Ok((true, Value::Null))
        })?;
        // If the process is interrupted, the checking claim is retained.
        // Another invocation may close it, never replay it.
        let require_claim = |p: &Record| -> Result<()> {
            ensure!(
                p.status == Status::Checking
                    && p.review_sha256.as_deref() == Some(expected)
                    && p.submission_sha256 == before.submission_sha256,
                "verification claim changed"
            );
            Ok(())
        };
        let result = review.verify_while(|| {
            self.current()?;
            let team = get(self.of_team, self.state)?;
            require_claim(team.proposals.get(id).context("unknown proposal")?)
        });
        let mut finished = self.update(|t| {
            let p = t.proposals.get_mut(id).context("unknown proposal")?;
            require_claim(p)?;
            p.status = if matches!(result, Ok(None)) {
                Status::Verified
            } else {
                Status::Failed
            };
            Ok((true, p.row(id)?))
        })?;
        let fault = result.context(
            "verification failed; check the mission and verifier before creating a new offer",
        )?;
        if let Some(fault) = fault {
            fault.tell(&mut finished);
        }
        Ok(finished)
    }

    pub(super) fn patch(&self, id: &str, expected: &str) -> Result<Value> {
        let (_, review) = self.inspect(id, &[Status::Verified], Some(expected))?;
        let patch = review.patch()?;
        Ok(json!({"id":id,"patch":patch,"patch_sha256":digest(patch.as_bytes())}))
    }

    pub(super) fn close(&self, id: &str, expected: &str) -> Result<Value> {
        ensure!(
            pin(expected),
            "proposal changed, review the latest state before closing"
        );
        ensure!(key(id), "invalid proposal ID");
        let team = get(self.of_team, self.state)?;
        let p = team.proposals.get(id).context("unknown proposal")?;
        ensure!(p.status != Status::Closed, "proposal closed");
        ensure!(
            p.row(id)?["close_sha256"] == expected,
            "proposal changed, review the latest state before closing"
        );
        let lease = self.lease(id)?;
        let row = self.update(|team| {
            let p = team.proposals.get_mut(id).context("unknown proposal")?;
            ensure!(
                p.status != Status::Closed && p.row(id)?["close_sha256"] == expected,
                "proposal changed, review the latest state before closing"
            );
            p.close();
            Ok((true, p.row(id)?))
        })?;
        drop(lease);
        if let Ok(path) = self.lease_path(id) {
            let _ = fs::remove_file(path);
        }
        Ok(row)
    }
}
