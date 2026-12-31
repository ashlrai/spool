//! Review a proposed public-run enrollment. Never enroll, collect, or publish.
#[cfg(target_os = "linux")]
use crate::{
    spec::{Pool, hash, identifier},
    store::now,
};
#[cfg(target_os = "linux")]
use serde::Deserialize;
use serde_json::{Value, json};
#[cfg(target_os = "linux")]
use std::collections::BTreeSet;
use std::path::Path;

#[cfg(target_os = "linux")]
const DRAFT: &str = "run-enrollment.draft.json";
#[cfg(target_os = "linux")]
const MAX_DRAFT: u64 = 32 * 1024;
#[cfg(target_os = "linux")]
const MAX_POOL: u64 = 2 * 1024 * 1024;
#[cfg(target_os = "linux")]
const MAX_ROUTES: usize = 64;
#[cfg(target_os = "linux")]
const LAST_UTC_SECOND: u64 = 253_402_300_799;

#[cfg(target_os = "linux")]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    version: u8,
    state: String,
    scope: String,
    repository: String,
    consent_epoch: String,
    factory_id: String,
    pool_sha256: String,
    not_before_utc: u64,
    routes: Vec<Route>,
}

#[cfg(target_os = "linux")]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Route {
    resource: String,
    route: String,
    provider: String,
    adapter_sha256: String,
    executable_sha256: String,
    proof_protocol: u8,
}

#[cfg(target_os = "linux")]
fn hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

fn status(state: &'static str, reason: &'static str) -> Value {
    json!({
        "version": 1, "status": state, "reason": reason,
        "collection_enabled": false, "export_enabled": false
    })
}

#[cfg(target_os = "linux")]
fn invalid() -> Value {
    status("unavailable", "invalid_draft")
}

#[cfg(target_os = "linux")]
fn unavailable() -> Value {
    status("unavailable", "unsafe_or_unreadable")
}

#[cfg(target_os = "linux")]
fn missing() -> Value {
    status("not_configured", "missing_draft")
}

/// This is only a shape and selected-pool check. Declared route pins are not
/// verified executables, no factory has consented, and no receipt is created.
#[cfg(target_os = "linux")]
fn validate(raw: &[u8], pool: &Pool, at: u64) -> Value {
    let Ok(draft) = serde_json::from_slice::<Draft>(raw) else {
        return invalid();
    };
    if draft.version != 1
        || draft.state != "review_only"
        || draft.scope != "ashlr_public_build"
        || draft.repository != "ashlrai/spool"
        || draft.consent_epoch != "ashlr-public-build-v1"
        || !hex(&draft.factory_id, 32)
        || !hex(&draft.pool_sha256, 64)
        || draft.not_before_utc == 0
        || draft.not_before_utc > LAST_UTC_SECOND
        || draft.routes.is_empty()
        || draft.routes.len() > MAX_ROUTES
    {
        return invalid();
    }
    let mut resources = BTreeSet::new();
    for route in &draft.routes {
        if identifier(&route.resource).is_err()
            || !resources.insert(&route.resource)
            || route.route != "engine_local"
            || route.provider != "codex"
            || route.proof_protocol != 1
            || !hex(&route.adapter_sha256, 64)
            || !hex(&route.executable_sha256, 64)
        {
            return invalid();
        }
    }
    let Ok(current) = hash(pool) else {
        return unavailable();
    };
    if draft.pool_sha256 != current {
        return status("unavailable", "pool_changed");
    }
    if draft.not_before_utc < at {
        return status("unavailable", "boundary_passed");
    }
    for route in &draft.routes {
        let Some(resource) = pool.resources.get(&route.resource) else {
            return invalid();
        };
        // Negative check only: don't claim that command/route names attest
        // a bundled worker or a particular provider executable.
        if resource.host.is_some()
            || resource.target.is_some()
            || resource.computer() != Some(crate::fleet::LOCAL)
        {
            return invalid();
        }
    }
    status("draft_valid_no_collection", "review_only")
}

#[cfg(target_os = "linux")]
mod local {
    use super::*;
    use std::{
        ffi::{CString, OsStr},
        fs::{File, Metadata},
        io::{self, Read},
        os::unix::{
            ffi::OsStrExt,
            fs::MetadataExt,
            io::{AsRawFd, FromRawFd},
        },
        path::Component,
    };

    fn refused() -> io::Error {
        io::Error::from(io::ErrorKind::PermissionDenied)
    }

