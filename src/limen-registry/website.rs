//! The Limen website as a source: the module catalogue, a module's versions,
//! and their files.
//!
//! It is the only place a module or a new Limen comes from. Only the asking
//! is here — what the website answers, and which failure each answer is.
//! What is trusted is nobody's here: every file from the website is checked
//! against the team's signature, and the website's own `digest` and `sha256`
//! are a convenience, never a reason to trust anything.
//!
//! No sign-in.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::RwLock;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::http::{self, Ask};

/// The website's API root (`https://limen…/api/v1`), or `None`: not said
/// yet, and nothing can be asked.
static WEBSITE: RwLock<Option<String>> = RwLock::new(None);

/// Say where the website is — its API root — or, with `None`, that it is not
/// to be asked. Until this is called it is not.
pub fn set_website(api: Option<String>) {
    let api = api.map(|a| a.trim().trim_end_matches('/').to_string()).filter(|a| !a.is_empty());
    *WEBSITE.write().unwrap() = api;
}

/// The website's API root, when there is a website to ask.
pub fn api() -> Option<String> {
    WEBSITE.read().ok().and_then(|w| w.clone())
}

/// The longest the website is waited for when it says "too many requests".
/// The server sets its limits and may change them; what is fixed here is only
/// that one header cannot hang an install.
pub const MAX_WAIT: Duration = Duration::from_secs(120);

/// Whether a caller can wait when the website asks it to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wait {
    /// Somebody asked for this: wait as told, up to [`MAX_WAIT`], and ask once
    /// more.
    Yes,
    /// A check in the background: skip this round, ask again at the next.
    No,
}

/// Why the website did not give what was asked for. Which of these it is
/// decides what the user is told, and that is the whole reason they are
/// apart. None of them is a reason to ask anywhere else: there is nowhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebError {
    /// The registry says there is no such thing: the module, the version, the
    /// file.
    Missing { code: String, description: String },
    /// Too many requests, and waiting did not help or was too long: try
    /// again later.
    Busy,
    /// The website could not be asked, or what answered was not the registry:
    /// no connection, a timeout, a TLS error, a server error, a page from a
    /// captive portal, a site that has no registry yet. Try again later;
    /// what is installed keeps running meanwhile.
    Unavailable(String),
    /// The website answered, and what it sent could not be kept on this
    /// machine: a full disk, a folder that cannot be written to. Not the
    /// website's doing, and waiting for it does not help.
    NotSaved(String),
    /// The website sent, or said it would send, more than the answer or
    /// the file may be: it was stopped there, nothing of it was kept, and
    /// nothing installed was changed. In words that say which limit it
    /// was. Asking again does not help.
    TooLarge(String),
}

impl std::fmt::Display for WebError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WebError::Missing { code, description } if description.is_empty() => write!(f, "the website: {code}"),
            WebError::Missing { description, .. } => write!(f, "the website: {description}"),
            WebError::Busy => write!(f, "the website: too many requests, try again later"),
            WebError::Unavailable(why) => write!(f, "the website is unavailable: {why}"),
            WebError::NotSaved(why) => write!(f, "the download was not saved: {why}"),
            WebError::TooLarge(why) => write!(
                f,
                "the website sent too much: {why}. It was stopped there, and nothing of it \
                 was kept"
            ),
        }
    }
}

impl std::error::Error for WebError {}

/// The website's own refusal, when that is what `error` comes down to —
/// whatever was said around it. For telling the user "the website is
/// unavailable" in their language, and not as a failure of the module.
pub fn website_error(error: &anyhow::Error) -> Option<&WebError> {
    error
        .chain()
        .find_map(|cause| cause.downcast_ref::<WebError>())
}

type R<T> = Result<T, WebError>;

/// The codes with which the registry says "does not exist". Any other `404`
/// — the site's generic `not_found`, a body that is not the error shape — did
/// not come from a registry at all.
const MISSING: [&str; 4] = ["module_not_found", "version_not_found", "asset_not_found", "release_not_found"];

#[derive(Deserialize)]
struct ErrorBody {
    error: String,
    #[serde(default)]
    error_description: String,
}

/// One request to the website, by its status: a success gives the
/// answer, and everything else says which of the three failures it is.
/// `429` is waited out once here, when the caller can wait.
fn ask(url: &str, wait: Wait, etag: Option<&str>, to_file: Option<Download>) -> R<http::Response> {
    let (to_file, limit) = match &to_file {
        Some(download) => (Some(download.dest), download.limit.clone()),
        None => (None, answer_limit()),
    };
    let once = || {
        http::ask(
            url,
            Ask {
                accept: Some("application/json"),
                etag,
                impatient: true,
                to_file,
                limit: limit.clone(),
            },
        )
        .map_err(not_fetched)
    };
    let mut answer = once()?;
    if answer.status == 429 {
        let asked = answer.retry_after.map(Duration::from_secs);
        match asked {
            Some(asked) if wait == Wait::Yes && asked <= MAX_WAIT => {
                limen_proto::say!("[registry] the website asks to wait {} s", asked.as_secs());
                std::thread::sleep(asked);
                answer = once()?;
            }
            _ => return Err(WebError::Busy),
        }
    }
    by_status(answer)
}

/// Why nothing was fetched, as one of the website's failures.
fn not_fetched(e: anyhow::Error) -> WebError {
    if let Some(here) = e.downcast_ref::<http::CannotWrite>() {
        return WebError::NotSaved(here.0.clone());
    }
    if let Some(much) = e.downcast_ref::<http::TooLarge>() {
        return WebError::TooLarge(much.0.clone());
    }
    WebError::Unavailable(format!("{e:#}"))
}

const MB: u64 = 1024 * 1024;

/// The most an answer that is read into memory may be: the catalogue, a
/// version, the keys, the revoked versions. The longest of them are
/// thousands of times shorter.
pub const MAX_ANSWER: u64 = 16 * MB;

/// The most a file of a module may be — its source archive, a library:
/// what the website lets one uploaded file be.
pub const MAX_MODULE_FILE: u64 = 50 * MB;

