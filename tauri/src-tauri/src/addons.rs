//! Addons (the Tauri port of web/desktop/src/addons.ts).
//!
//! Two things live here: the `addon.*` bridge methods (fetching from an
//! addon's own server) and the `bitchord-media://` protocol that serves
//! addon audio to the page.
//!
//! **Addon auth is disabled in this build.** There is no verification
//! service configured (`__ADDON_AUTH_URL__` is empty, exactly as Electron
//! leaves it when BITCHORD_ADDON_AUTH_URL is unset): addons that do not
//! ask for auth work; one that asks gets `unauthenticated` — the same
//! answer Electron's `service()` gives when AUTH_URL is empty
//! (AttestRefused). The sealed store, the media protocol and the plain
//! fetch are all implemented; only the attestation flow is absent, and
//! it cannot exist without a server to attest to.

// `Nonce` MUST come from `aead`, not from `aes_gcm`: aead's
// `Nonce<A>` takes the cipher (`Nonce::<Aes256Gcm>` = 12 random
// bytes), while aes-gcm's own `Nonce<NonceSize>` takes the SIZE as
// its parameter — `Nonce::<Aes256Gcm>` from aes_gcm is a type error
// (that was build #5's E0277/E0599 at seal()).
use aead::{Aead, Generate, Key, KeyInit, Nonce};
use aes_gcm::Aes256Gcm;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::Duration;
use tauri::{AppHandle, Manager};

use crate::fetch::client as http_client;
use crate::store::JsonStore;

const MAX_MEDIA_BYTES: u64 = 512 * 1024 * 1024; // 512 MB cap for one buffered media response
const ADDON_FETCH_TIMEOUT: Duration = Duration::from_secs(45);
const ADDON_UA: &str = concat!("BitChord/", env!("CARGO_PKG_VERSION"), " (desktop; windows)");

fn addons_store(app: &AppHandle) -> Result<JsonStore, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("internal: cannot find the app data folder: {e}"))?;
    Ok(JsonStore::new(dir.join("bitchord-addons.json")))
}

/* ------------------------------------------------------------------ */
/* Sealing the addon sources (keyring + AES-256-GCM, plaintext fallback) */
/* ------------------------------------------------------------------ */

const KEYRING_SERVICE: &str = "in.bitchord.desktop";
const KEYRING_USER: &str = "addons-key";

/// The 32-byte key, held in the Windows Credential Manager. `Ok(None)`
/// means the keychain is unavailable on this machine — the store then
/// falls back to plaintext, exactly as Electron does when safeStorage
/// is unavailable.
fn encryption_key() -> Result<Option<[u8; 32]>, String> {
    let entry = match keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER) {
        Ok(entry) => entry,
        Err(_) => return Ok(None),
    };
    match entry.get_password() {
        Ok(stored) => {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(stored.as_bytes())
                .map_err(|e| format!("internal: the stored addon key is not valid base64: {e}"))?;
            if bytes.len() != 32 {
                return Err("internal: the stored addon key is not 32 bytes".to_string());
            }
            let mut key = [0u8; 32];
            key.copy_from_slice(&bytes);
            Ok(Some(key))
        }
        Err(keyring::Error::NoEntry) => {
            // aead 0.6: la clave aleatoria se genera con
            // Generate::try_generate() (trait Generate de
            // crypto-common 0.2, re-exportado por aead; exige la
            // feature `getrandom`). KeyInit::generate_key() en 0.6
            // exige un RNG como argumento, y Aes256Gcm no tiene
            // ningún generate_key() sin argumentos.
            let key_array = Key::<Aes256Gcm>::try_generate()
                .map_err(|e| format!("internal: cannot generate the addon key: {e}"))?;
            let mut key = [0u8; 32];
            key.copy_from_slice(&key_array);
            match entry.set_password(&base64::engine::general_purpose::STANDARD.encode(key)) {
                Ok(()) => Ok(Some(key)),
                Err(_) => Ok(None),
            }
        }
        Err(_) => Ok(None),
    }
}

