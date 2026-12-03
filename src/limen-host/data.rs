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
    let plain = !who.is_empty()
        && who.len() <= 64
        && who.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        && who.chars().next().is_some_and(|c| c.is_ascii_alphanumeric());
    if !plain {
        return Err(RpcError::new(rpc::INVALID_REQUEST, format!("a module called {who:?} has no data folder")));
    }
    let dir = home.join("state").join("modules").join(who);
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

    #[test]
    fn a_name_that_is_not_a_folder_s_name_gets_none() {
        let home = home("names");
        for who in ["", "..", "../loki", "a/b", "a\\b", ".hidden", "name with spaces"] {
            assert_eq!(host_data_dir(&home, who).unwrap_err().code, rpc::INVALID_REQUEST, "{who:?}");
        }
        assert!(!home.join("state").exists(), "nothing was made");
    }
}