/// The most a file of a release of Limen itself may be: what the website
/// lets one be. A build is some 12 MB.
pub const MAX_LIMEN_FILE: u64 = 100 * MB;

fn answer_limit() -> http::Limit {
    http::Limit {
        bytes: MAX_ANSWER,
        said: format!("the {} MB an answer may be", MAX_ANSWER / MB),
    }
}

/// A file to fetch: where to, and the most it may be.
struct Download<'a> {
    dest: &'a Path,
    limit: http::Limit,
}

/// The most `what` — "the source of sysinfo 1.2.0" — may be: the size the
/// website stated for it, and never more than `cap`. A file stated to be
/// larger than `cap` is not asked for at all.
fn file_limit(what: &str, stated: u64, cap: u64) -> R<http::Limit> {
    if stated > cap {
        return Err(WebError::TooLarge(format!(
            "it states {stated} bytes for {what}, and Limen takes no more than {} MB for \
             such a file: it was not asked for",
            cap / MB
        )));
    }
    Ok(match stated {
        // Not stated: the cap alone.
        0 => http::Limit {
            bytes: cap,
            said: format!("the {} MB that Limen takes for {what}", cap / MB),
        },
        stated => http::Limit {
            bytes: stated,
            said: format!("the {stated} bytes the website stated for {what}"),
        },
    })
}

/// An answer by its status: a success is the answer, and anything else is
/// which failure it is.
fn by_status(answer: http::Response) -> R<http::Response> {
    match answer.status {
        200..=299 | 304 => Ok(answer),
        429 => Err(WebError::Busy),
        404 => match serde_json::from_slice::<ErrorBody>(&answer.body) {
            Ok(e) if MISSING.contains(&e.error.as_str()) => {
                Err(WebError::Missing { code: e.error, description: e.error_description })
            }
            _ => Err(WebError::Unavailable("it has no registry (HTTP 404)".into())),
        },
        other => Err(WebError::Unavailable(match serde_json::from_slice::<ErrorBody>(&answer.body) {
            Ok(e) => format!("{} (HTTP {other})", e.error),
            Err(_) => format!("HTTP {other}"),
        })),
    }
}

/// Whether a public request was refused for want of a sign-in: `401`, as
/// [`by_status`] words it. The website has things only a member is shown.
fn wants_a_sign_in(no: &WebError) -> bool {
    matches!(no, WebError::Unavailable(why) if why.ends_with("(HTTP 401)"))
}

/// A `200` that is not what was asked for is a failure: a captive portal or a
/// proxy answers `200` with a page of its own.
fn parse<T: DeserializeOwned>(body: &[u8]) -> R<T> {
    serde_json::from_slice(body).map_err(|e| WebError::Unavailable(format!("not the answer that was asked for: {e}")))
}

fn base() -> R<String> {
    api().ok_or_else(|| WebError::Unavailable("its address is not set".into()))
}

fn get<T: DeserializeOwned>(path: &str, wait: Wait) -> R<T> {
    parse(&ask(&format!("{}{path}", base()?), wait, None, None)?.body)
}

/// A name that goes into an address as it is: a module's, a version's, a
/// file's. Anything else is not asked for — it is never one of ours, and it
/// is not for the website to say where a request goes.
fn plain(what: &str, value: &str) -> R<()> {
    let ok = !value.is_empty()
        && value.len() <= 200
        && value != "."
        && value != ".."
        && value.chars().all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c));
    if ok {
        Ok(())
    } else {
        Err(WebError::Missing { code: format!("{what}_not_found"), description: format!("{value:?} is not a {what}'s name") })
    }
}

// --------------------------------------------------------------------------- //
// What a signed-in member asks.
// --------------------------------------------------------------------------- //

/// Where a signed-in member's questions go, under the website's API root:
/// the workspaces they belong to, and what is under each. The user's token
/// is sent here and to no other address.
const MEMBER: &str = "/workspaces";

/// The address of a member's request: the website's `/workspaces`, and
/// `under` it — a workspace's id, `modules`, a name — each part a plain
/// name. It is built here from the website's own address, never taken from
/// an answer, so there is no way to say "send the token there".
fn member_address(under: &[&str]) -> R<String> {
    let mut address = format!("{}{MEMBER}", base()?);
    for part in under {
        plain("workspace", part)?;
        address.push('/');
        address.push_str(part);
    }
    Ok(address)
}

/// Why the website did not give a signed-in member what they asked for.
/// Each of these calls for something else, which is why they are apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemberError {
    /// There is no sign-in to ask with: nobody signed in, or no keychain
    /// to take it from. Nothing was asked of the website.
    NotSignedIn(String),
    /// `401`: the website does not take the token — and did not take a
    /// fresh one either — or the platform no longer renews the sign-in.
    /// The user signs in again.
    SignedOut,
    /// `401`, asked with an API key in place of a sign-in
    /// (`LIMEN_TOKEN`): the website does not take the key. There is
    /// nothing to renew and nobody to sign in: the key is replaced.
    KeyRefused,
    /// `404 workspace_not_found`: there is no such workspace for this user
    /// any more — it is gone, or they are no longer a member of it. Access
    /// ended; it is not "no such module", and not an outage.
    AccessEnded,
    /// Anything else, as for a request anybody makes. `503`, whatever code
    /// comes with it, and a website that cannot be reached are
    /// [`WebError::Unavailable`]: an outage, which changes nothing — what
    /// is installed stays, the sign-in stays — and is asked again later.
    Web(WebError),
}

impl std::fmt::Display for MemberError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MemberError::NotSignedIn(why) => write!(f, "not signed in: {why}"),
            MemberError::SignedOut => {
                write!(
                    f,
                    "signed out: the sign-in is no longer accepted. Sign in again in Limen's window"
                )
            }
            MemberError::KeyRefused => write!(
                f,
                "the website refused the API key in LIMEN_TOKEN: it was revoked, has expired, \
                 or is not a key of this platform. Nothing was changed"
            ),
            MemberError::AccessEnded => write!(
                f,
                "the website: there is no such workspace for this user any more (access ended)"
            ),
            MemberError::Web(no) => no.fmt(f),
        }
    }
}

