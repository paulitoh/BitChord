//! The app-side commands behind `window.bitchordDesktop` (preload.ts),
//! the extension storage, and the window controls: settings, the app
//! root, the config and playback stores, window state, and the app
//! version. Storage files:
//!  - extension state:  <app data>/bitchord-extension.json
//!  - desktop settings: <app data>/bitchord-desktop.json
//!  - config:           Music/BitChord/config/settings.json
//!  - playback:         Music/BitChord/config/playback.json
//! (Electron kept the same four files in the same two places.)

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::PathBuf;
use tauri::{AppHandle, Manager};
use tauri_plugin_opener::OpenerExt;

use crate::store::JsonStore;

pub struct Stores {
    pub extension: JsonStore,
    pub desktop_settings: JsonStore,
    pub config: JsonStore,
    pub playback: JsonStore,
}

impl Stores {
    pub fn new(app: &AppHandle) -> Result<Self, String> {
        let app_data = app
            .path()
            .app_data_dir()
            .map_err(|e| format!("internal: cannot find the app data folder: {e}"))?;
        let music = app
            .path()
            .audio_dir()
            .map_err(|e| format!("internal: cannot find the Music folder: {e}"))?;
        let config_dir = music.join("BitChord").join("config");
        Ok(Stores {
            extension: JsonStore::new(app_data.join("bitchord-extension.json")),
            desktop_settings: JsonStore::new(app_data.join("bitchord-desktop.json")),
            config: JsonStore::new(config_dir.join("settings.json")),
            playback: JsonStore::new(config_dir.join("playback.json")),
        })
    }
}

fn stores(app: &AppHandle) -> &Stores {
    // app.state() returns State<'_, T>, not &T: State derefs to the
    // managed value, so take a reference to it (deref coercion).
    &app.state::<Stores>()
}

/* ------------------------------------------------------------------ */
/* Extension storage (browser.storage.local)                           */
/* ------------------------------------------------------------------ */

#[tauri::command]
pub async fn storage_get(app: AppHandle) -> Result<Value, String> {
    Ok(stores(&app).extension.get_all())
}

#[tauri::command]
pub async fn storage_set(app: AppHandle, items: Map<String, Value>) -> Result<Value, String> {
    stores(&app).extension.set_items(&items)
}

#[tauri::command]
pub async fn storage_remove(app: AppHandle, keys: Vec<String>) -> Result<(), String> {
    stores(&app).extension.remove_keys(&keys)
}

#[tauri::command]
pub async fn storage_clear(app: AppHandle) -> Result<(), String> {
    stores(&app).extension.clear()
}

/* ------------------------------------------------------------------ */
/* Desktop settings (closeToTray)                                      */
/* ------------------------------------------------------------------ */

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct DesktopSettings {
    #[serde(rename = "closeToTray")]
    pub close_to_tray: bool,
}

impl Default for DesktopSettings {
    fn default() -> Self {
        DesktopSettings { close_to_tray: true }
    }
}

#[derive(Deserialize)]
pub struct DesktopSettingsChange {
    #[serde(rename = "closeToTray")]
    pub close_to_tray: Option<bool>,
}

pub(crate) fn read_settings(app: &AppHandle) -> DesktopSettings {
    let value = stores(app).desktop_settings.get_all();
    serde_json::from_value(value).unwrap_or_default()
}

#[tauri::command]
pub async fn desktop_settings_get(app: AppHandle) -> Result<DesktopSettings, String> {
    Ok(read_settings(&app))
}

#[tauri::command]
pub async fn desktop_settings_set(app: AppHandle, change: DesktopSettingsChange) -> Result<DesktopSettings, String> {
    let mut settings = read_settings(&app);
    if let Some(close_to_tray) = change.close_to_tray {
        settings.close_to_tray = close_to_tray;
    }
    stores(&app)
        .desktop_settings
        .replace(&serde_json::to_value(&settings).map_err(|e| format!("internal: cannot serialise settings: {e}"))?)?;
    crate::tray::sync_tray(&app, settings.close_to_tray);
    Ok(settings)
}

/* ------------------------------------------------------------------ */
/* App root, config, playback                                          */
/* ------------------------------------------------------------------ */

fn app_root(app: &AppHandle) -> Result<PathBuf, String> {
    let music = app
        .path()
        .audio_dir()
        .map_err(|e| format!("internal: cannot find the Music folder: {e}"))?;
    Ok(music.join("BitChord"))
}

#[tauri::command]
pub async fn get_app_root(app: AppHandle) -> Result<String, String> {
    let root = app_root(&app)?;
    std::fs::create_dir_all(root.join("config")).map_err(|e| format!("internal: cannot create the config folder: {e}"))?;
    std::fs::create_dir_all(root.join("downloads")).map_err(|e| format!("internal: cannot create the downloads folder: {e}"))?;
    Ok(root.to_string_lossy().into_owned())
}

