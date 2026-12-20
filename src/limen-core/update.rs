//! Self-update: check the app's releases and (best-effort) apply.
//!
//! **Where from.** The Limen website first, GitHub when the website cannot be
//! asked — the same choice, by the same rules, as for modules
//! (`limen_registry::choice`). Which of them answered changes nothing about
//! what is trusted: the build is checked against the team's signature either
//! way, and a release that is not newer than the running one is never an
//! update, so a source that lags — or lies — cannot take Limen backwards.
//!
//! The check compares the running version against the latest release tag. Apply
//! downloads the platform asset, and — if it's a `.tar.gz`/`.zip` distribution
//! archive — extracts the executable out of it, then swaps it in over the running
//! executable and restarts. A raw binary asset (no extension) is used directly.
//! Uses `curl` + `tar`/`unzip`; no extra Rust dependencies.
//!
//! **Signed.** A release's build has a detached signature beside it — the
//! same name with `.sig` or `.asc` — made with the team's key. What was
//! downloaded is checked against it (`limen-sign`) before anything is
//! unpacked: a signature that does not match refuses the update; a build with
//! no signature, or one by a key that is not the team's, is installed only if
//! the user says so. A build from the dev-mode update directory is the
//! developer's own: checked if a signature is beside it, taken without one.
//!
//! NOTE: the apply/replace/restart path is platform-sensitive and hard to verify
//! automatically — treat it as best-effort until tested on real releases.

use std::path::{Path, PathBuf};
use std::process::Command;

use limen_proto::NoConsole;
use std::sync::Mutex;

/// The GitHub repo the app updates from.
pub const APP_REPO: &str = "CRC-BARRACUDA/Limen";

/// Dev-mode override: a local directory of `Limen-<ver>-<platform>.tar.gz` builds
/// to source app updates from instead of GitHub. Session-only (see below).
static UPDATE_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Point the app self-update at a local directory (or `None` to clear). Drop
/// `Limen-<ver>-<platform>.tar.gz` builds there and the update check/apply read
/// from the newest one. Set from the in-app **dev mode** (available to everyone);
/// not persisted, so it resets when the app restarts. A relative path resolves
/// against the working directory.
pub fn set_update_dir(dir: Option<PathBuf>) {
    if let Ok(mut slot) = UPDATE_DIR.lock() {
        *slot = dir;
    }
}

/// The active dev-mode update dir this session, if one was set.
fn update_dir() -> Option<PathBuf> {
    UPDATE_DIR.lock().ok().and_then(|slot| slot.clone())
}

/// An available update.
#[derive(Debug, Clone)]
pub struct UpdateInfo {
    pub current: String,
    pub latest: String,
    /// The release page (for "view details").
    pub url: String,
    /// Release notes (may be empty).
    pub notes: String,
    /// Direct download URL of the binary for this platform, if the release has one.
    pub asset_url: Option<String>,
    /// Where that build's detached signature is, if the release has one.
    pub signature_url: Option<String>,
    /// The build as the website publishes it, when it was the website that
    /// answered: it is then downloaded from there, and `asset_url` is only
    /// its file name.
    pub website: Option<limen_registry::website::LimenAsset>,
}

/// Why an update was not applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateError {
    /// The build is not signed by the team — no signature, or one by a key
    /// (`unknown_key`) that is not the team's. Applied only if the user
    /// accepts that.
    Unsigned { unknown_key: Option<String> },
    /// The signature is wrong for what was downloaded: never applied.
    Refused(String),
    /// Anything else: no build, the download, the unpacking, the swap.
    Failed(String),
}

impl std::fmt::Display for UpdateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UpdateError::Unsigned { unknown_key: None } => write!(f, "the update is not signed"),
            UpdateError::Unsigned { unknown_key: Some(k) } => write!(f, "the update is signed by an unknown key ({k})"),
            UpdateError::Refused(why) => write!(f, "refused: {why}"),
            UpdateError::Failed(why) => write!(f, "{why}"),
        }
    }
}

impl From<String> for UpdateError {
    fn from(why: String) -> Self {
        UpdateError::Failed(why)
    }
}

impl From<&str> for UpdateError {
    fn from(why: &str) -> Self {
        UpdateError::Failed(why.to_string())
    }
}

