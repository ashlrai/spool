//! One explicit repair, with the same verification, publication and lifetime
//! spending rules as a complete discovery mission. No generated files in the repo.
use super::*;

#[derive(clap::Args)]
pub struct Options {
    /// Source directory. All source and pin paths resolve here.
    #[arg(long, default_value = ".")]
    root: PathBuf,
    /// File the writer may replace. Repeat for a multi-file fix.
    #[arg(long, required = true, value_name = "FILE")]
    write: Vec<String>,
    /// Read-only file shared with all selected workers. Repeat as needed.
    #[arg(long, value_name = "FILE")]
    context: Vec<String>,
    /// Trusted checker or data file. Matching command arguments become absolute paths.
    #[arg(long, required = true, value_name = "FILE")]
    pin: Vec<String>,
    /// Allowed worker IDs, including readers. Repeat or separate with commas.
    #[arg(long, required = true, value_delimiter = ',', value_name = "ID")]
    resource: Vec<String>,
    /// Instructions the workers will receive.
    #[arg(long)]
    goal: String,
    /// Task family for routing evidence.
    #[arg(long, default_value = "repair")]
    family: String,
    /// Total dispatch units for all attempts and handoffs.
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
    budget: u32,
    /// Maximum number of proposals, subject to the budget.
    #[arg(long, default_value_t = 2, value_parser = clap::value_parser!(u8).range(1..=8))]
    attempts: u8,
    /// Time limit per check or worker call.
    #[arg(long, default_value_t = 120000, value_parser = clap::value_parser!(u64).range(1..=3600000))]
    timeout_ms: u64,
    /// Exact stdout line indicating the known failure on exit 1.
    #[arg(long, required_unless_present = "hint")]
    failure_line: Option<String>,
    /// Approved diagnostic for a JSON check. With --failure-line, supply at most one.
    #[arg(long, value_name = "ID=TEXT")]
    hint: Vec<String>,
    /// Queue only the exact job returned by a previous preview.
    #[arg(long, value_name = "JOB")]
    submit: Option<String>,
    /// Trusted local verifier argv. Runs even in preview, in a temporary directory.
    #[arg(last = true, required = true, num_args = 1.., value_name = "COMMAND")]
    verify: Vec<String>,
}

fn same_file(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    let (Ok(a), Ok(b)) = (a.metadata(), b.metadata()) else {
        return true;
    };
    #[cfg(unix)]
    let same = {
        use std::os::unix::fs::MetadataExt;
        (a.dev(), a.ino()) == (b.dev(), b.ino())
    };
    #[cfg(not(unix))]
    let same = (a.len(), a.created().ok(), a.modified().ok())
        == (b.len(), b.created().ok(), b.modified().ok());
    same
}

fn on_path(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths).find_map(|dir| {
            let path = dir.join(name);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                path.metadata()
                    .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
                    .then_some(path)
            }
            #[cfg(windows)]
            {
                [path, dir.join(format!("{name}.exe"))]
                    .into_iter()
                    .find(|p| p.is_file())
            }
            #[cfg(not(any(unix, windows)))]
            path.is_file().then_some(path)
        })
    })
}

