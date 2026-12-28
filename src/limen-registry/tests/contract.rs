//! The contract with the website: its answers, recorded from its own
//! handlers, are read here by Limen's own client.
//!
//! The answers are the files of `tests/contract/`: one for each request,
//! with the path, the status and the body as the website's handlers gave
//! them (`scripts/record-website-contract.sh`; which website they are from
//! is in `tests/contract/WEBSITE`). The names in them are made up — the
//! website's own tests' — and so are the keys and the tokens.
//!
//! It fails when either side changes a field the other needs: a field
//! Limen starts to need is not in the recorded answer, and a field the
//! website drops or renames is not there at the next recording. Every
//! field Limen reads is therefore asserted by its value, not left to a
//! default.

use std::path::{Path, PathBuf};

use limen_registry::website::{self, Asset, MemberError, Owner, SignedIn, Wait, WebError};
use limen_registry::{
    Agreement, KEY_COMPROMISED, Lockfile, REVOKED, Registry, set_registry_cache_dir, set_website,
};

#[path = "support/mod.rs"]
mod support;
use support::{Bearer, Fake, site, team_keys, tmp};

/// The workspace of the recording, and its member's token.
const RED: &str = "00000000-0000-4000-8000-00000000c001";
const TOKEN: &str = "user-at";

fn recorded() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/contract")
}

/// One recorded answer.
struct Answer {
    request: String,
    signed_in: bool,
    status: u16,
    body: Vec<u8>,
    said: serde_json::Value,
}

fn answer(name: &str) -> Answer {
    let path = recorded().join(format!("{name}.json"));
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e}: record the contract again", path.display()));
    let all: serde_json::Value = serde_json::from_str(&text).unwrap();
    let said = all["body"].clone();
    let body = if let Some(file) = all["body_file"].as_str() {
        std::fs::read(recorded().join(file)).unwrap()
    } else if let Some(text) = all["body_text"].as_str() {
        text.as_bytes().to_vec()
    } else {
        serde_json::to_vec(&said).unwrap()
    };
    Answer {
        request: all["request"].as_str().unwrap().to_string(),
        signed_in: all["signed_in"].as_bool().unwrap(),
        status: all["status"].as_u64().unwrap() as u16,
        body,
        said,
    }
}

/// The website answers the recorded request with the recorded answer.
fn serve(web: &Fake, name: &str) -> Answer {
    let it = answer(name);
    web.put(
        &format!("/contract{}", it.request),
        it.status,
        it.body.clone(),
    );
    it
}

/// The recorded answer `name`, given at the address of `at`'s request:
/// what the website says there another time.
fn serve_at(web: &Fake, name: &str, at: &str) -> Answer {
    let it = answer(name);
    let to = answer(at).request;
    web.put(&format!("/contract{to}"), it.status, it.body.clone());
    it
}

fn hex(text: &str, digits: usize) -> bool {
    text.len() == digits && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A timestamp as the website writes them: a date, `T`, a time, `Z`.
fn timestamp(text: &str) -> bool {
    text.len() >= 20 && text.as_bytes()[10] == b'T' && text.ends_with('Z')
}

fn workspace_owner(owner: &Owner) -> (&str, &str, &str, bool) {
    match owner {
        Owner::Workspace {
            id,
            slug,
            name,
            gone,
        } => (id, slug, name, *gone),
        other => panic!("not a workspace: {other:?}"),
    }
}

/// A corner of the fake website for the recording, and nothing kept from
/// another test.
fn contract(tag: &str) -> (std::sync::MutexGuard<'static, ()>, &'static Fake, PathBuf) {
    let (held, web) = site();
    let home = tmp(tag);
    set_registry_cache_dir(home.clone());
    set_website(Some(format!("{}/contract/api/v1", web.base)));
    web.open_to_anybody();
    (held, web, home)
}

/// The recording says which website it is from.
#[test]
fn the_recording_names_the_website_it_is_from() {
    let from = std::fs::read_to_string(recorded().join("WEBSITE")).unwrap();
    let commit = from
        .lines()
        .find_map(|l| l.strip_prefix("commit: "))
        .expect("the commit");
    assert!(hex(commit, 40), "{commit}");
    assert!(from.contains("recorded: 20"), "{from}");
    // Made-up names only: nothing of a real platform is in the files.
    for entry in std::fs::read_dir(recorded()).unwrap().flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "json") {
            let text = std::fs::read_to_string(&path).unwrap();
            for real in ["apt_", "barracuda-team.tech", "Bearer ey", "refresh_token"] {
                assert!(!text.contains(real), "{}: {real}", path.display());
            }
        }
    }
}

