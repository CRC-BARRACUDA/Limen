//! Self-update: check the app's releases and (best-effort) apply.
//!
//! **Where from.** The Limen website, and nowhere else. With the website out
//! of reach there is no update this time, and nothing is said unless the
//! user asked. What the website says changes nothing about what is trusted:
//! the build is checked against the team's signature, and a release that is
//! not newer than the running one is never an update, so a website that
//! lags — or lies — cannot take Limen backwards.
//!
//! The check compares the running version against the latest release tag. Apply
//! downloads the platform asset, and — if it's a `.tar.gz`/`.zip` distribution
//! archive — extracts the executable out of it, then swaps it in over the running
//! executable and restarts. A raw binary asset (no extension) is used directly.
//! Uses `curl` + `tar`/`unzip`; no extra Rust dependencies.
//!
//! **Signed, as the version it is.** The team signs a *statement* of each
//! build ([`release_statement`]): one line naming the version, the file and
//! the file's SHA-256, its signature published beside the build as
//! `<file>.release.sig`. Limen writes the line again from the version and
//! the file it asked for and the digest of what it downloaded, and checks
//! the signature against that (`limen-sign`) before anything is unpacked.
//! A signature of the file alone would say that the team made it, not which
//! version it is: an old build, still signed, could be handed out as a new
//! one. An update from the website without a valid statement by the team's
//! key — no signature at all, a stranger's, or only the file's `.sig` — is
//! refused, and nobody is asked. The file's own `.sig` is still published,
//! for Limen 0.36.0 and for checking by hand; when it is there it has to
//! hold too.
//!
//! A build from the dev-mode update directory is the developer's own:
//! checked if a signature is beside it, taken without one.
//!
//! NOTE: the apply/replace/restart path is platform-sensitive and hard to verify
//! automatically — treat it as best-effort until tested on real releases.

use std::path::{Path, PathBuf};
use std::process::Command;

use limen_proto::NoConsole;
use std::sync::Mutex;

/// The repository Limen's sources are in: for a link. Nothing is fetched
/// from there.
pub const APP_REPO: &str = "CRC-BARRACUDA/Limen";

/// Dev-mode override: a local directory of `Limen-<ver>-<platform>.tar.gz` builds
/// to source app updates from instead of the website. Session-only (see below).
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
    /// The release page (for "view details"), when there is one to show.
    pub url: String,
    /// Release notes (may be empty).
    pub notes: String,
    /// The build for this platform, if the release has one: its file name
    /// on the website, or — from the dev-mode update directory — its path.
    pub asset_url: Option<String>,
    /// The path of a local build's detached signature, if one is beside it.
    pub signature_url: Option<String>,
    /// The build as the website publishes it: downloaded from there, with
    /// its signature. `None` for a build from the dev-mode update directory.
    pub website: Option<limen_registry::website::LimenAsset>,
}

/// Why an update was not applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateError {
    /// The build is not signed by the team as the version it is offered
    /// as: its statement has no signature, or one by a key (`unknown_key`)
    /// that is not the team's. Never applied: there is nothing to accept.
    Unsigned { unknown_key: Option<String> },
    /// The signature is wrong for what was downloaded: never applied.
    Refused(String),
    /// Anything else: no build, the download, the unpacking, the swap.
    Failed(String),
}

impl std::fmt::Display for UpdateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UpdateError::Unsigned { unknown_key: None } => write!(
                f,
                "refused: the update is not signed by the Barracuda team as this version (no signed release statement)"
            ),
            UpdateError::Unsigned {
                unknown_key: Some(k),
            } => write!(
                f,
                "refused: the update is signed by a key that is not the Barracuda team's ({k})"
            ),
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

/// The line the team signs for a build of Limen: which version it is, the
/// file's name as it is published, and the SHA-256 of the file — 64 hex
/// digits, written in lower case here whatever was given. One line feed
/// ends it. The packaging scripts write the same line and sign it into
/// `<filename>.release.sig`.
pub fn release_statement(version: &str, filename: &str, sha256: &str) -> String {
    format!(
        "limen-release {version} {filename} sha256:{}\n",
        sha256.trim().to_ascii_lowercase()
    )
}

