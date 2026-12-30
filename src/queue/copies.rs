//! The receipts of finished jobs once more, all in one file. To open thousands
//! of small files is most of what a status takes. A copy counts only while its
//! receipt has the same time and size, so the receipts stay the only truth.
//! This file can be old, torn or gone at any moment, and that only costs time.
use super::*;
use std::{collections::HashMap, io::Write, time::Duration};

/// With fewer jobs it would save nothing.
const JOBS: usize = 256;

/// How a receipt looks from outside. None right after it was saved, because the
/// next save could look the same.
fn look(receipt: &Path) -> Option<String> {
    let meta = receipt.symlink_metadata().ok().filter(|m| m.is_file())?;
    let saved = meta.modified().ok()?;
    let calm = saved.elapsed().ok()? > Duration::from_secs(2);
    let at = saved.duration_since(UNIX_EPOCH).ok()?.as_nanos();
    calm.then(|| format!("{at}-{}", meta.len()))
}

/// One line with the name, the look and the text of a receipt.
fn row(id: &str, receipt: &Path) -> Option<String> {
    let look = look(receipt)?;
    let text = fs::read_to_string(receipt).ok()?;
    // JSON has no line breaks inside a text.
    let text: String = text.lines().map(str::trim_start).collect();
    Some(format!("{id} {look} {text}\n"))
}

fn add(path: &Path, rows: &str) -> std::io::Result<()> {
    let mut options = File::options();
    options.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(rows.as_bytes())
}

fn compact<'a>(
    path: &Path,
    kept: impl Iterator<Item = (&'a str, &'a str)>,
    new: &str,
) -> Result<()> {
    let temp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    let mut file = std::io::BufWriter::new(temp);
    for (id, row) in kept {
        writeln!(file, "{id} {row}")?;
    }
    file.write_all(new.as_bytes())?;
    replace(file.into_inner()?, path)
}

/// Read all jobs of the pool, in the order of `ids`.
pub(super) fn read(q: &Queue, ids: &[String], snapshot: Option<&Ledger>) -> Vec<Result<Entry>> {
    let path = q.dir.join("receipts.copy");
    let many = ids.len() >= JOBS;
    let text = many.then(|| fs::read(&path).ok()).flatten();
    let text = text.unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    let (mut rows, mut lines) = (HashMap::new(), 0);
    for line in text.lines() {
        lines += 1;
        if let Some((id, row)) = line.split_once(' ') {
            rows.insert(id, row);
        }
    }
    let copy = |id: &str| {
        let (seen, text) = rows.get(id)?.split_once(' ')?;
        let same = look(&q.receipt(id))? == seen;
        let e = same.then(|| serde_json::from_str(text).ok())?;
        e.filter(Entry::closed)
    };
    let found = spread(ids, |id| match copy(id) {
        Some(e) => (Ok(e), true),
        None => (q.get_at(id, snapshot), false),
    });
    let new = |(e, copied): &(Result<Entry>, bool)| !copied && e.as_ref().is_ok_and(Entry::closed);
    let new = found.iter().zip(ids).filter(|(row, _)| new(row));
    let new: Vec<_> = new.map(|(_, id)| id).collect();
    let oversized = lines > 2 * ids.len();
    if many && (oversized || !new.is_empty()) {
        let fresh = spread(&new, |id| row(id, &q.receipt(id)));
        let fresh: String = fresh.into_iter().flatten().collect();
        if oversized {
            // Keep the rows we used without reopening those receipts.
            let kept = found
                .iter()
                .zip(ids)
                .filter(|((_, copied), _)| *copied)
                .map(|(_, id)| (id.as_str(), rows[id.as_str()]));
            let _ = compact(&path, kept, &fresh);
        } else if !fresh.is_empty() {
            // The last line can be torn. The next one must not become part of it.
            let _ = add(&path, &format!("\n{fresh}"));
        }
    }
    found.into_iter().map(|(e, _)| e).collect()
}
