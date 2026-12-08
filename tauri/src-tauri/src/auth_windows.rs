//! Sign-in windows (the Tauri port of web/desktop/src/windows.ts).
//!
//! Google, Spotify and Discord sign in inside small Tauri windows that
//! share the app's WebView2 profile with the main window, so the session
//! cookies they set are visible to the bridge immediately. A window closes
//! itself once it has landed on the service with the session cookie set
//! (that check lives in the cookie poller, cookies.rs — not in the
//! navigation callback, where reading cookies could deadlock).
//!
//! Navigation inside a sign-in window is restricted to the app's own
//! hosts (windows.ts's IN_APP_HOSTS); anything else opens in the system
//! browser instead of navigating the window.

use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_opener::OpenerExt;

const IN_APP_HOSTS: [&str; 5] = ["google.com", "youtube.com", "gstatic.com", "spotify.com", "discord.com"];

fn host_is_in_app(host: &str) -> bool {
    IN_APP_HOSTS.iter().any(|h| host == *h || host.ends_with(&format!(".{h}")))
}

/// Which sign-in provider a URL belongs to, if any (the same table as
/// the JS link interceptor's providerForUrl, in shim.ts).
pub fn provider_for_url(url: &str) -> Option<&'static str> {
    let host = url.parse::<tauri::Url>().ok()?.host_str()?.to_string();
    if host.ends_with("google.com") || host.ends_with("youtube.com") || host.ends_with("gstatic.com") {
        Some("google")
    } else if host.ends_with("spotify.com") {
        Some("spotify")
    } else if host.ends_with("discord.com") {
        Some("discord")
    } else {
        None
    }
}

