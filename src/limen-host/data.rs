//! A folder of a module's own that outlives the module being updated:
//! `host.data_dir`.
//!
//! A module's directory is replaced whole when the module is updated — its
//! `tools/` too, on purpose, so a new version starts clean. That leaves a
//! module nowhere to keep what the *user* made: rules of their own, a list
//! they keep. This is that place: `state/modules/<name>` under Limen's own
//! folder, so it travels with a portable Limen and is not touched by an
//! update of the module.
//!
//! An organization's module goes by owner and name, `org1/sysinfo`, and its
//! folder is `state/organizations/<owner>/<name>`: beside `state/modules/`
//! and not in it, where a module that is itself called `org1` would have its
//! folder around it. No module's own name leads there.
//!
//! It is outside the module's directory, so nothing in it is part of the
//! digest the user trusted, and Limen never reads it. Whose folder it is comes
//! from who is calling, never from a name the module gives.

use std::path::Path;

use limen_proto::rpc::{self, RpcError};
use serde_json::{json, Value};

/// Answer `host.data_dir` for module `who`: its folder under `home`, made if
/// it is not there yet.
pub(crate) fn host_data_dir(home: &Path, who: &str) -> Result<Value, RpcError> {
    // A module's name is a folder's name here, and nothing else.
    let plain = |part: &str| {
        !part.is_empty()
            && part.len() <= 64
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
            && part
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric())
    };
    let dir = match who.split_once('/') {
        None if plain(who) => home.join("state").join("modules").join(who),
        // An organization's module: owner and name, each a folder's name.
        Some((owner, name)) if plain(owner) && plain(name) => home
            .join("state")
            .join("organizations")
            .join(owner)
            .join(name),
        _ => {
            return Err(RpcError::new(
                rpc::INVALID_REQUEST,
                format!("a module called {who:?} has no data folder"),
            ));
        }
    };
    std::fs::create_dir_all(&dir).map_err(|e| RpcError::new(rpc::INTERNAL_ERROR, format!("{}: {e}", dir.display())))?;
    Ok(json!(dir.to_string_lossy()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(test: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join("limen-host-tests").join(format!("data-{test}"));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_module_has_a_folder_of_its_own_and_it_is_made_on_asking() {
        let home = home("own");
        let mine = host_data_dir(&home, "eml-analyzer").unwrap();
        let mine = std::path::PathBuf::from(mine.as_str().unwrap());
        assert_eq!(mine, home.join("state").join("modules").join("eml-analyzer"));
        assert!(mine.is_dir());
        // Asked again, it is the same folder and what is in it is still there.
        std::fs::write(mine.join("kept.txt"), "mine").unwrap();
        assert_eq!(host_data_dir(&home, "eml-analyzer").unwrap().as_str().unwrap(), mine.to_string_lossy());
        assert!(mine.join("kept.txt").is_file());
        // Another module's is another folder.
        assert_ne!(host_data_dir(&home, "loki").unwrap().as_str().unwrap(), mine.to_string_lossy());
    }

    /// An organization's module has a folder no module's own name leads to:
    /// not the team's of that name, not another organization's, and not
    /// inside the folder of a module called as the organization is.
    #[test]
    fn an_organizations_module_has_a_folder_no_plain_name_can_take() {
        let home = home("owned");
        let of = |who: &str| {
            std::path::PathBuf::from(host_data_dir(&home, who).unwrap().as_str().unwrap())
        };
        let teams = of("sysinfo");
        let org1 = of("org1/sysinfo");
        let org2 = of("org2/sysinfo");
        let called_org1 = of("org1");
        assert_eq!(teams, home.join("state/modules/sysinfo"));
        assert_eq!(org1, home.join("state/organizations/org1/sysinfo"));
        assert_eq!(org2, home.join("state/organizations/org2/sysinfo"));
        assert_eq!(called_org1, home.join("state/modules/org1"));
        for (a, b) in [(&teams, &org1), (&org1, &org2), (&called_org1, &org1)] {
            assert!(!a.starts_with(b) && !b.starts_with(a), "{a:?} and {b:?}");
        }
        // What one keeps the others do not see.
        std::fs::write(org1.join("kept.txt"), "org1's").unwrap();
        assert!(!teams.join("kept.txt").exists() && !org2.join("kept.txt").exists());
        // Nothing but one owner and one name.
        for who in [
            "org1/",
            "/sysinfo",
            "org1/../sysinfo",
            "org1/a/b",
            "../org1/x",
            "org1/.x",
            "org 1/x",
        ] {
            assert_eq!(
                host_data_dir(&home, who).unwrap_err().code,
                rpc::INVALID_REQUEST,
                "{who:?}"
            );
        }
        assert!(!home.join("state/organizations/org1/a").exists());
    }

    #[test]
    fn a_name_that_is_not_a_folder_s_name_gets_none() {
        let home = home("names");
        for who in [
            "",
            "..",
            "../loki",
            "a/b/c",
            "a\\b",
            ".hidden",
            "name with spaces",
        ] {
            assert_eq!(
                host_data_dir(&home, who).unwrap_err().code,
                rpc::INVALID_REQUEST,
                "{who:?}"
            );
        }
        assert!(!home.join("state").exists(), "nothing was made");
    }
}
