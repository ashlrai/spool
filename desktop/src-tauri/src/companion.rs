//! The companion: a small window without a frame that stays above the others and
//! shows what the agents do. It never takes the keyboard. Its page may only ask
//! what to show, be dragged and open Spool.
use crate::{bridge::Bridge, menubar};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{sync::Arc, thread};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

pub const LABEL: &str = "companion";
const SIZE: f64 = 240.0;

fn bridge(app: &AppHandle) -> Arc<Bridge> {
    app.state::<Arc<Bridge>>().inner().clone()
}

/// Show it or take it away, as the person wants it.
pub fn follow(app: &AppHandle) -> tauri::Result<()> {
    let bridge = bridge(app);
    let window = app.get_webview_window(LABEL);
    if !bridge.companion() {
        return window.map_or(Ok(()), |window| {
            keep(&window, &bridge);
            window.destroy()
        });
    }
    if window.is_some() {
        return Ok(());
    }
    let place = bridge.companion_place();
    let [_, _, width, height] = place.unwrap_or([0.0, 0.0, SIZE, SIZE]);
    let page = WebviewUrl::App("companion.html".into());
    let mut window = WebviewWindowBuilder::new(app, LABEL, page)
        .title("Spool companion")
        .inner_size(width, height)
        .min_inner_size(140.0, 140.0)
        .max_inner_size(480.0, 480.0)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        .skip_taskbar(true)
        .maximizable(false)
        .focused(false)
        .focusable(false)
        .accept_first_mouse(true);
    if let Some([x, y, ..]) = place {
        window = window.position(x, y);
    } else if let Some(screen) = app.primary_monitor()? {
        // Below on the right, clear of a Dock or a taskbar.
        let size = screen.size().to_logical::<f64>(screen.scale_factor());
        window = window.position(size.width - SIZE - 24.0, size.height - SIZE - 110.0);
    }
    let window = window.build()?;
    if window.current_monitor()?.is_none() {
        // That screen is gone.
        window.center()?;
    }
    Ok(())
}

/// Turn it on or off from the menu. On Windows, no window can be made while a
/// menu is answered.
pub fn turn(app: &AppHandle) {
    let app = app.clone();
    thread::spawn(move || {
        let bridge = bridge(&app);
        let _ = bridge.switch_companion(Some(!bridge.companion()));
        let _ = follow(&app);
    });
}

fn keep(window: &WebviewWindow, bridge: &Bridge) {
    let place = || -> tauri::Result<[f64; 4]> {
        let scale = window.scale_factor()?;
        let at = window.outer_position()?.to_logical(scale);
        let size = window.inner_size()?.to_logical(scale);
        Ok([at.x, at.y, size.width, size.height])
    };
    if let Ok(place) = place() {
        bridge.keep_companion_place(place);
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Wish {
    Look,
    Drag,
    Open,
}

#[tauri::command]
pub async fn companion(webview: WebviewWindow, wish: Wish) -> Result<Value, String> {
    if webview.label() != LABEL || !crate::local(&webview)? {
        return Err("Only available in the companion".into());
    }
    let app = webview.app_handle().clone();
    match wish {
        Wish::Look => tauri::async_runtime::spawn_blocking(move || {
            let bridge = bridge(&app);
            keep(&webview, &bridge);
            bridge.scene()
        })
        .await
        .map_err(|e| e.to_string()),
        Wish::Drag => {
            let done = webview.start_dragging();
            done.map(|()| Value::Null).map_err(|e| e.to_string())
        }
        Wish::Open => {
            let waits = bridge(&app).scene()["waits"] == true;
            let page = if waits { "overview" } else { "live" };
            menubar::open(&app, &json!({ "page": page }).to_string());
            Ok(Value::Null)
        }
    }
}
