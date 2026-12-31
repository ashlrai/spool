//! How changes of a project that improves itself go out to GitHub and what comes back from there.
//! The rest is in `improve.rs`. Together they took longer than a check may take, whenever others
//! ran beside them.
#![cfg(unix)]
#![allow(dead_code, unused_imports)]

#[path = "support/worker.rs"]
mod worker;

include!("support/improve_common.rs");
include!("support/improve_ship.rs");
