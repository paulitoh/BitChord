//! The system tray (the Tauri port of web/desktop/src/tray.ts).
//!
//! BitChord lives in the tray: closing the main window hides it there
//! when `closeToTray` is on (the default), and the app only quits from
//! the tray menu ("Salir de BitChord") or the window's close button when
//! `closeToTray` is off. There is no first-run balloon: Tauri 2.13 has
//! no balloon API, so that Electron behaviour cannot be replicated
//! (see tauri/README.md).

use tauri::menu::{Menu, MenuEvent, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};

const TRAY_ID: &str = "bitchord-tray";

fn show_principal(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("principal") {
        let _ = window.show();
        let _ = window.set_focus();
    }
}

pub fn build_tray(app: &AppHandle) -> Result<(), String> {
    if app.tray_by_id(TRAY_ID).is_some() {
        return Ok(());
    }
    let icon = app
        .default_window_icon()
        .cloned()
        .ok_or_else(|| "internal: the app has no default window icon for the tray".to_string())?;
    // MenuItem::with_id / Menu::with_items and
    // TrayIconBuilder::with_id are the constructors that exist in
    // Tauri 2.13 (MenuItemBuilder::build returns a Result, and
    // TrayIconBuilder has no .id() setter — .id() is a getter that
    // takes no arguments; the id goes in with_id). Same pattern as
    // WhatsApp PC, which builds with this exact version.
    let mostrar = MenuItem::with_id(app, "mostrar", "Mostrar BitChord", true, None::<&str>)
        .map_err(|e| format!("internal: cannot build the tray menu: {e}"))?;
    let salir = MenuItem::with_id(app, "salir", "Salir de BitChord", true, None::<&str>)
        .map_err(|e| format!("internal: cannot build the tray menu: {e}"))?;
    let menu = Menu::with_items(app, &[&mostrar, &salir])
        .map_err(|e| format!("internal: cannot build the tray menu: {e}"))?;
    TrayIconBuilder::with_id(TRAY_ID)
        .icon(icon)
        .menu(&menu)
        .tooltip("BitChord")
        .show_menu_on_left_click(false)
        .on_menu_event(|app: &AppHandle, event: MenuEvent| match event.id().as_ref() {
            "mostrar" => show_principal(app),
            "salir" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray: &TrayIcon, event: TrayIconEvent| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_principal(tray.app_handle());
            }
        })
        .build(app)
        .map_err(|e| format!("internal: cannot build the tray icon: {e}"))?;
    Ok(())
}

pub fn remove_tray(app: &AppHandle) {
    // Dropping the returned icon removes it from the tray.
    let _ = app.remove_tray_by_id(TRAY_ID);
}

/// Keeps the tray in sync with the `closeToTray` setting: no tray when
/// closing quits the app, a tray when closing hides it.
pub fn sync_tray(app: &AppHandle, close_to_tray: bool) {
    if close_to_tray {
        if let Err(e) = build_tray(app) {
            eprintln!("BitChord: could not build the tray icon: {e}");
        }
    } else {
        remove_tray(app);
    }
}

/// What closing the main window does: hide to the tray, or quit the app
/// outright when `closeToTray` is off.
pub fn hide_or_quit(app: &AppHandle) {
    let close_to_tray = crate::desktop::read_settings(app).close_to_tray;
    if close_to_tray {
        if let Some(window) = app.get_webview_window("principal") {
            let _ = window.hide();
        }
    } else {
        app.exit(0);
    }
}
