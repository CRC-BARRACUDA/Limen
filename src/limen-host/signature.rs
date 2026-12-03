//! Whether a file a module fetched was signed by the team:
//! `host.verify_team_signature`.
//!
//! A module that takes its data from a release — rules, lists, a database —
//! has to know the release is the team's before it uses it. The team's keys
//! are built into Limen (`limen-sign`), and this is how a module asks them:
//! here is a file, here is its detached signature. A module keeps no key of
//! its own, so there is one list of trusted keys, and it changes in one place.
//!
//! Nothing is asked of the user and nothing is written; any module may call
//! it. The answer is the verdict — `valid` and by whom, or why not.

use std::path::Path;
use std::time::UNIX_EPOCH;

use limen_proto::rpc::{self, RpcError};
use limen_sign::{Keyring, Verdict};
use serde_json::{json, Value};

use crate::Logger;

/// The most that is read to be checked: a release's file, and a signature.
const MAX_FILE: u64 = 256 * 1024 * 1024;
const MAX_SIGNATURE: u64 = 1024 * 1024;

fn read(path: &str, what: &str, most: u64) -> Result<Vec<u8>, RpcError> {
    if path.is_empty() {
        return Err(RpcError::new(rpc::INVALID_PARAMS, format!("which {what}")));
    }
    let size = std::fs::metadata(Path::new(path))
        .map_err(|e| RpcError::new(rpc::INVALID_PARAMS, format!("{path}: {e}")))?
        .len();
    if size > most {
        return Err(RpcError::new(rpc::INVALID_PARAMS, format!("{path}: too large to check ({size} bytes)")));
    }
    std::fs::read(path).map_err(|e| RpcError::new(rpc::INVALID_PARAMS, format!("{path}: {e}")))
}

/// Answer `host.verify_team_signature` for module `who`.
pub(crate) fn host_verify(params: Value, log: &Logger, who: &str) -> Result<Value, RpcError> {
    verify_with(Keyring::team(), params, log, who)
}

fn verify_with(keys: &Keyring, params: Value, log: &Logger, who: &str) -> Result<Value, RpcError> {
    let text = |key: &str| params.get(key).and_then(Value::as_str).unwrap_or_default();
    let path = text("path");
    let content = read(path, "file: `path`", MAX_FILE)?;
    let signature = read(text("signature"), "signature: `signature`", MAX_SIGNATURE)?;
    let refused = |verdict: &str, reason: String| {
        log(&format!("[sign] {who}: {path} is not the team's: {reason}"));
        Ok(json!({ "verdict": verdict, "reason": reason }))
    };
    match keys.verify(&content, Some(&signature)) {
        Verdict::Valid(signer) => {
            log(&format!("[sign] {who}: {path} is signed by {}", signer.name));
            Ok(json!({
                "verdict": "valid",
                "name": signer.name,
                "fingerprint": signer.fingerprint,
                "signed_at": signer.signed_at.and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs()),
                "retired": signer.retired,
            }))
        }
        Verdict::Unsigned => refused("unsigned", "there is no signature".into()),
        Verdict::UnknownSigner { key } => refused("unknown_signer", format!("signed by an unknown key, {key}")),
        Verdict::Bad(why) => refused("bad", why),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use limen_sign::{KeyStatus, TrustedKey};
    use std::sync::{Arc, Mutex};

    /// The throwaway keys and signatures `limen-sign` is tested with.
    fn fixture(name: &str) -> String {
        format!("{}/../limen-sign/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))
    }

    /// Trusting `new` — not `stranger`.
    fn ring() -> Keyring {
        let all = std::fs::read_to_string(fixture("fingerprints.txt")).unwrap();
        let line = all.lines().find(|l| l.starts_with("new")).unwrap();
        let fingerprint: &'static str = Box::leak(line.split_whitespace().nth(1).unwrap().to_string().into_boxed_str());
        let armored: &'static str = Box::leak(std::fs::read_to_string(fixture("key.new.asc")).unwrap().into_boxed_str());
        Keyring::from_keys(&[TrustedKey { name: "new", fingerprint, armored, status: KeyStatus::Active }]).unwrap()
    }

    fn logged() -> (Logger, Arc<Mutex<Vec<String>>>) {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let l = lines.clone();
        (Arc::new(move |s: &str| l.lock().unwrap().push(s.to_string())), lines)
    }

    fn asked(file: &str, signature: &str) -> Result<Value, RpcError> {
        let (log, _) = logged();
        verify_with(&ring(), json!({ "path": file, "signature": signature }), &log, "rules")
    }

    #[test]
    fn a_file_the_team_signed_is_said_to_be_theirs() {
        let (log, lines) = logged();
        let params = json!({ "path": fixture("release.txt"), "signature": fixture("release.new.asc") });
        let v = verify_with(&ring(), params, &log, "rules").unwrap();
        assert_eq!(v["verdict"], json!("valid"));
        assert_eq!(v["name"], json!("new"));
        assert_eq!(v["fingerprint"].as_str().unwrap().len(), 40);
        assert!(v["signed_at"].as_u64().unwrap() > 0);
        assert_eq!(v["retired"], json!(false));
        assert!(lines.lock().unwrap()[0].contains("rules"), "the console says who asked");
        // A binary signature is one too.
        assert_eq!(asked(&fixture("release.txt"), &fixture("release.new.sig")).unwrap()["verdict"], json!("valid"));
    }

    #[test]
    fn anything_else_is_not_and_says_why() {
        // Signed, but by nobody the ring trusts.
        let v = asked(&fixture("release.txt"), &fixture("release.stranger.asc")).unwrap();
        assert_eq!(v["verdict"], json!("unknown_signer"));
        assert!(!v["reason"].as_str().unwrap().is_empty());
        // The team's signature, of another file.
        let v = asked(&fixture("key.new.asc"), &fixture("release.new.asc")).unwrap();
        assert_eq!(v["verdict"], json!("bad"));
        // Not a signature at all.
        let v = asked(&fixture("release.txt"), &fixture("release.txt")).unwrap();
        assert_eq!(v["verdict"], json!("bad"));
    }

    #[test]
    fn a_file_that_cannot_be_read_is_an_error_not_a_verdict() {
        let missing = asked("/nonexistent/rules.tar.gz", &fixture("release.new.asc")).unwrap_err();
        assert_eq!(missing.code, rpc::INVALID_PARAMS);
        assert!(missing.message.contains("/nonexistent/rules.tar.gz"));
        assert_eq!(asked("", &fixture("release.new.asc")).unwrap_err().code, rpc::INVALID_PARAMS);
        assert_eq!(asked(&fixture("release.txt"), "").unwrap_err().code, rpc::INVALID_PARAMS);
    }
}