/// Routes a URL the page asked to open in a new window. This is the
/// backstop for what the JS link interceptor does not see (middle-clicks
/// and links inside iframes, which reach Rust through `on_new_window`
/// on the main window): sign-in hosts open an auth window, everything
/// else opens in the system browser.
pub async fn route_new_window(app: AppHandle, url: String) {
    match provider_for_url(&url) {
        Some(provider) => {
            if let Err(e) = open_auth_window(app, url, provider.to_string()).await {
                eprintln!("BitChord: could not open the sign-in window: {e}");
            }
        }
        None => {
            if let Err(e) = crate::desktop::open_external(app, url).await {
                eprintln!("BitChord: could not open the link: {e}");
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct AuthWindowInfo {
    pub id: u32,
    pub label: String,
    pub url: String,
    pub provider: String,
}

#[derive(Serialize, Clone, Debug)]
pub struct AuthWindowListItem {
    id: u32,
    url: String,
}

#[derive(Default)]
pub struct AuthWindowsState {
    windows: Mutex<HashMap<u32, AuthWindowInfo>>,
}

static NEXT_ID: AtomicU32 = AtomicU32::new(1);

fn state(app: &AppHandle) -> &AuthWindowsState {
    // app.state() returns State<'_, T>, not &T: State derefs to the
    // managed value, so take a reference to it (deref coercion).
    &app.state::<AuthWindowsState>()
}

/// The browser args the principal window was built with, read from the
/// app config (not duplicated here): every webview must use the same
/// args string, or WebView2 puts it in a different profile and the
/// session cookies stop being shared. Failing loudly is better than a
/// sign-in window that cannot see the main window's session.
fn shared_browser_args(app: &AppHandle) -> Result<String, String> {
    app.config()
        .app
        .windows
        .iter()
        .find(|w| w.label == "principal")
        .and_then(|w| w.additional_browser_args.clone())
        .ok_or_else(|| {
            "internal: the principal window has no additional_browser_args in tauri.conf.json; sign-in windows cannot share its profile".to_string()
        })
}

fn live_windows(app: &AppHandle) -> Vec<AuthWindowInfo> {
    let mut guard = state(app).windows.lock().unwrap_or_else(|e| e.into_inner());
    guard.retain(|_, info| app.get_webview_window(&info.label).is_some());
    guard.values().cloned().collect()
}

#[tauri::command]
pub async fn open_auth_window(app: AppHandle, url: String, provider: String) -> Result<u32, String> {
    let parsed = url
        .parse::<tauri::Url>()
        .map_err(|e| format!("internal: invalid URL {url}: {e}"))?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return Err(format!("internal: refusing to open a sign-in window for a {scheme} URL"));
    }
    let host = parsed.host_str().unwrap_or("").to_string();
    if !host_is_in_app(&host) {
        return Err(format!("internal: {host} is not a sign-in host"));
    }
    // One window per provider: a second "Continue with Google" click
    // focuses the window that is already open instead of piling up.
    if let Some(existing) = live_windows(&app).into_iter().find(|w| w.provider == provider) {
        if let Some(window) = app.get_webview_window(&existing.label) {
            let _ = window.show();
            let _ = window.set_focus();
        }
        return Ok(existing.id);
    }
    let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
    let label = format!("auth-{id}");
    let args = shared_browser_args(&app)?;
    let info = AuthWindowInfo {
        id,
        label: label.clone(),
        url: url.clone(),
        provider: provider.clone(),
    };
    {
        let mut guard = state(&app).windows.lock().unwrap_or_else(|e| e.into_inner());
        guard.insert(id, info);
    }
    let state_for_nav = app.clone();
    let app_for_nav = app.clone();
    let app_for_event = app.clone();
    let window = WebviewWindowBuilder::new(&app, label.clone(), WebviewUrl::External(parsed))
        .title("Iniciar sesión — BitChord")
        .inner_size(520.0, 760.0)
        .center()
        .focused(true)
        // additional_browser_args takes &str in Tauri 2.13
        // (webview_window.rs: `additional_browser_args(&str)`).
        .additional_browser_args(&args)
        .on_navigation(move |url| {
            let host = url.host_str().unwrap_or("").to_string();
            if host_is_in_app(&host) {
                let state = state_for_nav.state::<AuthWindowsState>();
                if let Ok(mut guard) = state.windows.lock() {
                    if let Some(info) = guard.get_mut(&id) {
                        info.url = url.to_string();
                    }
                }
                return true;
            }
            // Anything else (a help page, a third-party IdP, a link out)
            // opens in the system browser; the sign-in window stays put.
            let _ = app_for_nav.opener().open_url(url.to_string(), None::<&str>);
            false
        })
        .build();
    match window {
        Ok(window) => {
            // WebviewWindowBuilder has NO on_window_event in Tauri 2.13
            // (verified on docs.rs: the builder page has no such method);
            // the handler is registered on the built window instead
            // (WebviewWindow::on_window_event, one argument: the event).
            window.on_window_event(move |event| {
                if matches!(event, WindowEvent::CloseRequested { .. } | WindowEvent::Destroyed) {
                    let state = app_for_event.state::<AuthWindowsState>();
                    if let Ok(mut guard) = state.windows.lock() {
                        guard.remove(&id);
                    }
                }
            });
            Ok(id)
        }
        Err(e) => {
            if let Ok(mut guard) = state(&app).windows.lock() {
                guard.remove(&id);
            }
            Err(format!("internal: could not open the sign-in window: {e}"))
        }
    }
}

#[tauri::command]
pub async fn list_auth_windows(app: AppHandle) -> Result<Vec<AuthWindowListItem>, String> {
    let mut items = Vec::new();
    for info in live_windows(&app) {
        // WebviewWindow::url() returns Result<Url, Error> in Tauri
        // 2.13: unwrap it first, then read the string; fall back to
        // the stored URL when the window has no URL to give.
        let url = app
            .get_webview_window(&info.label)
            .and_then(|w| w.url().ok())
            .map(|u| u.to_string())
            .unwrap_or(info.url);
        items.push(AuthWindowListItem { id: info.id, url });
    }
    Ok(items)
}

#[tauri::command]
pub async fn close_auth_window(app: AppHandle, id: u32) -> Result<(), String> {
    let label = {
        let mut guard = state(&app).windows.lock().unwrap_or_else(|e| e.into_inner());
        guard.remove(&id).map(|info| info.label)
    };
    if let Some(label) = label {
        if let Some(window) = app.get_webview_window(&label) {
            let _ = window.close();
        }
    }
    Ok(())
}

/// How many sign-in windows are open (used by the cookie poller).
pub fn open_auth_window_count(app: &AppHandle) -> usize {
    live_windows(app).len()
}

/// Called by the cookie poller when a watched session cookie appears:
/// if the window for that provider has already landed on the service,
/// it has done its job and closes. Discord has no cookie to watch for
/// (its token lives in localStorage), so the lib closes its window
/// itself after reading the token.
pub fn close_finished_auth_windows(app: &AppHandle, cookie_name: &str, host: &str) {
    for info in live_windows(app) {
        let landed = match (cookie_name, info.provider.as_str(), host) {
            ("SAPISID", "google", "music.youtube.com" | "www.youtube.com") => true,
            ("sp_dc", "spotify", "open.spotify.com") => true,
            _ => false,
        };
        if !landed {
            continue;
        }
        // w.url() is Result<Url, Error>: unwrap it before asking
        // for the host, or there is no host_str to call.
        let on_service = app
            .get_webview_window(&info.label)
            .and_then(|w| w.url().ok())
            .and_then(|u| u.host_str().map(|h| h.to_string()))
            .map(|h| match cookie_name {
                "SAPISID" => h == "music.youtube.com" || h == "www.youtube.com",
                _ => h == "open.spotify.com",
            })
            .unwrap_or(false);
        if on_service {
            if let Some(window) = app.get_webview_window(&info.label) {
                let _ = window.close();
            }
        }
    }
}

/// Runs `source` in the sign-in window's own (MAIN) world and returns its
/// value — the Tauri port of Electron's scripting.executeScript, which the
/// Discord connect flow uses to read localStorage.token. The evaluated
/// code is wrapped in try/catch returning a JSON envelope, because on
/// Windows an exception in eval_with_callback is swallowed (Tauri's own
/// docs say to catch it and return it as a string).
#[tauri::command]
pub async fn eval_in_window(app: AppHandle, label: String, source: String) -> Result<serde_json::Value, String> {
    let window = app
        .get_webview_window(&label)
        .ok_or_else(|| format!("internal: no window {label}"))?;
    let wrapped = format!(
        "(() => {{ try {{ return {{ ok: true, value: ({source}) }}; }} catch (e) {{ return {{ ok: false, error: e instanceof Error ? e.message : String(e) }}; }} }})()",
        source = source
    );
    let (tx, rx) = tokio::sync::oneshot::channel::<String>();
    // eval_with_callback's handler is Fn (it may run more than
    // once), so the one-shot sender cannot move into it: it lives
    // behind Arc<Mutex<Option<..>>> and is taken on the first answer.
    let tx = Arc::new(Mutex::new(Some(tx)));
    window.eval_with_callback(wrapped, move |result| {
        if let Some(tx) = tx.lock().ok().and_then(|mut guard| guard.take()) {
            let _ = tx.send(result.to_string());
        }
    });
    let json = tokio::time::timeout(std::time::Duration::from_secs(10), rx)
        .await
        .map_err(|_| "internal: the sign-in window did not answer within 10 s".to_string())
        .and_then(|r| r.map_err(|_| "internal: the sign-in window closed before answering".to_string()))?;
    let envelope: serde_json::Value =
        serde_json::from_str(&json).map_err(|e| format!("internal: the sign-in window answered with invalid JSON: {e}"))?;
    if envelope.get("ok").and_then(|v| v.as_bool()) == Some(true) {
        Ok(envelope.get("value").cloned().unwrap_or(serde_json::Value::Null))
    } else {
        Err(envelope
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("the script in the sign-in window failed")
            .to_string())
    }
}