/// What anybody is shown: the catalogue, a module, a version, the revoked
/// versions, an organization's keys, Limen's releases.
#[test]
fn the_public_answers_are_read_by_the_client() {
    let (_held, web, _home) = contract("contract-public");

    // The catalogue: the team's module and an organization's.
    serve(web, "catalogue");
    let listed = website::catalogue(Wait::No).unwrap();
    assert_eq!(listed.len(), 2, "{listed:?}");
    let probe = listed.iter().find(|m| m.name == "probe").unwrap();
    assert_eq!(
        workspace_owner(&probe.owner),
        (RED, "red", "Red Team", false)
    );
    assert_eq!(probe.owner.slug(), Some("red"));
    assert_eq!(probe.version, "1.0.0");
    assert_eq!(probe.visibility, "public");
    assert_eq!(probe.language, "python");
    assert_eq!(probe.capabilities, ["script.run"]);
    let words = &probe.locales["en"];
    assert_eq!(words.title.as_deref(), Some("Script"));
    assert_eq!(words.description.as_deref(), Some("A script."));
    assert!(timestamp(&probe.published_at), "{}", probe.published_at);
    let sysinfo = listed.iter().find(|m| m.name == "sysinfo").unwrap();
    assert!(sysinfo.owner.is_team());
    assert_eq!(sysinfo.owner.slug(), Some(website::TEAM_SLUG));
    assert_eq!(sysinfo.version, "2.0.0");
    // The fields the website sends and Limen reads are all named as
    // Limen names them: nothing it reads was left to a default.
    let said = &answer("catalogue").said["modules"][0];
    for field in [
        "name",
        "owner",
        "version",
        "visibility",
        "language",
        "abi",
        "os",
        "tags",
        "capabilities",
        "locales",
        "platforms",
        "published_at",
    ] {
        assert!(!said[field].is_null(), "the catalogue has no {field}");
    }

    // A module: the team's, and an organization's.
    serve(web, "module-team");
    let module = website::module(website::TEAM_SLUG, "sysinfo", Wait::No).unwrap();
    assert_eq!(module.name, "sysinfo");
    assert!(module.owner.is_team());
    assert_eq!(module.latest.as_deref(), Some("2.0.0"));
    assert_eq!(module.versions.len(), 1, "the revoked 1.9.0 is not listed");
    assert_eq!(module.versions[0].version, "2.0.0");
    assert!(timestamp(&module.versions[0].published_at));
    serve(web, "module-organization");
    let module = website::module("red", "probe", Wait::No).unwrap();
    assert_eq!(
        workspace_owner(&module.owner),
        (RED, "red", "Red Team", false)
    );
    assert_eq!(module.latest.as_deref(), Some("1.0.0"));
    assert!(!answer("module-organization").said["repo"].is_null());

    // A version, by its number and as the latest.
    for (name, owner, module, asked, version) in [
        (
            "version-team",
            website::TEAM_SLUG,
            "sysinfo",
            "2.0.0",
            "2.0.0",
        ),
        (
            "version-team-latest",
            website::TEAM_SLUG,
            "sysinfo",
            "latest",
            "2.0.0",
        ),
        ("version-organization", "red", "probe", "1.0.0", "1.0.0"),
        (
            "version-organization-latest",
            "red",
            "probe",
            "latest",
            "1.0.0",
        ),
    ] {
        let recorded = serve(web, name);
        let found = website::version(owner, module, asked, Wait::No).unwrap();
        assert_eq!(found.name, module, "{name}");
        assert_eq!(found.owner.slug(), Some(owner), "{name}");
        assert_eq!(found.version, version, "{name}");
        assert_eq!(found.visibility, "public", "{name}");
        assert!(hex(&found.source.sha256, 64), "{name}");
        assert!(found.source.size > 0, "{name}");
        assert!(
            found.statement_signature().is_some_and(|s| s.len() > 64),
            "{name}: the signature over the statement"
        );
        assert!(timestamp(&found.published_at), "{name}");
        for field in [
            "visibility",
            "signature",
            "source",
            "assets",
            "published_at",
        ] {
            assert!(!recorded.said[field].is_null(), "{name} has no {field}");
        }
    }

    // The revoked versions: by the platform, with its words; and by a key
    // that was compromised.
    serve(web, "revocations");
    let revoked = website::revocations(Wait::No).unwrap();
    assert_eq!(revoked.len(), 3, "{revoked:?}");
    let of = |name: &str| revoked.iter().find(|r| r.name == name).unwrap();
    let probe = of("probe");
    assert_eq!(probe.owner.slug(), Some("red"));
    assert_eq!(
        (probe.version.as_str(), probe.by.as_str()),
        ("0.9.0", "platform")
    );
    assert_eq!(probe.reason, REVOKED);
    assert_eq!(probe.note, "It deletes files.");
    assert!(timestamp(&probe.at), "{}", probe.at);
    let sysinfo = of("sysinfo");
    assert!(sysinfo.owner.is_team());
    assert_eq!(
        (sysinfo.version.as_str(), sysinfo.reason.as_str()),
        ("1.9.0", REVOKED)
    );
    let tool = of("tool");
    assert_eq!(
        (tool.by.as_str(), tool.reason.as_str()),
        ("publisher", KEY_COMPROMISED)
    );
    assert_eq!(tool.note, "", "a compromised key has no words with it");

    // An organization's signing keys, as anybody is shown them.
    serve(web, "keys");
    let list = website::keys(RED, None, Wait::No).unwrap();
    assert_eq!(list.keys.len(), 2);
    let active = list.keys.iter().find(|k| k.state == "active").unwrap();
    assert!(active.verifies());
    assert!(hex(&active.fingerprint_hex().unwrap(), 40));
    assert_eq!(active.key_user_id, "Red Signer <red@example.test>");
    assert!(active.armored.contains("BEGIN PGP PUBLIC KEY BLOCK"));
    assert!(timestamp(&active.added_at));
    assert_eq!(active.revoked_at, None);
    let lost = list.keys.iter().find(|k| k.state == "compromised").unwrap();
    assert!(!lost.verifies());
    assert!(lost.revoked_at.as_deref().is_some_and(timestamp));

    // Limen's own releases.
    for (name, asked) in [
        ("limen-release-latest", "latest"),
        ("limen-release", "0.40.0"),
    ] {
        serve(web, name);
        let release = website::limen_release(asked, Wait::No).unwrap();
        assert_eq!(release.version, "0.40.0", "{name}");
        assert!(timestamp(&release.published_at), "{name}");
        assert_eq!(release.assets.len(), 2, "{name}");
        for asset in &release.assets {
            assert!(asset.filename.starts_with("Limen-0.40.0-"), "{name}");
            assert!(hex(&asset.sha256, 64) && asset.size > 0, "{name}");
            assert!(asset.file_signature().is_some(), "{name}: the file's");
            assert!(
                asset.statement_signature().is_some(),
                "{name}: the release statement's"
            );
        }
        assert!(!answer(name).said["notes"].is_null(), "{name} has no notes");
    }
}

