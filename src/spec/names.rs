//! Which names a file may have.
use anyhow::{Result, ensure};
use std::path::Path;

// Windows also recognizes reserved basenames with extensions or trailing
// spaces. Verbatim paths and ordinary applications must agree on each file.
pub(crate) fn windows_component(name: &str) -> bool {
    if name.is_empty()
        || name.ends_with([' ', '.'])
        || name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|'])
        || name.chars().any(|c| c < ' ')
    {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap()
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    !matches!(
        stem.as_str(),
        "AUX" | "CON" | "NUL" | "PRN" | "CONIN$" | "CONOUT$"
    ) && !["COM", "LPT"].into_iter().any(|prefix| {
        stem.strip_prefix(prefix)
            .is_some_and(|suffix| suffix.chars().count() == 1 && "123456789¹²³".contains(suffix))
    })
}

pub(crate) fn source_path(name: &str) -> bool {
    // Backslash and controls are never a folder here. On Windows they already
    // fail `windows_component`; on Unix a name with them is still one file,
    // and later joins must not treat it as a path of another system.
    if name.is_empty() || name.contains('\\') || name.chars().any(char::is_control) {
        return false;
    }
    #[cfg(windows)]
    if !name.split('/').all(windows_component) {
        return false;
    }
    name.split('/')
        .all(|part| !matches!(part, "" | "." | "..") && !part.eq_ignore_ascii_case(".git"))
}

/// A mission path may not walk up with `..`. A mission can come with a project of somebody
/// else, and such a path leads out of that project on every computer. A whole path is still
/// allowed: whoever writes it knows this computer, and some projects keep one checker for
/// several roots.
pub(super) fn no_parent(field: &str, path: &Path) -> Result<()> {
    let up = |part| matches!(part, std::path::Component::ParentDir);
    ensure!(
        !path.components().any(up),
        "{field} {} leaves the folder of the mission. Write its absolute path instead",
        path.display()
    );
    Ok(())
}