/// Whether a build with this signature verdict may be installed.
/// `accept_unsigned`: the user said to install one the team did not sign.
#[doc(hidden)]
pub fn admit(verdict: &limen_sign::Verdict, accept_unsigned: bool) -> Result<(), UpdateError> {
    use limen_sign::Verdict;
    match verdict {
        Verdict::Valid(_) => Ok(()),
        Verdict::Bad(why) => Err(UpdateError::Refused(why.clone())),
        Verdict::Unsigned | Verdict::UnknownSigner { .. } if accept_unsigned => Ok(()),
        Verdict::Unsigned => Err(UpdateError::Unsigned { unknown_key: None }),
        Verdict::UnknownSigner { key } => Err(UpdateError::Unsigned { unknown_key: Some(key.clone()) }),
    }
}

/// From `(lowercased_name, url)` release assets, the detached signature of the
/// build at `asset_url`: the asset named as the build is, with `.sig` or `.asc`.
#[doc(hidden)]
pub fn select_signature(assets: &[(String, String)], asset_url: &str) -> Option<String> {
    let build = assets.iter().find(|(_, url)| url == asset_url)?.0.as_str();
    [".sig", ".asc"]
        .iter()
        .find_map(|ext| assets.iter().find(|(n, _)| n.strip_suffix(ext) == Some(build)))
        .map(|(_, url)| url.clone())
}

/// The signature at `at` (a URL, or a local path): its bytes.
fn fetch_signature(at: &str) -> Result<Vec<u8>, String> {
    if at.starts_with("http://") || at.starts_with("https://") {
        let out = Command::new("curl")
            .args(["-fsSL", "--max-filesize", "1000000", at])
            .no_console()
            .output()
            .map_err(|e| format!("running curl: {e}"))?;
        if !out.status.success() {
            return Err("downloading the update's signature failed".into());
        }
        Ok(out.stdout)
    } else {
        std::fs::read(at).map_err(|e| format!("reading the update's signature: {e}"))
    }
}

/// Parse `1.2.3` / `v1.2.3` into a comparable `(major, minor, patch)`.
fn version_tuple(s: &str) -> (u32, u32, u32) {
    let mut it = s.trim().trim_start_matches('v').split('.').map(|p| {
        p.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap_or(0)
    });
    (it.next().unwrap_or(0), it.next().unwrap_or(0), it.next().unwrap_or(0))
}

/// Whether `latest` is a newer version than `current`.
pub fn is_newer(latest: &str, current: &str) -> bool {
    version_tuple(latest) > version_tuple(current)
}

/// The expected substrings in a release asset name for this platform's binary.
#[doc(hidden)]
pub fn platform_needle() -> (&'static str, &'static str) {
    (std::env::consts::OS, std::env::consts::ARCH) // e.g. ("linux", "x86_64")
}

/// Whether an asset name is a distribution archive we can extract a binary from.
///
/// Getting this list wrong is destructive, not merely unhelpful: anything not
/// recognised here is taken for a raw binary and renamed straight over the
/// running executable. A `.7z` slipping through did exactly that — the installed
/// `Limen.exe` became a 7-Zip archive, and Windows then refused to start it with
/// "Unsupported 16-Bit Application". Every archive format the packaging scripts
/// can emit must appear here.
#[doc(hidden)]
pub fn is_extractable_archive(name: &str) -> bool {
    const EXTS: [&str; 5] = [".tar.gz", ".tgz", ".tar", ".zip", ".7z"];
    EXTS.iter().any(|e| name.ends_with(e))
}

/// Whether an asset name is a checksum/metadata file (never an update payload).
fn is_sidecar(name: &str) -> bool {
    const EXTS: [&str; 3] = [".sha256", ".txt", ".sig"];
    EXTS.iter().any(|e| name.ends_with(e))
}

/// From `(lowercased_name, url)` release assets, pick the one for this platform.
/// Prefer a raw binary (used directly); else a distribution archive (extracted).
/// Checksums / signatures are never chosen. `None` if nothing matches.
#[doc(hidden)]
pub fn select_asset(assets: &[(String, String)]) -> Option<String> {
    let (os, arch) = platform_needle();
    let matches_platform = |n: &str| n.contains(os) && n.contains(arch);
    assets
        .iter()
        .find(|(n, _)| matches_platform(n) && !is_extractable_archive(n) && !is_sidecar(n))
        .or_else(|| assets.iter().find(|(n, _)| matches_platform(n) && is_extractable_archive(n)))
        .map(|(_, url)| url.clone())
}