/// What a member of a workspace is shown, asked with their token.
#[test]
fn the_members_answers_are_read_by_the_client() {
    let (_held, web, _home) = contract("contract-member");
    let who = Bearer(TOKEN);
    for name in [
        "workspaces",
        "member-catalogue",
        "member-module",
        "member-version",
        "member-version-latest",
        "member-revocations",
    ] {
        assert!(answer(name).signed_in, "{name} was asked with a token");
    }
    web.members_only("/contract/api/v1/workspaces", TOKEN);

    serve(web, "workspaces");
    let mine = website::workspaces(&who).unwrap();
    assert_eq!(mine.len(), 1);
    assert_eq!(
        (
            mine[0].id.as_str(),
            mine[0].slug.as_str(),
            mine[0].name.as_str(),
            mine[0].role.as_str()
        ),
        (RED, "red", "Red Team", "admin")
    );

    let member = website::Member {
        workspace: RED,
        who: &who,
    };
    serve(web, "member-catalogue");
    let listed = website::catalogue_in(&member).unwrap();
    let probe = listed.iter().find(|m| m.name == "probe").unwrap();
    assert_eq!(
        (probe.version.as_str(), probe.visibility.as_str()),
        ("1.1.0", "private")
    );
    assert_eq!(
        workspace_owner(&probe.owner),
        (RED, "red", "Red Team", false)
    );
    let teams = listed.iter().find(|m| m.name == "sysinfo").unwrap();
    assert!(teams.owner.is_team() && teams.visibility == "public");

    serve(web, "member-module");
    let module = website::module_in(&member, "red", "probe").unwrap();
    assert_eq!(module.latest.as_deref(), Some("1.1.0"));
    let versions: Vec<&str> = module.versions.iter().map(|v| v.version.as_str()).collect();
    assert!(
        versions.contains(&"1.1.0") && versions.contains(&"1.0.0"),
        "{versions:?}"
    );

    for (name, asked) in [
        ("member-version", "1.1.0"),
        ("member-version-latest", "latest"),
    ] {
        serve(web, name);
        let found = website::version_in(&member, "red", "probe", asked).unwrap();
        assert_eq!(found.version, "1.1.0", "{name}");
        assert_eq!(found.visibility, "private", "{name}");
        assert_eq!(found.owner.slug(), Some("red"), "{name}");
        assert!(found.statement_signature().is_some(), "{name}");
        assert!(hex(&found.source.sha256, 64), "{name}");
    }

    serve(web, "member-revocations");
    let revoked = website::revocations_in(RED, &who).unwrap();
    assert!(
        revoked
            .iter()
            .any(|r| r.name == "probe" && r.version == "0.9.0" && r.reason == REVOKED),
        "{revoked:?}"
    );

    serve(web, "member-keys");
    let list = website::keys(RED, Some(&who), Wait::No).unwrap();
    assert!(
        list.keys
            .iter()
            .any(|k| k.state == "active" && k.verifies())
    );
    web.open_to_anybody();
}

