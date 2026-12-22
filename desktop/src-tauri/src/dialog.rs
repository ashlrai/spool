//! The system's own windows for choosing a file and confirming an action.
//! Without the `window` feature nobody can answer, so every answer is no.
//! Interface tests build that way, and need no window system.
use std::path::PathBuf;

#[cfg(feature = "window")]
mod native {
    use super::PathBuf;
    use rfd::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};

    /// A JSON file. `kind` names what it holds.
    pub fn file(title: &str, kind: &str) -> Option<PathBuf> {
        FileDialog::new()
            .set_title(title)
            .add_filter(kind, &["json"])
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
}
#[cfg(feature = "window")]
pub use native::{confirm, file, folder, save};

#[cfg(not(feature = "window"))]
pub fn file(_: &str, _: &str) -> Option<PathBuf> {
    None
}
#[cfg(not(feature = "window"))]
pub fn folder(_: &str) -> Option<PathBuf> {
    None
}
#[cfg(not(feature = "window"))]
pub fn save(_: &str, _: &str) -> Option<PathBuf> {
    None
}
#[cfg(not(feature = "window"))]
pub fn confirm(_: &str, _: &str, _: &str) -> bool {
    false
}
