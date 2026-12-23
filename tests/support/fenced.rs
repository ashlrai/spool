//! Some tests need what a sandbox keeps from them. Inside one they leave themselves
//! out, so that `check_inside` can hold for all others.
#![allow(dead_code)]
use std::{io::Write, process::Command};

/// Written past the test runner, which hides what a passing test prints.
pub fn skipped(why: &str) {
    let line = format!("skipped: {why}\n");
    std::io::stderr().write_all(line.as_bytes()).unwrap();
}

/// Whether this Mac runs the test in a sandbox. No second one starts there.
pub fn fenced() -> bool {
    cfg!(target_os = "macos")
        && !Command::new("sandbox-exec")
            .args(["-p", "(version 1) (allow default)", "true"])
            .status()
            .unwrap()
            .success()
}