/// [`release_statement`] for the build in `file`, as `version`: its name
/// as it is, and the digest of its bytes. Refused when the name does not
/// say it is that version — Limen would refuse the build for the same.
pub fn release_statement_of(version: &str, file: &Path) -> Result<String, String> {
    let name = file
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("{} has no file name", file.display()))?;
    if !names_version(name, version) {
        return Err(format!(
            "{name} is not named as a build of Limen {version}: Limen-{version}-<os>-<arch>.<ext>"
        ));
    }
    use sha2::{Digest, Sha256};
    let bytes = std::fs::read(file).map_err(|e| format!("reading {}: {e}", file.display()))?;
    Ok(release_statement(
        version,
        name,
        &format!("{:x}", Sha256::digest(&bytes)),
    ))
}

/// The version a published file's name says it is a build of:
/// `Limen-<version>-<os>-<arch>.<ext>`, as the packaging scripts name it.
/// The version is all of what stands before the system's name — a
/// pre-release's `1.0.0-rc.1` whole, so that such a file is not taken for a
/// build of `1.0.0`.
fn version_named(filename: &str) -> Option<String> {
    let lower = filename.to_ascii_lowercase();
    let rest = lower.strip_prefix("limen-")?;
    let at = ["-linux-", "-windows-", "-macos-", "-darwin-"]
        .iter()
        .filter_map(|os| rest.find(os))
        .min()?;
    (at > 0).then(|| rest[..at].to_string())
}

/// Whether a published file's name says it is a build of `version`:
/// `Limen-<version>-<os>-<arch>.<ext>`, as the packaging scripts name it.
#[doc(hidden)]
pub fn names_version(filename: &str, version: &str) -> bool {
    version_named(filename).is_some_and(|named| named.eq_ignore_ascii_case(version))
}

/// Whether a build with this signature verdict may be installed. `local`:
/// it is the developer's own, from the dev-mode update directory, and is
/// taken without a signature; one from the website never is.
#[doc(hidden)]
pub fn admit(verdict: &limen_sign::Verdict, local: bool) -> Result<(), UpdateError> {
    use limen_sign::Verdict;
    match verdict {
        Verdict::Valid(_) => Ok(()),
        Verdict::Bad(why) => Err(UpdateError::Refused(why.clone())),
        Verdict::Unsigned | Verdict::UnknownSigner { .. } if local => Ok(()),
        Verdict::Unsigned => Err(UpdateError::Unsigned { unknown_key: None }),
        Verdict::UnknownSigner { key } => Err(UpdateError::Unsigned { unknown_key: Some(key.clone()) }),
    }
}

/// A local build's signature, from the file beside it.
fn fetch_signature(at: &str) -> Result<Vec<u8>, String> {
    std::fs::read(at).map_err(|e| format!("reading the update's signature: {e}"))
}

/// Whether `latest` is a newer version than `current`: 1.0.0 is newer than
/// 1.0.0-rc.1, which is not newer than 1.0.0 ([`limen_proto::is_newer`]).
pub fn is_newer(latest: &str, current: &str) -> bool {
    limen_proto::is_newer(latest, current)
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
    let mut best: Option<(String, String)> = None;
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let fname = entry.file_name().to_string_lossy().to_lowercase();
        if !fname.starts_with("limen-")
            || !is_extractable_archive(&fname)
            || !fname.contains(os)
            || !fname.contains(arch)
        {
            continue;
        }
        // The version whole, a pre-release's too; a name with no system in
        // it, as an older script made, by what stands before the next `-`.
        let ver = version_named(&fname).unwrap_or_else(|| {
            fname
                .trim_start_matches("limen-")
                .split('-')
                .next()
                .unwrap_or("")
                .to_string()
        });
        if ver.is_empty() {
            continue;
        }
        if best.as_ref().is_none_or(|(b, _)| is_newer(&ver, b)) {
            best = Some((ver, entry.path().to_string_lossy().into_owned()));
        }
    }
    let (latest, path) = best?;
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

/// Check for a newer release than `current` (e.g. `env!("CARGO_PKG_VERSION")`)
/// on the website. Returns `None` if up to date, there's no release, or the
/// website cannot be asked. When dev mode set
/// an update dir (see [`set_update_dir`]), it sources from there instead.
pub fn check_update(current: &str) -> Option<UpdateInfo> {
    use limen_registry::website::{self, Wait};
    if let Some(dir) = update_dir() {
        return check_update_local(&dir, current);
    }
    // A check nobody is waiting for: told "too many requests", it skips the
    // round rather than wait.
    let release = website::limen_release("latest", Wait::No).ok()?;
    from_website(release, current)
}