/// Testing variant of [`check_update`]: find the newest `Limen-<ver>-<platform>`
/// archive in `dir` and, if it's newer than `current`, return it as the update —
/// its local path becomes the "asset" that [`apply_update`] copies in.
#[doc(hidden)]
pub fn check_update_local(dir: &Path, current: &str) -> Option<UpdateInfo> {
    let (os, arch) = platform_needle();
    let mut best: Option<((u32, u32, u32), String, String)> = None;
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let fname = entry.file_name().to_string_lossy().to_lowercase();
        if !fname.starts_with("limen-")
            || !is_extractable_archive(&fname)
            || !fname.contains(os)
            || !fname.contains(arch)
        {
            continue;
        }
        let ver = fname.trim_start_matches("limen-").split('-').next().unwrap_or("");
        if ver.is_empty() {
            continue;
        }
        let vt = version_tuple(ver);
        if best.as_ref().is_none_or(|(b, _, _)| vt > *b) {
            best = Some((vt, ver.to_string(), entry.path().to_string_lossy().into_owned()));
        }
    }
    let (_, latest, path) = best?;
    if !is_newer(&latest, current) {
        return None;
    }
    let signature_url = [".sig", ".asc"].iter().map(|ext| format!("{path}{ext}")).find(|p| Path::new(p).is_file());
    Some(UpdateInfo {
        current: current.to_string(),
        latest,
        url: String::new(),
        notes: format!("Local test build: {path}"),
        asset_url: Some(path),
        signature_url,
        website: None,
    })
}

/// Check for a newer release than `current` (e.g. `env!("CARGO_PKG_VERSION")`):
/// on the website, or on GitHub when the website cannot be asked.
/// Returns `None` if up to date, offline, or there's no release. When dev mode set
/// an update dir (see [`set_update_dir`]), it sources from there instead.
pub fn check_update(current: &str) -> Option<UpdateInfo> {
    use limen_registry::website::{self, Wait};
    use limen_registry::Tried;
    if let Some(dir) = update_dir() {
        return check_update_local(&dir, current);
    }
    // A check nobody is waiting for: told "too many requests", it skips the
    // round rather than wait — and rather than ask GitHub, which was not the
    // one that said no.
    match limen_registry::choice::ask(|| website::limen_release("latest", Wait::No)) {
        Tried::Website(release) => from_website(release, current),
        Tried::Refused(_) => None,
        Tried::GitHub { .. } => check_update_github(current),
    }
}

/// The website's release as an update, if it is one: newer than `current`.
fn from_website(release: limen_registry::website::LimenRelease, current: &str) -> Option<UpdateInfo> {
    if !is_newer(&release.version, current) {
        return None;
    }
    // The same file names as GitHub's, so the same choice of one.
    let named: Vec<(String, String)> =
        release.assets.iter().map(|a| (a.filename.to_lowercase(), a.filename.clone())).collect();
    let build = select_asset(&named).and_then(|name| release.assets.iter().find(|a| a.filename == name).cloned());
    Some(UpdateInfo {
        current: current.to_string(),
        latest: release.version,
        url: String::new(),
        notes: release.notes,
        asset_url: build.as_ref().map(|b| b.filename.clone()),
        signature_url: None,
        website: build,
    })
}

