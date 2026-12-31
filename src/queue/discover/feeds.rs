//! A single producer rotates among approved profiles. The consumer never
//! waits on a checker during a timed shift. Each campaign keeps its own pin,
//! clean cache and lifetime grants, but contention is pool-wide.
use super::*;

#[derive(Serialize, Deserialize)]
pub(in crate::queue) struct Progress {
    id: String,
    status: String,
    counts: Map<u32>,
    jobs: u32,
    granted_units: u64,
    passes: u64,
    updated_at: u64,
}

// Only bounded counters reach live queue status. Full findings remain in
// the originating command, never in a shared progress file.
#[derive(Default, Serialize, Deserialize)]
pub(in crate::queue) struct Active {
    // Keep the original on-disk progress row readable across upgrades.
    #[serde(flatten)]
    pub(in crate::queue) discovery: Option<Progress>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub(in crate::queue) feeds: Map<Progress>,
}

impl Active {
    fn update(&mut self, original: Option<&str>, row: Progress) {
        if original == Some(&row.id) {
            self.discovery = Some(row);
        } else {
            self.feeds.insert(row.id.clone(), row);
        }
    }
}

#[derive(PartialEq, Eq)]
enum Scan {
    Ready,
    OnRelease,
    Idle,
}

pub(in crate::queue) struct Prepared<'a> {
    scanner: Scanner<'a>,
    template: Campaign,
    cap: Capacity,
    items: Vec<Value>,
    passes: u64,
    scan: Scan,
}

impl Prepared<'_> {
    fn progress(&self, status: &str, counts: Map<u32>) -> Progress {
        Progress {
            id: self.scanner.opts.id.clone(),
            status: status.into(),
            counts,
            jobs: self.cap.jobs,
            granted_units: self.cap.granted,
            passes: self.passes,
            updated_at: now(),
        }
    }
}

