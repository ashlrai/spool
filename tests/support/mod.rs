use std::{fs, path::Path};

/// A running bridge checks for changes to the installed CLI's file identity.
/// Even a hard link to Cargo's binary can change its ctime in a sibling test.
pub fn install_cli(destination: &Path) {
    fs::copy(env!("CARGO_BIN_EXE_spool"), destination).unwrap();
    // A parallel fork on Linux can briefly inherit the writer of the copy.
    // Wait only for the kernel to accept an inert version probe. Never retry
    // a bridge operation, a nonzero exit or any other spawn error.
    #[cfg(target_os = "linux")]
    {
        let start = std::time::Instant::now();
        loop {
            match std::process::Command::new(destination)
                .arg("--version")
                .output()
            {
                Err(e)
                    if e.kind() == std::io::ErrorKind::ExecutableFileBusy
                        && start.elapsed() < std::time::Duration::from_secs(2) =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(5))
                }
                result => {
                    assert!(result.unwrap().status.success());
                    break;
                }
            }
        }
    }
}
