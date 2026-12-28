//! Nothing the website sends is taken without end: an answer is at most
//! 16 MB, a file at most what the website stated for it and never more than
//! Limen's own cap — whether the website says how much is coming or does
//! not. Past the limit it is stopped, nothing of it is kept, nothing
//! installed changes, and the limit is named.

mod support;

use limen_registry::website::{self, LimenAsset, Member, Version, Wait};
use limen_registry::*;
use std::sync::Arc;
use support::{Bearer, Reply, module, site, team_keys, tmp};

const MB: usize = 1024 * 1024;

/// The two ways an answer comes: saying how long it is, and not.
fn each_way(body: Vec<u8>) -> [(&'static str, Reply); 2] {
    [
        ("with Content-Length", Reply::new(200, body.clone())),
        ("without Content-Length", Reply::new(200, body).unsized_()),
    ]
}

fn too_large<T: std::fmt::Debug>(answer: Result<T, WebError>, how: &str) -> String {
    match answer {
        Err(WebError::TooLarge(why)) => why,
        other => panic!("{how}: not stopped: {other:?}"),
    }
}

/// An answer that is read into memory — here the catalogue, and a
/// workspace's, asked with the sign-in — is at most 16 MB.
#[test]
fn an_answer_is_at_most_16_mb() {
    let (_held, web) = site();
    let home = tmp("limits-answer");
    set_registry_cache_dir(home.clone());
    web.open_to_anybody();
    // A list that is one long name: more than may be read.
    let mut long = br#"{"modules":[{"name":""#.to_vec();
    long.resize(16 * MB + 1024, b'a');
    for (how, reply) in each_way(long.clone()) {
        web.say("/site/api/v1/modules", vec![reply.clone()]);
        let why = too_large(website::catalogue(Wait::No), how);
        assert!(
            why.contains("/site/api/v1/modules sent more than the 16 MB an answer may be"),
            "{how}: {why}"
        );
        // The same of what only a member is shown.
        web.say("/site/api/v1/workspaces/id-lim/modules", vec![reply]);
        let who = Bearer("member-token");
        let member = Member {
            workspace: "id-lim",
            who: &who,
        };
        match website::catalogue_in(&member) {
            Err(website::MemberError::Web(WebError::TooLarge(why))) => assert!(
                why.contains("sent more than the 16 MB an answer may be"),
                "{how}: {why}"
            ),
            other => panic!("{how}: not stopped: {:?}", other.map(|all| all.len())),
        }
    }
    // What it says in full, once.
    web.say("/site/api/v1/modules", vec![Reply::new(200, long)]);
    let said = website::catalogue(Wait::No).unwrap_err().to_string();
    assert!(
        said.starts_with("the website sent too much: ")
            && said.ends_with("It was stopped there, and nothing of it was kept"),
        "{said}"
    );
    // One that is within it is read.
    web.catalogue(&[("lim-a", "", "1.0.0")]);
    assert_eq!(website::catalogue(Wait::No).unwrap().len(), 1);
}

fn version(name: &str, size: usize, sha256: &str) -> Version {
    serde_json::from_value(serde_json::json!({
        "name": name,
        "owner": { "kind": "team", "slug": "barracuda", "name": "Barracuda" },
        "version": "1.0.0",
        "source": { "size": size, "sha256": sha256 },
    }))
    .unwrap()
}

const SOURCE: &str = "/site/api/v1/modules/barracuda/lim-file/versions/1.0.0/source";

/// A file is at most what the website stated for it: one byte more, and it
/// is stopped and nothing is left where it was to go.
#[test]
fn a_file_is_never_more_than_the_website_stated() {
    let (_held, web) = site();
    let dest = tmp("limits-file").join("source.tar.gz");
    let stated = 300 * 1024;
    // One byte more; and far more than what is held back while it comes.
    for extra in [1, 200 * 1024] {
        for (how, reply) in each_way(vec![7u8; stated + extra]) {
            web.say(SOURCE, vec![reply]);
            let of = version("lim-file", stated, &support::sha256(&vec![7u8; stated]));
            let why = too_large(website::source(&of, &dest), how);
            assert!(
                why.contains(&format!(
                    "sent more than the {stated} bytes the website stated for the source of \
                     lim-file 1.0.0"
                )),
                "{how}: {why}"
            );
            assert!(!dest.exists(), "{how}, {extra} more: a part of it was kept");
        }
    }
    // Exactly what was stated is the file.
    for (how, reply) in each_way(vec![7u8; stated]) {
        web.say(SOURCE, vec![reply]);
        let of = version("lim-file", stated, &support::sha256(&vec![7u8; stated]));
        website::source(&of, &dest).unwrap_or_else(|e| panic!("{how}: {e}"));
        assert_eq!(
            std::fs::metadata(&dest).unwrap().len(),
            stated as u64,
            "{how}"
        );
    }
}

/// Limen's own cap holds over what the website states: a file stated to be
/// larger is not asked for, and one whose size was not stated is stopped
/// at the cap.
#[test]
fn a_file_of_a_module_is_never_more_than_50_mb() {
    let (_held, web) = site();
    let dest = tmp("limits-cap").join("source.tar.gz");
    assert_eq!(website::MAX_MODULE_FILE, 50 * MB as u64);
    web.say(SOURCE, vec![Reply::new(200, "never sent")]);
    let before = web.asked("lim-file").len();
    let of = version("lim-file", 50 * MB + 1, "00");
    let why = too_large(website::source(&of, &dest), "stated");
    assert!(
        why.contains(&format!(
            "it states {} bytes for the source of lim-file 1.0.0, and Limen takes no more \
             than 50 MB for such a file: it was not asked for",
            50 * MB + 1
        )),
        "{why}"
    );
    assert_eq!(web.asked("lim-file").len(), before, "it was asked for");

    // Not stated: the cap alone, counted as it comes.
    for (how, reply) in each_way(vec![7u8; 50 * MB + 64 * 1024]) {
        web.say(SOURCE, vec![reply]);
        let of = version("lim-file", 0, "00");
        let why = too_large(website::source(&of, &dest), how);
        assert!(
            why.contains(
                "sent more than the 50 MB that Limen takes for the source of lim-file 1.0.0"
            ),
            "{how}: {why}"
        );
        assert!(!dest.exists(), "{how}: a part of it was kept");
    }
}

/// A build of Limen itself: the size stated for it, and 100 MB at most.
#[test]
fn a_build_of_limen_is_never_more_than_stated_nor_than_100_mb() {
    let (_held, web) = site();
    let dest = tmp("limits-limen").join("Limen.tar.gz");
    assert_eq!(website::MAX_LIMEN_FILE, 100 * MB as u64);
    let build = |size: usize| -> LimenAsset {
        serde_json::from_value(serde_json::json!({
            "filename": "Limen-9.9.9-linux-x86_64.tar.gz",
            "size": size,
            "sha256": support::sha256(&vec![7u8; 4096]),
        }))
        .unwrap()
    };
    let at = "/site/api/v1/limen/releases/9.9.9/assets/Limen-9.9.9-linux-x86_64.tar.gz";
    for (how, reply) in each_way(vec![7u8; 4097]) {
        web.say(at, vec![reply]);
        let why = too_large(website::limen_asset("9.9.9", &build(4096), &dest), how);
        assert!(
            why.contains(
                "sent more than the 4096 bytes the website stated for \
                 Limen-9.9.9-linux-x86_64.tar.gz of Limen 9.9.9"
            ),
            "{how}: {why}"
        );
        assert!(!dest.exists(), "{how}: a part of it was kept");
    }
    let before = web.asked("releases/9.9.9").len();
    let why = too_large(
        website::limen_asset("9.9.9", &build(100 * MB + 1), &dest),
        "stated",
    );
    assert!(
        why.contains("Limen takes no more than 100 MB for such a file: it was not asked for"),
        "{why}"
    );
    assert_eq!(
        web.asked("releases/9.9.9").len(),
        before,
        "it was asked for"
    );
    for (how, reply) in each_way(vec![7u8; 4096]) {
        web.say(at, vec![reply]);
        website::limen_asset("9.9.9", &build(4096), &dest).unwrap_or_else(|e| panic!("{how}: {e}"));
    }
}

/// An install or an update that is sent too much changes nothing that is
/// installed, leaves nothing behind, and says which limit it was — for
/// the team's module and for a workspace's own, fetched with the sign-in.
#[test]
fn too_much_sent_changes_nothing_installed() {
    let (_held, web) = site();
    let home = tmp("limits-install");
    set_registry_cache_dir(home.clone());
    web.open_to_anybody();
    web.revoked(&[]);
    let reg = Registry::new(&home).with_keys(team_keys());
    web.catalogue(&[("lim-mod", "", "1.0.0")]);
    web.release("lim-mod", "", "1.0.0", &module("lim-mod", "1.0.0"));
    let source =
        |version: &str| format!("/site/api/v1/modules/barracuda/lim-mod/versions/{version}/source");
    let nothing_left = |when: &str| {
        assert!(
            !home.join(".tmp").exists(),
            "{when}: something was left behind"
        );
    };

    // Nothing installed yet: nothing is, after it.
    for (how, reply) in each_way(vec![7u8; 400 * 1024]) {
        web.say(&source("1.0.0"), vec![reply]);
        let said = format!("{:#}", reg.add("lim-mod").unwrap_err());
        assert!(
            said.contains("the website sent too much")
                && said.contains("bytes the website stated for the source of lim-mod 1.0.0"),
            "{how}: {said}"
        );
        assert!(reg.list().unwrap().is_empty(), "{how}");
        assert!(!home.join("modules/barracuda/lim-mod").exists(), "{how}");
        nothing_left(how);
    }

    // Installed, and its update is sent too much: it stays as it was.
    web.release("lim-mod", "", "1.0.0", &module("lim-mod", "1.0.0"));
    reg.add("lim-mod").unwrap();
    let lock = std::fs::read(reg.lock_path()).unwrap();
    web.catalogue(&[("lim-mod", "", "1.1.0")]);
    web.release("lim-mod", "", "1.1.0", &module("lim-mod", "1.1.0"));
    for (how, reply) in each_way(vec![7u8; 400 * 1024]) {
        web.say(&source("1.1.0"), vec![reply]);
        let report = reg.update(Some("lim-mod")).unwrap();
        assert!(report.installed.is_empty(), "{how}");
        let said = format!("{:#}", report.refused[0].1);
        assert!(
            said.contains("bytes the website stated for the source of lim-mod 1.1.0"),
            "{how}: {said}"
        );
        assert_eq!(std::fs::read(reg.lock_path()).unwrap(), lock, "{how}");
        assert_eq!(reg.verify().unwrap()[0].status, VerifyStatus::Ok, "{how}");
        assert!(
            !home.join("modules/barracuda/lim-mod/1.1.0").exists(),
            "{how}"
        );
        assert_eq!(
            loadable(&home, None).dirs,
            [home.join("modules/barracuda/lim-mod/1.0.0")],
            "{how}"
        );
        nothing_left(how);
    }

    // A workspace's own module, fetched with the sign-in.
    let org1 = support::Org::new("org1", "Org One");
    let key = limen_sign::testing::Signer::new("org1");
    web.keys_of(&org1, &[(&key, "active")]);
    web.revoked_in("id-lim", &[]);
    let tree = tmp("limits-own");
    support::copy(&module("lim-own", "0.1.0"), &tree);
    let signature = support::signed_as(&key, "org1", &tree);
    web.publish_in(
        "id-lim",
        &org1,
        "lim-own",
        "0.1.0",
        &tree,
        Some(&signature),
        "private",
    );
    let member = Registry::new(&home)
        .with_keys(team_keys())
        .in_workspace("id-lim", Arc::new(Bearer("member-token")))
        .agreeing(Agreement {
            workspace_id: org1.id.clone(),
            fingerprints: vec![key.fingerprint.to_string()],
        });
    let own = "/site/api/v1/workspaces/id-lim/modules/org1/lim-own/versions/0.1.0/source";
    for (how, reply) in each_way(vec![7u8; 400 * 1024]) {
        web.say(own, vec![reply]);
        let said = format!("{:#}", member.add("org1/lim-own").unwrap_err());
        assert!(
            said.contains("the website sent too much")
                && said.contains("bytes the website stated for the source of lim-own 0.1.0"),
            "{how}: {said}"
        );
        assert!(!home.join("modules/org1").exists(), "{how}");
        assert_eq!(std::fs::read(reg.lock_path()).unwrap(), lock, "{how}");
        nothing_left(how);
    }
}