fn seal(plaintext: &str) -> Result<String, String> {
    match encryption_key()? {
        Some(key) => {
            // `Key::from_slice` is deprecated in hybrid-array
            // (use `TryFrom` instead); `KeyInit::new_from_slice`
            // is the current constructor and is not deprecated.
            let cipher = Aes256Gcm::new_from_slice(&key)
                .map_err(|_| "internal: the addon key is not 32 bytes".to_string())?;
            // aead 0.6: el nonce aleatorio se genera con
            // Generate::try_generate() (mismo trait que la clave;
            // AeadCore en 0.6 no tiene generate_nonce y
            // Aes256Gcm no tiene ningún generate_nonce()).
            let nonce = Nonce::<Aes256Gcm>::try_generate()
                .map_err(|e| format!("internal: cannot generate the nonce: {e}"))?;
            let ciphertext = cipher
                .encrypt(&nonce, plaintext.as_bytes())
                .map_err(|e| format!("internal: cannot seal the addon sources: {e}"))?;
            let mut combined = nonce.to_vec();
            combined.extend_from_slice(&ciphertext);
            Ok(format!("v1:{}", base64::engine::general_purpose::STANDARD.encode(combined)))
        }
        None => Ok(plaintext.to_string()),
    }
}

fn unseal(stored: &str) -> Result<String, String> {
    let Some(encoded) = stored.strip_prefix("v1:") else {
        return Ok(stored.to_string()); // Plaintext fallback from a keychain-less install.
    };
    let combined = base64::engine::general_purpose::STANDARD
        .decode(encoded.as_bytes())
        .map_err(|e| format!("internal: the sealed addon sources are not valid base64: {e}"))?;
    if combined.len() < 12 {
        return Err("internal: the sealed addon sources are too short for a nonce".to_string());
    }
    let (nonce_bytes, ciphertext) = combined.split_at(12);
    let key = encryption_key()?.ok_or_else(|| {
        "internal: the addon sources are sealed but the keychain has no key for them".to_string()
    })?;
    // `Key::from_slice` / `Nonce::from_slice` are deprecated in
    // hybrid-array ("use TryFrom instead"); `new_from_slice` is the
    // current cipher constructor and `TryFrom<&[u8]>` the current way
    // to build the nonce from its 12 bytes.
    let cipher = Aes256Gcm::new_from_slice(&key)
        .map_err(|_| "internal: the addon key is not 32 bytes".to_string())?;
    let nonce = Nonce::<Aes256Gcm>::try_from(nonce_bytes)
        .map_err(|_| "internal: the sealed addon sources have an invalid nonce".to_string())?;
    let plaintext = cipher
        // try_from gives an owned nonce now (from_slice used to
        // return a reference); decrypt takes &Nonce.
        .decrypt(&nonce, ciphertext)
        .map_err(|_| "internal: cannot unseal the addon sources (wrong key or corrupt data)".to_string())?;
    String::from_utf8(plaintext).map_err(|e| format!("internal: the unsealed addon sources are not UTF-8: {e}"))
}

/* ------------------------------------------------------------------ */
/* The addon.* bridge methods                                          */
/* ------------------------------------------------------------------ */

#[derive(Serialize)]
pub struct AddonFetchResult {
    status: u16,
    headers: HashMap<String, String>,
    body: String,
    #[serde(rename = "bodyEncoding")]
    body_encoding: String,
    url: String,
    authed: bool,
}

#[derive(Deserialize)]
pub struct AddonFetchArgs {
    url: String,
    method: Option<String>,
    headers: Option<HashMap<String, String>>,
    body: Option<String>,
    #[serde(rename = "bodyEncoding")]
    body_encoding: Option<String>,
    auth: Option<bool>,
}

fn is_loopback(url: &reqwest::Url) -> bool {
    matches!(url.host_str(), Some("localhost") | Some("127.0.0.1") | Some("[::1]"))
}