    fn opened(dir: &File, name: &OsStr, flags: libc::c_int) -> io::Result<File> {
        let name = CString::new(name.as_bytes()).map_err(|_| refused())?;
        // SAFETY: the directory owns the live descriptor, name is NUL-terminated,
        // and none of the supplied flags creates or writes a file.
        let fd = unsafe {
            libc::openat(
                dir.as_raw_fd(),
                name.as_ptr(),
                flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: openat returned a new owned descriptor.
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    fn directory(dir: &File, name: &OsStr) -> io::Result<File> {
        opened(dir, name, libc::O_RDONLY | libc::O_DIRECTORY)
    }

    fn walk(path: &Path) -> io::Result<File> {
        if !path.is_absolute() {
            return Err(refused());
        }
        let mut dir = File::open("/")?;
        for part in path.components() {
            match part {
                Component::RootDir => {}
                Component::Normal(name) => dir = directory(&dir, name)?,
                _ => return Err(refused()),
            }
        }
        Ok(dir)
    }

    fn owner(meta: &Metadata) -> bool {
        // SAFETY: geteuid takes no arguments and has no side effects.
        meta.uid() == unsafe { libc::geteuid() }
    }

    fn safe_dir(meta: &Metadata, private: bool) -> bool {
        meta.is_dir() && owner(meta) && meta.mode() & (if private { 0o077 } else { 0o022 }) == 0
    }

    fn same_inode(a: &Metadata, b: &Metadata) -> bool {
        a.dev() == b.dev() && a.ino() == b.ino()
    }

    fn same_file(a: &Metadata, b: &Metadata) -> bool {
        same_inode(a, b)
            && a.len() == b.len()
            && a.uid() == b.uid()
            && a.mode() == b.mode()
            && a.nlink() == b.nlink()
            && a.mtime() == b.mtime()
            && a.mtime_nsec() == b.mtime_nsec()
            && a.ctime() == b.ctime()
            && a.ctime_nsec() == b.ctime_nsec()
    }

    fn safe_file(meta: &Metadata, private: bool, max: u64) -> bool {
        meta.is_file()
            && owner(meta)
            && meta.nlink() == 1
            && meta.mode() & if private { 0o077 } else { 0o022 } == 0
            && meta.len() <= max
    }

    fn file_at(dir: &File, name: &OsStr) -> io::Result<File> {
        opened(dir, name, libc::O_RDONLY | libc::O_NONBLOCK)
    }

    fn read_file(
        dir: &File,
        name: &OsStr,
        private: bool,
        max: u64,
    ) -> io::Result<Option<(Vec<u8>, Metadata)>> {
        let mut file = match file_at(dir, name) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let before = file.metadata()?;
        if !safe_file(&before, private, max) {
            return Err(refused());
        }
        let mut raw = Vec::new();
        (&mut file).take(max + 1).read_to_end(&mut raw)?;
        let after = file.metadata()?;
        let named = file_at(dir, name)?.metadata()?;
        if raw.len() as u64 != before.len()
            || !same_file(&before, &after)
            || !same_file(&before, &named)
        {
            return Err(refused());
        }
        Ok(Some((raw, before)))
    }

    enum DraftRead {
        Missing,
        Ready(Box<Pool>, Vec<u8>),
        InvalidPool,
    }

    fn inspect(path: &Path) -> io::Result<DraftRead> {
        // Match the normal selected pool, but do not accept a final symlink or
        // an aliased/inaccessible file in this more narrowly scoped check.
        let before = path.symlink_metadata()?;
        if !safe_file(&before, false, MAX_POOL) {
            return Err(refused());
        }
        let path = path.canonicalize()?;
        let parent_path = path.parent().ok_or_else(refused)?;
        let name = path.file_name().ok_or_else(refused)?;
        let parent = walk(parent_path)?;
        let parent_meta = parent.metadata()?;
        if !safe_dir(&parent_meta, false) {
            return Err(refused());
        }
        let (raw, pool_meta) = read_file(&parent, name, false, MAX_POOL)?.ok_or_else(refused)?;
        if !same_file(&before, &pool_meta) {
            return Err(refused());
        }
        let Ok(pool) = crate::spec::parse::<Pool>(&path, &raw) else {
            return Ok(DraftRead::InvalidPool);
        };
        if pool.validate().is_err() {
            return Ok(DraftRead::InvalidPool);
        }
        let state = match directory(&parent, OsStr::new(".spool")) {
            Ok(state) => state,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(DraftRead::Missing),
            Err(e) => return Err(e),
        };
        let state_meta = state.metadata()?;
        if !safe_dir(&state_meta, true) {
            return Err(refused());
        }
        let Some((raw, draft_meta)) = read_file(&state, OsStr::new(DRAFT), true, MAX_DRAFT)? else {
            return Ok(DraftRead::Missing);
        };
        // Detect replacements during the bounded read; no claim about future
        // state is made, and this never creates or activates an enrollment.
        let named_parent = walk(parent_path)?;
        let named_parent_meta = named_parent.metadata()?;
        let named_state = directory(&named_parent, OsStr::new(".spool"))?;
        let named_state_meta = named_state.metadata()?;
        if !same_inode(&parent_meta, &named_parent_meta)
            || !safe_dir(&named_parent_meta, false)
            || !same_inode(&state_meta, &named_state_meta)
            || !safe_dir(&named_state_meta, true)
            || !same_file(&pool_meta, &file_at(&named_parent, name)?.metadata()?)
            || !same_file(
                &draft_meta,
                &file_at(&named_state, OsStr::new(DRAFT))?.metadata()?,
            )
        {
            return Err(refused());
        }
        Ok(DraftRead::Ready(Box::new(pool), raw))
    }

    pub(super) fn check(path: &Path) -> Value {
        match inspect(path) {
            Ok(DraftRead::Missing) => missing(),
            Ok(DraftRead::InvalidPool) => status("unavailable", "invalid_pool"),
            Ok(DraftRead::Ready(pool, raw)) => validate(&raw, &pool, now()),
            Err(_) => unavailable(),
        }
    }
}

pub(super) fn check(path: &Path) -> Value {
    #[cfg(target_os = "linux")]
    {
        local::check(path)
    }
    #[cfg(not(target_os = "linux"))]
    {
        // macOS extended ACLs and Windows reparse-point checks alone do not
        // prove an owner-only local ACL. No fallback to a mode-only check.
        let _ = path;
        status("unavailable", "unsupported_local_permissions")
    }
}