impl Options {
    fn mission(
        mut self,
        pool: &Pool,
        state: Option<&Path>,
        pool_file: Option<&Path>,
    ) -> Result<Mission> {
        fn checked_file(
            root: &Path,
            state: Option<&Path>,
            pool_file: Option<&Path>,
            name: &str,
            path: PathBuf,
            kind: &str,
            group: &str,
        ) -> Result<PathBuf> {
            ensure!(
                path.starts_with(root),
                "keep {group} inside the repair root: {name:?}"
            );
            ensure!(
                !state.is_some_and(|dir| path.starts_with(dir)),
                "keep {group} outside the queue directory: {name:?}"
            );
            ensure!(
                path.is_file(),
                "{kind} {name:?} is not a file; choose a file instead"
            );
            ensure!(
                !pool_file.is_some_and(|pool_file| same_file(&path, pool_file)),
                "keep {group} separate from the pool file: {name:?}"
            );
            Ok(path)
        }
        let root = self.root.canonicalize().with_context(|| {
            format!(
                "invalid repair root {:?}; restore the directory or correct --root",
                self.root
            )
        })?;
        ensure!(
            root.is_dir(),
            "repair root {:?} is not a directory; correct --root to name a directory",
            self.root
        );
        ensure!(
            !self.goal.trim().is_empty(),
            "repair --goal cannot be blank"
        );
        ensure!(
            !self.family.trim().is_empty(),
            "repair --family cannot be blank"
        );
        ensure!(
            self.verify
                .first()
                .is_some_and(|exe| !exe.trim().is_empty()),
            "repair verifier executable cannot be blank"
        );
        if let Some(line) = self.failure_line.as_deref() {
            ensure!(
                !line.trim().is_empty(),
                "repair --failure-line cannot be blank"
            );
            ensure!(
                !line.contains(['\r', '\n']),
                "repair --failure-line must be a single line"
            );
        }
        // Spellings that resolve to one source must share one repair.
        let mut missing_files = BTreeSet::new();
        let mut resolved_paths = std::collections::BTreeMap::<String, PathBuf>::new();
        let mut resolved_files = Vec::with_capacity(self.write.len() + self.context.len());
        for name in self.write.iter_mut().chain(self.context.iter_mut()) {
            if missing_files.contains(name.as_str()) {
                continue;
            }
            let result = resolved_paths
                .get(name.as_str())
                .cloned()
                .map(Ok)
                .unwrap_or_else(|| root.join(name.as_str()).canonicalize());
            match result {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    missing_files.insert(name.clone());
                }
                result => {
                    if let Ok(path) = &result {
                        resolved_paths.insert(name.clone(), path.clone());
                    }
                    resolved_files.push((name, result));
                }
            }
        }
        if missing_files.len() == 1 {
            anyhow::bail!(
                "missing repair file {:?}; restore the file or correct --write or --context",
                missing_files.first().unwrap()
            );
        }
        ensure!(
            missing_files.is_empty(),
            "missing repair files {missing_files:?}; restore the files or correct --write or --context"
        );
        let mut file_errors = Vec::new();
        let mut seen_file_errors = BTreeSet::new();
        for (name, result) in resolved_files {
            let checked = (|| -> Result<()> {
                let path = result.with_context(|| {
                format!(
                    "invalid repair file {name:?}; restore the file or correct --write or --context"
                )
            })?;
                let path = checked_file(
                    &root,
                    state,
                    pool_file,
                    name,
                    path,
                    "repair file",
                    "repair files",
                )?;
                let rel = path
                    .strip_prefix(&root)
                    .ok()
                    .and_then(|item| item.to_str())
                    .context("expected a UTF-8 path")?;
                #[cfg(unix)]
                ensure!(
                    !rel.contains('\\'),
                    "repair file {rel:?} contains a literal backslash"
                );
                *name = rel.replace('\\', "/");
                Ok(())
            })();
            if let Err(error) = checked
                && seen_file_errors.insert(format!("{error:#}"))
            {
                file_errors.push(error);
            }
        }
        if file_errors.len() == 1 {
            return Err(file_errors.remove(0));
        }
        if !file_errors.is_empty() {
            anyhow::bail!(
                "{}",
                file_errors
                    .iter()
                    .map(|e| format!("{e:#}"))
                    .collect::<Vec<_>>()
                    .join("; ")
            );
        }
        // Option order has no meaning and must not fund the same repair twice.
        self.write.sort();
        self.context.sort();
        self.resource.sort();
        let has_file = |list: &[String], path: &Path| {
            list.iter().any(|item| same_file(&root.join(item), path))
        };
        for (list, flag, kind) in [
            (&self.write, "--write", "writable"),
            (&self.context, "--context", "context"),
        ] {
            let mut overlaps = BTreeSet::new();
            let mut duplicates = BTreeSet::new();
            for (index, name) in list.iter().enumerate() {
                let path = root.join(name);
                if flag == "--context" && has_file(&self.write, &path) {
                    overlaps.insert(name);
                    continue;
                }
                if has_file(&list[..index], &path) {
                    duplicates.insert(name);
                }
            }
            if overlaps.len() == 1 {
                anyhow::bail!(
                    "file {:?} is listed in both --write and --context; remove it from --context",
                    overlaps.first().unwrap()
                );
            }
            ensure!(
                overlaps.is_empty(),
                "files {overlaps:?} are listed in both --write and --context; remove them from --context"
            );
            if duplicates.len() == 1 {
                anyhow::bail!(
                    "duplicate {flag} file {:?}; list each {kind} file once",
                    duplicates.first().unwrap()
                );
            }
            ensure!(
                duplicates.is_empty(),
                "duplicate {flag} files {duplicates:?}; list each {kind} file once"
            );
        }
        let mut enabled: Vec<&str> = pool
            .resources
            .iter()
            .filter(|(_, r)| !r.disabled)
            .map(|(k, _)| k.as_str())
            .collect();
        enabled.sort();
        let mut resources = BTreeSet::new();
        let mut duplicate_resources = BTreeSet::new();
        let mut unknown = BTreeSet::new();
        let mut disabled = BTreeSet::new();
        for key in &self.resource {
            if !resources.insert(key) {
                duplicate_resources.insert(key);
                continue;
            }
            match pool.resources.get(key) {
                None => {
                    unknown.insert(key);
                }
                Some(r) if r.disabled => {
                    disabled.insert(key);
                }
                Some(_) => {}
            }
        }
        if !unknown.is_empty() {
            let problem = if unknown.len() > 1 {
                format!("unknown repair resources {unknown:?}")
            } else {
                format!("unknown repair resource {:?}", unknown.first().unwrap())
            };
            if enabled.is_empty() {
                anyhow::bail!("{problem}; no enabled resources in the pool");
            }
            anyhow::bail!(
                "{problem}; choose an enabled resource: {}",
                enabled.join(", ")
            );
        }
        if !disabled.is_empty() {
            let (problem, target) = if disabled.len() > 1 {
                (format!("disabled repair resources {disabled:?}"), "them")
            } else {
                (
                    format!("disabled repair resource {:?}", disabled.first().unwrap()),
                    "it",
                )
            };
            if enabled.is_empty() {
                anyhow::bail!("{problem}; enable {target} in the pool or add an enabled resource");
            }
            anyhow::bail!(
                "{problem}; enable {target} in the pool or choose: {}",
                enabled.join(", ")
            );
        }
        if duplicate_resources.len() == 1 {
            anyhow::bail!(
                "duplicate repair resource {:?}; list each resource once",
                duplicate_resources.first().unwrap()
            );
        }
        ensure!(
            duplicate_resources.is_empty(),
            "duplicate repair resources {duplicate_resources:?}; list each resource once"
        );
        let least = pool
            .actions
            .values()
            .filter(|a| {
                a.readers
                    .iter()
                    .chain([&a.writer])
                    .all(|k| resources.contains(k))
            })
            .map(|a| a.units(pool))
            .min();
        match least {
            Some(need) if need <= u64::from(self.budget) => {}
            Some(need) => anyhow::bail!(
                "repair budget {} is below the cheapest matching action ({need}); raise --budget to at least {need}",
                self.budget
            ),
            None => anyhow::bail!(
                "no complete action uses only the listed --resource workers; include every reader and writer of an action"
            ),
        }
        let malformed: BTreeSet<_> = self
            .hint
            .iter()
            .filter(|hint| {
                !hint
                    .split_once('=')
                    .is_some_and(|(id, text)| !id.trim().is_empty() && !text.trim().is_empty())
            })
            .map(|hint| {
                if hint
                    .split_once('=')
                    .is_some_and(|(id, _)| id.trim().is_empty())
                {
                    "<blank ID>".to_owned()
                } else if !hint.contains('=') {
                    "<missing =>".to_owned()
                } else {
                    hint.clone()
                }
            })
            .collect();
        if malformed.len() == 1 {
            anyhow::bail!("expected --hint ID=TEXT: {:?}", malformed.first().unwrap());
        }
        ensure!(
            malformed.is_empty(),
            "expected --hint ID=TEXT for each hint: {malformed:?}"
        );
        let mut hints = Map::new();
        let mut duplicate_hints = BTreeSet::new();
        for hint in &self.hint {
            let (id, text) = hint.split_once('=').unwrap();
            if hints.insert(id.into(), text.into()).is_some() {
                duplicate_hints.insert(id);
            }
        }
        if duplicate_hints.len() == 1 {
            anyhow::bail!(
                "duplicate repair hint {:?}; use each --hint ID once",
                duplicate_hints.first().unwrap()
            );
        }
        ensure!(
            duplicate_hints.is_empty(),
            "duplicate repair hints {duplicate_hints:?}; use each --hint ID once"
        );
        ensure!(
            self.failure_line.is_none() || hints.len() <= 1,
            "with --failure-line, supply at most one --hint"
        );
        if hints.is_empty() && self.failure_line.is_some() {
            hints.insert(
                "check".into(),
                "The selected check failed. Address the stated goal.".into(),
            );
        }
        let files = [self.write.as_slice(), self.context.as_slice()].concat();
        let exe_arg = self.verify[0].as_str();
        let exe_is_path = exe_arg.contains(['/', '\\']) || matches!(exe_arg, "." | "..");
        let exe = if exe_is_path {
            Some(
                root.join(exe_arg)
                    .canonicalize()
                    .with_context(|| format!("invalid repair verifier executable {exe_arg:?}; restore the executable or correct the verifier command"))?,
            )
        } else if let Some(path) = on_path(exe_arg) {
            #[cfg(unix)]
            {
                Some(path.canonicalize()?)
            }
            #[cfg(not(unix))]
            {
                let _ = path;
                None
            }
        } else {
            Some(root.join(exe_arg).canonicalize().ok().with_context(|| {
                format!("invalid repair verifier executable {exe_arg:?}: not found on PATH; install it or correct the verifier command")
            })?)
        };
        if let Some(exe) = &exe {
            ensure!(
                exe.is_file(),
                "repair verifier executable {exe_arg:?} is not a file; correct the verifier command to name an executable file"
            );
            ensure!(
                !has_file(&files, exe),
                "repair verifier executable cannot be a worker file: {exe_arg:?}"
            );
        }
        let mut missing_pins = BTreeSet::new();
        let mut resolved_pins = Vec::with_capacity(self.pin.len());
        let mut pin_paths = std::collections::BTreeMap::<String, PathBuf>::new();
        for name in &self.pin {
            if missing_pins.contains(name) {
                continue;
            }
            let result = pin_paths
                .get(name)
                .cloned()
                .map(Ok)
                .unwrap_or_else(|| root.join(name).canonicalize());
            match result {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    missing_pins.insert(name);
                }
                result => {
                    if let Ok(path) = &result {
                        pin_paths.insert(name.clone(), path.clone());
                    }
                    resolved_pins.push((name, result));
                }
            }
        }
        if missing_pins.len() == 1 {
            anyhow::bail!(
                "missing repair pin {:?}; restore the file or correct --pin",
                missing_pins.first().unwrap()
            );
        }
        ensure!(
            missing_pins.is_empty(),
            "missing repair pins {missing_pins:?}; restore the files or correct --pin"
        );
        let mut pins = BTreeSet::<PathBuf>::new();
        let mut conflicts = BTreeSet::new();
        let mut duplicates = BTreeSet::new();
        let mut pin_errors = Vec::new();
        let mut seen_pin_errors = BTreeSet::new();
        for (name, result) in resolved_pins {
            let file = result
                .with_context(|| {
                    format!("invalid repair pin {name:?}; restore the file or correct --pin")
                })
                .and_then(|path| {
                    checked_file(
                        &root,
                        state,
                        pool_file,
                        name,
                        path,
                        "repair pin",
                        "checker pins",
                    )
                });
            let file = match file {
                Ok(file) => file,
                Err(error) => {
                    if seen_pin_errors.insert(format!("{error:#}")) {
                        pin_errors.push(error);
                    }
                    continue;
                }
            };
            if has_file(&files, &file) {
                conflicts.insert(name);
                continue;
            }
            if pins.iter().any(|other| same_file(other, &file)) {
                duplicates.insert(name);
                continue;
            }
            if let Err(error) = file.to_str().context("expected a UTF-8 checker path") {
                if seen_pin_errors.insert(format!("{error:#}")) {
                    pin_errors.push(error);
                }
                continue;
            }
            pins.insert(file);
        }
        if conflicts.len() == 1 {
            anyhow::bail!(
                "keep checker pins separate from worker files: {:?}",
                conflicts.first().unwrap()
            );
        }
        ensure!(
            conflicts.is_empty(),
            "keep checker pins separate from worker files: {conflicts:?}"
        );
        if pin_errors.len() == 1 {
            return Err(pin_errors.remove(0));
        }
        if !pin_errors.is_empty() {
            anyhow::bail!(
                "{}",
                pin_errors
                    .iter()
                    .map(|e| format!("{e:#}"))
                    .collect::<Vec<_>>()
                    .join("; ")
            );
        }
        if duplicates.len() == 1 {
            anyhow::bail!(
                "duplicate repair pin {:?}; list each pin once",
                duplicates.first().unwrap()
            );
        }
        ensure!(
            duplicates.is_empty(),
            "duplicate repair pins {duplicates:?}; list each pin once"
        );
        if let Some(exe) = exe {
            let resolved = if exe.starts_with(&root) {
                pins.iter().find(|p| same_file(p, &exe)).with_context(|| {
                    format!(
                        "verifier executable {:?} is an unpinned file; list it with --pin",
                        self.verify[0]
                    )
                })?
            } else {
                &exe
            };
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                ensure!(
                    exe.metadata()?.permissions().mode() & 0o111 != 0,
                    "repair verifier executable {:?} lacks execute permission; grant it with chmod u+x before retrying",
                    self.verify[0]
                );
            }
            self.verify[0] = resolved
                .to_str()
                .context("expected a UTF-8 verifier executable path")?
                .into();
        }
        #[cfg(unix)]
        for (list, kind) in [(&self.write, "writable"), (&self.context, "context")] {
            use std::os::unix::fs::MetadataExt;
            for name in list {
                ensure!(
                    root.join(name).metadata()?.nlink() == 1,
                    "repair {kind} file {name:?} has multiple hard links; replace it with an independent copy before retrying"
                );
            }
        }
        let mut unpinned = BTreeSet::new();
        let mut empty_dirs = BTreeSet::new();
        let mut missing = BTreeSet::new();
        let mut resolved = std::collections::BTreeMap::<String, String>::new();
        for arg in &mut self.verify[1..] {
            if missing.contains(arg) {
                continue;
            }
            if let Some(previous) = resolved.get(arg.as_str()) {
                *arg = previous.clone();
                continue;
            }
            let original = arg.clone();
            let known = pin_paths
                .get(&original)
                .or_else(|| resolved_paths.get(&original));
            let path = match known
                .cloned()
                .map(Ok)
                .unwrap_or_else(|| root.join(arg.as_str()).canonicalize())
            {
                Ok(path) => path,
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::NotFound
                            | std::io::ErrorKind::NotADirectory
                            | std::io::ErrorKind::InvalidFilename
                    ) =>
                {
                    let path = Path::new(arg.as_str());
                    ensure!(
                        !path.is_absolute()
                            && !path
                                .components()
                                .any(|c| matches!(c, std::path::Component::ParentDir)),
                        "keep verifier arguments inside the repair root: {arg:?}"
                    );
                    missing.insert(arg.clone());
                    continue;
                }
                Err(e) => anyhow::bail!("invalid repair verifier argument {arg:?}: {e}"),
            };
            if let Some(pin) = pins.iter().find(|p| same_file(p, &path)) {
                *arg = pin
                    .to_str()
                    .context("expected a UTF-8 checker path")?
                    .into();
            } else if let Some(file) = files.iter().find(|file| same_file(&root.join(file), &path))
            {
                *arg = if file.starts_with('-') {
                    format!("./{file}")
                } else {
                    file.clone()
                };
            } else if path.is_file() {
                unpinned.insert(arg.clone());
            } else if path.is_dir() && !path.starts_with(&root) {
                anyhow::bail!("keep verifier directories inside the repair root: {arg:?}");
            } else if path.is_dir() && !files.iter().any(|file| root.join(file).starts_with(&path))
            {
                empty_dirs.insert(arg.clone());
            } else if let Ok(rel) = path.strip_prefix(&root)
                && (Path::new(arg.as_str()).is_absolute() || root.join(arg.as_str()) != path)
                && files.iter().any(|file| Path::new(file).starts_with(rel))
            {
                // The check must read the proposal, not the original directory.
                *arg = Path::new(".")
                    .join(rel)
                    .to_str()
                    .context("expected a UTF-8 path")?
                    .into();
            }
            resolved.insert(original, arg.clone());
        }
        if empty_dirs.len() == 1 {
            anyhow::bail!(
                "verifier directory {:?} has no worker files; list the needed files with --write or --context",
                empty_dirs.first().unwrap()
            );
        }
        ensure!(
            empty_dirs.is_empty(),
            "verifier directories {empty_dirs:?} have no worker files; list the needed files with --write or --context"
        );
        if unpinned.len() == 1 {
            let arg = unpinned.first().unwrap();
            anyhow::bail!(
                "verifier argument {arg:?} is an unpinned file; list it with --pin or use a worker file"
            );
        }
        ensure!(
            unpinned.is_empty(),
            "verifier arguments are unpinned files: {unpinned:?}; list each with --pin or use worker files"
        );
        Ok(Mission {
            version: 1,
            family: self.family,
            goal: self.goal,
            root,
            files,
            writable: self.write,
            verify: self.verify,
            verify_files: pins.into_iter().collect(),
            guards: vec![],
            verify_hints: hints,
            verify_failure_line: self.failure_line,
            budget: self.budget,
            timeout_ms: self.timeout_ms,
            attempts: self.attempts,
            requires: vec![],
            allow_resources: self.resource,
            public: false,
            last_time: String::new(),
            limits: Map::new(),
            revision: None,
            source: Default::default(),
        })
    }
}