impl std::error::Error for MemberError {}

impl From<WebError> for MemberError {
    fn from(no: WebError) -> Self {
        MemberError::Web(no)
    }
}

/// The code with which the website says a workspace is not there for the
/// one who asks. Not one of [`MISSING`]: those are of modules and files.
const WORKSPACE_GONE: &str = "workspace_not_found";

/// Who is asking as a member: where the access token comes from. Limen's
/// sign-in is this (`limen_core::account::Session`); the registry does not
/// know how a token is got, only that one can be asked for again.
pub trait SignedIn {
    /// The access token to ask with, refreshed if it is about to expire.
    fn token(&self) -> Result<String, MemberError>;
    /// A new one, after the website refused the last: the sign-in is
    /// refreshed whatever time the old token had left.
    fn renewed(&self) -> Result<String, MemberError>;
    /// Whether somebody is signed in, as far as can be told with nobody
    /// asked: there is a sign-in to try. Not that the website takes it.
    fn signed_in(&self) -> bool {
        true
    }
    /// Whether a refused token can be renewed. Not an API key: it is what
    /// it is, and a `401` is the end of it ([`MemberError::KeyRefused`]).
    fn renews(&self) -> bool {
        true
    }
}

/// [`member`], asked as `who`. A `401` is answered by refreshing the
/// sign-in once and asking once more; a second `401` is
/// [`MemberError::SignedOut`]. Nothing else is asked twice: an outage is
/// not a reason to spend a refresh.
pub fn member_as(under: &[&str], who: &dyn SignedIn) -> Result<Vec<u8>, MemberError> {
    member_as_to(under, who, None)
}

/// A file to fetch as a member: where to, and the most it may be.
type MemberDownload<'a> = (&'a Path, &'a http::Limit);

/// [`member_as`], with the answer written to `to_file` when it is a file
/// that was asked for.
fn member_as_to(
    under: &[&str],
    who: &dyn SignedIn,
    to_file: Option<MemberDownload>,
) -> Result<Vec<u8>, MemberError> {
    match member_to(under, &who.token()?, to_file) {
        Err(MemberError::SignedOut) if !who.renews() => Err(MemberError::KeyRefused),
        Err(MemberError::SignedOut) => member_to(under, &who.renewed()?, to_file),
        answer => answer,
    }
}

/// A workspace to ask the website in, as one of its members: the
/// workspace's id, and the sign-in.
#[derive(Clone, Copy)]
pub struct Member<'a> {
    pub workspace: &'a str,
    pub who: &'a dyn SignedIn,
}

impl Member<'_> {
    /// What is at `under` this workspace, as this member is shown it.
    fn get<T: DeserializeOwned>(&self, under: &[&str]) -> Result<T, MemberError> {
        let mut parts = vec![self.workspace];
        parts.extend_from_slice(under);
        Ok(parse(&member_as(&parts, self.who)?)?)
    }
}

/// A module and its versions, as a member of this workspace is shown
/// them: [`module`], with the workspace's private versions among them.
pub fn module_in(member: &Member, owner: &str, name: &str) -> Result<Module, MemberError> {
    plain("module", owner)?;
    plain("module", name)?;
    let found: Module = member.get(&["modules", owner, name])?;
    if found.name != name || found.owner.slug() != Some(owner) {
        return Err(WebError::Unavailable(format!(
            "asked for {owner}/{name}, answered with {}/{}",
            found.owner.slug().unwrap_or("?"),
            found.name
        ))
        .into());
    }
    Ok(found)
}

/// One version of a module, as a member of this workspace is shown it:
/// [`version`], with the workspace's private versions among those there
/// are. `latest` is the newest this workspace is shown.
pub fn version_in(
    member: &Member,
    owner: &str,
    name: &str,
    version: &str,
) -> Result<Version, MemberError> {
    plain("module", owner)?;
    plain("module", name)?;
    plain("version", version)?;
    let found: Version = member.get(&["modules", owner, name, "versions", version])?;
    if found.name != name
        || found.owner.slug() != Some(owner)
        || (version != "latest" && found.version != version)
    {
        return Err(WebError::Unavailable(format!(
            "asked for {owner}/{name} {version}, answered with {}/{} {}",
            found.owner.slug().unwrap_or("?"),
            found.name,
            found.version
        ))
        .into());
    }
    plain("version", &found.version)?;
    Ok(found)
}

/// Download a version's source archive to `dest`, as a member: the file
/// is under the workspace, and asked for with the sign-in.
pub fn source_in(member: &Member, of: &Version, dest: &Path) -> Result<(), MemberError> {
    let limit = file_limit(&source_of(of), of.source.size, MAX_MODULE_FILE)?;
    member.download(of, &["source"], &of.source.sha256, dest, &limit)
}

/// The source archive of a version, in words.
fn source_of(of: &Version) -> String {
    format!("the source of {} {}", of.name, of.version)
}

/// A library of a version, in words.
fn library_of(of: &Version, which: &Asset) -> String {
    format!("{} of {} {}", which.filename, of.name, of.version)
}

/// Download one of a version's libraries to `dest`, as a member.
pub fn asset_in(
    member: &Member,
    of: &Version,
    which: &Asset,
    dest: &Path,
) -> Result<(), MemberError> {
    plain("asset", &which.filename)?;
    let limit = file_limit(&library_of(of, which), which.size, MAX_MODULE_FILE)?;
    member.download(
        of,
        &["assets", &which.filename],
        &which.sha256,
        dest,
        &limit,
    )
}

