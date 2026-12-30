//! The companion: a small window without a frame that stays above the others and
//! shows what the agents do. It never takes the keyboard. Its page may only ask
//! what to show, where the pointer is, be dragged, change size and open Spool.
use crate::{bridge::Bridge, menubar};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    thread,
};
use tauri::{
    AppHandle, LogicalPosition, LogicalSize, Manager, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, WindowEvent,
};

pub const LABEL: &str = "companion";
const SIZE: f64 = 240.0;
const LEAST: f64 = 140.0;
const MOST: f64 = 480.0;

fn bridge(app: &AppHandle) -> Arc<Bridge> {
    app.state::<Arc<Bridge>>().inner().clone()
}

/// A pull at the edge, from the place and the pointer when it began.
struct Pull {
    edge: String,
    cursor: (f64, f64),
    place: [f64; 4],
}
static PULL: Mutex<Option<Pull>> = Mutex::new(None);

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
    let place = bridge.companion_place().map(fit);
    let [_, _, width, height] = place.unwrap_or([0.0, 0.0, SIZE, SIZE]);
    let page = WebviewUrl::App("companion.html".into());
    let mut window = WebviewWindowBuilder::new(app, LABEL, page)
        .title("Spool companion")
        .inner_size(width, height)
        .min_inner_size(LEAST, LEAST)
        .max_inner_size(MOST, MOST)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        .skip_taskbar(true)
        .resizable(true)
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
    stay(&window);
    watch(&window);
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
        Ok(fit([at.x, at.y, size.width, size.height]))
    };
    if let Ok(place) = place() {
        bridge.keep_companion_place(place);
    }
}

/// Keep a stored place on the screen and inside the sizes the window allows.
fn fit(place: [f64; 4]) -> [f64; 4] {
    let [x, y, w, h] = place;
    let w = if w.is_finite() { w } else { SIZE };
    let h = if h.is_finite() { h } else { SIZE };
    [
        if x.is_finite() { x } else { 0.0 },
        if y.is_finite() { y } else { 0.0 },
        w.clamp(LEAST, MOST),
        h.clamp(LEAST, MOST),
    ]
}

/// The place after a pull of `dx` and `dy` from `edge`.
fn grown(start: [f64; 4], edge: &str, dx: f64, dy: f64) -> [f64; 4] {
    let [mut x, mut y, mut w, mut h] = start;
    if edge.contains('w') {
        x += dx;
        w -= dx;
    }
    if edge.contains('e') {
        w += dx;
    }
    if edge.contains('n') {
        y += dy;
        h -= dy;
    }
    if edge.contains('s') {
        h += dy;
    }
    let (nw, nh) = (
        if w.is_finite() {
            w.clamp(LEAST, MOST)
        } else {
            SIZE
        },
        if h.is_finite() {
            h.clamp(LEAST, MOST)
        } else {
            SIZE
        },
    );
    if edge.contains('w') {
        x += w - nw;
    }
    if edge.contains('n') {
        y += h - nh;
    }
    fit([x, y, nw, nh])
}

fn place_of(window: &WebviewWindow) -> tauri::Result<[f64; 4]> {
    let scale = window.scale_factor()?;
    let at = window.outer_position()?.to_logical(scale);
    let size = window.inner_size()?.to_logical(scale);
    Ok(fit([at.x, at.y, size.width, size.height]))
}

/// The pointer in the window, in the same pixels as the page.
fn pointer(window: &WebviewWindow) -> tauri::Result<Value> {
    let scale = window.scale_factor()?;
    let cursor = window.cursor_position()?;
    let origin = window.inner_position()?;
    let size = window.inner_size()?;
    let x = (cursor.x - f64::from(origin.x)) / scale;
    let y = (cursor.y - f64::from(origin.y)) / scale;
    let w = f64::from(size.width) / scale;
    let h = f64::from(size.height) / scale;
    Ok(json!({
        "x": x,
        "y": y,
        "inside": x >= 0.0 && y >= 0.0 && x < w && y < h
    }))
}

fn pull(window: &WebviewWindow, edge: &str) -> tauri::Result<()> {
    let scale = window.scale_factor()?;
    let cursor = window.cursor_position()?;
    let mut held = PULL.lock().unwrap_or_else(|e| e.into_inner());
    match held.as_mut() {
        Some(start) if start.edge == edge => {
            let dx = (cursor.x - start.cursor.0) / scale;
            let dy = (cursor.y - start.cursor.1) / scale;
            let [x, y, w, h] = grown(start.place, edge, dx, dy);
            window.set_size(LogicalSize::new(w, h))?;
            window.set_position(LogicalPosition::new(x, y))?;
        }
        _ => {
            *held = Some(Pull {
                edge: edge.into(),
                cursor: (cursor.x, cursor.y),
                place: place_of(window)?,
            });
        }
    }
    Ok(())
}