/// The website's release as an update, if it is one: newer than `current`.
fn from_website(release: limen_registry::website::LimenRelease, current: &str) -> Option<UpdateInfo> {
    if !is_newer(&release.version, current) {
        return None;
    }
    // By their names: the one for this system.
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

/// Download the new build, check its signature, swap it in over the running
/// executable, and restart. Best-effort and platform-sensitive.
pub fn apply_update(info: &UpdateInfo) -> Result<(), UpdateError> {
    let exe = std::env::current_exe().map_err(|e| format!("locating executable: {e}"))?;
    let new_binary = fetch_update(info, &exe)?;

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

/// The first half of [`apply_update`]: the new build beside `exe`, checked
/// and unpacked, and `exe` itself not touched. What is returned is the new
/// executable, to be renamed over the running one.
///
/// The build comes from the website — by its file name there, never from
/// an address the release's document gives — or, in dev mode, from the
/// local update directory. Whatever stops it leaves no download behind.
#[doc(hidden)]
pub fn fetch_update(info: &UpdateInfo, exe: &Path) -> Result<PathBuf, UpdateError> {
    fetch_update_with(info, exe, limen_sign::Keyring::team())
}

/// [`fetch_update`], checked against `keys` in place of the team's (tests).
#[doc(hidden)]
pub fn fetch_update_with(
    info: &UpdateInfo,
    exe: &Path,
    keys: &limen_sign::Keyring,
) -> Result<PathBuf, UpdateError> {
    let asset = info
        .asset_url
        .as_deref()
        .ok_or("this release has no build for your platform — download it manually")?;
    let exe_name = exe
        .file_name()
        .ok_or("executable has no file name")?
        .to_owned();

    // Fetch next to the current executable — from the website, or (dev mode)
    // copied from the local update directory.
    let staged = exe.with_extension("update-download");
    let _ = std::fs::remove_file(&staged);
    if let Some(build) = &info.website {
        // Before a byte of it is asked for: the file is one of that version
        // by its own name, which is what its statement is checked with.
        if !names_version(&build.filename, &info.latest) {
            return Err(UpdateError::Refused(format!(
                "{} is not named as a build of Limen {}",
                build.filename, info.latest
            )));
        }
        limen_registry::website::limen_asset(&info.latest, build, &staged)
            .map_err(|no| format!("{no}: the update was not downloaded; try again later"))?;
    } else {
        std::fs::copy(asset, &staged).map_err(|e| format!("copying local update: {e}"))?;
    }

    // Before anything in it is unpacked or run: is it the team's?
    let checked = (|| {
        let bytes =
            std::fs::read(&staged).map_err(|e| format!("reading the downloaded update: {e}"))?;
        let Some(build) = &info.website else {
            // A local build is the developer's own: checked against the
            // signature beside it, and taken without one.
            let signature = info
                .signature_url
                .as_deref()
                .map(fetch_signature)
                .transpose()?;
            return admit(&keys.verify(&bytes, signature.as_deref()), true);
        };
        // The website's: the team's statement that this file is this
        // version, written again here from what was asked for and what
        // arrived — nothing of it on the website's word.
        use sha2::{Digest, Sha256};
        let digest = format!("{:x}", Sha256::digest(&bytes));
        let line = release_statement(&info.latest, &build.filename, &digest);
        admit(
            &keys.verify(line.as_bytes(), build.statement_signature().as_deref()),
            false,
        )?;
        // And the file's own signature, when it is published: not a wrong one.
        match keys.verify(&bytes, build.file_signature().as_deref()) {
            limen_sign::Verdict::Bad(why) => Err(UpdateError::Refused(why)),
            _ => Ok(()),
        }
    })();
    if let Err(e) = checked {
        let _ = std::fs::remove_file(&staged);
        return Err(e);
    }

    // If the asset is a distribution archive, extract the executable out of it;
    // otherwise the download *is* the raw binary.
    let name = asset.rsplit('/').next().unwrap_or("").to_lowercase();
    let new_binary = if is_extractable_archive(&name) {
        let extracted = extract_binary(&staged, exe, &exe_name, &name);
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
    Ok(new_binary)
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
