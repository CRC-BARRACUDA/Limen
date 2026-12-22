//! Which module digests the user has vouched for.

use limen_registry::*;

#[test]
fn approval_is_pinned_to_digest() {
    let mut trust = TrustStore::default();
    assert!(!trust.is_trusted("crowdstrike", "sha256:aaa"));

    trust.approve("crowdstrike", "sha256:aaa");
    assert!(trust.is_trusted("crowdstrike", "sha256:aaa"));
    // A changed digest invalidates the approval (trust revoked on change).
    assert!(!trust.is_trusted("crowdstrike", "sha256:bbb"));

    assert!(trust.revoke("crowdstrike"));
    assert!(!trust.is_trusted("crowdstrike", "sha256:aaa"));
    assert!(!trust.revoke("crowdstrike"));
}

/// Versions are kept side by side, and each has its own approval: going
/// from one to the other and back asks nothing again.
#[test]
fn each_version_has_its_own_approval() {
    let mut trust = TrustStore::default();
    trust.approve_version("crowdstrike", "0.3.0", "sha256:aaa");
    trust.approve_version("crowdstrike", "0.4.0", "sha256:bbb");
    assert!(
        trust.is_trusted("crowdstrike", "sha256:aaa"),
        "the older version's approval stands"
    );
    assert!(trust.is_trusted("crowdstrike", "sha256:bbb"));
    assert!(!trust.is_trusted("crowdstrike", "sha256:ccc"));
    assert!(
        !trust.is_trusted("other", "sha256:aaa"),
        "an approval is of one module"
    );

    // Through the file, and beside what 0.36.0 keeps there.
    let home = std::env::temp_dir().join(format!("limen-trust-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    trust.save(&home).unwrap();
    let back = TrustStore::load(&home).unwrap();
    assert!(
        back.is_trusted("crowdstrike", "sha256:aaa")
            && back.is_trusted("crowdstrike", "sha256:bbb")
    );
    assert_eq!(
        back.approvals().get("crowdstrike").map(String::as_str),
        Some("sha256:bbb"),
        "the last one, as before"
    );

    // A file from 0.36.0 — approvals by name alone — reads as it did.
    std::fs::write(
        home.join("trust.json"),
        r#"{"approvals":{"loki":"sha256:ddd"}}"#,
    )
    .unwrap();
    let old = TrustStore::load(&home).unwrap();
    assert!(old.is_trusted("loki", "sha256:ddd") && !old.is_trusted("loki", "sha256:eee"));

    // Revoked: every version.
    let mut trust = back;
    assert!(trust.revoke("crowdstrike"));
    assert!(
        !trust.is_trusted("crowdstrike", "sha256:aaa")
            && !trust.is_trusted("crowdstrike", "sha256:bbb")
    );
    let _ = std::fs::remove_dir_all(&home);
}
