//! What a judge is shown of a change that has landed. One that is too long for a call comes in
//! parts, and what nobody can show is named instead.
use super::*;

/// So many judges read one change, each another part of it.
pub const PARTS: usize = 6;
/// So many of its files are named with their size.
const NAMED: usize = 40;

/// What no judge has seen yet of a change that is too long for one call.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Rest {
    pub files: Vec<String>,
    /// Where it goes on in the first of them.
    from: usize,
    /// How many judges had a part before.
    pub parts: usize,
}

/// A landed change as another worker sees it: what it says about itself and
/// what it did, but not who wrote it.
pub struct Shown {
    head: String,
    files: Vec<File>,
    before: Rest,
}

struct File {
    name: String,
    /// What it was and what it is, for Git.
    blobs: [String; 2],
    diff: String,
    /// It is no text, so its name and size have to do.
    blind: bool,
}

impl Shown {
    pub fn of(p: &Round, change: &Change, around: &str) -> Result<Self> {
        let commit = change.commit.as_deref().context("missing commit")?;
        let said = p.tree.text(&["log", "-1", "--format=%B", commit])?;
        let said = said.split("\n\nSpool-Job: ").next().unwrap_or_default();
        let aim = match &*change.angle {
            SIMPLIFY => "This was only meant to say the same in less code.\n\n",
            FIRST_TESTS => {
                "These are the first tests of this code, which stayed as it was. Look for one that \
                 holds on to something wrong.\n\n"
            }
            _ => "",
        };
        Ok(Self {
            head: format!("{aim}{said}{}\n\n", takes_back(p, change)),
            files: files(&p.tree, commit, around)?,
            before: Rest::default(),
        })
    }

    /// The same as one of several parts: what comes after this, or all of it. Tests come first
    /// and long files last, because the end has the least chance to be read.
    pub fn part(mut self, tree: &Tree, tests: &[String], after: Option<&Rest>) -> Result<Self> {
        if let Some(rest) = after {
            let at = |file: &File| rest.files.iter().position(|name| *name == file.name);
            self.files.retain(|file| at(file).is_some());
            self.files.sort_by_key(at);
            if let Some(first) = self.files.first_mut() {
                first.diff = first.diff.get(rest.from..).unwrap_or_default().into();
            }
            self.before = rest.clone();
        } else {
            let last = |file: &File| (!tests.contains(&file.name), file.diff.len());
            self.files.sort_by_key(last);
        }
        self.head.push_str(&format!(
            "This is part {} of it, because all of it is too long for one answer.",
            self.before.parts + 1
        ));
        if self.before.from > 0 {
            self.head.push_str(" It goes on within the first file.");
        }
        self.head.push_str(" These files are left:");
        let sizes = sizes(tree, self.files.iter().take(NAMED))?;
        for (file, size) in self.files.iter().zip(sizes) {
            self.head.push_str(&format!("\n- {}, {size}", file.name));
        }
        if let more @ 1.. = self.files.len().saturating_sub(NAMED) {
            self.head.push_str(&format!("\n- and {more} more"));
        }
        self.head.push_str("\n\n");
        Ok(self)
    }

    pub fn text(&self) -> String {
        let diffs = self.files.iter().map(|file| &*file.diff);
        [&*self.head].into_iter().chain(diffs).collect()
    }

    /// The files whose lines nobody can be shown.
    pub fn blind(&self) -> Vec<String> {
        let blind = self.files.iter().filter(|file| file.blind);
        blind.map(|file| file.name.clone()).collect()
    }

    /// Whether so much of the text shows more than what it says about itself.
    pub fn shows(&self, kept: &str) -> bool {
        let diff = kept.get(self.head.len()..).unwrap_or_default();
        diff.lines().any(|line| line.trim().chars().count() >= 8)
    }

