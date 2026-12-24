//! Language-runtime discovery for scripted modules.
//!
//! Limen is portable: it prefers a **bundled** interpreter shipped next to the
//! executable (under `<base>/runtimes/<lang>/`) so users don't have to install
//! Python/Lua/Node themselves. If there's no bundled interpreter it falls back to
//! one on the system `PATH`; if neither exists the runtime is *missing* and the
//! GUI offers Quick Setup to download it.
//!
//! Paths are platform-aware (Windows vs. Unix).

use std::path::{Path, PathBuf};

use limen_proto::{Language, NoConsole};

/// A scripted-language runtime Limen can launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Runtime {
    Python,
    Lua,
    Js,
}

impl Runtime {
    /// The scripted runtime a module language needs (native modules need none).
    pub fn for_language(language: Language) -> Option<Runtime> {
        match language {
            Language::Python => Some(Runtime::Python),
            Language::Lua => Some(Runtime::Lua),
            Language::Js => Some(Runtime::Js),
            Language::Native => None,
        }
    }

    /// Directory name under `<base>/runtimes/`.
    pub fn dir_name(self) -> &'static str {
        match self {
            Runtime::Python => "python",
            Runtime::Lua => "lua",
            Runtime::Js => "node",
        }
    }

    /// Human-readable name.
    pub fn display(self) -> &'static str {
        match self {
            Runtime::Python => "Python",
            Runtime::Lua => "Lua",
            Runtime::Js => "JavaScript (Node)",
        }
    }

    /// The command names to look for on the system `PATH`, most wanted first.
    pub fn system_cmds(self) -> &'static [&'static str] {
        match self {
            // The installer from python.org puts a `python.exe` on Windows and
            // no `python3.exe` at all.
            Runtime::Python if cfg!(windows) => &["python3", "python"],
            Runtime::Python => &["python3"],
            Runtime::Lua => &["lua"],
            Runtime::Js => &["node"],
        }
    }

    /// Path of the bundled interpreter *relative to* `<base>/runtimes/<dir>/`,
    /// per platform (Windows layout vs. Unix layout).
    fn bundled_rel(self) -> &'static str {
        match (self, cfg!(windows)) {
            (Runtime::Python, true) => "python.exe",
            (Runtime::Python, false) => "bin/python3",
            (Runtime::Lua, true) => "lua.exe",
            (Runtime::Lua, false) => "lua",
            (Runtime::Js, true) => "node.exe",
            (Runtime::Js, false) => "bin/node",
        }
    }

    /// All runtimes, for enumeration.
    pub fn all() -> [Runtime; 3] {
        [Runtime::Python, Runtime::Lua, Runtime::Js]
    }
}

/// Where a runtime is available from.
#[derive(Debug, Clone)]
pub enum RuntimeStatus {
    /// Bundled next to the binary (the portable path).
    Bundled(PathBuf),
    /// Found on the system PATH (uses the user's own install).
    System(PathBuf),
    /// Not available — needs Quick Setup.
    Missing,
}

impl RuntimeStatus {
    pub fn is_available(&self) -> bool {
        !matches!(self, RuntimeStatus::Missing)
    }

    /// The launch command for this runtime, if available.
    pub fn command(&self) -> Option<String> {
        match self {
            RuntimeStatus::Bundled(p) | RuntimeStatus::System(p) => {
                Some(p.to_string_lossy().into_owned())
            }
            RuntimeStatus::Missing => None,
        }
    }
}

/// `<base>/runtimes` — where bundled interpreters live.
pub fn runtimes_dir(base: &Path) -> PathBuf {
    base.join("runtimes")
}

/// The bundled interpreter for `rt`, if present next to the binary.
pub fn bundled(base: &Path, rt: Runtime) -> Option<PathBuf> {
    let p = runtimes_dir(base).join(rt.dir_name()).join(rt.bundled_rel());
    p.exists().then_some(p)
}

/// Find `cmd` on the system `PATH` (adds `.exe` on Windows).
pub fn on_path(cmd: &str) -> Option<PathBuf> {
    let exe = if cfg!(windows) {
        format!("{cmd}.exe")
    } else {
        cmd.to_string()
    };
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(&exe))
        .find(|c| c.is_file())
}