/// [`check_update`], asking GitHub.
fn check_update_github(current: &str) -> Option<UpdateInfo> {
    let url = limen_registry::github_api_url(&format!("/repos/{APP_REPO}/releases/latest"));
    let out = Command::new("curl")
        .args([
            "-sSL",
            "-H",
            "User-Agent: limen",
            "-H",
            "Accept: application/vnd.github+json",
            &url,
        ])
        .no_console()
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    let tag = json.get("tag_name")?.as_str()?;
    if !is_newer(tag, current) {
        return None;
    }

    // Pick the asset for this OS + arch (see `select_asset`).
    let assets: Vec<(String, String)> = json
        .get("assets")
        .and_then(|a| a.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|a| {
                    Some((
                        a.get("name")?.as_str()?.to_lowercase(),
                        a.get("browser_download_url")?.as_str()?.to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    let asset_url = select_asset(&assets);
    let signature_url = asset_url.as_deref().and_then(|a| select_signature(&assets, a));

    Some(UpdateInfo {
        current: current.to_string(),
        latest: tag.trim_start_matches('v').to_string(),
        url: json.get("html_url").and_then(|v| v.as_str()).unwrap_or("").to_string(),
        notes: json.get("body").and_then(|v| v.as_str()).unwrap_or("").to_string(),
        asset_url,
        signature_url,
        website: None,
    })
}

/// Download the new build, check its signature, swap it in over the running
/// executable, and restart. `accept_unsigned`: install a build the team did
/// not sign — what the user answered to [`UpdateError::Unsigned`].
/// Best-effort and platform-sensitive.
pub fn apply_update(info: &UpdateInfo, accept_unsigned: bool) -> Result<(), UpdateError> {
    let asset = info
        .asset_url
        .as_deref()
        .ok_or("this release has no build for your platform — download it manually")?;
    let exe = std::env::current_exe().map_err(|e| format!("locating executable: {e}"))?;
    let exe_name = exe
        .file_name()
        .ok_or("executable has no file name")?
        .to_owned();

    // Fetch next to the current executable — over the network, or (testing) copy
    // from a local path when the "asset" is a filesystem path rather than a URL.
    let staged = exe.with_extension("update-download");
    let _ = std::fs::remove_file(&staged);
    let remote = info.website.is_some() || asset.starts_with("http://") || asset.starts_with("https://");
    if let Some(build) = &info.website {
        use limen_registry::Tried;
        // From the website, through the same choice as the check was. If it
        // has stopped answering since, the next check finds the release on
        // GitHub: that is said, not guessed at here.
        match limen_registry::choice::ask(|| limen_registry::website::limen_asset(&info.latest, build, &staged)) {
            Tried::Website(()) => {}
            Tried::Refused(no) => return Err(no.to_string().into()),
            Tried::GitHub { why } => {
                return Err(format!("the website stopped answering ({why}): check for updates again").into())
            }
        }
    } else if remote {
        let status = Command::new("curl")
            .args(["-fsSL", "-o"])
            .arg(&staged)
            .arg(asset)
            .no_console()
            .status()
            .map_err(|e| format!("running curl: {e}"))?;
        if !status.success() {
            let _ = std::fs::remove_file(&staged);
            return Err("download failed".into());
        }
    } else {
        std::fs::copy(asset, &staged).map_err(|e| format!("copying local update: {e}"))?;
    }

    // Before anything in it is unpacked or run: is it the team's?
    let checked = (|| {
        let signature = match &info.website {
            Some(build) => build.file_signature(),
            None => info.signature_url.as_deref().map(fetch_signature).transpose()?,
        };
        let build = std::fs::read(&staged).map_err(|e| format!("reading the downloaded update: {e}"))?;
        // A local build is the developer's own: taken unsigned without asking.
        admit(&limen_sign::verify(&build, signature.as_deref()), accept_unsigned || !remote)
    })();
    if let Err(e) = checked {
        let _ = std::fs::remove_file(&staged);
        return Err(e);
    }

    // If the asset is a distribution archive, extract the executable out of it;
    // otherwise the download *is* the raw binary.
    let name = asset.rsplit('/').next().unwrap_or("").to_lowercase();
    let new_binary = if is_extractable_archive(&name) {
        let extracted = extract_binary(&staged, &exe, &exe_name, &name);
        let _ = std::fs::remove_file(&staged); // archive no longer needed
        extracted?
    } else {
        staged.clone()
    };

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&new_binary, std::fs::Permissions::from_mode(0o755));
    }

    // Swap the new binary in. On Unix the running process keeps the old inode, so
    // renaming over it is safe. On Windows the running .exe can't be replaced
    // directly, so move it aside first.
    #[cfg(windows)]
    {
        let backup = exe.with_extension("old");
        let _ = std::fs::remove_file(&backup);
        std::fs::rename(&exe, &backup).map_err(|e| format!("backing up current exe: {e}"))?;
    }
    std::fs::rename(&new_binary, &exe).map_err(|e| format!("installing update: {e}"))?;
    // Best-effort cleanup of the extraction scratch dir.
    let _ = std::fs::remove_dir_all(exe.with_extension("update-extract"));

    // Relaunch the *captured* exe path — after the swap `current_exe()` points at
    // the replaced (deleted) inode, so re-deriving it would fail to spawn.
    relaunch(&exe);
}

/// Relaunch `exe` with the current arguments and exit. Never returns.
fn relaunch(exe: &Path) -> ! {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let _ = Command::new(exe).args(&args).no_console().spawn();
    std::process::exit(0);
}

/// Relaunch the running executable and exit — for cases without a binary swap
/// (e.g. reloading native modules whose code can't hot-swap in-process).
pub fn restart_app() -> ! {
    match std::env::current_exe() {
        Ok(exe) => relaunch(&exe),
        Err(_) => std::process::exit(0),
    }
}

/// The app icon written to disk, so a notifier can point at it.
///
/// Notifiers take an image path, but the icon ships compiled into the binary, so
/// it is extracted to `<home>/state/icon.png` on first use. Rewritten only when
/// missing or a different size, so repeat notifications don't touch the disk.
/// `None` means the notification simply goes out without an icon.
fn icon_file() -> Option<PathBuf> {
    const ICON: &[u8] = include_bytes!("../../resources/icon.png");
    let path = crate::paths::icon_path();
    let current = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    if current as usize == ICON.len() {
        return Some(path);
    }
    std::fs::create_dir_all(path.parent()?).ok()?;
    std::fs::write(&path, ICON).ok()?;
    Some(path)
}

/// Register Limen's identity with the Windows notification platform, so toasts
/// carry the app name **and icon** in their header rather than a bare name.
///
/// Windows takes that identity from an AppUserModelID registration; there is no
/// way to supply it on the toast itself. The only alternative source is a Start
/// Menu shortcut carrying `System.AppUserModel.ID`, which would mean writing into
/// the user's profile — this single `HKCU` key is the smaller footprint. It is
/// still the one thing Limen leaves outside its base dir, so it is written only
/// when absent or stale (a portable install changes path when the stick moves).
///
/// Note the icon does **not** appear on the run that registers: `WpnUserService`
/// caches an app's display data when it starts, so the header icon shows from the
/// next sign-in onwards. Best-effort throughout — failure just means a plainer
/// notification. A no-op on other platforms.
pub fn register_notifier() {
    #[cfg(target_os = "windows")]
    {
        const KEY: &str = r"HKCU\Software\Classes\AppUserModelId\Limen";
        let Some(icon) = icon_file() else { return };
        let icon = icon.to_string_lossy().to_string();

        // Skip the write when it already says the right thing — this runs at
        // every startup, and the registry is not ours to churn.
        let current = Command::new("reg")
            .args(["query", KEY, "/v", "IconUri"])
            .no_console()
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
        // `reg query` prints "    IconUri    REG_SZ    <value>".
        if current.lines().any(|l| l.trim_end().ends_with(&icon)) {
            return;
        }

        // A `.png` is what the platform actually renders here; an `.ico` is not
        // picked up. IconBackgroundColor is only used by older shells.
        for (name, value) in [
            ("DisplayName", "Limen"),
            ("IconUri", icon.as_str()),
            ("IconBackgroundColor", "00000000"),
        ] {
            // `.output()` rather than `run_ok`: it captures reg's chatty "The
            // operation completed successfully." instead of letting it land in
            // the debug build's console.
            let _ = Command::new("reg")
                .args(["add", KEY, "/v", name, "/t", "REG_SZ", "/d", value, "/f"])
                .no_console()
                .output();
        }
    }
}

/// Show a best-effort native desktop notification using the OS's own notifier
/// (`notify-send` / `osascript` / PowerShell toast) — no extra dependency, and a
/// silent no-op if the notifier isn't present.
pub fn notify(title: &str, body: &str) {
    #[cfg(target_os = "linux")]
    {
        let mut cmd = Command::new("notify-send");
        cmd.args(["--app-name", "Limen"]);
        if let Some(icon) = icon_file() {
            cmd.arg("--icon").arg(icon);
        }
        let _ = cmd.args([title, body]).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        // `display notification` has no icon parameter — the notification always
        // carries the icon of whatever ran the script. Showing a custom one needs
        // a signed app bundle, so the icon is simply omitted here.
        let q = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
        let script = format!("display notification {} with title {}", q(body), q(title));
        let _ = Command::new("osascript").args(["-e", &script]).spawn();
    }
    #[cfg(target_os = "windows")]
    {
        // Escape for XML first (the toast payload is a document), then for the
        // single-quoted PowerShell string that carries it.
        let xml = |s: &str| {
            s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
        };
        let ps = |s: String| s.replace('\'', "''");
        // The modern `ToastGeneric` binding is NOT usable here: Limen has no
        // registered AppUserModelID (registering one means writing outside the
        // portable dir), and for an unregistered id Windows accepts only the
        // legacy templates. A ToastGeneric document is dropped *silently* —
        // `Show()` returns without error and nothing is displayed. The legacy
        // `ToastImageAndText02` is accepted and has an image slot, so use it,
        // falling back to the image-less `ToastText02` when the icon is missing.
        let image = icon_file().map(|p| {
            // The image needs a URI, and the path must use forward slashes.
            format!(
                "<image id='1' src='file:///{}'/>",
                xml(&p.to_string_lossy().replace('\\', "/"))
            )
        });
        let template = if image.is_some() {
            "ToastImageAndText02"
        } else {
            "ToastText02"
        };
        let doc = format!(
            "<toast><visual><binding template='{template}'>{}\
             <text id='1'>{}</text><text id='2'>{}</text>\
             </binding></visual></toast>",
            image.unwrap_or_default(),
            xml(title),
            xml(body),
        );
        let script = format!(
            "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType=WindowsRuntime] > $null; \
             [Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom, ContentType=WindowsRuntime] > $null; \
             $x = New-Object Windows.Data.Xml.Dom.XmlDocument; \
             $x.LoadXml('{}'); \
             [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('Limen').Show([Windows.UI.Notifications.ToastNotification]::new($x));",
            ps(doc),
        );
        let _ = Command::new("powershell")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script])
            .no_console()
            .spawn();
    }
}

