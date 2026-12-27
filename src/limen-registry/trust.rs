//! The trust store — `~/.limen/trust.json`.
//!
//! Downloading and running third-party modules that can execute scripts across a
//! fleet is a real supply-chain surface. The trust store records an explicit
//! operator approval per module, **pinned to a content digest**: if the module's
//! files later change, its recorded approval no longer matches and it counts as
//! untrusted again (trust-on-first-use, revoked on change).

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// The approvals the user gave.
///
/// A module is on record under what it goes by
/// ([`crate::LockEntry::id`]): the team's and the user's own under the name
/// alone, as they always were, and an organization's under owner and name —
/// `org1/sysinfo`. Approving one of two modules called `sysinfo` says
/// nothing of the other.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TrustStore {
    /// module name -> approved `sha256:` digest: the approval given last.
    #[serde(default)]
    approvals: BTreeMap<String, String>,
    /// module name -> version -> approved digest. One approval a version, so
    /// that going from one installed version to another and back asks
    /// nothing again. A Limen from before versions were kept side by side
    /// reads `approvals` alone, which is still written.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    versions: BTreeMap<String, BTreeMap<String, String>>,
}

impl TrustStore {
    fn path(home: &Path) -> std::path::PathBuf {
        home.join("trust.json")
    }

    pub fn load(home: &Path) -> Result<Self> {
        let path = Self::path(home);
        if !path.exists() {
            return Ok(Self::default());
        }
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))
    }

    pub fn save(&self, home: &Path) -> Result<()> {
        let path = Self::path(home);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }
        let text = serde_json::to_string_pretty(self)?;
        std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))
    }

    /// True if `name` is approved at exactly `digest` — whichever of its
    /// versions those files are.
    pub fn is_trusted(&self, name: &str, digest: &str) -> bool {
        self.approvals.get(name).map(String::as_str) == Some(digest)
            || self
                .versions
                .get(name)
                .is_some_and(|of| of.values().any(|approved| approved == digest))
    }

    /// Approve `name` at `digest` (replacing any prior approval).
    pub fn approve(&mut self, name: &str, digest: &str) {
        self.approvals.insert(name.to_string(), digest.to_string());
    }

    /// Approve `version` of `name` at `digest`. The approvals of its other
    /// versions stand.
    pub fn approve_version(&mut self, name: &str, version: &str, digest: &str) {
        self.approve(name, digest);
        self.versions
            .entry(name.to_string())
            .or_default()
            .insert(version.to_string(), digest.to_string());
    }

    /// Revoke approval, of every version; returns whether there was any.
    pub fn revoke(&mut self, name: &str) -> bool {
        let one = self.approvals.remove(name).is_some();
        let more = self.versions.remove(name).is_some();
        one || more
    }

    pub fn approvals(&self) -> &BTreeMap<String, String> {
        &self.approvals
    }
}
