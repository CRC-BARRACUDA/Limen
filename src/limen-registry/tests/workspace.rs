//! The modules of a workspace: what a member is shown, what somebody who is
//! not a member is not, and where the sign-in goes.

mod support;

use limen_registry::website::Member;
use limen_registry::*;
use limen_sign::testing::Signer;
use std::sync::Arc;
use support::{Bearer, Fake, Org, TEAM, copy, entry, module, signed_as, site, team_keys, tmp};

const DEV: &str = "id-dev";

/// A member's list has the team's modules, the organizations' public ones
/// and the workspace's private ones — each with whose it is, and the
/// private ones marked. Nobody else is shown the private ones, and what
/// the member was shown is not left on the disk.
#[test]
fn a_member_is_shown_the_workspaces_private_modules_and_nobody_else_is() {
    let (_held, web) = site();
    let home = tmp("ws-list");
    set_registry_cache_dir(home.clone());
    let org1 = Org::new("org1", "Org One");
    let nameless = Org::new("org2", "");
    web.catalogue(&[("sysinfo", "", "1.0.0")]);
    web.members_only("/site/api/v1/workspaces/", "member-token");
    web.listed_in(
        DEV,
        &[
            entry(TEAM, "sysinfo", "1.0.0", "public"),
            entry(&org1.owner(), "sysinfo", "0.9.0", "public"),
            entry(&org1.owner(), "secret-probe", "0.3.0", "private"),
            entry(&nameless.owner(), "tool", "2.0.0", "private"),
            entry(
                r#"{"kind":"guild","slug":"g","name":"G"}"#,
                "odd",
                "1.0.0",
                "public",
            ),
        ],
    );

    let member = Bearer("member-token");
    let asking = Member {
        workspace: DEV,
        who: &member,
    };
    let shown = list_modules_in(&asking).expect("listed");
    let names: Vec<&str> = shown.iter().map(|m| m.name.as_str()).collect();
    // By what each is installed by: an organization's by its full name.
    // An owner of a kind this Limen does not know is left out.
    assert_eq!(
        names,
        ["org1/secret-probe", "org1/sysinfo", "org2/tool", "sysinfo"]
    );
    let by = |name: &str| shown.iter().find(|m| m.name == name).unwrap();
    assert!(by("sysinfo").owner.is_none() && !by("sysinfo").private);
    let theirs = by("org1/sysinfo");
    assert_eq!(theirs.owner.as_ref().unwrap().name, "Org One");
    assert_eq!(theirs.owner.as_ref().unwrap().slug, "org1");
    assert!(!theirs.private, "a public version of an organization's");
    assert_eq!(theirs.version.as_deref(), Some("0.9.0"));
    assert!(by("org1/secret-probe").private);
    // One with no name is called by its short name.
    assert_eq!(by("org2/tool").owner.as_ref().unwrap().name, "org2");

    // It was asked with the sign-in, under the workspace and nowhere else.
    let with_token: Vec<String> = web
        .requests("")
        .into_iter()
        .filter(|head| head.contains("Authorization:"))
        .map(|head| head.lines().next().unwrap_or_default().to_string())
        .collect();
    // (The other tests of this file ask under workspaces too.)
    let list = format!("GET /site/api/v1/workspaces/{DEV}/modules ");
    assert!(
        with_token.iter().any(|line| line.starts_with(&list)),
        "{with_token:?}"
    );
    assert!(
        with_token
            .iter()
            .all(|line| line.starts_with("GET /site/api/v1/workspaces/")),
        "{with_token:?}"
    );

    // Nobody signed in, and somebody who is not a member: neither is
    // shown it, and each is told which they are.
    struct Nobody;
    impl SignedIn for Nobody {
        fn token(&self) -> Result<String, MemberError> {
            Err(MemberError::NotSignedIn("nobody is signed in".into()))
        }
        fn renewed(&self) -> Result<String, MemberError> {
            self.token()
        }
    }
    let no = list_modules_in(&Member {
        workspace: DEV,
        who: &Nobody,
    })
    .unwrap_err();
    assert!(matches!(no, MemberError::NotSignedIn(_)), "{no:?}");
    let stranger = Bearer("another-token");
    let no = list_modules_in(&Member {
        workspace: DEV,
        who: &stranger,
    })
    .unwrap_err();
    assert_eq!(no, MemberError::AccessEnded);
    // What anybody is shown has none of it: the team's only.
    let public: Vec<String> = list_modules(Wait::Yes)
        .unwrap()
        .into_iter()
        .map(|m| m.name)
        .collect();
    assert_eq!(public, ["sysinfo"]);
    assert!(remembered_modules().iter().all(|m| m.owner.is_none()));

    // Nothing of the member's list is kept: not a private module's name.
    let kept = std::fs::read_to_string(home.join("registry-cache.json")).unwrap_or_default();
    assert!(kept.contains("sysinfo"), "the public list is kept: {kept}");
    assert!(
        !kept.contains("secret-probe") && !kept.contains("workspaces/"),
        "{kept}"
    );

    // The website away is that, and not "no access".
    web.put(
        &format!("/site/api/v1/workspaces/{DEV}/modules"),
        503,
        r#"{"error":"workspace_unavailable","error_description":"x"}"#,
    );
    let no = list_modules_in(&asking).unwrap_err();
    assert!(
        matches!(no, MemberError::Web(WebError::Unavailable(_))),
        "{no:?}"
    );
}

