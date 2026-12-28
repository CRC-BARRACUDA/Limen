//! Versions that were revoked, and what the user said of each.
//!
//! A version that was published can be taken back: by the platform, with a
//! reason, or because the key that signed it was marked compromised by its
//! publisher. Limen learns of it from the website's lists at its check, and
//! from nothing else. From then on that version is **installed, not
//! loaded**: its files stay where they are, and no workspace runs it —
//! until the user says to keep it. Nothing is removed without them.
//!
//! What Limen knows is kept here, in `revocations.json` in its home, so
//! that a module that was stopped stays stopped at the next start with no
//! request made, and with the website off. A version with no line here is
//! not stopped by anything.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

const FILE: &str = "revocations.json";

/// Revoked by the platform: [`Revoked::reason`].
pub const REVOKED: &str = "revoked";
/// Withdrawn because the key that signed it was compromised.
pub const KEY_COMPROMISED: &str = "key_compromised";

/// What the user said of a revoked version. Said once, for every
/// workspace that runs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Choice {
    /// It runs, marked as revoked.
    Keep,
    /// It stays installed and is not loaded, until a newer version that
    /// is not revoked is installed.
    Wait,
    /// It was rolled back where an earlier version could be had. Where
    /// none could, it is not loaded, and rolling back is offered there.
    RollBack,
}

/// One revoked version that is installed here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revoked {
    /// What the module goes by: `sysinfo`, `org1/sysinfo`.
    pub module: String,
    pub version: String,
    /// `platform` or `publisher`.
    #[serde(default)]
    pub by: String,
    /// [`REVOKED`] or [`KEY_COMPROMISED`].
    #[serde(default)]
    pub reason: String,
    /// The platform's words, when it gave any.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// When, as the website says it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub at: String,
    /// The lists it was on: `public`, `workspace:<id>`, `keys:<id>`. It is
    /// undone only by those lists, read again without it.
    #[serde(default)]
    pub from: Vec<String>,
    /// What the user said; `None` until they do — and until then it is
    /// not loaded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice: Option<Choice>,
    /// The revocation was undone after the user had the module disabled:
    /// it is not turned on by itself, it is offered again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub undone: bool,
}

impl Revoked {
    /// Whether it keeps the version from being loaded: everything but
    /// the user's "keep".
    pub fn stops(&self) -> bool {
        self.choice != Some(Choice::Keep)
    }

    /// Whether the user is still to be asked about it.
    pub fn unanswered(&self) -> bool {
        self.choice.is_none() && !self.undone
    }

    /// Why, in a few words, for a line of a list or of the log.
    pub fn why(&self) -> String {
        let why = match (self.undone, self.reason.as_str()) {
            (true, _) => "it was revoked, and no longer is; it is still turned off".to_string(),
            (_, KEY_COMPROMISED) => "the key that signed it was compromised".to_string(),
            _ => "it was revoked".to_string(),
        };
        match self.note.trim() {
            "" => why,
            note => format!("{why}: {note}"),
        }
    }
}

/// The record.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revocations {
    #[serde(default)]
    pub revoked: Vec<Revoked>,
    /// The lists that could not be read at the last check (`public`,
    /// `workspace:<id>`, `keys:<id>`). While there is one, a version the
    /// website no longer offers may have been revoked, and nobody could
    /// say so: nothing is concluded of it — not that it was taken back
    /// from this user either.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_read: Vec<String>,
}

impl Revocations {
    fn path(home: &Path) -> PathBuf {
        home.join(FILE)
    }

    /// The record in `home`; empty when there is none. One that cannot be
    /// read is an error: it is not taken for "nothing was revoked" and
    /// written over.
    pub fn load(home: &Path) -> Result<Self> {
        let path = Self::path(home);
        if !path.exists() {
            return Ok(Self::default());
        }
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))
    }

    /// Write it to `home`, whole or not at all.
    pub fn save(&self, home: &Path) -> Result<()> {
        let path = Self::path(home);
        std::fs::create_dir_all(home).with_context(|| format!("creating {}", home.display()))?;
        let part = path.with_extension("json.part");
        std::fs::write(&part, serde_json::to_string_pretty(self)?)
            .and_then(|()| std::fs::rename(&part, &path))
            .with_context(|| format!("writing {}", path.display()))
    }

    /// What is known of the version `version` of the module that goes by
    /// `module`.
    pub fn of(&self, module: &str, version: &str) -> Option<&Revoked> {
        self.revoked
            .iter()
            .find(|r| r.module == module && r.version == version)
    }

    pub fn of_mut(&mut self, module: &str, version: &str) -> Option<&mut Revoked> {
        self.revoked
            .iter_mut()
            .find(|r| r.module == module && r.version == version)
    }

    /// The line that keeps that version from being loaded, if one does.
    pub fn stops(&self, module: &str, version: &str) -> Option<&Revoked> {
        self.of(module, version).filter(|r| r.stops())
    }

    /// Forget that version. Whether there was a line of it.
    pub fn forget(&mut self, module: &str, version: &str) -> bool {
        let had = self.revoked.len();
        self.revoked
            .retain(|r| !(r.module == module && r.version == version));
        self.revoked.len() != had
    }
}