#[tauri::command]
pub async fn addon_fetch(args: AddonFetchArgs) -> Result<AddonFetchResult, String> {
    if args.auth.unwrap_or(false) {
        // Auth is disabled in this build: there is no service to attest
        // to, so an addon that asks for auth cannot be verified.
        return Err(
            "unauthenticated: this build of BitChord has no addon verification service configured".to_string(),
        );
    }
    let url = args
        .url
        .parse::<reqwest::Url>()
        .map_err(|e| format!("internal: invalid addon URL {}: {e}", args.url))?;
    if url.scheme() != "https" && !is_loopback(&url) {
        return Err(format!(
            "internal: addon fetches must be HTTPS (got {})",
            url.scheme()
        ));
    }
    let method = args
        .method
        .unwrap_or_else(|| "GET".to_string())
        .parse::<reqwest::Method>()
        .map_err(|e| format!("internal: invalid addon method: {e}"))?;
    let mut request = http_client()
        .request(method, url.clone())
        .timeout(ADDON_FETCH_TIMEOUT)
        .header(reqwest::header::USER_AGENT, ADDON_UA);
    for (name, value) in args.headers.unwrap_or_default() {
        request = request.header(name.as_str(), value.as_str());
    }
    if let Some(body) = args.body {
        let bytes = match args.body_encoding.as_deref() {
            Some("base64") => base64::engine::general_purpose::STANDARD
                .decode(body.as_bytes())
                .map_err(|e| format!("internal: invalid base64 addon body: {e}"))?,
            _ => body.into_bytes(),
        };
        request = request.body(bytes);
    }
    let response = request.send().await.map_err(|e| format!("network: {e}"))?;
    let status = response.status();
    if status.as_u16() == 401 {
        let challenges: Vec<String> = response
            .headers()
            .get_all(reqwest::header::WWW_AUTHENTICATE)
            .iter()
            .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
            .collect();
        if challenges.iter().any(|c| c.contains("BitChord")) {
            return Err(
                "unauthenticated: the addon asked for verification and this build has no verification service configured"
                    .to_string(),
            );
        }
    }
    let final_url = response.url().to_string();
    let headers: HashMap<String, String> = response
        .headers()
        .iter()
        .map(|(k, v)| (k.to_string(), String::from_utf8_lossy(v.as_bytes()).into_owned()))
        .collect();
    // Addon responses are always text (addons.ts).
    let body = response.text().await.map_err(|e| format!("network: {e}"))?;
    Ok(AddonFetchResult {
        status: status.as_u16(),
        headers,
        body,
        body_encoding: "text".to_string(),
        url: final_url,
        authed: false,
    })
}

#[derive(Serialize)]
pub struct AddonAuthState {
    verified: bool,
    #[serde(rename = "expiresAt")]
    expires_at: Option<u64>,
    problem: Option<String>,
}

#[tauri::command]
pub async fn addon_check_auth(_app: AppHandle, _url: String) -> Result<AddonAuthState, String> {
    Ok(AddonAuthState {
        verified: false,
        expires_at: None,
        problem: Some("This build of BitChord has no addon verification service configured".to_string()),
    })
}

#[tauri::command]
pub async fn addon_load_sources(app: AppHandle) -> Result<serde_json::Value, String> {
    let store = addons_store(&app)?;
    let current = store.get_all();
    let sealed = current.get("sources").and_then(|v| v.as_str()).unwrap_or("");
    let sources = if sealed.is_empty() {
        serde_json::Value::Null
    } else {
        let text = unseal(sealed)?;
        serde_json::from_str(&text).unwrap_or(serde_json::Value::Null)
    };
    Ok(serde_json::json!({ "sources": sources }))
}