// A symlinked stand-in could lead outside the queue. Missing is fine: the
// first pin or clean cache creates it.
fn directory(path: &Path, kind: &str) -> Result<()> {
    match path.symlink_metadata() {
        Ok(meta) => ensure!(
            meta.is_dir(),
            "{kind} {} is not a directory; remove it or replace it with a real directory",
            path.display()
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

// Preflight every profile and its prior grants before allowing the consumer
// to accept any work. A bad sibling must not pin a new ID on a failed start.
pub(in crate::queue) fn prepare<'a>(
    q: &'a Queue<'a>,
    pool: &'a Pool,
    pool_path: &'a Path,
    profiles: Vec<Options>,
    cancelled: &'a AtomicBool,
    deadline: Instant,
) -> Result<Vec<Prepared<'a>>> {
    if profiles.is_empty() {
        return Ok(vec![]);
    }
    let preview = profiles[0].plan;
    let generation = q.stop_generation()?;
    let mut feeds = vec![];
    for opts in profiles {
        validate_id(&opts.id)?;
        // A pool that was kept before a crash, without its pin, says nothing.
        let begun = q.dir.join("discovery").join(format!("{}.json", opts.id));
        let first = match begun.exists() {
            true => terms::first(q, &opts.id)?,
            false => None,
        };
        let template = Campaign::load(&opts.profile, pool, first.as_ref())?;
        // Counted below, once the saved pin is known to match.
        let cap = Capacity::default();
        let scanner = Scanner {
            q,
            pool,
            pool_path,
            end: (opts.for_seconds != 0).then_some(deadline),
            opts,
            cancelled,
            pin: template.pin.clone(),
            first: first.or_else(|| Some(pool.clone())),
            generation,
            clean: Default::default(),
            check_errors: Default::default(),
            added: vec![],
        };
        feeds.push(Prepared {
            scanner,
            template,
            cap,
            items: vec![],
            passes: 0,
            scan: Scan::Ready,
        });
    }
    let dir = q.dir.join("discovery");
    let _edit = if preview { None } else { Some(q.edit()?) };
    directory(&dir, "discovery directory")?;
    directory(&q.dir.join("discovery-clean"), "discovery clean cache")?;
    directory(&q.dir.join(terms::FOLDER), "pools of the campaigns")?;
    let mut new = vec![];
    for feed in &mut feeds {
        let path = dir.join(format!("{}.json", feed.scanner.opts.id));
        match path.symlink_metadata() {
            Ok(meta) => {
                ensure!(
                    meta.is_file(),
                    "discovery pin {} for campaign {} is not a regular file; restore the original file to resume it, or use a new ID to start a new budget",
                    path.display(),
                    feed.scanner.opts.id
                );
                let saved: String = read(&path).with_context(|| {
                    format!(
                        "discovery pin {} for campaign {} is unreadable; restore the original file to resume it, or use a new ID to start a new budget",
                        path.display(),
                        feed.scanner.opts.id
                    )
                })?;
                ensure!(
                    saved == feed.template.pin,
                    "discovery profile, pool or verifier changed for campaign {}; restore them to resume it, or use a new ID to start a new budget",
                    feed.scanner.opts.id
                );
                // From an older Spool, which kept none.
                if !preview && terms::first(q, &feed.scanner.opts.id)?.is_none() {
                    terms::keep(q, &feed.scanner.opts.id, pool)?;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if !preview {
                    terms::keep(q, &feed.scanner.opts.id, pool)?;
                    new.push((path, &feed.template.pin));
                }
            }
            Err(error) => return Err(error.into()),
        }
        let clean = q
            .dir
            .join("discovery-clean")
            .join(format!("{}.json", feed.scanner.opts.id));
        match clean.symlink_metadata() {
            Ok(meta) => ensure!(
                meta.is_file(),
                "discovery clean cache {} for campaign {} is not a regular file; remove it or replace it with a regular file",
                clean.display(),
                feed.scanner.opts.id
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        feed.cap = Capacity::load(q, &feed.template, &feed.scanner.opts.id)?;
    }
    for (path, pin) in new {
        fs::create_dir_all(&dir)?;
        save(&path, pin)?;
    }
    Ok(feeds)
}

// Identical inputs need one verdict. The job ID binds the mission, sources,
// verifier and pool, so a differing sibling still runs its own check.
fn share_verdict(
    feeds: &mut [Prepared<'_>],
    from: usize,
    index: usize,
    job: &str,
    failed: bool,
) -> Result<()> {
    let paths = feeds[from].template.targets[index].paths().to_owned();
    for (j, peer) in feeds.iter_mut().enumerate() {
        if j == from {
            continue;
        }
        for i in 0..peer.template.targets.len() {
            if (!failed && peer.scanner.clean.get(&i).map(String::as_str) == Some(job))
                || (failed && peer.scanner.check_errors.get(&i).map(String::as_str) == Some(job))
            {
                continue;
            }
            if peer.template.targets[i].paths() == paths.as_slice()
                && format!("find-{}", hash(&peer.template.snapshot(i)?.identity)?) == job
            {
                if failed {
                    peer.scanner.check_errors.insert(i, job.to_owned());
                } else {
                    peer.scanner.load_clean()?;
                    if peer.scanner.clean.insert(i, job.to_owned()).as_deref() != Some(job) {
                        peer.scanner.save_clean()?;
                    }
                }
            }
        }
    }
    Ok(())
}

// Give every profile one publication before any profile gets a second.
// On a tight backlog the next pass starts after the last successful grant.
fn rotate(feeds: &mut [Prepared<'_>]) -> Result<()> {
    let mut next = 0;
    loop {
        let mut published = false;
        for i in 0..feeds.len() {
            let mut feed = &mut feeds[i];
            if feed.scan != Scan::Ready {
                continue;
            }
            while feed.items.len() < feed.template.targets.len() {
                if feed.scanner.controls()?.is_some() {
                    break;
                }
                let index = feed.items.len();
                let known_error = feed.scanner.check_errors.get(&index).cloned();
                let mut item = match feed.scanner.inspect(&feed.template, index, &mut feed.cap) {
                    Ok(item) => item,
                    Err(error)
                        if !feed.scanner.opts.plan
                            && deferrable_source_failure(&feed.template, &error) =>
                    {
                        break;
                    }
                    Err(error) => return Err(feed_error(&feed.scanner.opts.id, error)),
                };
                item["target"] = json!(index + 1);
                let queued = item["state"] == "queued";
                let clean = item["state"] == "clean";
                let failed = item["state"] == "check_error";
                feed.items.push(item);
                let share = if failed {
                    feed.scanner
                        .check_errors
                        .get(&index)
                        .filter(|job| known_error.as_ref() != Some(*job))
                        .cloned()
                } else if clean {
                    feed.scanner.clean.get(&index).cloned()
                } else {
                    None
                };
                if let Some(job) = share {
                    share_verdict(feeds, i, index, &job, failed)?;
                    feed = &mut feeds[i];
                }
                if queued {
                    published = true;
                    next = i + 1;
                    // Save peers an expensive check. Publication rechecks the
                    // authoritative snapshot under the edit lock regardless.
                    let target = feed.template.targets[index].paths().to_owned();
                    for (j, peer) in feeds.iter_mut().enumerate() {
                        if i != j {
                            peer.cap.backlog += 1;
                            peer.cap.active.extend(target.iter().cloned());
                        }
                    }
                    break;
                }
            }
        }
        if !published {
            feeds.rotate_left(next);
            return Ok(());
        }
    }
}

pub(super) fn authority_changed(error: &anyhow::Error) -> bool {
    error
        .chain()
        .any(|cause| cause.to_string() == "discovery profile, mission, pool or verifier changed")
}

fn feed_error(id: &str, error: anyhow::Error) -> anyhow::Error {
    if authority_changed(&error) {
        anyhow::anyhow!(
            "discovery profile, mission, pool or verifier changed for campaign {id}; restore them to resume it, or use a new ID to start a new budget"
        )
    } else {
        error
    }
}

fn deferrable_source_failure(t: &Campaign, error: &anyhow::Error) -> bool {
    source_missing(t) && !authority_changed(error)
}

fn source_paths(t: &Campaign) -> impl Iterator<Item = PathBuf> {
    t.templates
        .iter()
        .flat_map(|t| t.files.keys().map(|p| t.mission.root.join(p)))
}

pub(super) fn source_missing(t: &Campaign) -> bool {
    // An interrupted write can leave a source that is no longer valid text.
    source_paths(t).any(|path| !path.is_file() || fs::read_to_string(path).is_err())
}

type SourceStamp = Option<(u64, Option<SystemTime>)>;

fn source_stamps(t: &Campaign) -> Vec<SourceStamp> {
    source_paths(t)
        .map(|path| {
            let meta = fs::metadata(path).ok()?;
            meta.is_file().then(|| (meta.len(), meta.modified().ok()))
        })
        .collect()
}

fn mark_restored(feeds: &mut [Prepared<'_>], missing: &Map<Vec<SourceStamp>>) -> bool {
    let mut restored = false;
    for feed in feeds {
        let Some(before) = missing.get(&feed.scanner.opts.id) else {
            continue;
        };
        let after = source_stamps(&feed.template);
        if after != *before && after.iter().all(Option::is_some) {
            feed.scan = Scan::Ready;
            restored = true;
        }
    }
    restored
}

pub(in crate::queue) fn follow(
    mut feeds: Vec<Prepared<'_>>,
    released: &AtomicBool,
    publish_progress: bool,
    original: Option<&str>,
) -> Result<Map<Value>> {
    let mut results = Map::new();
    let mut active = Active::default();
    let Some(first) = feeds.first() else {
        return Ok(results);
    };
    let path = first.scanner.q.dir.join("discovery-active.json");
    if publish_progress {
        for feed in &feeds {
            active.update(original, feed.progress("scanning", Map::new()));
        }
        save(&path, &active)?;
    }
    let mut wake = Instant::now();
    let mut next_probe = wake + Duration::from_secs(1);
    let mut early = false;
    let mut missing = Map::new();
    let mut clean = BTreeSet::new();
    loop {
        rotate(&mut feeds)?;
        for feed in &feeds {
            clean.extend(feed.scanner.clean.values().cloned());
        }
        for feed in feeds.iter_mut().filter(|feed| feed.scan == Scan::Ready) {
            let scanner = &feed.scanner;
            let mut result = match scanner.finish(&feed.template, std::mem::take(&mut feed.items)) {
                Ok(result) => result,
                Err(error)
                    if !scanner.opts.plan && deferrable_source_failure(&feed.template, &error) =>
                {
                    let status = scanner.controls()?.unwrap_or("check_error");
                    let id = &scanner.opts.id;
                    missing.insert(id.clone(), source_stamps(&feed.template));
                    if let Some(result) = results.get_mut(id) {
                        result["status"] = json!(status);
                        result["jobs"] = json!(feed.cap.jobs);
                        result["granted_units"] = json!(feed.cap.granted);
                        result["added"] = json!(scanner.added);
                    } else {
                        results.insert(
                            id.clone(),
                            json!({
                                "version": 1,
                                "id": id,
                                "profile_sha256": scanner.pin,
                                "status": status,
                                "granted_units": feed.cap.granted,
                                "jobs": feed.cap.jobs,
                                "added": scanner.added,
                                "counts": {},
                                "items": [],
                                "passes": feed.passes,
                            }),
                        );
                    }
                    active.update(original, feed.progress(status, Map::new()));
                    feed.scan = Scan::Idle;
                    continue;
                }
                Err(error) => return Err(feed_error(&scanner.opts.id, error)),
            };
            feed.passes += 1;
            result["passes"] = json!(feed.passes);
            let mut row = feed.progress(
                result["status"].as_str().context("missing scan status")?,
                serde_json::from_value(result["counts"].clone())?,
            );
            row.jobs = serde_json::from_value(result["jobs"].clone())?;
            row.granted_units = serde_json::from_value(result["granted_units"].clone())?;
            feed.scan = if row.counts.contains_key("backlog") || row.counts.contains_key("active") {
                Scan::OnRelease
            } else {
                Scan::Idle
            };
            results.insert(row.id.clone(), result);
            active.update(original, row);
        }
        if publish_progress {
            save(&path, &active)?;
        }
        feeds.retain(|f| {
            !matches!(
                results[&f.scanner.opts.id]["status"].as_str(),
                Some("limit" | "expired" | "stopped")
            )
        });
        let Some(first) = feeds.first() else { break };
        let scanner = &first.scanner;
        let Some(end) = scanner.end else { break };
        // Refill only deferred campaigns. A busy queue must neither hammer a
        // broken sibling's checker nor postpone its ordinary scan forever.
        if !early {
            wake = end.min(Instant::now() + Duration::from_secs(scanner.opts.interval_seconds));
        }
        early = false;
        let paused = results.values().any(|r| r["status"] == "paused");
        let deferred = !paused && feeds.iter().any(|feed| feed.scan == Scan::OnRelease);
        while Instant::now() < wake && feeds[0].scanner.controls()? == paused.then_some("paused") {
            if !paused && !missing.is_empty() && Instant::now() >= next_probe {
                next_probe = Instant::now() + Duration::from_secs(1);
                early = mark_restored(&mut feeds, &missing);
            }
            if early || deferred && released.load(Ordering::Acquire) {
                early = true;
                break;
            }
            thread::sleep(
                Duration::from_millis(50).min(wake.saturating_duration_since(Instant::now())),
            );
        }
        // A release racing a restored source joins this pass or wakes the next.
        let freed = released.swap(false, Ordering::AcqRel);
        for feed in &mut feeds {
            if !early || feed.scan == Scan::Ready {
                missing.remove(&feed.scanner.opts.id);
                feed.scanner.check_errors.clear();
                feed.scan = Scan::Ready;
            } else if freed && feed.scan == Scan::OnRelease {
                feed.scan = Scan::Ready;
            }
            if feed.scan == Scan::Ready {
                feed.template = match feed.scanner.settled(&feed.template) {
                    Ok(template) => template,
                    // Changed authority still ends the shift.
                    Err(error) if deferrable_source_failure(&feed.template, &error) => {
                        let status = feed.scanner.controls()?.unwrap_or("check_error");
                        let id = &feed.scanner.opts.id;
                        missing.insert(id.clone(), source_stamps(&feed.template));
                        if let Some(result) = results.get_mut(id) {
                            result["status"] = json!(status);
                        }
                        for row in active.discovery.iter_mut().chain(active.feeds.values_mut()) {
                            if row.id == *id {
                                row.status = status.into();
                                row.updated_at = now();
                            }
                        }
                        feed.scan = Scan::Idle;
                        continue;
                    }
                    Err(error) => return Err(feed_error(&feed.scanner.opts.id, error)),
                };
                feed.cap = Capacity::load(feed.scanner.q, &feed.template, &feed.scanner.opts.id)?;
                if !clean.is_empty() {
                    feed.scanner.load_clean()?;
                    let mut changed = false;
                    for target in 0..feed.template.targets.len() {
                        let job =
                            format!("find-{}", hash(&feed.template.snapshot(target)?.identity)?);
                        if clean.contains(&job) && feed.scanner.clean.get(&target) != Some(&job) {
                            feed.scanner.clean.insert(target, job);
                            changed = true;
                        }
                    }
                    if changed {
                        feed.scanner.save_clean()?;
                    }
                }
            }
        }
    }
    Ok(results)
}
