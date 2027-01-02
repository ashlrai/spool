#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(target_os = "macos"))]
mod alone;
mod bridge;
mod companion;
mod dialog;
mod engine;
mod factory;
mod menubar;
mod notify;
mod requests;
mod restart;
mod session;

use bridge::Bridge;
use requests::Request;
use serde_json::Value;
use std::sync::Arc;
use tauri::{Manager, RunEvent, WindowEvent};

// Native supervision continues while the WebView is minimized. No
// listener starts from a pool file alone. The selected, unchanged workspace
// has to carry this device's consent for the corresponding activity. While a new
// version of its file waits for a yes, a person only hears of what waits, and their
// phone can watch.
#[derive(Clone, Copy)]
enum Monitor {
    Compute,
    Offers,
    #[cfg(target_os = "macos")]
    BrowserUsage,
    Maintenance,
    Readings,
    SignIns,
    Phone,
    #[cfg(target_os = "macos")]
    Waiting,
}
fn observe(app: &Arc<Bridge>, monitor: Monitor) -> std::io::Result<()> {
    let owner = Arc::downgrade(app);
    let (name, delay) = match monitor {
        Monitor::Compute => ("spool-compute", 20),
        Monitor::Offers => ("spool-offers", 120),
        #[cfg(target_os = "macos")]
        Monitor::BrowserUsage => ("spool-browser-usage", 60),
        Monitor::Maintenance => ("spool-upkeep", 60),
        Monitor::Readings => ("spool-readings", 60),
        Monitor::SignIns => ("spool-sign-ins", 60),
        Monitor::Phone => ("spool-phone", 60),
        #[cfg(target_os = "macos")]
        Monitor::Waiting => ("spool-waiting", 5),
    };
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(3));
            while let Some(app) = owner.upgrade() {
                if let Some(ws) = app.watched() {
                    let op = match monitor {
                        #[cfg(target_os = "macos")]
                        Monitor::Waiting => {
                            app.notify(&ws);
                            None
                        }
                        Monitor::Phone => {
                            app.phone_again();
                            None
                        }
                        _ if !ws.access.trusted => None,
                        Monitor::Maintenance if ws.maintenance.is_some() => {
                            Some(Request::Maintain { if_due: true })
                        }
                        Monitor::Readings if ws.access.auto_refresh && app.unattended() => {
                            Some(Request::Snapshot {
                                refresh: true,
                                since: u64::MAX,
                            })
                        }
                        Monitor::SignIns if ws.access.auto_refresh => {
                            let _ = app.check_sign_ins(&ws.token);
                            None
                        }
                        Monitor::Compute if ws.access.monitor_compute => Some(Request::Compute {
                            refresh: true,
                            cores: None,
                        }),
                        Monitor::Offers if ws.access.monitor_offers => Some(Request::Offers {
                            refresh: true,
                            open_usage: false,
                        }),
                        #[cfg(target_os = "macos")]
                        Monitor::BrowserUsage => {
                            // Serialize Chrome reads. Each source rechecks its own
                            // consent and independent due time before collecting.
                            if ws.grok_binding.is_some() {
                                let _ = app.handle(&ws.token, Request::GrokDue {});
                            }
                            for &source in ws.grant_bindings.keys() {
                                let _ = app.handle(&ws.token, Request::GrantDue { source });
                            }
                            None
                        }
                        _ => None,
                    };
                    if let Some(op) = op {
                        let _ = app.handle(&ws.token, op);
                    }
                }
                drop(app);
                std::thread::sleep(std::time::Duration::from_secs(delay));
            }
        })?;
    Ok(())
}

