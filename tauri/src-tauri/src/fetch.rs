//! The HTTP client behind the JS fetch/XHR override and the addon fetches.
//!
//! One reqwest client (120 s timeout, up to 10 redirects), no cookie jar:
//! cookies are attached by the caller (the bridge's signing code reads them
//! from the WebView2 jar through the cookies module), exactly as Electron's
//! sessionFetch worked — the session lives in the webview, not in Rust.
//! The user agent is applied per request, not at client build time, so the
//! init script's `set_user_agent` call order cannot matter: a request made
//! before it simply uses reqwest's default UA.

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
static USER_AGENT: Mutex<Option<String>> = Mutex::new(None);

pub(crate) fn client() -> &'static reqwest::Client {
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(120))
            .redirect(reqwest::redirect::Policy::limited(10))
            .build()
            .expect("the reqwest client builds with a default configuration")
    })
}

/// The Chrome-style user agent the page sees (Electron's chromeUserAgent).
/// Called once by the init script, before any request.
#[tauri::command]
pub fn set_user_agent(user_agent: String) {
    if let Ok(mut slot) = USER_AGENT.lock() {
        *slot = Some(user_agent);
    }
}

#[derive(Deserialize)]
pub struct RustFetchArgs {
    url: String,
    method: String,
    headers: Vec<(String, String)>,
    body: Option<String>,
    #[serde(rename = "bodyEncoding")]
    body_encoding: Option<String>,
}

#[derive(Serialize)]
pub struct RustFetchResult {
    status: u16,
    status_text: String,
    headers: Vec<(String, String)>,
    url: String,
    body_encoding: String,
    body: String,
}

/// Textual content types are returned as text, everything else as base64 —
/// the same rule as ytFetch.ts / lyricsFetch.ts. The caller (the JS
/// override) rebuilds a Response from this.
fn is_textual(content_type: &str) -> bool {
    let lower = content_type.to_ascii_lowercase();
    lower.is_empty()
        || lower.contains("json")
        || lower.contains("text")
        || lower.contains("javascript")
        || lower.contains("xml")
        || lower.contains("html")
}

#[tauri::command]
pub async fn rust_fetch(args: RustFetchArgs) -> Result<RustFetchResult, String> {
    let url = args.url.parse::<reqwest::Url>().map_err(|e| format!("internal: invalid URL {}: {e}", args.url))?;
    let method = args
        .method
        .parse::<reqwest::Method>()
        .map_err(|e| format!("internal: invalid method {}: {e}", args.method))?;
    let mut request = client().request(method, url);
    for (name, value) in &args.headers {
        request = request.header(name.as_str(), value.as_str());
    }
    if let Ok(slot) = USER_AGENT.lock() {
        if let Some(ua) = slot.as_ref() {
            request = request.header(reqwest::header::USER_AGENT, ua.as_str());
        }
    }
    if let Some(body) = args.body {
        let bytes = match args.body_encoding.as_deref() {
            Some("base64") => base64::engine::general_purpose::STANDARD
                .decode(body.as_bytes())
                .map_err(|e| format!("internal: invalid base64 body: {e}"))?,
            _ => body.into_bytes(),
        };
        request = request.body(bytes);
    }
    let response = request.send().await.map_err(|e| format!("network: {e}"))?;
    let status = response.status();
    let status_text = status.canonical_reason().unwrap_or("").to_string();
    let final_url = response.url().to_string();
    let headers: Vec<(String, String)> = response
        .headers()
        .iter()
        .map(|(k, v)| (k.to_string(), String::from_utf8_lossy(v.as_bytes()).into_owned()))
        .collect();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let bytes = response.bytes().await.map_err(|e| format!("network: {e}"))?;
    let (body_encoding, body) = if is_textual(&content_type) {
        ("text".to_string(), String::from_utf8_lossy(&bytes).into_owned())
    } else {
        (
            "base64".to_string(),
            base64::engine::general_purpose::STANDARD.encode(&bytes),
        )
    };
    Ok(RustFetchResult {
        status: status.as_u16(),
        status_text,
        headers,
        url: final_url,
        body_encoding,
        body,
    })
}
