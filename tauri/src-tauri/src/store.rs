//! A small JSON file store with write-through temp+rename, the Tauri port of
//! Electron's `FileStorage` (web/desktop/src/storage.ts): a JSON object on
//! disk, debounced there, immediate here (one write per call; the files are
//! small and writes are rare). One store per file; a mutex serialises the
//! read-modify-write so two concurrent commands cannot lose each other's
//! keys. A missing or corrupt file reads as an empty object — the same
//! recovery the Electron store has (it starts empty on a parse failure).

use serde_json::{Map, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub struct JsonStore {
    path: PathBuf,
    lock: Mutex<()>,
}

impl JsonStore {
    pub fn new(path: PathBuf) -> Self {
        JsonStore {
            path,
            lock: Mutex::new(()),
        }
    }

    fn read_locked(&self) -> Value {
        match fs::read_to_string(&self.path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or(Value::Object(Map::new())),
            Err(_) => Value::Object(Map::new()),
        }
    }

    fn write_locked(&self, value: &Value) -> Result<(), String> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("internal: cannot create {}: {e}", parent.display()))?;
        }
        let tmp = self.path.with_extension("tmp");
        let text = serde_json::to_string_pretty(value).map_err(|e| format!("internal: cannot serialise store: {e}"))?;
        fs::write(&tmp, text).map_err(|e| format!("internal: cannot write {}: {e}", tmp.display()))?;
        fs::rename(&tmp, &self.path).map_err(|e| format!("internal: cannot replace {}: {e}", self.path.display()))?;
        Ok(())
    }

    pub fn get_all(&self) -> Value {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        self.read_locked()
    }

    /// Merges `items` into the stored object (WebExtension `storage.set`
    /// semantics) and returns the full object.
    pub fn set_items(&self, items: &Map<String, Value>) -> Result<Value, String> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut current = self.read_locked();
        let object = current.as_object_mut().ok_or("internal: store is not an object")?;
        for (key, value) in items {
            object.insert(key.clone(), value.clone());
        }
        self.write_locked(&current)?;
        Ok(current)
    }

    pub fn remove_keys(&self, keys: &[String]) -> Result<(), String> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut current = self.read_locked();
        if let Some(object) = current.as_object_mut() {
            for key in keys {
                object.remove(key);
            }
        }
        self.write_locked(&current)
    }

    pub fn clear(&self) -> Result<(), String> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        self.write_locked(&Value::Object(Map::new()))
    }

    /// Replaces the whole stored value (used by the config/playback stores).
    pub fn replace(&self, value: &Value) -> Result<(), String> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        self.write_locked(value)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}
