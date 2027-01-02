//! The system's own windows for choosing a file and confirming an action.
//! Without the `window` feature nobody can answer, so every answer is no unless
//! a test gives one. Interface tests build that way, and need no window system.
use std::path::PathBuf;

#[cfg(feature = "window")]
mod native {
    use super::PathBuf;
    use rfd::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
    use std::process::Command;

    /// A JSON file. `kind` names what it holds.
    pub fn file(title: &str, kind: &str) -> Option<PathBuf> {
        FileDialog::new()
            .set_title(title)
            .add_filter(kind, &["json"])
            .pick_file()
    }

    /// Any file, also one whose name starts with a dot.
    pub fn any_file(title: &str) -> Option<PathBuf> {
        FileDialog::new()
            .set_title(title)
            .set_show_hidden_files(true)
            .pick_file()
    }

    pub fn folder(title: &str) -> Option<PathBuf> {
        FileDialog::new().set_title(title).pick_folder()
    }

    pub fn save(title: &str, name: &str) -> Option<PathBuf> {
        FileDialog::new()
            .set_title(title)
            .set_file_name(name)
            .save_file()
    }

    /// Whether the person chose `action` and not Cancel.
    pub fn confirm(title: &str, detail: &str, action: &str) -> bool {
        let buttons = MessageButtons::OkCancelCustom(action.into(), "Cancel".into());
        MessageDialog::new()
            .set_title(title)
            .set_description(detail)
            .set_level(MessageLevel::Warning)
            .set_buttons(buttons)
            .show()
            == MessageDialogResult::Custom(action.into())
    }

    /// The page of System Settings with the folders that each app may read.
    pub fn privacy() -> bool {
        const PAGE: &str =
            "x-apple.systempreferences:com.apple.preference.security?Privacy_FilesAndFolders";
        let shown = Command::new("/usr/bin/open").arg(PAGE).status();
        shown.is_ok_and(|status| status.success())
    }

    /// Shows a page in this person's own browser.
    pub fn page(url: &str) -> bool {
        let (program, first) = if cfg!(target_os = "macos") {
            ("/usr/bin/open", None)
        } else if cfg!(windows) {
            ("rundll32.exe", Some("url.dll,FileProtocolHandler"))
        } else {
            ("xdg-open", None)
        };
        let shown = Command::new(program).args(first).arg(url).spawn();
        shown.is_ok_and(super::worked)
    }

    /// For what nobody would see otherwise, as no window is open yet.
    pub fn tell(title: &str, detail: &str) {
        MessageDialog::new()
            .set_title(title)
            .set_description(detail)
            .set_level(MessageLevel::Error)
            .show();
    }
}
#[cfg(feature = "window")]
pub use native::{any_file, confirm, file, folder, page, privacy, save, tell};

/// Whether it did what it was started for. Some of these programs become the browser
/// themselves, and then they end with that, so one that still runs did it too.
#[cfg(any(feature = "window", test))]
fn worked(mut child: std::process::Child) -> bool {
    for _ in 0..20 {
        match child.try_wait() {
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(100)),
            ended => return ended.is_ok_and(|status| status.is_some_and(|s| s.success())),
        }
    }
    std::thread::spawn(move || child.wait());
    true
}

#[cfg(all(test, unix))]
mod tests {
    use std::{
        process::Command,
        time::{Duration, Instant},
    };

    #[test]
    fn a_browser_that_stays_open_holds_nobody_up() {
        let worked = |script: &str| {
            let child = Command::new("/bin/sh").args(["-c", script]).spawn();
            super::worked(child.unwrap())
        };
        let began = Instant::now();
        assert!(worked("exit 0") && !worked("exit 3"));
        assert!(worked("exec sleep 30"));
        assert!(began.elapsed() < Duration::from_secs(15));
    }
}

#[cfg(not(feature = "window"))]
pub fn file(_: &str, _: &str) -> Option<PathBuf> {
    None
}
/// A test names the file or folder that a person would choose.
#[cfg(not(feature = "window"))]
pub fn any_file(_: &str) -> Option<PathBuf> {
    std::env::var_os("SPOOL_TEST_FILE").map(PathBuf::from)
}
#[cfg(not(feature = "window"))]
pub fn folder(_: &str) -> Option<PathBuf> {
    std::env::var_os("SPOOL_TEST_FOLDER").map(PathBuf::from)
}
#[cfg(not(feature = "window"))]
pub fn save(_: &str, _: &str) -> Option<PathBuf> {
    None
}
#[cfg(not(feature = "window"))]
pub fn confirm(_: &str, _: &str, _: &str) -> bool {
    false
}
#[cfg(not(feature = "window"))]
pub fn privacy() -> bool {
    false
}
#[cfg(not(feature = "window"))]
pub fn page(_: &str) -> bool {
    false
}