#[tauri::command]
pub async fn config_get(app: AppHandle) -> Result<Value, String> {
    Ok(stores(&app).config.get_all())
}

#[tauri::command]
pub async fn config_set(app: AppHandle, patch: Map<String, Value>) -> Result<Value, String> {
    stores(&app).config.set_items(&patch)
}

/// The port of playbackStore.ts's normalize(): a saved playback is only
/// valid with a track that has a videoId and numeric, non-negative
/// position/duration. Anything else is refused (null) and the previous
/// save is kept.
fn normalize_playback(state: &Value) -> Option<Value> {
    let object = state.as_object()?;
    let track = object.get("track")?.as_object()?;
    if track.get("videoId")?.as_str().filter(|s| !s.is_empty()).is_none() {
        return None;
    }
    let position = object.get("positionSec")?.as_f64()?;
    let duration = object.get("durationSec")?.as_f64()?;
    if !position.is_finite() || !duration.is_finite() || position < 0.0 || duration < 0.0 {
        return None;
    }
    if let Some(artists) = object.get("artists") {
        if !artists.is_array() {
            return None;
        }
    }
    if let Some(album) = object.get("album") {
        if !album.is_null() && !album.is_object() {
            return None;
        }
    }
    if let Some(source) = object.get("source") {
        if !source.is_null() && !source.is_object() {
            return None;
        }
    }
    let mut normalized = state.clone();
    if let Some(saved) = normalized.as_object_mut() {
        saved
            .entry("savedAt")
            .or_insert_with(|| Value::from(now_ms()));
    }
    Some(normalized)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[tauri::command]
pub async fn playback_get(app: AppHandle) -> Result<Option<Value>, String> {
    let value = stores(&app).playback.get_all();
    if value.as_object().map(|o| o.is_empty()).unwrap_or(true) {
        return Ok(None);
    }
    Ok(normalize_playback(&value))
}

#[tauri::command]
pub async fn playback_set(app: AppHandle, state: Value) -> Result<Option<Value>, String> {
    match normalize_playback(&state) {
        Some(normalized) => {
            stores(&app).playback.replace(&normalized)?;
            Ok(Some(normalized))
        }
        None => Ok(None),
    }
}

/* ------------------------------------------------------------------ */
/* Window controls                                                     */
/* ------------------------------------------------------------------ */

#[derive(Serialize)]
pub struct WindowState {
    maximized: bool,
    fullscreen: bool,
}

fn principal(app: &AppHandle) -> Result<tauri::WebviewWindow, String> {
    app.get_webview_window("principal")
        .ok_or_else(|| "internal: the main window is gone".to_string())
}

#[tauri::command]
pub async fn window_state(app: AppHandle) -> Result<WindowState, String> {
    let window = principal(&app)?;
    Ok(WindowState {
        maximized: window.is_maximized().unwrap_or(false),
        fullscreen: window.is_fullscreen().unwrap_or(false),
    })
}

#[tauri::command]
pub async fn set_fullscreen(app: AppHandle, on: bool) -> Result<bool, String> {
    let window = principal(&app)?;
    window
        .set_fullscreen(on)
        .map_err(|e| format!("internal: cannot change fullscreen: {e}"))?;
    Ok(window.is_fullscreen().unwrap_or(on))
}

#[tauri::command]
pub async fn window_minimize(app: AppHandle) -> Result<(), String> {
    principal(&app)?
        .minimize()
        .map_err(|e| format!("internal: cannot minimize: {e}"))
}

#[tauri::command]
pub async fn window_maximize(app: AppHandle) -> Result<(), String> {
    let window = principal(&app)?;
    if window.is_maximized().unwrap_or(false) {
        window.unmaximize().map_err(|e| format!("internal: cannot restore: {e}"))
    } else {
        window.maximize().map_err(|e| format!("internal: cannot maximize: {e}"))
    }
}

#[tauri::command]
pub async fn window_close(app: AppHandle) -> Result<(), String> {
    crate::tray::hide_or_quit(&app);
    Ok(())
}

#[tauri::command]
pub async fn get_version() -> Result<String, String> {
    Ok(env!("CARGO_PKG_VERSION").to_string())
}

#[tauri::command]
pub async fn open_external(app: AppHandle, url: String) -> Result<(), String> {
    let parsed = url
        .parse::<tauri::Url>()
        .map_err(|e| format!("internal: invalid URL {url}: {e}"))?;
    match parsed.scheme() {
        "http" | "https" | "mailto" => app
            // Clone: url is used again in the error message below.
            .opener()
            .open_url(url.clone(), None::<&str>)
            .map_err(|e| format!("internal: cannot open {url}: {e}")),
        other => Err(format!("internal: refusing to open a {other} URL in the browser")),
    }
}

#[tauri::command]
pub async fn quit_app(app: AppHandle) -> Result<(), String> {
    app.exit(0);
    Ok(())
}