/// Extract `archive` into a scratch dir next to the exe and return the path to
/// the executable inside it (matched by file name, e.g. `Limen`/`Limen.exe`).
#[doc(hidden)]
pub fn extract_binary(
    archive: &Path,
    exe: &Path,
    exe_name: &std::ffi::OsStr,
    lower_name: &str,
) -> Result<PathBuf, String> {
    let dir = exe.with_extension("update-extract");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| format!("creating extract dir: {e}"))?;

    let ok = if lower_name.ends_with(".zip") {
        // bsdtar (default `tar` on Windows/macOS) reads zips; fall back to unzip.
        run_ok(Command::new("tar").arg("-xf").arg(archive).arg("-C").arg(&dir))
            || run_ok(Command::new("unzip").arg("-oq").arg(archive).arg("-d").arg(&dir))
    } else if lower_name.ends_with(".tar") || lower_name.ends_with(".7z") {
        // bsdtar reads 7-Zip archives too (libarchive), so no 7z.exe is needed.
        run_ok(Command::new("tar").arg("-xf").arg(archive).arg("-C").arg(&dir))
    } else {
        run_ok(Command::new("tar").arg("-xzf").arg(archive).arg("-C").arg(&dir))
    };
    if !ok {
        return Err("extracting archive failed".into());
    }

    locate(&dir, exe_name).ok_or_else(|| {
        format!("no `{}` found inside the release archive", exe_name.to_string_lossy())
    })
}

/// Run a command, returning whether it exited successfully.
#[doc(hidden)]
pub fn run_ok(cmd: &mut Command) -> bool {
    cmd.no_console().status().map(|s| s.success()).unwrap_or(false)
}

/// Recursively find a file named `wanted` under `dir`.
fn locate(dir: &Path, wanted: &std::ffi::OsStr) -> Option<PathBuf> {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).ok()?.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.file_name() == Some(wanted) {
                return Some(path);
            }
        }
    }
    None
}