impl Campaign {
    pub(super) fn repair(m: &Mission, pool: &Pool) -> Result<Self> {
        let t = Template::from_mission(&m.root, &m.root, m.clone())?;
        let paths = m
            .writable
            .iter()
            .map(|p| hash(&m.root.join(p)))
            .collect::<Result<_>>()?;
        let pool_sha256 = hash(pool)?;
        let pin = hash(&("repair-v1", &t.mission, &t.verifier, &pool_sha256))?;
        Ok(Self {
            profile: Discovery {
                version: 1,
                mission: None,
                missions: Some(vec![m.root.clone()]),
                max_jobs: 1,
                budget: m.budget,
                backlog: 64,
                priority: 0,
            },
            templates: vec![t],
            targets: vec![Target::Mission { index: 0, paths }],
            now_sha256: pool_sha256.clone(),
            pool_sha256,
            pin,
        })
    }

    pub(super) fn repair_job(&self) -> Result<String> {
        Ok(format!("find-{}", hash(&self.snapshot(0)?.identity)?))
    }
}

pub(in crate::queue) fn run(
    q: &Queue,
    pool: &Pool,
    pool_path: &Path,
    mut opts: Options,
) -> Result<Value> {
    let submit = opts.submit.take();
    let state = q.dir.canonicalize().ok();
    let pool_file = pool_path.canonicalize().ok();
    let mission = opts.mission(pool, state.as_deref(), pool_file.as_deref())?;
    let mut campaign = Campaign::repair(&mission, pool)?;
    let mut job = campaign.repair_job()?;
    // The pool can change after a submit. The job's name holds the one it began with.
    if let Some(id) = submit.as_ref().filter(|id| **id != job && reserved(id))
        && q.path(id).try_exists()?
    {
        campaign.pool_sha256 = match terms::first(q, &format!("repair-{}", &id[5..]))? {
            Some(first) => hash(&first)?,
            None => q.get(id)?.identity.pool_sha256,
        };
        let t = &campaign.templates[0];
        campaign.pin = hash(&(
            "repair-v1",
            &t.mission,
            &t.verifier,
            &campaign.pool_sha256,
        ))?;
        job = campaign.repair_job()?;
    }
    ensure!(
        submit.as_ref().is_none_or(|id| id == &job),
        "repair inputs changed since preview; run without --submit to preview the current job"
    );
    let mut report = json!({
        "version":1, "preview":submit.is_none(), "files":mission.files,
        "writable":mission.writable, "resources":mission.allow_resources,
        "budget":mission.budget, "attempts":mission.attempts,
        "pinned_files":mission.verify_files.len(), "pool_sha256":campaign.pool_sha256,
    });
    let id = format!("repair-{}", &job[5..]);
    // A known job needs only its own receipt, not a scan of the whole queue.
    if q.path(&job).try_exists()? {
        let e = q.get(&job)?;
        // It can be in a later pool now.
        let mut found = e.identity.clone();
        found.pool_sha256.clone_from(&campaign.pool_sha256);
        ensure!(
            found == campaign.snapshot(0)?.identity,
            "discovery receipt changed"
        );
        let grant_path = q.path(&job).join("grant.json");
        if submit.is_some() && !grant_path.try_exists()? {
            let grant = Grant {
                id: id.clone(),
                pin: campaign.pin.clone(),
                job: job.clone(),
                target: campaign.targets[0].clone(),
                units: mission.budget,
            };
            ensure!(
                e.grant_sha256.as_deref() == Some(hash(&grant)?.as_str()),
                "discovery grant changed"
            );
            let tmp = grant_path.with_extension(format!("json.{}.tmp", std::process::id()));
            std::fs::write(&tmp, serde_json::to_vec(&grant)?)?;
            std::fs::rename(&tmp, &grant_path)?;
        }
        let grant = Grant::load(&grant_path, &e)
            .with_context(|| format!("cannot read grant.json for repair job {job}"))?;
        let owned = grant.id == id;
        ensure!(
            !owned || (grant.pin == campaign.pin && grant.units == mission.budget),
            "discovery profile changed"
        );
        report["state"] = json!("duplicate");
        report["job"] = json!(job);
        report["status"] = json!(e.status);
        if submit.is_none() {
            report["campaign"] = json!(grant.id);
        }
        report["granted_units"] = json!(if owned { grant.units } else { 0 });
        return Ok(report);
    }
    let next = |state: &str| {
        json!(if state == "paused" {
            "resume the queue, then retry --submit with this job"
        } else {
            "wait for the consumer to stop, then retry --submit with this job"
        })
    };
    if submit.is_some() {
        let state = if q.stopping()? && q.consumer_active()? {
            Some("stopped")
        } else if q.paused()? || q.holding()? {
            Some("paused")
        } else {
            None
        };
        if let Some(state) = state {
            let granted = if q.path(&job).try_exists()? {
                let e = q.get(&job)?;
                let grant = Grant::load(&q.path(&job).join("grant.json"), &e)?;
                if grant.id == id { grant.units } else { 0 }
            } else {
                0
            };
            report["state"] = json!(state);
            report["job"] = json!(job);
            report["next"] = next(state);
            report["granted_units"] = json!(granted);
            return Ok(report);
        }
        let clean = q.dir.join("discovery-clean").join(format!("{id}.json"));
        if clean.try_exists()?
            && let Ok(cache) = read::<CleanCache>(&clean)
            && cache.pin == campaign.pin
            && cache.clean.get(&0) == Some(&job)
        {
            report["state"] = json!("clean");
            report["granted_units"] = json!(0);
            return Ok(report);
        }
    }
    let opts = super::Options {
        id,
        profile: Source::Repair {
            mission: Box::new(mission),
            expected: job.clone(),
        },
        plan: submit.is_none(),
        for_seconds: 0,
        interval_seconds: 30,
    };
    let mut cap = if opts.plan {
        // This campaign can only fund its own job, which is not queued yet.
        // A preview has nothing to account for in the rest of the queue.
        Capacity::default()
    } else {
        Capacity::load(q, &campaign, &opts.id)?
    };
    let item = if !opts.plan
        && let Some(reason) = cap.blocked(&campaign, &campaign.targets[0], campaign.profile.budget)
    {
        json!({"state":reason})
    } else {
        if !opts.plan {
            let pin_path = q.dir.join("discovery").join(format!("{}.json", opts.id));
            let saved = match pin_path.symlink_metadata() {
                Ok(meta) => {
                    ensure!(meta.is_file(), "discovery profile changed");
                    // A torn pin funded nothing: this job has no receipt yet.
                    serde_json::from_slice::<Value>(&std::fs::read(&pin_path)?).ok()
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(e.into()),
            };
            if let Some(saved) = saved {
                ensure!(saved == campaign.pin, "discovery profile changed");
            } else {
                if let Some(parent) = pin_path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let tmp = pin_path.with_extension(format!("json.{}.tmp", std::process::id()));
                std::fs::write(&tmp, serde_json::to_vec(&campaign.pin)?)?;
                std::fs::rename(&tmp, &pin_path)?;
            }
        }
        let cancelled = AtomicBool::new(false);
        let generation = if opts.plan { 0 } else { q.stop_generation()? };
        let mut scanner = Scanner {
            q,
            pool,
            pool_path,
            opts,
            cancelled: &cancelled,
            first: None,
            pin: campaign.pin.clone(),
            end: None,
            generation,
            clean: Default::default(),
            check_errors: Default::default(),
            added: vec![],
        };
        let item = scanner.inspect(&campaign, 0, &mut cap);
        if submit.is_none() {
            item.and_then(|item| {
                // inspect already reloaded the inputs before reporting a check error.
                if item["state"] != "check_error" {
                    scanner.reload()?;
                }
                Ok(item)
            })
            .map_err(|e| anyhow::anyhow!("repair stopped during preview, nothing queued: {e:#}"))?
        } else {
            item?
        }
    };
    report["state"] = item["state"].clone();
    if item["state"] == "check_error" {
        report["next"] = json!(
            "the check neither passed nor reported an approved failure consistently; it runs in a temporary directory with only the --write and --context files, so list the files it needs there, then make it print the exact --failure-line and exit 1, or report a --hint ID"
        );
    }
    // A held job claims its files with nothing running. Name what a smaller job waits for.
    if item["state"] == "active" {
        let paths = campaign.targets[0].paths();
        let mut blockers = Vec::new();
        for e in q.entries()?.0 {
            let path = q.path(&e.id).join("grant.json");
            if (e.resumable()
                || (e.status == Status::Held && e.reason.as_deref() != Some("input_changed")))
                && path.try_exists()?
                && Grant::load(&path, &e)?
                    .target
                    .paths()
                    .iter()
                    .any(|p| paths.contains(p))
            {
                blockers.push(json!({"job":e.id,"status":e.status,"reason":e.reason}));
            }
        }
        report["blocked_by"] = json!(blockers);
    }
    // The queue can also pause or stop while the check runs.
    if let Some(state @ ("paused" | "stopped")) = item["state"].as_str() {
        report["job"] = json!(job);
        report["next"] = next(state);
    }
    for key in ["job", "diagnostics", "status", "campaign"] {
        if let Some(value) = item.get(key) {
            report[key] = value.clone();
        }
    }
    report["granted_units"] = json!(cap.granted);
    Ok(report)
}