impl Member<'_> {
    /// A file of the version `of` into `dest`, and nothing left there
    /// unless it is the file the website described ([`download`]). The
    /// address is this client's own, built from the names.
    fn download(
        &self,
        of: &Version,
        file: &[&str],
        sha256: &str,
        dest: &Path,
        limit: &http::Limit,
    ) -> Result<(), MemberError> {
        let owner = of.owner.slug().ok_or_else(|| WebError::Missing {
            code: "module_not_found".into(),
            description: format!("{} has no owner to ask for it by", of.name),
        })?;
        let mut parts = vec![
            self.workspace,
            "modules",
            owner,
            &of.name,
            "versions",
            &of.version,
        ];
        parts.extend_from_slice(file);
        member_as_to(&parts, self.who, Some((dest, limit)))?;
        let got = file_sha256(dest)
            .map_err(|e| WebError::Unavailable(format!("reading the download: {e}")))?;
        if !got.eq_ignore_ascii_case(sha256.trim()) {
            let _ = std::fs::remove_file(dest);
            return Err(WebError::Unavailable(
                "a download is not the file it was said to be".into(),
            )
            .into());
        }
        Ok(())
    }
}

/// The modules a member of this workspace is shown: the public catalogue,
/// and the workspace's private versions — its own, and those passed on to
/// it. Asked each time and kept nowhere: what one user may see is not left
/// on the disk for the next.
pub fn catalogue_in(member: &Member) -> Result<Vec<CatalogueEntry>, MemberError> {
    let listed: Catalogue = member.get(&["modules"])?;
    Ok(listed.entries())
}

/// A version that was taken back from distribution, as the website's
/// lists of them have it: by the platform, with its reason, or because
/// the key that signed it was marked compromised by its publisher.
///
/// These lists are the only thing that says a version was revoked. Asked
/// for anywhere else, a version taken back is "not found" — as is one the
/// user's access to has ended, and one that never was.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Revocation {
    pub name: String,
    #[serde(default)]
    pub owner: Owner,
    pub version: String,
    /// `platform` or `publisher`.
    #[serde(default)]
    pub by: String,
    /// `revoked` or `key_compromised`.
    #[serde(default)]
    pub reason: String,
    /// The platform's words, when it gave any.
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub at: String,
}

/// A list of them. An answer that is not one — `{}`, a page, an error —
/// is not read as "nothing is revoked".
#[derive(Deserialize)]
struct RevocationList {
    revocations: Vec<Revocation>,
}

/// The versions taken back that anybody could have installed: the team's,
/// and the organizations' public ones. Asked as anybody, with the `ETag`
/// of the last answer.
pub fn revocations(wait: Wait) -> R<Vec<Revocation>> {
    let list: RevocationList = get_kept(&format!("{}/revocations", base()?), wait)?;
    Ok(list.revocations)
}

/// The versions taken back that the members of the workspace `id` could
/// have installed, its private ones among them. Asked as `who`, and kept
/// nowhere.
pub fn revocations_in(id: &str, who: &dyn SignedIn) -> Result<Vec<Revocation>, MemberError> {
    let list: RevocationList = parse(&member_as(&[id, "revocations"], who)?)?;
    Ok(list.revocations)
}

/// A workspace the user belongs to that uses Limen, as the website lists
/// it for them.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Workspace {
    pub id: String,
    /// Its short name: the owner's half of a module's full name.
    pub slug: String,
    #[serde(default)]
    pub name: String,
    /// What the user is in it: `admin`, `member`.
    #[serde(default)]
    pub role: String,
}

/// The workspaces `who` belongs to: `GET /workspaces`.
pub fn workspaces(who: &dyn SignedIn) -> Result<Vec<Workspace>, MemberError> {
    #[derive(Deserialize)]
    struct Answer {
        workspaces: Vec<Workspace>,
    }
    let answer: Answer = parse(&member_as(&[], who)?)?;
    Ok(answer.workspaces)
}

/// One of an organization's signing keys, as its list on the website has
/// it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SigningKey {
    /// The primary key's fingerprint: what the key is trusted by, and what
    /// the user compares with what the organization's administrator says.
    pub fingerprint: String,
    /// The key's own user id, for the screen.
    #[serde(default)]
    pub key_user_id: String,
    /// `active`: signed with. `retired`: no longer signed with, and what
    /// it signed stays. `compromised`: nothing it signed is to be trusted.
    #[serde(default)]
    pub state: String,
    /// The public key, ASCII-armored.
    #[serde(default)]
    pub armored: String,
    #[serde(default)]
    pub added_at: String,
    #[serde(default)]
    pub revoked_at: Option<String>,
}

impl SigningKey {
    /// Whether what it signed is accepted: an active key, or a retired
    /// one. A compromised key, and one in a state this Limen does not
    /// know, verify nothing.
    pub fn verifies(&self) -> bool {
        matches!(self.state.as_str(), "active" | "retired")
    }

    /// The fingerprint as forty hex digits in upper case, or `None` when
    /// it is not one.
    pub fn fingerprint_hex(&self) -> Option<String> {
        let hex: String = self
            .fingerprint
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        (hex.len() == 40 && hex.chars().all(|c| c.is_ascii_hexdigit())).then(|| hex.to_uppercase())
    }
}

/// An organization's signing keys: the list its modules are checked
/// against, and no other's.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyList {
    /// The workspace the list is of, as the website says.
    #[serde(default)]
    pub workspace_id: String,
    #[serde(default)]
    pub keys: Vec<SigningKey>,
}

impl KeyList {
    /// The keys to verify with — those that [verify](SigningKey::verifies)
    /// — and why each of the others that should have was left out: not a
    /// key, or not the key its fingerprint says.
    pub fn ring(&self) -> (limen_sign::Keyring, Vec<String>) {
        let given: Vec<limen_sign::GivenKey> = self
            .keys
            .iter()
            .filter(|key| key.verifies())
            .map(|key| limen_sign::GivenKey {
                name: key.key_user_id.clone(),
                fingerprint: key.fingerprint.clone(),
                armored: key.armored.clone(),
                status: match key.state.as_str() {
                    "retired" => limen_sign::KeyStatus::Retired,
                    _ => limen_sign::KeyStatus::Active,
                },
            })
            .collect();
        limen_sign::Keyring::from_given(&given)
    }
}