fn watch(window: &WebviewWindow) {
    let seen = window.clone();
    window.on_window_event(move |event| match event {
        WindowEvent::Moved(_) | WindowEvent::Resized(_) => {
            keep(&seen, &bridge(seen.app_handle()));
        }
        WindowEvent::Focused(true) => stay(&seen),
        _ => {}
    });
}

/// Stay above the others, and leave the keyboard where it is.
fn stay(window: &WebviewWindow) {
    let _ = window.set_focusable(false);
    let _ = window.set_always_on_top(true);
    #[cfg(target_os = "macos")]
    macos::stay(window);
    #[cfg(windows)]
    windows::stay(window);
    #[cfg(any(
        target_os = "linux",
        target_os = "dragonfly",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd"
    ))]
    linux::stay(window);
}

#[cfg(target_os = "macos")]
mod macos {
    use super::WebviewWindow;
    use objc2::{msg_send, runtime::AnyObject};

    /// A click must not make this window key. Tao already refuses that when the
    /// window is not focusable. This keeps it in front without taking the keyboard.
    pub fn stay(window: &WebviewWindow) {
        let seen = window.clone();
        let _ = window.run_on_main_thread(move || {
            let Ok(ptr) = seen.ns_window() else { return };
            if ptr.is_null() {
                return;
            }
            let ns = ptr as *mut AnyObject;
            // SAFETY: Tauri owns this NSWindow for as long as the companion lives.
            unsafe {
                let _: () = msg_send![ns, setHidesOnDeactivate: false];
                let _: () = msg_send![ns, orderFrontRegardless];
            }
        });
    }
}

#[cfg(windows)]
mod windows {
    use super::WebviewWindow;

    /// Tao sets WS_EX_NOACTIVATE when the window is not focusable, so a click
    /// does not take the keyboard. This asks for that again after a drag.
    pub fn stay(window: &WebviewWindow) {
        let _ = window.set_focusable(false);
        let _ = window.set_skip_taskbar(true);
        let _ = window.set_always_on_top(true);
    }
}

#[cfg(any(
    target_os = "linux",
    target_os = "dragonfly",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd"
))]
mod linux {
    use super::WebviewWindow;

    /// Where the desktop allows it, a window that does not take focus stays out
    /// of the way of the app in front. Some compositors still give it the keyboard.
    pub fn stay(window: &WebviewWindow) {
        let _ = window.set_focusable(false);
        let _ = window.set_skip_taskbar(true);
        let _ = window.set_always_on_top(true);
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Wish {
    Look,
    Drag,
    Open,
    Resize,
    Pointer,
}

#[tauri::command]
pub async fn companion(
    webview: WebviewWindow,
    wish: Wish,
    edge: Option<String>,
) -> Result<Value, String> {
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
            *PULL.lock().unwrap_or_else(|e| e.into_inner()) = None;
            stay(&webview);
            webview
                .start_dragging()
                .map(|()| Value::Null)
                .map_err(|e| e.to_string())
        }
        Wish::Resize => {
            stay(&webview);
            let edge = edge.unwrap_or_default();
            if edge.is_empty() || !edge.chars().all(|c| matches!(c, 'n' | 's' | 'e' | 'w')) {
                *PULL.lock().unwrap_or_else(|e| e.into_inner()) = None;
                return Ok(Value::Null);
            }
            pull(&webview, &edge)
                .map(|()| Value::Null)
                .map_err(|e| e.to_string())
        }
        Wish::Pointer => pointer(&webview).map_err(|e| e.to_string()),
        Wish::Open => {
            let waits = bridge(&app).scene()["waits"] == true;
            let page = if waits { "overview" } else { "live" };
            menubar::open(&app, &json!({ "page": page }).to_string());
            Ok(Value::Null)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{SIZE, fit, grown};

    #[test]
    fn a_stored_place_comes_back_inside_the_sizes_the_window_allows() {
        assert_eq!(fit([12.0, 34.0, 240.0, 180.0]), [12.0, 34.0, 240.0, 180.0]);
        assert_eq!(fit([0.0, 0.0, 20.0, 900.0]), [0.0, 0.0, 140.0, 480.0]);
        assert_eq!(
            fit([f64::NAN, 1.0, f64::NAN, 200.0]),
            [0.0, 1.0, SIZE, 200.0]
        );
    }

    #[test]
    fn a_pull_at_the_west_edge_keeps_the_right_side() {
        assert_eq!(
            grown([100.0, 80.0, 240.0, 240.0], "w", -20.0, 0.0),
            [80.0, 80.0, 260.0, 240.0]
        );
        assert_eq!(
            grown([100.0, 80.0, 240.0, 240.0], "nw", -20.0, -10.0),
            [80.0, 70.0, 260.0, 250.0]
        );
        assert_eq!(
            grown([100.0, 80.0, 150.0, 150.0], "w", 40.0, 0.0),
            [110.0, 80.0, 140.0, 150.0]
        );
    }
}