/// The first of `cmds` that is a real program in one of `dirs`, which are
/// searched in order (adds `.exe` on Windows).
///
/// A file of no length is not taken at its word. Windows puts such files on
/// the `PATH` under the names `python.exe` and `python3.exe`: with Python
/// installed from the Store they start it, and without they print an advert
/// for the Store and exit. So one is used only when nothing with a body was
/// found anywhere, and only if it runs.
pub fn find(dirs: impl IntoIterator<Item = PathBuf>, cmds: &[&str]) -> Option<PathBuf> {
    let mut hollow = Vec::new();
    for dir in dirs {
        for cmd in cmds {
            let file = dir.join(if cfg!(windows) { format!("{cmd}.exe") } else { cmd.to_string() });
            match std::fs::metadata(&file) {
                Ok(meta) if meta.is_file() && meta.len() > 0 => return Some(file),
                Ok(meta) if meta.is_file() => hollow.push(file),
                _ => {}
            }
        }
    }
    hollow.into_iter().find(|file| answers(file))
}

/// Whether a program that might be a stand-in is an interpreter after all:
/// asked for its version, it gives one. Asked once per program.
fn answers(program: &Path) -> bool {
    use std::collections::HashMap;
    use std::sync::Mutex;
    static ASKED: Mutex<Option<HashMap<PathBuf, bool>>> = Mutex::new(None);

    let mut asked = ASKED.lock().unwrap_or_else(|e| e.into_inner());
    let asked = asked.get_or_insert_with(HashMap::new);
    if let Some(&known) = asked.get(program) {
        return known;
    }
    let ok = std::process::Command::new(program)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .no_console()
        .status()
        .is_ok_and(|s| s.success());
    asked.insert(program.to_path_buf(), ok);
    ok
}

/// Resolve where `rt` comes from: bundled first, then system PATH.
pub fn status(base: &Path, rt: Runtime) -> RuntimeStatus {
    if let Some(p) = bundled(base, rt) {
        return RuntimeStatus::Bundled(p);
    }
    let dirs = std::env::var_os("PATH").map(|path| std::env::split_paths(&path).collect::<Vec<_>>());
    if let Some(p) = find(dirs.unwrap_or_default(), rt.system_cmds()) {
        return RuntimeStatus::System(p);
    }
    RuntimeStatus::Missing
}

/// The launch command for `rt` (bundled-first), or `None` if missing.
pub fn resolve(base: &Path, rt: Runtime) -> Option<String> {
    status(base, rt).command()
}

// --------------------------------------------------------------------------- //
// Quick Setup — download a portable interpreter next to the binary.
// --------------------------------------------------------------------------- //

/// A downloadable portable interpreter for one runtime + platform.
#[doc(hidden)]
pub struct Source {
    pub url: &'static str,
    /// The SHA-256 of the archive, in hex, as its publisher's own checksum
    /// file gives it. What is downloaded is run: one that is not this file
    /// is deleted, and nothing of it is unpacked.
    pub sha256: &'static str,
    /// The archive's top-level directory, if it must be renamed to `dir_name()`.
    /// `None` means the archive already extracts to `dir_name()`.
    pub top_dir: Option<&'static str>,
}

/// Every archive Quick Setup may download: the runtime, the OS and the
/// architecture it is for, and the archive.
///
/// The checksums are the publishers' own: `SHA256SUMS` of the
/// python-build-standalone release `20240814`, and `SHASUMS256.txt` of Node
/// `v20.17.0`. A new archive comes with its checksum from there, or not at
/// all.
///
/// NOTE: only linux-x86_64 Python is verified. Windows/macOS and Node/Lua entries
/// need real-world testing; add/adjust here as they're confirmed.
#[doc(hidden)]
pub const SOURCES: &[(Runtime, &str, &str, Source)] = &[
    // python-build-standalone `install_only` extracts to `python/bin/python3`.
    (
        Runtime::Python,
        "linux",
        "x86_64",
        Source {
            url: "https://github.com/astral-sh/python-build-standalone/releases/download/20240814/cpython-3.12.5+20240814-x86_64-unknown-linux-gnu-install_only.tar.gz",
            sha256: "3be3bd9b7bd11f4a71bcaf16813fe61f93812cdb814da3fb0d7298f1086752ef",
            top_dir: None,
        },
    ),
    (
        Runtime::Python,
        "windows",
        "x86_64",
        Source {
            url: "https://github.com/astral-sh/python-build-standalone/releases/download/20240814/cpython-3.12.5+20240814-x86_64-pc-windows-msvc-shared-install_only.tar.gz",
            sha256: "ba89687d1a1b68e662ca40bdbcbfb2457903553329ba3020f4c96365fda4a254",
            top_dir: None,
        },
    ),
    // Node official dist extracts to `node-vX-<os>-<arch>/bin/node`.
    (
        Runtime::Js,
        "linux",
        "x86_64",
        Source {
            url: "https://nodejs.org/dist/v20.17.0/node-v20.17.0-linux-x64.tar.xz",
            sha256: "a24db3dcd151a52e75965dba04cf1b3cd579ff30d6e0af9da1aede4d0f17486b",
            top_dir: Some("node-v20.17.0-linux-x64"),
        },
    ),
    // Lua has no canonical portable binary distribution — source TBD.
];