fn keys_address(workspace: &str) -> R<String> {
    member_address(&[workspace, "keys"])
}

/// The signing keys of the workspace `id`: its owner's list, which its
/// modules are verified against.
///
/// Asked as anybody first: the keys of a workspace with public modules are
/// public, and then nothing says who asks. A workspace whose modules are
/// all private shows its keys to members only; that is asked as `who`,
/// when somebody is signed in. The answer is kept, with its `ETag`, and a
/// list that has not changed is not sent again.
pub fn keys(id: &str, who: Option<&dyn SignedIn>, wait: Wait) -> Result<KeyList, MemberError> {
    let address = keys_address(id)?;
    let list: KeyList = match get_kept(&address, wait) {
        Ok(list) => list,
        Err(no) if wants_a_sign_in(&no) => {
            let Some(who) = who else {
                return Err(MemberError::NotSignedIn(
                    "the signing keys of this workspace are shown to its members only".into(),
                ));
            };
            let body = member_as(&[id, "keys"], who)?;
            let list: KeyList = parse(&body)?;
            if let Ok(body) = String::from_utf8(body) {
                let mut cache = crate::cache::load_cache();
                let etag = String::new();
                cache.insert(address, crate::cache::CacheEntry { etag, body });
                crate::cache::save_cache(&cache);
            }
            list
        }
        Err(no) => return Err(no.into()),
    };
    // The list of the workspace that was asked about, or not a list to
    // check anything against.
    if !list.workspace_id.is_empty() && !list.workspace_id.eq_ignore_ascii_case(id) {
        return Err(WebError::Unavailable(format!(
            "asked for the keys of workspace {id}, answered with those of {}",
            list.workspace_id
        ))
        .into());
    }
    Ok(list)
}

/// The signing keys of the workspace `id` as they were last read, from
/// what is kept on the disk: no request is made. `None` when they never
/// were.
pub fn remembered_keys(id: &str) -> Option<KeyList> {
    let address = keys_address(id).ok()?;
    let kept = crate::cache::load_cache().get(&address)?.body.clone();
    serde_json::from_str(&kept).ok()
}

/// Ask the website as the signed-in user: `GET /workspaces` and `under` it,
/// with `token`. The body of a success.
///
/// This is the only request that carries the token. It goes to the website
/// and to `/workspaces…` there, and it is not sent on: a redirect is an
/// error, whether it leads to another site or to another address of this
/// one. Every other request — the catalogue, a module, a download, Limen's
/// own releases — carries none.
///
/// What a refusal means is told apart here: see [`MemberError`].
pub fn member(under: &[&str], token: &str) -> Result<Vec<u8>, MemberError> {
    member_to(under, token, None)
}

fn member_to(
    under: &[&str],
    token: &str,
    to_file: Option<MemberDownload>,
) -> Result<Vec<u8>, MemberError> {
    let address = member_address(under)?;
    let answers = answer_limit();
    let (to_file, limit) = match to_file {
        Some((dest, limit)) => (Some(dest), limit),
        None => (None, &answers),
    };
    let answer = http::ask_signed_in(&address, token, to_file, limit).map_err(not_fetched)?;
    match answer.status {
        401 => Err(MemberError::SignedOut),
        404 if serde_json::from_slice::<ErrorBody>(&answer.body)
            .is_ok_and(|e| e.error == WORKSPACE_GONE) =>
        {
            Err(MemberError::AccessEnded)
        }
        _ => Ok(by_status(answer)?.body),
    }
}

// --------------------------------------------------------------------------- //
// What the website says.
// --------------------------------------------------------------------------- //

/// A platform a native module has a library for.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Platform {
    pub os: String,
    pub arch: String,
}

/// A card's words in one language.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Words {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

/// The team, as an owner: the `{owner}` of its modules' addresses, and the
/// directory they are installed in.
pub const TEAM_SLUG: &str = "barracuda";

/// What is never a workspace's slug: the team's, and the directories Limen
/// keeps for itself.
pub const RESERVED_OWNERS: [&str; 4] = [TEAM_SLUG, "limen", "local", "github"];

/// Whose a module is, as the website says it.
///
/// Said by the website, and so believed for nothing that matters: what makes
/// a module the team's is the team's signature, checked on this machine. It
/// decides what is shown and offered, and what is recorded as where a module
/// came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Owner {
    /// The Barracuda team.
    Team,
    /// A workspace: an organization that publishes modules of its own.
    Workspace {
        /// What identifies it. The slug and the name are for showing.
        id: String,
        slug: String,
        name: String,
        /// The workspace was deleted: there will be no updates.
        gone: bool,
    },
    /// A kind this Limen does not know — or no owner said at all.
    Unknown(String),
}

impl Owner {
    pub fn is_team(&self) -> bool {
        matches!(self, Owner::Team)
    }

    /// The owner as it stands in a module's full name and in its address:
    /// `barracuda` for the team — by this Limen's word, not the website's —
    /// and a workspace's slug. `None` for an owner that has none.
    pub fn slug(&self) -> Option<&str> {
        match self {
            Owner::Team => Some(TEAM_SLUG),
            Owner::Workspace { slug, .. } if !slug.is_empty() => Some(slug),
            _ => None,
        }
    }
}

impl Default for Owner {
    fn default() -> Self {
        Owner::Unknown(String::new())
    }
}

impl std::fmt::Display for Owner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Owner::Team => write!(f, "the Barracuda team"),
            Owner::Workspace { name, slug, .. } if name.is_empty() => {
                write!(f, "the organization {slug}")
            }
            Owner::Workspace { name, .. } => write!(f, "the organization {name}"),
            Owner::Unknown(kind) if kind.is_empty() => {
                write!(f, "an owner the website did not name")
            }
            Owner::Unknown(kind) => {
                write!(f, "an owner of a kind this Limen does not know ({kind})")
            }
        }
    }
}

