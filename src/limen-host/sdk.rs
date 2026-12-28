//! The script SDKs the host writes out for module runtimes.

use std::path::{PathBuf};
use anyhow::{Context, Result};
use limen_proto::{Language};

use crate::host::*;

pub(crate) const LUA_SDK: &str = include_str!("../../sdk/lua/limen.lua");

/// Paths to the extracted SDKs, and the env each language needs to find them.
pub(crate) struct SdkPaths {
    python: PathBuf,
    js: PathBuf,
    lua: PathBuf,
    /// Where Python keeps compiled files in this run: see [`Bytecode`].
    bytecode: PathBuf,
}

/// The directory Python keeps its compiled files in (`PYTHONPYCACHEPREFIX`)
/// for one run of Limen: new, empty and this user's alone when it is made,
/// under a name nobody could have known, and removed when Limen is done.
///
/// Python runs a compiled file it finds in place of the source beside it.
/// In `__pycache__` in the module's own folder that was a file nobody
/// signed and no digest covers; in a directory that lasts from one run to
/// the next it would be the same file somewhere else. So nothing that was
/// there before this run is ever read: the directory did not exist.
pub(crate) struct Bytecode {
    dir: PathBuf,
}

impl Bytecode {
    /// A new one under `<limen home>/.bytecode`. What a run that did not
    /// end well left there is removed on the way.
    pub(crate) fn new() -> Result<Bytecode> {
        let all = limen_home().join(".bytecode");
        std::fs::create_dir_all(&all).with_context(|| format!("creating {}", all.display()))?;
        left_behind(&all);
        let mut random = [0u8; 16];
        getrandom::fill(&mut random)
            .map_err(|e| anyhow::anyhow!("no random name for Python's compiled files: {e}"))?;
        let name: String = random.iter().map(|b| format!("{b:02x}")).collect();
        let dir = all.join(format!("{}-{name}", std::process::id()));
        let mut make = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            make.mode(0o700);
        }
        // Not `create_dir_all`: one that is already there is not ours.
        make.create(&dir)
            .with_context(|| format!("creating {}", dir.display()))?;
        Ok(Bytecode { dir })
    }

    pub(crate) fn dir(&self) -> &std::path::Path {
        &self.dir
    }
}

impl Drop for Bytecode {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Remove the directories of runs that are over and did not remove their
/// own: the process they are named after is gone, or they are a month old.
fn left_behind(all: &std::path::Path) {
    let Ok(found) = std::fs::read_dir(all) else {
        return;
    };
    for entry in found.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let pid = name.split('-').next().and_then(|p| p.parse::<u32>().ok());
        let gone = match pid {
            Some(pid) if pid == std::process::id() => false,
            Some(pid) if cfg!(target_os = "linux") => {
                !std::path::Path::new(&format!("/proc/{pid}")).exists()
            }
            _ => false,
        };
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|at| at.elapsed().ok())
            .is_some_and(|age| age > std::time::Duration::from_secs(30 * 24 * 3600));
        if gone || old {
            let path = entry.path();
            // As it is on the disk: a link is removed, not followed.
            let _ = match entry.file_type() {
                Ok(kind) if kind.is_dir() => std::fs::remove_dir_all(&path),
                _ => std::fs::remove_file(&path),
            };
        }
    }
}

impl SdkPaths {
    /// The env vars to set when spawning a module of `language` so its runtime
    /// can find the injected SDK.
    pub(crate) fn env_for(&self, language: Language) -> Vec<(String, String)> {
        match language {
            Language::Python => vec![
                (
                    "PYTHONPATH".to_string(),
                    self.python.to_string_lossy().into_owned(),
                ),
                // Compiled files are kept, and looked for, only in this
                // run's own directory: never beside the module's sources.
                (
                    "PYTHONPYCACHEPREFIX".to_string(),
                    self.bytecode.to_string_lossy().into_owned(),
                ),
            ],
            // Node searches each NODE_PATH entry like a node_modules dir, so
            // `require("limen")` resolves to <js>/limen.js.
            Language::Js => vec![(
                "NODE_PATH".to_string(),
                self.js.to_string_lossy().into_owned(),
            )],
            // Lua's require uses package.path patterns; `require("limen")` maps
            // to <lua>/limen.lua.
            Language::Lua => vec![(
                "LUA_PATH".to_string(),
                format!("{}/?.lua;;", self.lua.to_string_lossy()),
            )],
            Language::Native => Vec::new(),
        }
    }
}

/// Extract the embedded SDKs under `<limen home>/sdk/` and return their paths.
pub(crate) fn install_sdks(bytecode: &std::path::Path) -> Result<SdkPaths> {
    let base = limen_home().join("sdk");
    let python = base.join("python");
    let js = base.join("js");
    let lua = base.join("lua");
    for dir in [&python, &js, &lua] {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    put(&python.join("limen_sdk.py"), PY_SDK).context("writing python SDK")?;
    put(&js.join("limen.js"), JS_SDK).context("writing js SDK")?;
    put(&lua.join("limen.lua"), LUA_SDK).context("writing lua SDK")?;
    Ok(SdkPaths {
        python,
        js,
        lua,
        bytecode: bytecode.to_path_buf(),
    })
}

/// Make `path` hold `text`, without it ever being found half-written.
///
/// This runs at every start and every refresh, of every Limen that shares
/// the home — and a module of any of them may be importing the file at that
/// moment. Written in place it is empty for an instant, and the module that
/// read it then dies on its first line and is reported as failed to start.
/// So: left alone when it already holds this, and otherwise written beside
/// and renamed over. Where the rename is refused — Windows, while a module
/// has the old file open — it is written in place, as it always was.
fn put(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    if std::fs::read(path).is_ok_and(|there| there == text.as_bytes()) {
        return Ok(());
    }
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let beside = path.with_extension(format!(
        "{}-{}.tmp",
        std::process::id(),
        N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::write(&beside, text)?;
    std::fs::rename(&beside, path).or_else(|_| {
        let _ = std::fs::remove_file(&beside);
        std::fs::write(path, text)
    })
}

/// The Limen base dir: `$LIMEN_HOME`, else the executable's directory (portable).
/// Kept local so limen-host needn't depend on limen-core (must match
/// `limen_core::paths::home`).
pub(crate) fn limen_home() -> PathBuf {
    if let Some(dir) = limen_proto::home_override() {
        return dir;
    }
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."))
}
