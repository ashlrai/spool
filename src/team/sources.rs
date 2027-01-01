//! Imports are data. Only project documents chosen by the operator are
//! eligible. Never crawl a home directory or use a provider's session store.
use super::*;
use std::{collections::BTreeSet, fs};
const MAX_EXPORT: u64 = 1_048_576;
const PROJECT_FILES: [(&str, &str); 6] = [
    ("AGENTS.md", "agents"),
    ("CLAUDE.md", "claude"),
    ("GEMINI.md", "gemini"),
    ("GROK.md", "grok"),
    ("SPOOL.md", "spool"),
    ("CONTRIBUTING.md", "contributing"),
];

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Packet {
    // A file supplied to team import cannot declare itself a project root.
    #[serde(skip)]
    project: Option<String>,
    version: u8,
    #[serde(default)]
    agents: Vec<Agent>,
    #[serde(default)]
    memories: Vec<Note>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Note {
    id: String,
    author: String,
    source: String,
    text: String,
    expires_at: Option<u64>,
}

fn file(path: &Path, max: u64) -> Result<Vec<u8>> {
    let md = path
        .symlink_metadata()
        .ok()
        .context("source file unavailable")?;
    ensure!(
        md.is_file() && md.len() <= max,
        "expected a bounded regular file"
    );
    let mut bytes = vec![];
    fs::File::open(path)?
        .take(max + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= max, "source grew during import");
    Ok(bytes)
}

pub(super) fn read_export(path: &Path) -> Result<Packet> {
    let bytes = file(path, MAX_EXPORT)?;
    crate::transport::object(&bytes).context("invalid project packet")
}

pub(super) fn project(root: &Path) -> Result<Packet> {
    // A trailing slash, dot, or parent component after a link would follow it.
    let mut tip = std::path::PathBuf::new();
    let mut plain = true;
    let mut linked = false;
    for component in root.components() {
        if component == std::path::Component::ParentDir && linked {
            plain = false;
            break;
        }
        tip.push(component);
        if matches!(component, std::path::Component::Normal(_)) {
            linked |= !tip.symlink_metadata()?.is_dir();
        }
    }
    ensure!(
        plain && tip.symlink_metadata()?.is_dir(),
        "expected a plain project directory"
    );
    let path = root.canonicalize()?;
    let project = Some(digest(path.as_os_str().as_encoded_bytes()));
    let mut packet = Packet {
        version: 1,
        project,
        agents: vec![],
        memories: vec![],
    };
    let mut seen = BTreeSet::new();
    for (filename, source) in PROJECT_FILES {
        let path = root.join(filename);
        match path.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
            // Many projects keep one file and link the others to it. That one is read
            // under its own name, and a link to anywhere else is still refused.
            Ok(meta) if meta.is_symlink() && beside(root, &path) => continue,
            Ok(_) => {}
        }
        let text = file(&path, 65536)
            .and_then(|bytes| Ok(String::from_utf8(bytes)?))
            .with_context(|| format!("{filename} must be a regular UTF-8 file up to 64 KiB"))?;
        let text = text.replace("\r\n", "\n");
        let mut remaining = text.trim_start_matches('\u{feff}').trim();
        // Projects often keep one copy of the same instructions per agent.
        if !seen.insert(remaining.to_owned()) {
            continue;
        }
        let mut part = 1;
        while !remaining.is_empty() {
            let mut end = remaining.len().min(4096);
            while !remaining.is_char_boundary(end) {
                end -= 1
            }
            // Long lines have no newline to use, so keep at least their words whole.
            let cut = |mark: char| remaining[..end].rfind(mark).filter(|at| *at > 2048);
            if end < remaining.len()
                && let Some(split) = cut('\n').or_else(|| cut(' '))
            {
                end = split
            }
            let (piece, rest) = remaining.split_at(end);
            if !piece.trim().is_empty() {
                packet.memories.push(Note {
                    id: format!("project-{source}-{part:02}"),
                    author: OPERATOR.into(),
                    source: source.into(),
                    text: piece.into(),
                    expires_at: None,
                });
                part += 1;
            }
            remaining = rest.trim_start_matches(['\n', '\r']);
        }
    }
    Ok(packet)
}