impl<'de> Deserialize<'de> for Owner {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Said {
            #[serde(default)]
            kind: String,
            #[serde(default)]
            id: String,
            #[serde(default)]
            slug: String,
            #[serde(default)]
            name: String,
            #[serde(default)]
            gone: bool,
        }
        let said = Said::deserialize(from)?;
        Ok(match said.kind.as_str() {
            "team" => Owner::Team,
            // A workspace is its id: one without is not one that can be
            // told from another.
            // A workspace under the team's name, or under one of Limen's
            // own directories, is not a workspace.
            "workspace" if RESERVED_OWNERS.contains(&said.slug.as_str()) => {
                Owner::Unknown(format!("a workspace called {}", said.slug))
            }
            "workspace" if !said.id.is_empty() => Owner::Workspace {
                id: said.id,
                slug: said.slug,
                name: said.name,
                gone: said.gone,
            },
            _ => Owner::Unknown(said.kind),
        })
    }
}

/// Why a module asked for by its name alone is not installed: a name
/// alone is the team's module, and what the website has under it is
/// another publisher's. That one is asked for by its full name — which
/// is what brings the question about its publisher before anything of
/// it is installed. An owner of a kind this Limen does not know has no
/// name to ask by.
pub fn not_the_teams(name: &str, owner: &Owner) -> Option<String> {
    match owner {
        Owner::Team => None,
        Owner::Workspace { slug, .. } => Some(format!(
            "{name} is published by {owner}, not by the Barracuda team: it is installed by its \
             full name, {slug}/{name}"
        )),
        Owner::Unknown(_) => Some(format!(
            "{name} is published by {owner}: this Limen does not know that kind of publisher, \
             and does not install its modules"
        )),
    }
}

fn public() -> String {
    "public".into()
}

/// A module as the catalogue lists it: its newest stable version.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CatalogueEntry {
    pub name: String,
    /// Whose it is. One that does not say is nobody's this Limen knows.
    #[serde(default)]
    pub owner: Owner,
    /// Where its sources are, to link to — empty when it has no repository,
    /// as a workspace's module has none. Never where it is fetched from, and
    /// never what tells one module from another: that is its name.
    #[serde(default)]
    pub repo: String,
    pub version: String,
    /// `public` or `private`.
    #[serde(default = "public")]
    pub visibility: String,
    #[serde(default)]
    pub language: String,
    #[serde(default)]
    pub abi: String,
    /// The systems it runs on; empty for all.
    #[serde(default)]
    pub os: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// Language code → the card's words in it.
    #[serde(default)]
    pub locales: BTreeMap<String, Words>,
    /// For a native module, the platforms it has a library for.
    #[serde(default)]
    pub platforms: Vec<Platform>,
    /// Which Limen it needs, as its manifest says (`">=1.0.0"`); none when
    /// it does not say.
    #[serde(default)]
    pub limen: Option<String>,
    #[serde(default)]
    pub published_at: String,
}

/// The catalogue as it arrives: read entry by entry, so that one this Limen
/// cannot read — a field of a later website — costs that entry and not the
/// list.
#[derive(Deserialize)]
struct Catalogue {
    modules: Vec<serde_json::Value>,
}

impl Catalogue {
    fn entries(self) -> Vec<CatalogueEntry> {
        self.modules
            .into_iter()
            .filter_map(|said| {
                let name = said.get("name").and_then(|n| n.as_str()).unwrap_or("?").to_string();
                match serde_json::from_value::<CatalogueEntry>(said) {
                    Ok(entry) => Some(entry),
                    Err(e) => {
                        limen_proto::say!("[registry] the catalogue's entry for {name} cannot be read, and is left out: {e}");
                        None
                    }
                }
            })
            .collect()
    }
}

/// One published version in a module's list.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct VersionSummary {
    pub version: String,
    #[serde(default)]
    pub platforms: Vec<Platform>,
    /// Which Limen it needs; none when its manifest does not say.
    #[serde(default)]
    pub limen: Option<String>,
    #[serde(default)]
    pub published_at: String,
}

/// A module and what is published of it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Module {
    pub name: String,
    #[serde(default)]
    pub owner: Owner,
    /// Where its sources are; empty when it has no repository.
    #[serde(default)]
    pub repo: String,
    /// The newest stable version.
    #[serde(default)]
    pub latest: Option<String>,
    #[serde(default)]
    pub versions: Vec<VersionSummary>,
}

/// A file of a version, as the website describes it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct File {
    #[serde(default)]
    pub size: u64,
    pub sha256: String,
}

/// A native module's library for one platform.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Asset {
    pub os: String,
    pub arch: String,
    pub filename: String,
    #[serde(default)]
    pub size: u64,
    pub sha256: String,
    /// The team's detached signature of the file, base64.
    #[serde(default)]
    pub signature: Option<String>,
}

/// Everything needed to install one version of a module.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Version {
    pub name: String,
    #[serde(default)]
    pub owner: Owner,
    /// Where its sources are; empty when it has no repository.
    #[serde(default)]
    pub repo: String,
    pub version: String,
    /// `public` or `private`.
    #[serde(default = "public")]
    pub visibility: String,
    /// The commit the release was cut from.
    #[serde(default)]
    pub commit: String,
    /// The team's detached signature over the module's statement, base64.
    /// Checked here, against the files as fetched: nothing else in this
    /// answer is believed.
    #[serde(default)]
    pub signature: Option<String>,
    pub source: File,
    #[serde(default)]
    pub assets: Vec<Asset>,
    /// Which Limen it needs; none when its manifest does not say. The
    /// manifest itself is what is checked once the files are here.
    #[serde(default)]
    pub limen: Option<String>,
    #[serde(default)]
    pub published_at: String,
}

impl Version {
    /// The statement's signature, as the bytes of a signature file.
    pub fn statement_signature(&self) -> Option<Vec<u8>> {
        self.signature.as_deref().and_then(unbase64)
    }
}

impl Asset {
    /// The library's signature, as the bytes of a signature file.
    pub fn file_signature(&self) -> Option<Vec<u8>> {
        self.signature.as_deref().and_then(unbase64)
    }
}

