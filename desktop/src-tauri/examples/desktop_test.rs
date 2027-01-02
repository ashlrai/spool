//! Playwright runs this process in its own temporary directory. Every
//! operation goes through the same typed bridge as the packaged application.
//! This example is never linked into a shipped binary.
// Each test has a folder of its own.
#[allow(dead_code)]
#[path = "../src/alone.rs"]
mod alone;
#[path = "../src/bridge.rs"]
mod bridge;
#[path = "../src/dialog.rs"]
mod dialog;
#[path = "../src/engine.rs"]
mod engine;
#[path = "../src/factory.rs"]
mod factory;
// Nobody clicks a notification here.
#[allow(dead_code)]
#[path = "../src/notify.rs"]
mod notify;
#[path = "../src/requests.rs"]
mod requests;
#[path = "../src/session.rs"]
mod session;

use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    env,
    io::{self, BufRead},
    path::PathBuf,
    sync::Arc,
};

#[derive(Deserialize)]
struct Frame {
    seq: u32,
    token: String,
    request: Value,
}

fn main() -> Result<()> {
    let root = env::current_dir()?;
    let engine = match env::var_os("SPOOL_TEST_ENGINE") {
        Some(p) => engine::Engine(PathBuf::from(p).canonicalize()?),
        None => engine::Engine::bundled()?,
    };
    let app = Arc::new(bridge::Bridge::new(
        engine,
        root.join("private"),
        root.join("pool.json"),
    ));
    for input in io::stdin().lock().lines() {
        let frame: Frame = serde_json::from_str(&input?).context("Bad test frame")?;
        let handle = app.clone();
        std::thread::spawn(move || {
            // The item in the menu bar and the notification ask the bridge
            // without a request.
            let result = if frame.request["op"] == "glance" {
                Ok(json!(handle.glance()))
            } else if frame.request["op"] == "scene" {
                Ok(handle.scene())
            } else if frame.request["op"] == "notify" {
                Ok(json!(handle.watched().map(|ws| handle.notify(&ws))))
            } else {
                serde_json::from_value(frame.request)
                    .map_err(anyhow::Error::new)
                    .and_then(|operation| handle.handle(&frame.token, operation))
            };
            let response = match result {
                Ok(data) => json!({"seq":frame.seq,"data":data}),
                Err(e) => json!({"seq":frame.seq,"error":e.to_string()}),
            };
            println!("{response}");
        });
    }
    Ok(())
}
