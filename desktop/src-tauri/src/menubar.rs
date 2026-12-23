//! Spool in the menu bar of a Mac, the notification area of Windows and the
//! tray of Linux. It draws what the bridge says and does what is chosen.
use crate::{
    bridge::{
        Bridge,
        glance::{EVERY, Row, View},
    },
    companion, dialog,
    requests::{Control, Request},
};
use anyhow::Context;
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
    thread,
};
use tauri::{
    AppHandle, CloseRequestApi, Manager, Wry,
    image::Image,
    include_image,
    menu::{IsMenuItem, Menu, MenuItem, PredefinedMenuItem},
    tray::{TrayIcon, TrayIconBuilder},
};

const ITEM: &str = "spool";
const MARK: Image<'_> = include_image!("icons/menu-bar.png");
const MARK_WAITS: Image<'_> = include_image!("icons/menu-bar-waits.png");

fn bridge(app: &AppHandle) -> Arc<Bridge> {
    app.state::<Arc<Bridge>>().inner().clone()
}

/// Place the item and keep it up to date, whatever the window does.
pub fn start(app: &AppHandle) -> tauri::Result<()> {
    let menu = Menu::new(app)?;
    let item = TrayIconBuilder::with_id(ITEM)
        .icon_templated(MARK)
        .menu(&menu);
    // Without a library for the tray, Linux panics here. Spool then does
    // without the item.
    let Ok(Ok(item)) = catch_unwind(AssertUnwindSafe(|| item.build(app))) else {
        return Ok(());
    };
    let (app, bridge) = (app.clone(), bridge(app));
    thread::Builder::new()
        .name("spool-menu-bar".into())
        .spawn(move || {
            let _ = bridge.item.set(thread::current());
            let mut shown = Some(View::default());
            loop {
                let view = bridge.glance();
                if view != shown {
                    let (app, item, menu) = (app.clone(), item.clone(), menu.clone());
                    let (old, new) = (shown, view.clone());
                    let handle = app.clone();
                    let _ = handle.run_on_main_thread(move || {
                        let _ = draw(&app, &item, &menu, old, new);
                    });
                    shown = view;
                }
                // The bridge wakes it for news. Turned off, it only waits for that.
                match shown {
                    Some(_) => thread::park_timeout(EVERY),
                    None => thread::park(),
                }
            }
        })?;
    Ok(())
}

fn draw(
    app: &AppHandle,
    item: &TrayIcon,
    menu: &Menu<Wry>,
    old: Option<View>,
    new: Option<View>,
) -> tauri::Result<()> {
    item.set_visible(new.is_some())?;
    let Some(view) = new else { return Ok(()) };
    item.set_icon_templated(Some(if view.waits { MARK_WAITS } else { MARK }))?;
    item.set_tooltip(Some(&view.tip))?;
    #[cfg(target_os = "macos")]
    item.set_title((view.running > 0).then(|| view.running.to_string()))?;
    // An open menu closes when it is replaced, so it stays the same one. While
    // its lines stand for the same things, only their words change.
    let key = |row: &Row| {
        if row.id.is_empty() {
            row.text.clone()
        } else {
            row.id.clone()
        }
    };
    if old.is_some_and(|old| old.rows.iter().map(key).eq(view.rows.iter().map(key))) {
        for (line, row) in menu.items()?.iter().zip(&view.rows) {
            if let Some(line) = line.as_menuitem() {
                line.set_text(&row.text)?;
            }
        }
        return Ok(());
    }
    while menu.remove_at(0)?.is_some() {}
    for Row { id, text } in &view.rows {
        let line: Box<dyn IsMenuItem<Wry>> = match (id.as_str(), text.as_str()) {
            ("", "") => Box::new(PredefinedMenuItem::separator(app)?),
            ("", _) => Box::new(PredefinedMenuItem::section_header(app, text)?),
            _ => Box::new(MenuItem::with_id(app, id, text, true, None::<&str>)?),
        };
        menu.append(&*line)?;
    }
    Ok(())
}

/// Do what was chosen in the item's menu, or in the menu of a Mac app.
pub fn chosen(app: &AppHandle, id: &str) {
    match id {
        "quit" => quit(app),
        "pause" => control(app, Control::Pause),
        "resume" => control(app, Control::Resume),
        "companion" => companion::turn(app),
        place => open(app, place),
    }
}

/// Bring the window to the front, at a place if `place` names one.
pub fn open(app: &AppHandle, place: &str) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let _ = window.unminimize();
    let _ = window.show();
    let _ = window.set_focus();
    if place.starts_with('{') {
        let event = format!("dispatchEvent(new CustomEvent('spool-open',{{detail:{place}}}))");
        let _ = window.eval(event);
    }
}

fn control(app: &AppHandle, action: Control) {
    let app = app.clone();
    thread::spawn(move || {
        let bridge = bridge(&app);
        let done = bridge.selected().and_then(|ws| {
            let token = ws.context("Open a factory first")?.token;
            bridge.handle(&token, Request::Control { action, id: None })?;
            // The menu says so when it opens again.
            let (refresh, since) = (false, u64::MAX);
            let _ = bridge.handle(&token, Request::Snapshot { refresh, since });
            Ok(())
        });
        if let Err(error) = done
            && dialog::confirm("The queue did not change", &error.to_string(), "Open Spool")
        {
            open(&app, "");
        }
    });
}

/// Leave Spool. A shift goes on by itself, so say what does not.
pub fn quit(app: &AppHandle) {
    let app = app.clone();
    // The question holds up the thread that asks it.
    thread::spawn(move || {
        let shift = bridge(&app).worker.try_lock().is_err();
        if !shift || dialog::confirm("Quit while a shift runs?", LEAVE, "Quit Spool") {
            app.exit(0);
        }
    });
}
const LEAVE: &str = "The shift goes on until it is done, and its results stay in the queue. What \
    stops is what Spool does itself: checks of computers and plans, upkeep and phone access.";

/// Close the window. While the item is there, a Mac keeps the app, as people
/// expect of one with an item in the menu bar and a place in the Dock. Windows
/// hides new icons, and a Linux may have no tray to come back from, so there it
/// is the same as leaving.
pub fn close(app: &AppHandle, api: &CloseRequestApi) {
    if app.tray_by_id(ITEM).is_none() || !bridge(app).menu_bar() {
        // The app ends with its last window.
        if let Some(window) = app.get_webview_window(companion::LABEL) {
            let _ = window.destroy();
        }
        return;
    }
    api.prevent_close();
    #[cfg(target_os = "macos")]
    if let Some(window) = app.get_webview_window("main") {
        thread::spawn(move || {
            // Hidden in full screen, it would leave an empty screen behind.
            // The system shows it again as it comes out, and does not say when.
            if window.is_fullscreen().unwrap_or(false) {
                let _ = window.set_fullscreen(false);
                thread::sleep(std::time::Duration::from_secs(1));
            }
            let _ = window.hide();
        });
    }
    #[cfg(not(target_os = "macos"))]
    quit(app);
}

/// The usual menu of a Mac app, with a Quit that can ask. The system's own
/// one ends the app at once.
#[cfg(target_os = "macos")]
pub fn app_menu(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let menu = Menu::default(app)?;
    if let Some(first) = menu.items()?.first().and_then(|item| item.as_submenu()) {
        first.remove_at(first.items()?.len() - 1)?;
        first.append(&MenuItem::with_id(
            app,
            "quit",
            "Quit Spool",
            true,
            Some("Cmd+Q"),
        )?)?;
    }
    Ok(menu)
}
