//! One row of the list for many packages that are alike. A list has room for 64, and with one row
//! for all of them a new package has its check at once.
use super::*;

/// Up to so many packages have a row each, with just what it reads. Of more, so many are tried
/// with every file and show what all of them need.
pub(super) const FEW: usize = 8;

/// What the checks of such packages have in common.
#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct Alike {
    run: Vec<String>,
    each: String,
    build: [Vec<String>; 4],
}

/// That of this check, and the name of its package. None if it is not about a package, or if its
/// command holds more of it than the folder.
pub(super) fn alike(draft: &Draft) -> Option<(Alike, &str)> {
    let (folder, file) = draft.from.rsplit_once('/')?;
    let name = folder.rsplit('/').next().unwrap_or(folder);
    let any = format!("{}{NAME}", folder.strip_suffix(name)?);
    let put = |arg: &String| {
        // A script for a shell can begin with the way there.
        let (way, at) = match arg.strip_prefix("cd ") {
            Some(at) => ("cd ", at),
            None => ("", &**arg),
        };
        match at.strip_prefix(folder) {
            Some(rest) if rest.is_empty() || rest.starts_with(['/', ' ']) => {
                format!("{way}{any}{rest}")
            }
            _ => arg.clone(),
        }
    };
    let group = &draft.group;
    // Go downloads for the whole computer, and by itself where nobody did it before.
    let loads = group.keep.is_empty() && group.first.iter().any(|arg| arg == folder);
    let first = if loads { &vec![] } else { &group.first };
    let like = Alike {
        run: group.run.iter().map(put).collect(),
        each: format!("{any}/{file}"),
        build: [first, &group.first_needs, &group.keep, &group.env].map(Clone::clone),
    };
    let plain = !draft.from.contains(['*', '{', '!']) && group.fix.is_empty();
    (plain && like.run != group.run).then_some((like, name))
}

/// How many rows these take at least.
pub(super) fn count(found: &[Draft]) -> usize {
    let like: Vec<_> = found
        .iter()
        .filter_map(alike)
        .map(|(like, _)| like)
        .collect();
    found.len() - like.len() + BTreeSet::from_iter(like).len()
}

/// Takes those out that need no try of their own, because enough of the same kind get one.
pub(super) fn rest(found: &mut Vec<Draft>) -> Vec<Draft> {
    let mut seen: BTreeMap<Alike, usize> = BTreeMap::new();
    let (few, rest) = std::mem::take(found).into_iter().partition(|draft| {
        let count = alike(draft).map(|(like, _)| seen.entry(like).or_default());
        count.is_none_or(|count| {
            *count += 1;
            *count <= FEW
        })
    });
    *found = few;
    rest
}

/// Whether most of its kind passed. Then it gets just what those need, and shows by itself whether
/// that is enough.
pub(super) fn goes(draft: &Draft, passed: &[Draft]) -> bool {
    let like = alike(draft).map(|(like, _)| like);
    let same = |d: &&Draft| alike(d).map(|(like, _)| like) == like;
    passed.iter().filter(same).count() * 2 >= FEW
}

/// A row of the list, and where the checks are that it stands for, by package.
pub(super) struct Row {
    pub(super) group: Group,
    pub(super) of: BTreeMap<String, usize>,
}

pub(super) fn rows(drafts: &[Draft], files: &Files) -> Vec<Row> {
    let mut kinds: BTreeMap<Alike, BTreeMap<&str, usize>> = BTreeMap::new();
    for (at, draft) in drafts.iter().enumerate() {
        // That one needs every file.
        if draft.note != WIDE
            && let Some((like, name)) = alike(draft)
        {
            kinds.entry(like).or_default().insert(name, at);
        }
    }
    let kinds = kinds.iter();
    let mut rows: Vec<_> = kinds
        .filter_map(|(like, names)| row(like, names, drafts, files))
        .collect();
    let done: BTreeSet<_> = rows
        .iter()
        .flat_map(|row| row.of.values().copied())
        .collect();
    let alone = (0..drafts.len()).filter(|at| !done.contains(at));
    rows.extend(alone.map(|at| Row {
        group: drafts[at].group.clone(),
        of: BTreeMap::from([(drafts[at].group.id.clone(), at)]),
    }));
    rows.sort_by_key(|row| row.of.values().min().copied());
    // The name of a package is gone from that of its row.
    let mut ids = BTreeSet::new();
    for row in &mut rows {
        let own = row.group.id.clone();
        let mut next = (2..).map(|n| format!("{own}-{n}"));
        while !ids.insert(row.group.id.clone()) {
            row.group.id = next.next().expect("endless");
        }
    }
    rows
}

