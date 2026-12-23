//! Spool keeps itself up to date while it is open. The engine looks for a new
//! version and makes it ready. The page knows when nobody is at work here, and
//! asks for the restart. Then the app ends, the engine puts the new one in its
//! place and opens it, and that one stands where the old one stood.
use crate::bridge::Bridge;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    env,
    path::PathBuf,
    sync::{Arc, atomic::Ordering},
    thread,
    time::Duration,
};
use tauri::{App, AppHandle, Manager, WebviewWindow, WebviewWindowBuilder};

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct Place {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    maximized: bool,
    fullscreen: bool,
    minimized: bool,
    hidden: bool,
}

impl Place {
    fn of(window: &WebviewWindow) -> tauri::Result<Self> {
        let scale = window.scale_factor()?;
        let at = window.outer_position()?.to_logical(scale);
        let size = window.inner_size()?.to_logical(scale);
        Ok(Self {
            x: at.x,
            y: at.y,
            width: size.width,
            height: size.height,
            maximized: window.is_maximized()?,
            fullscreen: window.is_fullscreen()?,
            minimized: window.is_minimized()?,
            hidden: !window.is_visible()?,
        })
    }
}

/// Open the window. After a restart it stands where it stood, behind what is in
/// front now, and the page finds what it showed.
pub fn open(app: &App) -> tauri::Result<()> {
    let mut config = app.config().app.windows[0].clone();
    let Some(stood) = app.state::<Arc<Bridge>>().stood() else {
        WebviewWindowBuilder::from_config(app, &config)?.build()?;
        return Ok(());
    };
    let place: Place = serde_json::from_value(stood["window"].clone()).unwrap_or_default();
    // Windows puts a minimized window far outside of the screen.
    if place.width > 0.0 && !place.minimized {
        config.center = false;
        (config.x, config.y) = (Some(place.x), Some(place.y));
        (config.width, config.height) = (place.width, place.height);
    }
    config.maximized = place.maximized;
    config.fullscreen = place.fullscreen;
    config.visible = !place.hidden;
    config.focus = false;
    let window = WebviewWindowBuilder::from_config(app, &config)?
        .initialization_script(format!("window.spoolStood={}", stood["page"]))
        .build()?;
    if place.minimized && !place.hidden {
        window.minimize()?;
    } else if window.current_monitor()?.is_none() {
        // That screen is gone.
        window.center()?;
    }
    Ok(())
}

/// Each minute the engine does what is due for this computer and, where this
/// person allowed that, for the others. The page hears what came of it. Its own
/// timers sleep while nobody sees the window.
pub fn watch(app: &AppHandle) -> std::io::Result<()> {
    let app = app.clone();
    let look = move || {
        thread::sleep(Duration::from_secs(3));
        loop {
            let bridge = app.state::<Arc<Bridge>>();
            let allowed = bridge.selected().ok().flatten();
            let allowed = allowed.filter(|ws| ws.access.trusted && ws.access.all_in);
            let pool = allowed.as_ref().map(|ws| ws.file.as_path());
            // On Windows this only starts it. The next look then says more.
            let _ = bridge.engine.bytes(pool, &["upkeep", "keep"], None);
            if let Ok(report) = bridge.engine.json(None, &["upkeep", "status"], None)
                && let Some(window) = app.get_webview_window("main")
            {
                let news = &report["spool"];
                let _ = window.eval(format!(
                    "dispatchEvent(new CustomEvent('spool-update',{{detail:{news}}}))"
                ));
            }
            thread::sleep(Duration::from_secs(60));
        }
    };
    let thread = thread::Builder::new().name("spool-update".into());
    thread.spawn(look).map(|_| ())
}

/// The page asked for the restart and says what it shows. A window in full
/// screen that nobody saw comes back as a normal one, or it would show itself.
pub fn leave(window: &WebviewWindow, bridge: &Bridge, page: Value, seen: bool) -> Result<()> {
    let mut place = Place::of(window)?;
    place.fullscreen &= seen;
    bridge.leave(&json!({"page":page,"window":place}))?;
    window.app_handle().exit(0);
    Ok(())
}

/// The app ends. What waited for that takes its place now. It is opened again
/// only if it ended by itself.
pub fn finish(bridge: &Bridge) {
    let ws = bridge.selected().ok().flatten();
    let pool = ws.filter(|ws| ws.access.trusted).map(|ws| ws.file);
    let (program, note) = (program(), bridge.note());
    let mut args = vec!["upkeep", "finish-desktop"];
    if !bridge.leaving.load(Ordering::Relaxed) {
        // Whoever opened it after the last restart must not take this for a crash.
        let _ = bridge.resumed();
    } else if let (Some(program), Some(note)) =
        (program.as_deref().and_then(|p| p.to_str()), note.to_str())
    {
        args.extend(["--reopen", program, "--saved", note]);
    }
    let _ = bridge.engine.outlive(pool.as_deref(), &args);
}

/// What a person opens: this program, or on a Mac the folder that it is in.
fn program() -> Option<PathBuf> {
    let program = env::current_exe().ok()?;
    let mut around = program.ancestors();
    if cfg!(target_os = "macos") {
        return around
            .find(|p| p.extension().is_some_and(|e| e == "app"))
            .map(Into::into);
    }
    Some(program)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Engine;

    #[test]
    fn only_a_restart_leaves_a_note_for_the_app_that_follows() -> Result<()> {
        let root = tempfile::tempdir()?;
        let data = root.path().join("app");
        let app = Bridge::new(
            Engine(root.path().join("engine")),
            data,
            root.path().join("pool.json"),
        );
        app.leave(&json!({"page":null}))?;
        finish(&app);
        assert!(app.stood().is_some());
        // The next one is closed by a person before its page is there.
        app.leaving.store(false, Ordering::Relaxed);
        finish(&app);
        assert!(app.stood().is_none());
        Ok(())
    }
}