/// An API key in place of a sign-in: nothing renews it.
struct Key;

impl SignedIn for Key {
    fn token(&self) -> Result<String, MemberError> {
        Ok(TOKEN.to_string())
    }
    fn renewed(&self) -> Result<String, MemberError> {
        Err(MemberError::KeyRefused)
    }
    fn renews(&self) -> bool {
        false
    }
}

/// Each refusal Limen tells apart is the one the website gives.
#[test]
fn each_refusal_is_told_apart() {
    let (_held, web, home) = contract("contract-errors");
    let missing = |no: WebError| match no {
        WebError::Missing { code, description } => {
            assert!(!description.is_empty(), "{code} comes with words");
            code
        }
        other => panic!("not \"does not exist\": {other:?}"),
    };

    serve(web, "error-module-not-found");
    assert_eq!(
        missing(website::module("red", "nothing", Wait::No).unwrap_err()),
        "module_not_found"
    );
    for (name, owner, module, version) in [
        (
            "error-version-not-found",
            website::TEAM_SLUG,
            "sysinfo",
            "9.9.9",
        ),
        // A private version asked for as anybody asks, and a revoked
        // one: there is no such version, and no more is said.
        (
            "error-private-version-asked-publicly",
            "red",
            "probe",
            "1.1.0",
        ),
        ("error-revoked-version", "red", "probe", "0.9.0"),
    ] {
        serve(web, name);
        assert_eq!(
            missing(website::version(owner, module, version, Wait::No).unwrap_err()),
            "version_not_found",
            "{name}"
        );
    }

    serve(web, "error-asset-not-found");
    let version: website::Version = serde_json::from_value(answer("version-team").said).unwrap();
    let none = Asset {
        os: "linux".into(),
        arch: "x86_64".into(),
        filename: "none.so".into(),
        size: 0,
        sha256: "0".repeat(64),
        signature: None,
    };
    assert_eq!(
        missing(website::asset(&version, &none, &home.join("none.so")).unwrap_err()),
        "asset_not_found"
    );
    assert!(!home.join("none.so").exists());

    serve(web, "error-release-not-found");
    assert_eq!(
        missing(website::limen_release("9.9.9", Wait::No).unwrap_err()),
        "release_not_found"
    );

    // A `404` that is not the registry's: there is no registry there.
    // Not "no such module".
    let plain = serve_at(web, "error-not-a-registry-route", "catalogue");
    assert_eq!(plain.status, 404);
    match website::catalogue(Wait::No).unwrap_err() {
        WebError::Unavailable(why) => assert!(why.contains("no registry"), "{why}"),
        other => panic!("{other:?}"),
    }

    // No token, or one the website does not take: `401`. A sign-in is
    // renewed once and is then signed out; an API key is refused.
    for name in ["error-unauthorized", "error-unauthorized-bad-token"] {
        let it = serve_at(web, name, "workspaces");
        assert_eq!(it.status, 401, "{name}");
        assert_eq!(it.said["error"], "unauthorized", "{name}");
        assert_eq!(
            website::workspaces(&Bearer(TOKEN)),
            Err(MemberError::SignedOut),
            "{name}"
        );
        assert_eq!(
            website::workspaces(&Key),
            Err(MemberError::KeyRefused),
            "{name}"
        );
    }

    // Not a member of the workspace, or it is gone: access ended.
    serve(web, "error-workspace-not-found");
    let who = Bearer(TOKEN);
    let member = website::Member {
        workspace: RED,
        who: &who,
    };
    assert_eq!(
        website::catalogue_in(&member),
        Err(MemberError::AccessEnded)
    );
    // No such module for a member: that, and not the end of access.
    serve(web, "error-member-module-not-found");
    match website::module_in(&member, "red", "nothing") {
        Err(MemberError::Web(no)) => assert_eq!(missing(no), "module_not_found"),
        other => panic!("{other:?}"),
    }
    // The platform does not answer the website: an outage, which ends
    // nothing.
    let down = serve(web, "error-workspace-unavailable");
    assert_eq!(down.status, 503);
    match website::catalogue_in(&member) {
        Err(MemberError::Web(WebError::Unavailable(why))) => {
            assert!(why.contains("workspace_unavailable"), "{why}")
        }
        other => panic!("{other:?}"),
    }
}