/// One row for these packages, where enough of them need nothing but their own folder and what
/// all of them get.
fn row(
    like: &Alike,
    names: &BTreeMap<&str, usize>,
    drafts: &[Draft],
    files: &Files,
) -> Option<Row> {
    let (parent, _) = like.each.split_once(NAME)?;
    // The package next to these that a file is in, and the rest of its path.
    let beside = |path: &str| {
        let (package, rest) = path.strip_prefix(parent)?.split_once('/')?;
        Some((package.to_owned(), rest.to_owned()))
    };
    let tried = |at: usize| drafts[at].seconds > 0.0;
    // With the others that it reads.
    let names = names.iter().map(|(name, at)| {
        let read = drafts[*at].seen.iter().filter(|p| !p.ends_with('/'));
        let read = read.filter_map(|path| Some(beside(path)?.0));
        let read = read.filter(|package| tried(*at) && package != name);
        (*name, *at, read.collect::<BTreeSet<_>>())
    });
    let names: Vec<_> = names.collect();
    // A package that reads another one has a row of its own. If there are more of these, what
    // most of them read goes to all.
    let mut read: BTreeMap<&String, usize> = BTreeMap::new();
    for other in names.iter().flat_map(|(.., others)| others) {
        *read.entry(other).or_default() += 1;
    }
    let mut read = Vec::from_iter(read);
    read.sort_by_key(|(_, count)| *count);
    let mut shared = BTreeSet::new();
    let of: BTreeMap<&str, usize> = loop {
        let of = names
            .iter()
            .filter(|(.., others)| others.is_subset(&shared));
        let of: BTreeMap<_, _> = of.map(|(name, at, _)| (*name, *at)).collect();
        match read.pop_if(|_| names.len() - of.len() > FEW / 2) {
            Some((name, _)) => shared.insert(name.clone()),
            None => break of,
        };
    };
    let out = files.keys().filter_map(|path| varying(&like.each, path));
    let out: Vec<_> = out.filter(|name| !of.contains_key(name)).collect();
    if of.len() <= FEW {
        return None;
    }

    // As if they were one package with the name that stands for all.
    let any = format!("{parent}{NAME}");
    let own = |path: &String, is: &dyn Fn(&str) -> bool| {
        let (package, rest) = beside(path)?;
        is(&package).then(|| format!("{any}/{rest}"))
    };
    let all = |path: &String| beside(path).is_none_or(|(package, _)| shared.contains(&package));
    let mut every = Files::new();
    for (path, id) in files {
        every.extend(own(path, &|name| of.contains_key(name)).map(|path| (path, id.clone())));
        every.extend(all(path).then(|| (path.clone(), id.clone())));
    }
    let mut seen = BTreeSet::new();
    for (name, at) in of.iter().filter(|(_, at)| tried(**at)) {
        let draft = &drafts[*at];
        seen.extend(
            draft
                .seen
                .iter()
                .filter_map(|path| own(path, &|one| one == *name)),
        );
        seen.extend(draft.seen.iter().filter(|path| all(path)).cloned());
        if draft.note == BLIND {
            seen.extend(every.keys().cloned());
        }
    }
    let shares = shared.iter().map(|name| format!("{parent}{name}/**"));
    let just = [format!("!{parent}*/**")].into_iter().chain(shares);
    let just = just.chain([format!("{any}/**")]).collect();
    let mut needs = needs(&every, &seen, Some(&any), just);
    needs.extend(out.into_iter().map(|name| match shared.contains(name) {
        true => format!("!{}", like.each.replace(NAME, name)),
        false => format!("!{parent}{name}/**"),
    }));

    let at = *of.values().find(|at| tried(**at))?;
    let short = |name: &str| group(name, vec![], vec![]).id;
    let (_, name) = alike(&drafts[at])?;
    let id = short(&drafts[at].group.id.replacen(&short(name), "", 1));
    let limit = of
        .values()
        .filter(|at| tried(**at))
        .map(|at| drafts[*at].group.seconds);
    let group = Group {
        id,
        run: like.run.clone(),
        first: like.build[0].clone(),
        each: Some(like.each.clone()),
        needs,
        seconds: limit.max()?,
        ..drafts[at].group.clone()
    };
    let of = of.into_iter().map(|(name, at)| (name.to_owned(), at));
    Some(Row {
        of: of.collect(),
        group,
    })
}