fn tree(name: &str, version: &str, whose: &str) -> std::path::PathBuf {
    let dir = tmp(&format!("ws-tree-{whose}-{name}-{version}"));
    copy(&module(name, version), &dir);
    std::fs::write(
        dir.join("main.py"),
        format!("# {whose}'s {name} {version}\n"),
    )
    .unwrap();
    dir
}

/// A registry in `home` that works in the workspace `DEV` as the one
/// whose token is `token`, having agreed to `org`'s key.
fn member_of(home: &std::path::Path, token: &'static str, org: &Org, key: &Signer) -> Registry {
    Registry::new(home)
        .with_keys(team_keys())
        .in_workspace(DEV, Arc::new(Bearer(token)))
        .agreeing(Agreement {
            workspace_id: org.id.clone(),
            fingerprints: vec![key.fingerprint.to_string()],
        })
}

/// The requests that carried a sign-in, by their first line.
fn with_a_token(web: &Fake, about: &str) -> Vec<String> {
    web.requests(about)
        .into_iter()
        .filter(|head| head.contains("Authorization:"))
        .map(|head| head.lines().next().unwrap_or_default().to_string())
        .collect()
}

/// A member installs a private module of the workspace and updates it;
/// somebody who is not a member, or is not signed in, gets nothing of it.
#[test]
fn a_member_installs_and_updates_a_private_module_and_nobody_else_can() {
    let (_held, web) = site();
    let home = tmp("ws-install");
    set_registry_cache_dir(home.clone());
    website::let_organizations_through(false);
    let org1 = Org::new("org1", "Org One");
    let key = Signer::new("org1");
    // Everything under a workspace is its members': the module, its
    // files, and the keys of a workspace that never published publicly.
    web.members_only("/site/api/v1/workspaces/", "member-token");
    web.keys_of(&org1, &[(&key, "active")]);
    let first = tree("vault-probe", "0.3.0", "org1");
    web.publish_in(
        DEV,
        &org1,
        "vault-probe",
        "0.3.0",
        &first,
        Some(&signed_as(&key, "org1", &first)),
        "private",
    );
    web.listed_in(
        DEV,
        &[entry(&org1.owner(), "vault-probe", "0.3.0", "private")],
    );
    let nothing_installed = || {
        assert!(!home.join("modules/org1").exists());
        assert!(
            Lockfile::load(&home.join("limen.lock"))
                .unwrap_or_default()
                .modules
                .is_empty()
        );
    };

    // With no workspace: this Limen installs no organization's module,
    // and asks nobody.
    let no = Registry::new(&home)
        .with_keys(team_keys())
        .add("org1/vault-probe")
        .unwrap_err();
    assert!(
        no.to_string()
            .contains("not supported in this version of Limen yet"),
        "{no:#}"
    );
    // In the workspace, signed in as somebody who is not a member of it:
    // told that, and nothing of the module arrives.
    let no = member_of(&home, "another-token", &org1, &key)
        .add("org1/vault-probe")
        .unwrap_err();
    assert!(format!("{no:#}").contains("access ended"), "{no:#}");
    nothing_installed();
    // The public address has no such module at all.
    assert!(website::version("org1", "vault-probe", "latest", Wait::Yes).is_err());

    // A member: asked first, as for any organization — and installed.
    let asked = Registry::new(&home)
        .with_keys(team_keys())
        .in_workspace(DEV, Arc::new(Bearer("member-token")))
        .add("org1/vault-probe")
        .unwrap_err();
    assert!(
        asked
            .downcast_ref::<OrganizationQuestion>()
            .is_some_and(|q| q.first),
        "{asked:#}"
    );
    nothing_installed();
    let member = member_of(&home, "member-token", &org1, &key);
    let report = member.add("org1/vault-probe").unwrap();
    assert_eq!(report.installed[0].full_name(), "org1/vault-probe");
    assert_eq!(
        std::fs::read_to_string(home.join("modules/org1/vault-probe/0.3.0/main.py")).unwrap(),
        "# org1's vault-probe 0.3.0\n"
    );
    // The sign-in went with what is under a workspace — the version, its
    // file, the keys — and with nothing else.
    let signed = with_a_token(web, "vault-probe");
    assert!(
        signed.iter().any(|l| l.contains("/versions/0.3.0/source ")),
        "{signed:?}"
    );
    assert!(
        signed
            .iter()
            .all(|l| l.starts_with("GET /site/api/v1/workspaces/")),
        "{signed:?}"
    );
    assert!(
        with_a_token(web, "")
            .iter()
            .all(|l| l.starts_with("GET /site/api/v1/workspaces/"))
    );

    // Nothing newer: said. Then a newer private version: shown as an
    // update, and taken.
    let report = member.update(None).unwrap();
    assert!(report.installed.is_empty());
    assert!(
        report
            .notes
            .iter()
            .any(|n| n == "org1/vault-probe: nothing newer released"),
        "{:?}",
        report.notes
    );
    assert_eq!(member.workspace_updates(), Some(Default::default()));
    let second = tree("vault-probe", "0.4.0", "org1");
    web.publish_in(
        DEV,
        &org1,
        "vault-probe",
        "0.4.0",
        &second,
        Some(&signed_as(&key, "org1", &second)),
        "private",
    );
    web.listed_in(
        DEV,
        &[entry(&org1.owner(), "vault-probe", "0.4.0", "private")],
    );
    let updates = member.workspace_updates().unwrap();
    assert_eq!(
        updates.get("org1/vault-probe").map(String::as_str),
        Some("0.4.0")
    );

    // Not for one who works in no workspace: it stays, and is said.
    let report = Registry::new(&home)
        .with_keys(team_keys())
        .update(None)
        .unwrap();
    assert!(report.installed.is_empty() && report.refused.is_empty());
    assert!(
        report
            .notes
            .iter()
            .any(|n| n.contains("none is the current one")),
        "{:?}",
        report.notes
    );
    assert_eq!(Registry::new(&home).workspace_updates(), None);
    // Nor for one who is no longer a member: refused, and it stays.
    let report = member_of(&home, "another-token", &org1, &key)
        .update(Some("org1/vault-probe"))
        .unwrap();
    assert!(report.installed.is_empty());
    assert_eq!(report.refused.len(), 1);
    assert!(
        format!("{:#}", report.refused[0].1).contains("access ended"),
        "{:#}",
        report.refused[0].1
    );
    let lock = Lockfile::load(&home.join("limen.lock")).unwrap();
    assert_eq!(lock.by_id("org1/vault-probe").unwrap().version(), "0.3.0");

    // The member updates.
    let report = member.update(Some("org1/vault-probe")).unwrap();
    assert_eq!(
        report.installed.len(),
        1,
        "{:?} {:?}",
        report.notes,
        report.refused
    );
    let lock = Lockfile::load(&home.join("limen.lock")).unwrap();
    assert_eq!(lock.by_id("org1/vault-probe").unwrap().version(), "0.4.0");
    assert_eq!(
        std::fs::read_to_string(home.join("modules/org1/vault-probe/0.4.0/main.py")).unwrap(),
        "# org1's vault-probe 0.4.0\n"
    );

    // The workspace is no longer shown it: it stays as it is, and that is
    // not a failure of anything.
    web.put(
        &format!("/site/api/v1/workspaces/{DEV}/modules/org1/vault-probe/versions/latest"),
        404,
        r#"{"error":"module_not_found","error_description":"x"}"#,
    );
    let report = member.update(None).unwrap();
    assert!(report.refused.is_empty() && report.installed.is_empty());
    assert!(
        report
            .notes
            .iter()
            .any(|n| n.contains("the current workspace is not shown it")),
        "{:?}",
        report.notes
    );
    assert!(home.join("modules/org1/vault-probe/0.4.0").exists());
}

/// The team's modules are asked for as anybody asks, in a workspace too:
/// the sign-in is not sent for them.
#[test]
fn the_teams_modules_are_installed_without_the_sign_in_in_a_workspace_too() {
    let (_held, web) = site();
    let home = tmp("ws-team");
    set_registry_cache_dir(home.clone());
    web.catalogue(&[("ws-plain", "", "1.0.0")]);
    web.release("ws-plain", "", "1.0.0", &module("ws-plain", "1.0.0"));
    let reg = Registry::new(&home)
        .with_keys(team_keys())
        .in_workspace(DEV, Arc::new(Bearer("member-token")));
    reg.add("ws-plain").unwrap();
    reg.update(None).unwrap();
    assert!(!web.requests("ws-plain").is_empty());
    assert_eq!(with_a_token(web, "ws-plain"), Vec::<String>::new());
}