    /// What is left for the next one, if this much of the text is shown.
    pub fn left(&self, kept: usize) -> Option<Rest> {
        let mut at = self.head.len();
        for (index, file) in self.files.iter().enumerate() {
            let end = at + file.diff.len();
            if kept >= end {
                at = end;
                continue;
            }
            // Nobody sees all of a line that was cut, so the next one does.
            let seen = file.diff.get(..kept.saturating_sub(at)).unwrap_or_default();
            let seen = seen.rfind('\n').map_or(seen.len(), |end| end + 1);
            let names = self.files[index..].iter().map(|file| file.name.clone());
            return Some(Rest {
                files: names.collect(),
                from: seen + if index == 0 { self.before.from } else { 0 },
                parts: self.before.parts + 1,
            });
        }
        None
    }
}

/// What a commit did to each file. A merge shows what it brought.
fn files(tree: &Tree, commit: &str, around: &str) -> Result<Vec<File>> {
    let before = format!("{commit}^1");
    // A project can tell Git to take a file for no text. A judge reads it anyway.
    let args = ["diff-tree", "-r", "-z", "--raw", "-p", "--text"];
    let more = ["--no-ext-diff", "--no-abbrev", around, &before, commit];
    let out = tree.git(&[&args[..], &more].concat(), &[])?;
    ensure!(out.success, "Git could not say what a change did");
    let mut rest = &out.stdout[..];
    let mut rows = vec![];
    while rest.starts_with(b":") {
        let mut fields = rest.splitn(3, |byte| *byte == 0);
        let mut next = || fields.next().context("incomplete answer of Git");
        let (row, name) = (next()?, next()?);
        rows.push([row, name].map(|field| String::from_utf8_lossy(field).into_owned()));
        rest = next()?;
    }
    // Every line of a file has a mark before it, so only its first one can look like this.
    let mut diffs: Vec<Vec<u8>> = vec![];
    for line in rest
        .strip_prefix(b"\0")
        .unwrap_or(rest)
        .split_inclusive(|byte| *byte == b'\n')
    {
        if line.starts_with(b"diff --git ") {
            diffs.push(vec![]);
        }
        if let Some(diff) = diffs.last_mut() {
            diff.extend(line);
        }
    }
    let mut diffs = diffs.into_iter();
    let mut files: Vec<_> = rows
        .into_iter()
        .map(|[row, name]| {
            let fields: Vec<_> = row.split(' ').collect();
            let field = |at: usize| fields.get(at).copied().unwrap_or_default();
            // What was a file and is a link now has two: one that goes and one that comes.
            let many = if field(4) == "T" { 2 } else { 1 };
            let raw = diffs.by_ref().take(many).flatten().collect::<Vec<_>>();
            let blind = raw.contains(&0) && std::str::from_utf8(&raw).is_err();
            // One of these ends the text for some agents.
            let diff = String::from_utf8_lossy(&raw).replace('\0', "␀");
            File {
                blobs: [field(2), field(3)].map(str::to_owned),
                diff: if blind { String::new() } else { diff },
                blind,
                name,
            }
        })
        .collect();
    let mut blind: Vec<_> = files.iter_mut().filter(|file| file.blind).collect();
    let sizes = sizes(tree, blind.iter().map(|file| &**file))?;
    for (file, size) in blind.iter_mut().zip(sizes) {
        let name = &file.name;
        file.diff = format!("[{name} is no text, so nobody can show it here: {size}.]\n");
    }
    Ok(files)
}

/// How large each of them was before and is now.
fn sizes<'a>(tree: &Tree, files: impl Iterator<Item = &'a File>) -> Result<Vec<String>> {
    let ids: String = files
        .flat_map(|file| &file.blobs)
        .map(|id| format!("{id}\n"))
        .collect();
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let form = ["cat-file", "--batch-check=%(objectsize)"];
    let out = String::from_utf8(tree.git(&form, ids.as_bytes())?.stdout)?;
    // One that is not there has a word in place of a number.
    let sizes: Vec<_> = out.lines().map(|line| line.parse::<u64>().ok()).collect();
    let said = sizes.chunks(2).map(|pair| match pair {
        [Some(was), Some(is)] => format!("{was} bytes before and {is} now"),
        [None, Some(is)] => format!("new, {is} bytes"),
        [Some(was), None] => format!("gone, {was} bytes before"),
        _ => "of unknown size".into(),
    });
    Ok(said.collect())
}