/// An organization that no longer exists: its public module stays, and
/// the website says so of its owner.
#[test]
fn a_publisher_that_is_gone_is_said_to_be() {
    let (_held, web, _home) = contract("contract-gone");
    serve(web, "module-publisher-gone");
    let module = website::module("red", "probe", Wait::No).unwrap();
    assert_eq!(
        workspace_owner(&module.owner),
        (RED, "red", "Red Team", true)
    );
    serve(web, "catalogue-publisher-gone");
    let listed = website::catalogue(Wait::No).unwrap();
    let probe = listed.iter().find(|m| m.name == "probe").unwrap();
    assert!(workspace_owner(&probe.owner).3, "{:?}", probe.owner);
    let teams = listed.iter().find(|m| m.name == "sysinfo").unwrap();
    assert!(teams.owner.is_team());
}

/// The whole of it: the organization's module is installed from the
/// recorded answers — the version, the keys, the archive. The digest
/// Limen makes of the files is the one the website made, and the
/// signature the website passed on is good against the key it lists.
#[test]
fn a_module_is_installed_from_the_recorded_answers() {
    let (_held, web, home) = contract("contract-install");
    for name in [
        "catalogue",
        "module-organization",
        "version-organization",
        "version-organization-latest",
        "version-organization-source",
        "keys",
        "revocations",
    ] {
        serve(web, name);
    }
    let version = answer("version-organization");
    let signed_by = version.said["signed_by"].as_str().unwrap().to_string();
    assert!(hex(&signed_by, 40));
    let registry = Registry::new(&home)
        .with_keys(team_keys())
        .agreeing(Agreement {
            workspace_id: RED.to_string(),
            fingerprints: vec![signed_by.clone()],
        });
    let report = registry.add("red/probe").unwrap();
    assert_eq!(report.installed.len(), 1, "{:?}", report.notes);

    let lock = Lockfile::load(&home.join("limen.lock")).unwrap();
    let entry = lock.by_id("red/probe").expect("on record");
    assert_eq!(entry.version(), "1.0.0");
    let installed = &entry.installed[0];
    // The same digest of the same files, made by two programs.
    assert_eq!(
        Some(installed.digest.as_str()),
        version.said["digest"].as_str(),
        "Limen's digest of the files is not the website's"
    );
    assert_eq!(
        installed.fingerprint.to_uppercase(),
        signed_by.to_uppercase(),
        "signed by the key the website names"
    );
    assert!(home.join("modules/red/probe/1.0.0/limen.toml").is_file());
}