/// The download source for `rt` on the current OS/arch, if one is configured.
fn source(rt: Runtime) -> Option<&'static Source> {
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    SOURCES
        .iter()
        .find(|(of, on, at, _)| *of == rt && *on == os && *at == arch)
        .map(|(_, _, _, source)| source)
}

/// Whether Quick Setup can download `rt` on this platform.
pub fn can_install(rt: Runtime) -> bool {
    source(rt).is_some()
}

/// The SHA-256 of the file at `path`, in hex.
fn sha256_of(path: &Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher)?;
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

/// Download and install the portable interpreter for `rt` into
/// `<base>/runtimes/<dir>/`. Replaces any existing bundled copy. Uses `curl` and
/// `tar`.
///
/// The archive is checked against the checksum this Limen has for it before
/// anything is unpacked: see [`install_from`].
pub fn install(base: &Path, rt: Runtime) -> Result<(), String> {
    let src = source(rt).ok_or_else(|| {
        format!(
            "no download available for {} on {}/{}",
            rt.display(),
            std::env::consts::OS,
            std::env::consts::ARCH
        )
    })?;
    install_from(base, rt, src, |url, archive| {
        let status = std::process::Command::new("curl")
            .args([
                "-sSL",
                "--globoff",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "-o",
            ])
            .arg(archive)
            .arg(url)
            .no_console()
            .status()
            .map_err(|e| format!("running curl (is it installed?): {e}"))?;
        if !status.success() {
            return Err(format!("download failed (curl exit {status})"));
        }
        Ok(())
    })
}

/// [`install`], with `fetch` bringing the archive of `src` — its address,
/// and the file to write it to.
///
/// What was fetched is run, as the user: so it has to be the very file whose
/// SHA-256 this Limen was built with. One that is not — changed on its way,
/// or at its publisher's — is deleted; nothing of it is unpacked, nothing is
/// run, and the interpreter that was there stays as it was.
#[doc(hidden)]
pub fn install_from(
    base: &Path,
    rt: Runtime,
    src: &Source,
    fetch: impl FnOnce(&str, &Path) -> Result<(), String>,
) -> Result<(), String> {
    let runtimes = runtimes_dir(base);
    std::fs::create_dir_all(&runtimes).map_err(|e| format!("creating runtimes dir: {e}"))?;

    // Download to a temp file next to the runtimes dir.
    let archive = runtimes.join(format!(".{}-download", rt.dir_name()));
    let _ = std::fs::remove_file(&archive);
    if let Err(e) = fetch(src.url, &archive) {
        let _ = std::fs::remove_file(&archive);
        return Err(e);
    }

    // Before a byte of it is unpacked.
    let found = sha256_of(&archive);
    if !found
        .as_ref()
        .is_ok_and(|found| found.eq_ignore_ascii_case(src.sha256))
    {
        let _ = std::fs::remove_file(&archive);
        return Err(match found {
            Ok(found) => format!(
                "the {} that was downloaded is not the file Limen expects (SHA-256 {found}, expected {}). \
                 It was deleted; nothing was unpacked or run. Try again; if it happens again, the \
                 download is not to be trusted",
                rt.display(),
                src.sha256
            ),
            Err(e) => format!(
                "the downloaded {} could not be read to check it ({e}); nothing was unpacked or run",
                rt.display()
            ),
        });
    }

    // Extract into the runtimes dir (tar auto-detects gz/xz).
    let status = std::process::Command::new("tar")
        .arg("-xf")
        .arg(&archive)
        .arg("-C")
        .arg(&runtimes)
        .no_console()
        .status()
        .map_err(|e| format!("running tar (is it installed?): {e}"));
    let _ = std::fs::remove_file(&archive);
    let status = status?;
    if !status.success() {
        return Err(format!("extraction failed (tar exit {status})"));
    }

    // Normalize the extracted directory to `<dir_name>`.
    let dest = runtimes.join(rt.dir_name());
    if let Some(top) = src.top_dir {
        let extracted = runtimes.join(top);
        let _ = std::fs::remove_dir_all(&dest);
        std::fs::rename(&extracted, &dest)
            .map_err(|e| format!("placing interpreter: {e}"))?;
    }

    // Verify it's now discoverable.
    if bundled(base, rt).is_none() {
        return Err(format!(
            "installed {} but no interpreter at the expected path",
            rt.display()
        ));
    }
    Ok(())
}
