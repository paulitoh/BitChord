//! Cookies: the WebView2 jar, shared by the main window and the sign-in
//! windows (Tauri webviews share the app's data directory unless told
//! otherwise). The bridge's signing code (yt.auth's SAPISIDHASH, Spotify's
//! sp_dc) reads the session from here, exactly as the browser extension
//! reads the browser's jar.
//!
//! `cookies_for_url` is synchronous and must never run on a command thread
//! on Windows (Tauri's docs warn it can deadlock there), so every read goes
//! through `spawn_blocking` from an async command — including the poller
//! below, which is the only background reader.

use serde::Serialize;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, WebviewWindow};

#[derive(Serialize, Clone, Debug)]
pub struct CookieJson {
    name: String,
    value: String,
    domain: String,
    #[serde(rename = "hostOnly")]
    host_only: bool,
    path: String,
    secure: bool,
    #[serde(rename = "httpOnly")]
    http_only: bool,
    #[serde(rename = "sameSite")]
    same_site: String,
    session: bool,
    #[serde(rename = "expirationDate")]
    expiration_date: Option<f64>,
    #[serde(rename = "storeId")]
    store_id: String,
}

async fn read_cookies(window: &WebviewWindow, url: &str) -> Result<Vec<CookieJson>, String> {
    let parsed = url
        .parse::<tauri::Url>()
        .map_err(|e| format!("internal: invalid URL {url}: {e}"))?;
    let window = window.clone();
    // The synchronous WebView2 call runs on a blocking thread, never on
    // the async runtime's workers (Tauri's docs warn it can deadlock on
    // Windows if called from a synchronous command).
    let joined = tokio::task::spawn_blocking(move || window.cookies_for_url(parsed))
        .await
        .map_err(|e| format!("internal: the cookie read was interrupted: {e}"))?;
    let cookies = joined.map_err(|e| format!("internal: cannot read cookies for {url}: {e}"))?;
    // The mapping to `Browser.cookies.Cookie` is inlined here on purpose:
    // the cookie type comes from `tauri_runtime::Cookie` (a re-export of
    // the `cookie` crate) and naming it would tie this file to whichever
    // `cookie` version Tauri pins. Inferred inside the iterator, it works
    // with any of them. Two honest gaps, both documented: `expirationDate`
    // is always null (the timestamp inside the cookie's `Expiration`
    // cannot be read without naming its `time` types, and no code in the
    // bridge reads it — ytAuth/Spotify only use name/value/domain);
    // `hostOnly` is derived from the domain's leading dot, which is what
    // the flag means.
    Ok(cookies
        .iter()
        .map(|cookie| {
            let domain = cookie.domain().unwrap_or("").to_string();
            // `same_site()` returns Option<SameSite>; its Debug form is
            // "Some(Lax)" / "Some(Strict)" / "Some(None)" / "None".
            // SameSite has only those three variants, so anything that is
            // neither Lax nor Strict is no_restriction.
            let same_site_debug = format!("{:?}", cookie.same_site());
            let same_site = if same_site_debug.contains("Lax") {
                "lax"
            } else if same_site_debug.contains("Strict") {
                "strict"
            } else {
                "no_restriction"
            };
            CookieJson {
                name: cookie.name().to_string(),
                value: cookie.value().to_string(),
                domain: domain.clone(),
                host_only: !domain.starts_with('.'),
                path: cookie.path().unwrap_or("/").to_string(),
                secure: cookie.secure().unwrap_or(false),
                http_only: cookie.http_only().unwrap_or(false),
                same_site: same_site.to_string(),
                session: cookie.expires().is_none() && cookie.max_age().is_none(),
                expiration_date: None,
                store_id: "0".to_string(),
            }
        })
        .collect())
}

#[tauri::command]
pub async fn get_cookie(window: WebviewWindow, url: String, name: String) -> Result<Option<CookieJson>, String> {
    let cookies = read_cookies(&window, &url).await?;
    Ok(cookies.into_iter().find(|c| c.name == name))
}

#[tauri::command]
pub async fn get_cookies_for_url(window: WebviewWindow, url: String) -> Result<Vec<CookieJson>, String> {
    read_cookies(&window, &url).await
}

/* ------------------------------------------------------------------ */
/* The cookie poller                                                   */
/* ------------------------------------------------------------------ */

/**
 * The sign-in watch. Every 2 s while a sign-in window is open (and for
 * 15 s after the last one closes, so a landing that sets the cookie just
 * as the window closes is still seen), it re-reads the session cookies
 * and reports changes to the page:
 *  - SAPISID on music.youtube.com / www.youtube.com (YouTube sign-in);
 *  - sp_dc on open.spotify.com (Spotify sign-in).
 * A change emits `bitchord-cookie-changed` { name, domain } (domain here
 * is the hostname the cookie was read from, so the page can re-read it);
 * the page's cookie watcher (createCookieWatcher) then re-reads the
 * accounts. When a watched cookie appears AND its sign-in window has
 * landed on the service, the window closes itself (auth_windows.rs).
 */
pub async fn cookie_poller(app: AppHandle) {
    const WATCH: [(&str, &str); 3] = [
        ("SAPISID", "https://music.youtube.com/"),
        ("SAPISID", "https://www.youtube.com/"),
        ("sp_dc", "https://open.spotify.com/"),
    ];
    let mut seen: HashMap<(String, String), Option<String>> = HashMap::new();
    let mut last_open = Instant::now();
    loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let Some(principal) = app.get_webview_window("principal") else {
            continue;
        };
        let open = crate::auth_windows::open_auth_window_count(&app);
        if open > 0 {
            last_open = Instant::now();
        } else if last_open.elapsed() > Duration::from_secs(15) {
            continue;
        }
        for (name, url) in WATCH {
            let host = url
                .parse::<tauri::Url>()
                .map(|u| u.host_str().unwrap_or("").to_string())
                .unwrap_or_default();
            let current = match read_cookies(&principal, url).await {
                Ok(cookies) => cookies.into_iter().find(|c| c.name == name).map(|c| c.value),
                Err(_) => continue,
            };
            let key = (name.to_string(), host.clone());
            if seen.get(&key) != Some(&current) {
                seen.insert(key, current.clone());
                let _ = app.emit(
                    "bitchord-cookie-changed",
                    serde_json::json!({ "name": name, "domain": host }),
                );
                if current.is_some() {
                    crate::auth_windows::close_finished_auth_windows(&app, name, &host);
                }
            }
        }
    }
}