#[tauri::command]
pub async fn addon_save_sources(app: AppHandle, sources: serde_json::Value) -> Result<(), String> {
    if !sources.is_array() {
        return Err("internal: sources must be a list".to_string());
    }
    let sealed = seal(&serde_json::to_string(&sources).map_err(|e| format!("internal: cannot serialise sources: {e}"))?)?;
    let store = addons_store(&app)?;
    let mut current = store.get_all();
    if let Some(object) = current.as_object_mut() {
        object.insert("sources".to_string(), serde_json::Value::String(sealed));
        store.replace(&current)?;
    }
    Ok(())
}

/* ------------------------------------------------------------------ */
/* bitchord-media:// — addon audio for the page                         */
/* ------------------------------------------------------------------ */

/// Serves `bitchord-media://host/path` as `https://host/path`, the Tauri
/// port of addons.ts's mediaScheme/serveAddonMedia. Only the page's own
/// origin (or no Origin) may use it; OPTIONS answers 204; anything but
/// GET/HEAD is 405; Range/If-Range/Accept are forwarded; set-cookie and
/// the CORS/content-encoding/transfer-encoding response headers are
/// stripped (and content-length with them when the upstream decoded);
/// transport failures answer 502. The whole response is buffered — the
/// Tauri protocol responder has no streaming API — capped at 512 MB.
pub async fn serve_addon_media(request: http::Request<Vec<u8>>) -> http::Response<Vec<u8>> {
    let fail = |status: u16| -> http::Response<Vec<u8>> {
        http::Response::builder()
            .status(status)
            .body(Vec::new())
            .unwrap_or_else(|_| http::Response::new(Vec::new()))
    };
    let uri = request.uri().to_string();
    let Some(rest) = uri.strip_prefix("bitchord-media://") else {
        return fail(502);
    };
    let target = format!("https://{rest}");
    let Ok(url) = target.parse::<reqwest::Url>() else {
        return fail(502);
    };
    let origin = request
        .headers()
        .get(http::header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !origin.is_empty() && origin != "tauri://localhost" {
        return fail(403);
    }
    if request.method() == http::Method::OPTIONS {
        return http::Response::builder()
            .status(204)
            .header(http::header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
            .body(Vec::new())
            .unwrap_or_else(|_| http::Response::new(Vec::new()));
    }
    if request.method() != http::Method::GET && request.method() != http::Method::HEAD {
        return fail(405);
    }
    let mut upstream = http_client()
        .request(request.method().clone(), url)
        .header(reqwest::header::USER_AGENT, ADDON_UA);
    // HeaderName is not Copy: borrow it for .get() and move it once
    // into .header() — the borrow ends before the move.
    for name in [http::header::RANGE, http::header::IF_RANGE, http::header::ACCEPT] {
        if let Some(value) = request.headers().get(&name) {
            upstream = upstream.header(name, value.to_str().unwrap_or(""));
        }
    }
    let response = match upstream.send().await {
        Ok(response) => response,
        Err(_) => return fail(502),
    };
    let status = response.status();
    if let Some(len) = response.content_length() {
        if len > MAX_MEDIA_BYTES {
            return fail(502);
        }
    }
    let decoded = response
        .headers()
        .get(reqwest::header::CONTENT_ENCODING)
        .is_some();
    let mut builder = http::Response::builder().status(status.as_u16());
    for (name, value) in response.headers().iter() {
        let lower = name.as_str().to_ascii_lowercase();
        if lower == "set-cookie"
            || lower.starts_with("access-control-")
            || lower == "content-encoding"
            || lower == "transfer-encoding"
            || (decoded && lower == "content-length")
        {
            continue;
        }
        builder = builder.header(name, value);
    }
    builder = builder
        .header(http::header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(
            http::header::ACCESS_CONTROL_EXPOSE_HEADERS,
            "Content-Length, Content-Range, Content-Type, Accept-Ranges",
        );
    let bytes = match response.bytes().await {
        Ok(bytes) => bytes,
        Err(_) => return fail(502),
    };
    if bytes.len() as u64 > MAX_MEDIA_BYTES {
        return fail(502);
    }
    builder.body(bytes.to_vec()).unwrap_or_else(|_| http::Response::new(Vec::new()))
}
