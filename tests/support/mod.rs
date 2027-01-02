// Each file of tests uses some of these.
#![allow(dead_code)]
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

/// A script that runs right away. Another program writes it: whatever a test beside this one
/// starts holds what this process has open to write until it runs itself, and for that moment
/// Linux starts nothing from such a file.
#[cfg(unix)]
pub fn executable(path: &Path, text: &str) {
    use std::{io::Write, process};
    let mut writer = process::Command::new("sh")
        .args(["-c", "umask 077 && cat > \"$0\" && chmod 700 \"$0\""])
        .arg(path)
        .stdin(process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut text_in = writer.stdin.take().unwrap();
    text_in.write_all(text.as_bytes()).unwrap();
    drop(text_in);
    assert!(writer.wait().unwrap().success());
}

/// The same command of this program, but an update put another file in its place right after
/// the start.
#[cfg(target_os = "linux")]
pub fn replaced(command: &std::process::Command, program: &Path) -> std::process::Command {
    let mut late = std::process::Command::new("sh");
    let line = r#"exec 3<"$0"; cp "$0" "$0.new"; mv "$0.new" "$0"; exec /proc/self/fd/3 "$@""#;
    late.args(["-c", line])
        .arg(program)
        .args(command.get_args());
    late.envs(
        command
            .get_envs()
            .filter_map(|(name, value)| Some((name, value?))),
    );
    late.current_dir(command.get_current_dir().unwrap());
    late
}

/// Root reads and writes what is closed to it, and a container often runs as
/// root. Without that right it is like anyone else.
#[cfg(unix)]
pub fn like_anyone(command: &mut std::process::Command) {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        const CAP_DAC_OVERRIDE: libc::c_ulong = 1;
        const CAP_DAC_READ_SEARCH: libc::c_ulong = 2;
        // SAFETY: one system call that touches no memory. For anyone but root
        // it changes nothing.
        unsafe {
            command.pre_exec(|| {
                for right in [CAP_DAC_OVERRIDE, CAP_DAC_READ_SEARCH] {
                    libc::prctl(libc::PR_CAPBSET_DROP, right, 0, 0, 0);
                }
                Ok(())
            });
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = command;
}