/// Whether this link leads to another instruction file at the top of the same project.
pub(super) fn beside(root: &Path, link: &Path) -> bool {
    let target = fs::read_link(link).unwrap_or_default();
    let named = |(name, _): &(&str, &str)| target == Path::new(name);
    let there = root.join(&target).symlink_metadata();
    PROJECT_FILES.iter().any(named) && there.is_ok_and(|meta| meta.is_file())
}

/// A second project has notes of its own beside those of the first, under names with a
/// mark of its folder. If it brings just what another one has, such as after its folder
/// got a new name, it takes that over.
fn name_apart(team: &Team, packet: &mut Packet) {
    let Some(project) = packet.project.clone() else {
        return;
    };
    let mark = format!("project-{}-", &project[..8]);
    let own =
        |(id, n): (&String, &Memory)| n.project.as_ref() == Some(&project) && id.starts_with(&mark);
    let mut other = None;
    for note in &packet.memories {
        let old = team.memories.get(&note.id).and_then(|n| n.project.as_ref());
        other = other.or(old.filter(|old| **old != project));
    }
    let same = |other: &String| {
        let of = team.memories.iter();
        let theirs = of.filter(|(_, n)| n.project.as_ref() == Some(other));
        let theirs: BTreeSet<_> = theirs.map(|(id, n)| (id, &n.text)).collect();
        packet
            .memories
            .iter()
            .map(|n| (&n.id, &n.text))
            .collect::<BTreeSet<_>>()
            == theirs
    };
    let saved = &team.memories;
    let apart = saved.iter().any(own) || other.is_some_and(|other| !same(other));
    // Keep the reviewed name of a chunk even after a shorter name becomes free.
    let mut renamed = Map::new();
    for (id, old) in saved {
        if old.project == packet.project
            && let Some((name, _)) = id.split_once('_')
        {
            renamed.insert(name.replacen(&mark, "project-", 1), id);
        }
    }
    for note in &mut packet.memories {
        if let Some(id) = renamed.get(&note.id) {
            note.id.clone_from(id);
            continue;
        }
        if apart {
            note.id = note.id.replacen("project-", &mark, 1);
        }
        // A note edited by hand or imported separately keeps its ID.
        if saved.get(&note.id).is_some_and(|n| n.project.is_none()) {
            for number in 2..=saved.len() + 1 {
                let id = format!("{}_{number}", note.id);
                if !saved.contains_key(&id) {
                    note.id = id;
                    break;
                }
            }
        }
    }
}

// An updated instruction file can be shorter or disappear. Remove only
// chunks previously managed by this exact project after an explicit review.
// A manually revised note loses its marker and survives future cleanups.
fn obsolete(team: &Team, packet: &Packet) -> Vec<String> {
    let Some(project) = &packet.project else {
        return vec![];
    };
    let kept: BTreeSet<_> = packet.memories.iter().map(|n| &n.id).collect();
    team.memories
        .iter()
        .filter(|(id, n)| n.project.as_ref() == Some(project) && !kept.contains(id))
        .map(|(id, _)| id.clone())
        .collect()
}

