//! What the website last answered, kept on the disk with its `ETag`.
//!
//! So that an answer that has not changed costs the website nothing to
//! repeat (`If-None-Match`, `304`), and so that the catalogue as it was last
//! read is there to show when the website is not.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::RwLock;

use serde::{Deserialize, Serialize};

/// Where the ETag+body cache lives (set once from settings). Without it, requests
/// still work — just not conditionally.
static CACHE_DIR: RwLock<Option<PathBuf>> = RwLock::new(None);

/// Set the directory for the registry's conditional-request cache. Enables ETag /
/// `If-None-Match`: unchanged data returns `304` and the kept body is reused.
pub fn set_cache_dir(dir: PathBuf) {
    *CACHE_DIR.write().unwrap() = Some(dir);
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct CacheEntry {
    pub(crate) etag: String,
    pub(crate) body: String,
}

fn cache_path() -> Option<PathBuf> {
    CACHE_DIR
        .read()
        .unwrap()
        .clone()
        .map(|d| d.join("registry-cache.json"))
}

pub(crate) fn load_cache() -> HashMap<String, CacheEntry> {
    cache_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub(crate) fn save_cache(cache: &HashMap<String, CacheEntry>) {
    if let Some(p) = cache_path()
        && let Ok(s) = serde_json::to_string(cache)
    {
        let _ = std::fs::write(p, s);
    }
}
