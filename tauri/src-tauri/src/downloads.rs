//! Downloads into Music/BitChord/downloads — the Tauri port of
//! web/desktop/src/downloads.ts (same name cleaning, same 1 GB cap, same
//! audio extensions, same numbered collisions on an existing name).

use base64::Engine as _;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};
use tauri_plugin_opener::OpenerExt;

const MAX_BYTES: u64 = 1_073_741_824; // 1 GB, as in downloads.ts
const AUDIO_EXTENSIONS: [&str; 10] = ["flac", "m4a", "mp3", "opus", "ogg", "webm", "wav", "aac", "alac", "mp4"];

pub fn downloads_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let audio = app
        .path()
        .audio_dir()
        .map_err(|e| format!("internal: cannot find the Music folder: {e}"))?;
    Ok(audio.join("BitChord").join("downloads"))
}

/// The name cleaning from downloads.ts: illegal characters become `-`,
/// trailing dots are stripped, 150 characters max, reserved Windows
/// names (con, prn, aux, nul, com1.., lpt1..) and empty names become
/// "Track". (TypeScript slices by UTF-16 code unit; Rust slices by
/// character — the same limit for every name without astral characters.)
pub fn clean_name(name: &str) -> String {
    let illegal = |c: char| {
        (c as u32) <= 0x1f || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
    };
    let mut cleaned = String::new();
    let mut last_was_dash = false;
    for c in name.chars() {
        if illegal(c) {
            if !last_was_dash {
                cleaned.push('-');
                last_was_dash = true;
            }
        } else {
            cleaned.push(c);
            last_was_dash = false;
        }
    }
    let trimmed = cleaned.trim().trim_end_matches('.').trim();
    let truncated: String = trimmed.chars().take(150).collect();
    let lower = truncated.to_ascii_lowercase();
    let reserved = matches!(lower.as_str(), "con" | "prn" | "aux" | "nul")
        || (lower.starts_with("com") || lower.starts_with("lpt"))
            && lower.len() == 4
            && lower.chars().nth(3).map(|c| c.is_ascii_digit()).unwrap_or(false);
    if truncated.is_empty() || reserved {
        "Track".to_string()
    } else {
        truncated
    }
}

#[tauri::command]
pub async fn save_download(app: AppHandle, name: String, extension: String, bytes_base64: String) -> Result<Option<String>, String> {
    let ext = extension.trim_start_matches('.').to_ascii_lowercase();
    if !AUDIO_EXTENSIONS.contains(&ext.as_str()) {
        // Refused, not an error — the page treats null as "not saved".
        return Ok(None);
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(bytes_base64.as_bytes())
        .map_err(|e| format!("internal: invalid base64 download body: {e}"))?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(format!(
            "internal: the download is {} bytes, over the 1 GB limit",
            bytes.len()
        ));
    }
    let dir = downloads_dir(&app)?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("internal: cannot create {}: {e}", dir.display()))?;
    let stem = clean_name(&name);
    let mut candidate = dir.join(format!("{stem}.{ext}"));
    let mut n = 2;
    while candidate.exists() {
        candidate = dir.join(format!("{stem} ({n}).{ext}"));
        n += 1;
    }
    std::fs::write(&candidate, bytes).map_err(|e| format!("internal: cannot write {}: {e}", candidate.display()))?;
    Ok(Some(candidate.to_string_lossy().into_owned()))
}

/// Shows a saved file in Explorer (the downloads folder, given null).
/// A path outside the downloads folder, or without an audio extension,
/// opens the folder instead — never an arbitrary path (downloads.ts).
#[tauri::command]
pub async fn reveal_download(app: AppHandle, path: Option<String>) -> Result<bool, String> {
    let dir = downloads_dir(&app)?;
    match path {
        Some(p) => {
            let candidate = Path::new(&p);
            let inside = candidate.starts_with(&dir);
            let audio = candidate
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| AUDIO_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
                .unwrap_or(false);
            if inside && audio && candidate.exists() {
                // opener 2.7.3: reveal_item_in_dir lleva UN argumento
                // (docs.rs); open_path lleva dos (path, with).
                app.opener()
                    .reveal_item_in_dir(candidate)
                    .map_err(|e| format!("internal: cannot reveal {}: {e}", candidate.display()))?;
                Ok(true)
            } else {
                // open_path takes a String/&str in opener 2.7.3, not
                // a PathBuf (String: From<PathBuf> is not satisfied).
                app.opener()
                    .open_path(dir.to_string_lossy().into_owned(), None::<&str>)
                    .map_err(|e| format!("internal: cannot open {}: {e}", dir.display()))?;
                Ok(true)
            }
        }
        None => {
            // open_path takes a String/&str in opener 2.7.3, not a PathBuf.
            app.opener()
                .open_path(dir.to_string_lossy().into_owned(), None::<&str>)
                .map_err(|e| format!("internal: cannot open {}: {e}", dir.display()))?;
            Ok(true)
        }
    }
}