/// One file of a release of Limen itself.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LimenAsset {
    /// As the packaging scripts name it: `Limen-<ver>-<os>-<arch>.{tar.gz,7z,exe}`.
    pub filename: String,
    #[serde(default)]
    pub size: u64,
    pub sha256: String,
    /// The team's detached signature of the file, base64.
    #[serde(default)]
    pub signature: Option<String>,
    /// The team's detached signature of the file's release statement —
    /// which version of Limen the file is — base64. Published beside the
    /// file as `<filename>.release.sig`.
    #[serde(default)]
    pub release_signature: Option<String>,
}

impl LimenAsset {
    /// The file's signature, as the bytes of a signature file.
    pub fn file_signature(&self) -> Option<Vec<u8>> {
        self.signature.as_deref().and_then(unbase64)
    }

    /// The release statement's signature, as the bytes of a signature file.
    pub fn statement_signature(&self) -> Option<Vec<u8>> {
        self.release_signature.as_deref().and_then(unbase64)
    }
}

/// A published release of Limen itself.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LimenRelease {
    pub version: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub assets: Vec<LimenAsset>,
    #[serde(default)]
    pub published_at: String,
}

// --------------------------------------------------------------------------- //
// The calls.
// --------------------------------------------------------------------------- //

/// A release of Limen itself; `version` may be `latest`, the newest stable
/// one. (Under `/limen/releases`: the site's `/releases` is another thing.)
pub fn limen_release(version: &str, wait: Wait) -> R<LimenRelease> {
    plain("release", version)?;
    let found: LimenRelease = if version == "latest" {
        // What the hourly check asks: with the `ETag` of the last answer.
        get_kept(&format!("{}/limen/releases/latest", base()?), wait)?
    } else {
        get(&format!("/limen/releases/{version}"), wait)?
    };
    if version != "latest" && found.version != version {
        return Err(WebError::Unavailable(format!("asked for Limen {version}, answered with {}", found.version)));
    }
    plain("release", &found.version)?;
    Ok(found)
}

/// Download one file of a release of Limen to `dest`.
pub fn limen_asset(version: &str, which: &LimenAsset, dest: &Path) -> R<()> {
    plain("release", version)?;
    plain("asset", &which.filename)?;
    let limit = file_limit(
        &format!("{} of Limen {version}", which.filename),
        which.size,
        MAX_LIMEN_FILE,
    )?;
    download(
        &format!("/limen/releases/{version}/assets/{}", which.filename),
        &which.sha256,
        dest,
        limit,
    )
}

/// The whole catalogue, in one request. Asked with the `ETag` of the last
/// answer, so one that has not changed costs the website nothing to repeat.
pub fn catalogue(wait: Wait) -> R<Vec<CatalogueEntry>> {
    let listed: Catalogue = get_kept(&format!("{}/modules", base()?), wait)?;
    Ok(listed.entries())
}

/// What `url` answers, asked with the `ETag` of its last answer: told
/// "unchanged" (`304`), it is what was kept then. The answer is kept with or
/// without an `ETag` — it is also what there is to show when the website is
/// not there to ask.
fn get_kept<T: DeserializeOwned>(url: &str, wait: Wait) -> R<T> {
    let mut cache = crate::cache::load_cache();
    let kept = cache.get(url).cloned();
    let held = kept
        .as_ref()
        .map(|k| k.etag.as_str())
        .filter(|etag| !etag.is_empty());
    let answer = ask(url, wait, held, None)?;
    if answer.status == 304 {
        // Unchanged — if what was kept still reads. If not, ask afresh.
        return match kept.and_then(|k| serde_json::from_str::<T>(&k.body).ok()) {
            Some(same) => Ok(same),
            None => {
                cache.remove(url);
                crate::cache::save_cache(&cache);
                parse(&ask(url, wait, None, None)?.body)
            }
        };
    }
    let read: T = parse(&answer.body)?;
    if let Ok(body) = String::from_utf8(answer.body) {
        let etag = answer.etag.unwrap_or_default();
        cache.insert(url.to_string(), crate::cache::CacheEntry { etag, body });
        crate::cache::save_cache(&cache);
    }
    Ok(read)
}

/// How long an open Limen waits between two checks of the website — for
/// newer modules and a newer Limen, together: an hour.
pub const CHECK_EVERY: std::time::Duration = std::time::Duration::from_secs(3600);
/// How far a check may fall to either side of the hour, so that Limens
/// started together do not all ask together.
pub const CHECK_SPREAD: std::time::Duration = std::time::Duration::from_secs(300);

/// The wait before the next check: [`CHECK_EVERY`], give or take up to
/// [`CHECK_SPREAD`] — where in that, `random` says ([`random`]).
pub fn next_check(random: u64) -> std::time::Duration {
    let spread = CHECK_SPREAD.as_secs();
    let from = CHECK_EVERY.as_secs() - spread;
    std::time::Duration::from_secs(from + random % (2 * spread + 1))
}

/// A number nobody chose: another on every call, and in every Limen.
pub fn random() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish()
}

/// The catalogue's modules of the team: what a name alone means.
///
/// One with another owner is not among them — it goes by its full name
/// ([`not_the_teams`]).
pub fn team_modules(wait: Wait) -> R<Vec<CatalogueEntry>> {
    Ok(catalogue(wait)?
        .into_iter()
        .filter(|m| m.owner.is_team())
        .collect())
}

/// [`team_modules`], from the catalogue as it was last read: no request.
pub fn remembered_team_modules() -> Vec<CatalogueEntry> {
    remembered_catalogue()
        .into_iter()
        .filter(|m| m.owner.is_team())
        .collect()
}

/// The page of an organization's module on the website, for the user to
/// open in a browser: where its publisher is shown, and where a module
/// is reported. Limen opens nothing itself and sends nothing there.
/// `None`: the website's address is not set, or these are not names.
pub fn module_page(owner: &str, name: &str) -> Option<String> {
    let api = api()?;
    let site = api.trim_end_matches('/');
    let site = site.strip_suffix("/api/v1").unwrap_or(site);
    plain("owner", owner).ok()?;
    plain("module", name).ok()?;
    Some(format!("{site}/modules/{owner}/{name}"))
}

