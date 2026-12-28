//! Who holds a capability among the organizations' modules that provide
//! it, in each workspace ("no workspace" is one more).
//!
//! Two organizations' modules may provide one capability, and only one
//! module provides a capability at a time. Which one is never decided by
//! the alphabet or by what was installed last: the first of them to
//! provide it in a workspace **holds** it there, and that is kept in
//! `holders.json` in Limen's home. Neither an install nor an update moves
//! a capability from one organization's module to another's — an update
//! that makes a module declare a capability another holds takes nothing.
//! Only the user moves it, with `limen-cli prefer` or the button in the
//! window.
//!
//! What runs, in order: the module the user chose; with no choice, the
//! user's own copy, then the team's module, then the holder.
//!
//! * The holder is installed and not loaded (its version was revoked):
//!   the capability does not pass to another by itself, and a call says
//!   who holds it, why it is not loaded, and how to choose.
//! * The holder is removed, or its version here no longer provides the
//!   capability: if one other module provides it, that one holds it from
//!   then on, and Limen says so; if several do, none runs until the user
//!   chooses.
//! * Nothing on record and several provide it: none runs until the user
//!   chooses.

use std::collections::BTreeMap;
use std::path::Path;

use limen_host::Held;
use serde::{Deserialize, Serialize};

const FILE: &str = "holders.json";

/// The record: workspace (its id; empty for no workspace) → capability →
/// the module that holds it, by what it goes by (`org1/sysinfo`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Holders {
    #[serde(default)]
    pub workspaces: BTreeMap<String, BTreeMap<String, String>>,
}

impl Holders {
    /// As it is on the disk; nothing held when there is no record, or it
    /// cannot be read.
    pub fn load(home: &Path) -> Holders {
        std::fs::read_to_string(home.join(FILE))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Written whole or not at all. A home that cannot be written to keeps
    /// the record it had: what is decided is decided again the next time.
    pub fn save(&self, home: &Path) -> std::io::Result<()> {
        let text = serde_json::to_string_pretty(self).unwrap_or_default();
        let part = home.join(format!(".{FILE}.{}.part", std::process::id()));
        std::fs::write(&part, text)?;
        std::fs::rename(&part, home.join(FILE)).inspect_err(|_| {
            let _ = std::fs::remove_file(&part);
        })
    }

    /// What is held in `workspace`.
    pub fn of(&self, workspace: Option<&str>) -> BTreeMap<String, String> {
        self.workspaces
            .get(workspace.unwrap_or_default())
            .cloned()
            .unwrap_or_default()
    }

    /// Put what is held in `workspace`; nothing held there is no entry.
    pub fn set(&mut self, workspace: Option<&str>, held: BTreeMap<String, String>) {
        let id = workspace.unwrap_or_default().to_string();
        match held.is_empty() {
            true => self.workspaces.remove(&id),
            false => self.workspaces.insert(id, held),
        };
    }
}

/// An organization's module that is loaded: what it goes by, and the
/// capabilities it provides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provider {
    pub module: String,
    pub capabilities: Vec<String>,
}

/// A holder that is installed here and is not among the modules loaded:
/// why, and what its version here provides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotLoaded {
    pub why: String,
    pub capabilities: Vec<String>,
}

/// Decide who holds each capability the organizations' modules loaded
/// here provide. `held`: what is on record for this workspace, changed in
/// place. `theirs`: those modules. `chosen`: the user's own choices,
/// capability → module. `not_loaded`: asked of a holder that is not among
/// `theirs` — `None` when it is not installed here any more.
///
/// The answer is for [`limen_host::Host::load_held`]; the lines say what
/// changed hands, and why.
pub fn decide(
    held: &mut BTreeMap<String, String>,
    theirs: &[Provider],
    chosen: &BTreeMap<String, String>,
    not_loaded: &dyn Fn(&str) -> Option<NotLoaded>,
) -> (BTreeMap<String, Held>, Vec<String>) {
    let mut providers: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for provider in theirs {
        for capability in &provider.capabilities {
            providers
                .entry(capability.as_str())
                .or_default()
                .push(provider.module.as_str());
        }
    }
    let mut capabilities: Vec<String> = providers.keys().map(|c| c.to_string()).collect();
    capabilities.extend(held.keys().cloned());
    capabilities.sort();
    capabilities.dedup();

    let mut answer = BTreeMap::new();
    let mut said = Vec::new();
    for capability in capabilities {
        let modules = providers
            .get(capability.as_str())
            .cloned()
            .unwrap_or_default();
        // The user's choice among them moves it, and is who holds it.
        if let Some(module) = chosen.get(&capability)
            && modules.contains(&module.as_str())
        {
            held.insert(capability.clone(), module.clone());
            answer.insert(capability, Held::By(module.clone()));
            continue;
        }
        let holder = held.get(&capability).cloned();
        let now = match holder {
            Some(holder) if modules.contains(&holder.as_str()) => Some(Held::By(holder)),
            Some(holder) => match not_loaded(&holder) {
                Some(there) if there.capabilities.contains(&capability) => Some(Held::NotLoaded {
                    holder,
                    why: there.why,
                }),
                // Removed, or its version here no longer provides it.
                _ => match modules.as_slice() {
                    [] => {
                        held.remove(&capability);
                        None
                    }
                    [one] => {
                        said.push(format!(
                            "{capability}: {one} holds it from now on: {holder} is no longer \
                             installed here, or no longer provides it"
                        ));
                        held.insert(capability.clone(), one.to_string());
                        Some(Held::By(one.to_string()))
                    }
                    several => {
                        said.push(format!(
                            "{capability}: {holder} is no longer installed here, or no longer \
                             provides it, and {} provide it: none runs until you choose one",
                            several.join(", ")
                        ));
                        held.remove(&capability);
                        Some(Held::Nobody)
                    }
                },
            },
            None => match modules.as_slice() {
                [] => None,
                // The first to provide it here holds it.
                [one] => {
                    held.insert(capability.clone(), one.to_string());
                    Some(Held::By(one.to_string()))
                }
                _ => Some(Held::Nobody),
            },
        };
        if let Some(now) = now {
            answer.insert(capability, now);
        }
    }
    (answer, said)
}