fn merge(team: &mut Team, packet: &Packet, removed: &[String], at: u64) -> Result<bool> {
    // A project with no files left may still need review of previously imported notes.
    if packet.project.is_some() && packet.memories.is_empty() && removed.is_empty() {
        let names = PROJECT_FILES.map(|(name, _)| name).join(", ");
        anyhow::bail!(
            "No project instructions found. Run 'spool team project PATH' on a folder containing at least one nonempty file from this list ({names})."
        );
    }
    ensure!(
        packet.version == 1
            && (!packet.agents.is_empty() || !packet.memories.is_empty() || !removed.is_empty())
            && packet.agents.len() <= 256
            && packet.memories.len() <= 512,
        "empty or oversized import"
    );
    let mut agents = BTreeSet::new();
    for id in removed {
        team.memories.remove(id);
    }
    let mut changed = !removed.is_empty();
    for a in &packet.agents {
        ensure!(
            agents.insert(&a.id)
                && !matches!(a.id.as_str(), OPERATOR | LEADER)
                && a.channel != "leader",
            "invalid agent definition"
        );
        if let Some(old) = team.agents.get(&a.id) {
            ensure!(
                a.worker == old.worker && a.provider == old.provider && a.channel == old.channel,
                "agent identity changed"
            );
            let other = hash(a)? != hash(old)?;
            changed |= other;
            let open = |(_, p): &(&String, &proposal::Record)| {
                other && p.agent == a.id && p.event() != "proposal_closed"
            };
            if let Some((id, _)) = team.proposals.iter().find(open) {
                anyhow::bail!(
                    "{} has the open proposal {id}, and that counts for the member as it is now. \
                     Close it first: `spool team proposal list` prints the digest for \
                     `spool team proposal close --id {id} --expect DIGEST`",
                    a.id
                );
            }
        } else {
            ensure!(
                a.worker.is_none() && !a.id.starts_with("gb-"),
                "imports cannot manufacture a worker or observed bot"
            );
            changed = true;
        }
        team.agents.insert(a.id.clone(), a.clone());
    }
    let mut ids = BTreeSet::new();
    for n in &packet.memories {
        ensure!(
            ids.insert(&n.id)
                && team.agents.contains_key(&n.author)
                && text_ok(&n.text)
                && n.expires_at.is_none_or(|t| t > at),
            "invalid or expired memory"
        );
        if let Some(old) = team.memories.get(&n.id) {
            ensure!(
                old.author == n.author && old.source == n.source,
                "memory origin changed: {}",
                n.id
            );
            // `name_apart` left only those that this project takes over.
            ensure!(
                old.project.is_some() == packet.project.is_some(),
                "memory belongs to a different project root: {}",
                n.id
            );
            if old.text == n.text && old.expires_at == n.expires_at && old.project == packet.project
            {
                continue;
            }
        }
        changed = true;
        team.memories.insert(
            n.id.clone(),
            Memory {
                author: n.author.clone(),
                source: n.source.clone(),
                project: packet.project.clone(),
                revision: team.revision,
                updated_at: at,
                expires_at: n.expires_at,
                text: n.text.clone(),
            },
        );
    }
    Ok(changed)
}

pub(super) fn apply(
    pool: &Pool,
    state: &Path,
    mut packet: Packet,
    expected: Option<String>,
) -> Result<Value> {
    let mut current = get(pool, state)?;
    name_apart(&current, &mut packet);
    let revision = current.revision;
    let removed = obsolete(&current, &packet);
    let checksum = if packet.project.is_some() {
        hash(&(
            "team-project-v2",
            &current.pool_sha256,
            revision,
            &packet.project,
            &packet,
            &removed,
        ))?
    } else {
        hash(&("team-import-v1", &current.pool_sha256, revision, &packet))?
    };
    if let Some(value) = expected {
        ensure!(
            value == checksum,
            "team or import changed; rerun without --expect to review again"
        );
        return edit(pool, state, None, |team| {
            ensure!(team.revision - 1 == revision, "team changed during import");
            merge(team, &packet, &removed, now())
        });
    }
    current.revision = current
        .revision
        .checked_add(1)
        .context("team revision overflow")?;
    let changed = merge(&mut current, &packet, &removed, now())?;
    current.validate(pool)?;
    let agents: Vec<_> = packet.agents.iter().map(|a| &a.id).collect();
    let notes: Vec<_> = packet
        .memories
        .iter()
        .map(|n| current.memories[&n.id].metadata(&n.id))
        .collect();
    Ok(
        json!({"version":1,"pool_sha256":current.pool_sha256,"preview_sha256":checksum,"revision":revision,
        "agents":agents,"memories":notes,"removed":removed,"changes":changed,"share_all":current.share_all}),
    )
}