/// The catalogue as it was last read, from what is kept on the disk: no
/// request is made. Empty when the website is not to be asked, or has never
/// answered.
pub fn remembered_catalogue() -> Vec<CatalogueEntry> {
    let Ok(base) = base() else { return Vec::new() };
    crate::cache::load_cache()
        .get(&format!("{base}/modules"))
        .and_then(|kept| serde_json::from_str::<Catalogue>(&kept.body).ok())
        .map(Catalogue::entries)
        .unwrap_or_default()
}

/// The address of a module: `/modules/{owner}/{name}`. A module is its
/// owner and its name; `owner` is `barracuda` for the team's, or a
/// workspace's slug.
fn module_path(owner: &str, name: &str) -> R<String> {
    plain("module", owner)?;
    plain("module", name)?;
    Ok(format!("/modules/{owner}/{name}"))
}

/// A module and its published versions. The answer has to be of the module
/// that was asked for, the owner's too.
pub fn module(owner: &str, name: &str, wait: Wait) -> R<Module> {
    let found: Module = get(&module_path(owner, name)?, wait)?;
    if found.name != name || found.owner.slug() != Some(owner) {
        return Err(WebError::Unavailable(format!(
            "asked for {owner}/{name}, answered with {}/{}",
            found.owner.slug().unwrap_or("?"),
            found.name
        )));
    }
    Ok(found)
}

/// One version of a module; `version` may be `latest`, the newest stable one.
/// The answer has to be of the module that was asked for: one under another
/// name, or another owner's, is not an answer.
pub fn version(owner: &str, name: &str, version: &str, wait: Wait) -> R<Version> {
    let at = module_path(owner, name)?;
    plain("version", version)?;
    let found: Version = get(&format!("{at}/versions/{version}"), wait)?;
    if found.name != name
        || found.owner.slug() != Some(owner)
        || (version != "latest" && found.version != version)
    {
        return Err(WebError::Unavailable(format!(
            "asked for {owner}/{name} {version}, answered with {}/{} {}",
            found.owner.slug().unwrap_or("?"),
            found.name,
            found.version
        )));
    }
    plain("version", &found.version)?;
    Ok(found)
}

/// The address of a version that was read: this client's own, built from
/// the names — never one the website gave.
fn version_path(of: &Version) -> R<String> {
    let owner = of.owner.slug().ok_or_else(|| WebError::Missing {
        code: "module_not_found".into(),
        description: format!("{} has no owner to ask for it by", of.name),
    })?;
    plain("version", &of.version)?;
    Ok(format!(
        "{}/versions/{}",
        module_path(owner, &of.name)?,
        of.version
    ))
}

/// Download a version's source archive to `dest`.
pub fn source(of: &Version, dest: &Path) -> R<()> {
    download(
        &format!("{}/source", version_path(of)?),
        &of.source.sha256,
        dest,
        file_limit(&source_of(of), of.source.size, MAX_MODULE_FILE)?,
    )
}

/// Download one of a version's libraries to `dest`.
pub fn asset(of: &Version, which: &Asset, dest: &Path) -> R<()> {
    plain("asset", &which.filename)?;
    download(
        &format!("{}/assets/{}", version_path(of)?, which.filename),
        &which.sha256,
        dest,
        file_limit(&library_of(of, which), which.size, MAX_MODULE_FILE)?,
    )
}

/// A file from the website into `dest`, and nothing left there unless it is
/// the file the website described. That is a check of the download, not of
/// the file: a website that lies about one lies about both, and what is
/// trusted is the signature, checked by the caller.
fn download(path: &str, sha256: &str, dest: &Path, limit: http::Limit) -> R<()> {
    ask(
        &format!("{}{path}", base()?),
        Wait::Yes,
        None,
        Some(Download { dest, limit }),
    )?;
    let got = file_sha256(dest).map_err(|e| WebError::Unavailable(format!("reading the download: {e}")))?;
    if !got.eq_ignore_ascii_case(sha256.trim()) {
        let _ = std::fs::remove_file(dest);
        return Err(WebError::Unavailable("a download is not the file it was said to be".into()));
    }
    Ok(())
}

fn file_sha256(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher)?;
    Ok(format!("{:x}", hasher.finalize()))
}

/// Standard base64, padded or not, line breaks allowed. `None` if it is not.
fn unbase64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut bits, mut held) = (0u32, 0u8);
    for c in text.bytes().filter(|c| !c.is_ascii_whitespace()) {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => return None,
        };
        bits = (bits << 6) | u32::from(v);
        held += 6;
        if held >= 8 {
            held -= 8;
            out.push((bits >> held) as u8);
            bits &= (1 << held) - 1;
        }
    }
    (!out.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_reads_what_it_should_and_nothing_else() {
        assert_eq!(unbase64("aGVsbG8=").as_deref(), Some(&b"hello"[..]));
        assert_eq!(unbase64("aGVsbG8").as_deref(), Some(&b"hello"[..]));
        assert_eq!(unbase64("aGVs\nbG8h\n").as_deref(), Some(&b"hello!"[..]));
        assert_eq!(unbase64("/+8=").as_deref(), Some(&[0xff, 0xef][..]));
        assert_eq!(unbase64("not base64!"), None);
        assert_eq!(unbase64(""), None);
    }

    #[test]
    fn only_plain_names_go_into_an_address() {
        for ok in ["sysinfo", "1.2.3", "latest", "eml_analyzer-linux-x86_64.so", "a+b"] {
            assert!(plain("module", ok).is_ok(), "{ok}");
        }
        for bad in ["", ".", "..", "a/b", "../x", "a b", "a?b=c", "a%2fb", "https://x"] {
            assert!(matches!(plain("module", bad), Err(WebError::Missing { .. })), "{bad}");
        }
    }
}