/// What a person did with the notification: an answer, or a look at what waits.
#[cfg(target_os = "macos")]
fn notified(app: &tauri::AppHandle, ids: String, answer: Option<String>) {
    let app = app.clone();
    std::thread::spawn(move || {
        let bridge = app.state::<Arc<Bridge>>();
        let done = answer.is_some_and(|answer| bridge.told(ids, answer));
        // The list says why an answer did not work.
        if !done {
            menubar::open(&app, r#"{"page":"overview"}"#);
        }
    });
}

/// If Spool is open already, that one comes to the front, and this one ends.
#[cfg(not(target_os = "macos"))]
fn stay_alone(app: &tauri::AppHandle, data: &std::path::Path) {
    use std::time::Duration;
    match alone::only(data, Duration::from_secs(10)) {
        Ok(Some(held)) => {
            let (app, data) = (app.clone(), data.to_owned());
            std::thread::spawn(move || {
                // It is held until the app ends.
                let _held = held;
                loop {
                    std::thread::sleep(Duration::from_millis(500));
                    if alone::called(&data) {
                        menubar::open(&app, "");
                    }
                }
            });
        }
        Ok(None) => std::process::exit(0),
        // Two are better than none.
        Err(_) => {}
    }
}

/// Whether a window still shows a page of this app.
fn local(webview: &tauri::WebviewWindow) -> Result<bool, String> {
    let url = webview.url().map_err(|e| e.to_string())?;
    let packaged = matches!(
        (url.scheme(), url.host_str()),
        ("tauri", Some("localhost")) | ("http" | "https", Some("tauri.localhost"))
    );
    let dev = cfg!(debug_assertions)
        && url.scheme() == "http"
        && url.host_str() == Some("127.0.0.1")
        && url.port() == Some(1420);
    Ok(packaged || dev)
}

#[tauri::command]
async fn dispatch(
    webview: tauri::WebviewWindow,
    bridge: tauri::State<'_, Arc<Bridge>>,
    token: String,
    request: Request,
) -> Result<Value, String> {
    if webview.label() != "main" || !local(&webview)? {
        return Err("Only available in the local Spool window".into());
    }
    let bridge = bridge.inner().clone();
    tauri::async_runtime::spawn_blocking(move || match request {
        Request::Restart { page, seen } => {
            restart::leave(&webview, &bridge, page, seen).map(|()| Value::Null)
        }
        Request::TextSize { percent } => webview
            .set_zoom(f64::from(percent.clamp(80, 150)) / 100.0)
            .map(|()| Value::Null)
            .map_err(Into::into),
        Request::Companion { on } => {
            let on = bridge.switch_companion(on)?;
            companion::follow(webview.app_handle())?;
            Ok(on)
        }
        request => bridge.handle(&token, request),
    })
    .await
    .map_err(|_| "The desktop bridge stopped unexpectedly".to_string())?
    .map_err(|e| e.to_string())
}

fn main() {
    let builder = tauri::Builder::default();
    // Whoever opens the app has it in front already, and one that an update
    // opened stays behind. A build from a terminal has to come forward itself.
    #[cfg(target_os = "macos")]
    let builder = builder
        .menu(menubar::app_menu)
        .activate_ignoring_other_apps(cfg!(debug_assertions));
    builder
        .on_menu_event(|app, event| menubar::chosen(app, event.id().as_ref()))
        .setup(|app| {
            let paths = app.path();
            let data = paths.app_data_dir()?;
            // A build from a terminal opens beside the one that is installed.
            #[cfg(not(target_os = "macos"))]
            if !cfg!(debug_assertions) {
                stay_alone(app.handle(), &data);
            }
            let default_pool = paths
                .data_dir()?
                .join("Spool")
                .join("pool")
                .join("pool.json");
            let engine = engine::Engine::bundled().unwrap_or_else(|why| {
                // Nobody would hear of it otherwise, and a double-click would seem to do nothing.
                let help = "Install Spool again. Your factories and your settings stay.";
                dialog::tell("Spool cannot start", &format!("{why:#}. {help}"));
                std::process::exit(1)
            });
            let bridge = Arc::new(Bridge::new(engine, data, default_pool));
            observe(&bridge, Monitor::Compute)?;
            observe(&bridge, Monitor::Maintenance)?;
            observe(&bridge, Monitor::Readings)?;
            observe(&bridge, Monitor::SignIns)?;
            observe(&bridge, Monitor::Phone)?;
            observe(&bridge, Monitor::Offers)?;
            #[cfg(target_os = "macos")]
            observe(&bridge, Monitor::BrowserUsage)?;
            #[cfg(target_os = "macos")]
            {
                observe(&bridge, Monitor::Waiting)?;
                let app = app.handle().clone();
                notify::start(move |ids, answer| notified(&app, ids, answer));
            }
            app.manage(bridge);
            restart::open(app)?;
            restart::watch(app.handle())?;
            menubar::start(app.handle())?;
            companion::follow(app.handle())?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![dispatch, companion::companion])
        .build(tauri::generate_context!())
        .expect("could not start Spool")
        .run(|app, event| match event {
            RunEvent::WindowEvent {
                label,
                event: WindowEvent::CloseRequested { api, .. },
                ..
            } if label == "main" => menubar::close(app, &api),
            // Its icon in the Dock was chosen.
            #[cfg(target_os = "macos")]
            RunEvent::Reopen { .. } => menubar::open(app, ""),
            RunEvent::Exit => restart::finish(&app.state::<Arc<Bridge>>()),
            _ => {}
        });
}
