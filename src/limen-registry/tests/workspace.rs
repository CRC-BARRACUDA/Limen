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

    // Not for one who works in no workspace: a private version runs in
    // its workspace only, so with none there is nothing of it to update —
    // and it is said so to one who names it.
    let nowhere = || Registry::new(&home).with_keys(team_keys());
    let report = nowhere().update(None).unwrap();
    assert!(report.installed.is_empty() && report.refused.is_empty());
    assert!(report.notes.is_empty(), "{:?}", report.notes);
    let report = nowhere().update(Some("org1/vault-probe")).unwrap();
    assert!(report.installed.is_empty() && report.refused.is_empty());
    assert!(
        report
            .notes
            .iter()
            .any(|n| n.contains("no version of it is installed for this workspace")),
        "{:?}",
        report.notes
    );
    assert_eq!(Registry::new(&home).workspace_updates(), None);
    // Nor for one who is no longer a member: said, and it stays.
    let report = member_of(&home, "another-token", &org1, &key)
        .update(Some("org1/vault-probe"))
        .unwrap();
    assert!(report.installed.is_empty() && report.refused.is_empty());
    assert!(
        report
            .notes
            .iter()
            .any(|n| n.contains("you no longer have access to the workspace it came through")),
        "{:?}",
        report.notes
    );
    let lock = Lockfile::load(&home.join("limen.lock")).unwrap();
    assert_eq!(
        lock.by_id("org1/vault-probe")
            .unwrap()
            .version_in(Some(DEV)),
        "0.3.0"
    );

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
    assert_eq!(
        lock.by_id("org1/vault-probe")
            .unwrap()
            .version_in(Some(DEV)),
        "0.4.0"
    );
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

/// An organization's public version is scripts only, by what its files
/// are and not by what its manifest says; a private version, shown to a
/// member, may be native. Refused before anybody is asked anything.
#[test]
fn an_organizations_public_version_holds_no_native_code_whatever_it_says() {
    let (_held, web) = site();
    let home = tmp("ws-native");
    set_registry_cache_dir(home.clone());
    let org1 = Org::new("org1", "Org One");
    let key = Signer::new("org1");
    web.keys_of(&org1, &[(&key, "active")]);
    // Its keys are anybody's to see: it has public versions.
    web.open_to_anybody();
    web.members_only("/site/api/v1/workspaces/id-dev/", "member-token");
    const NATIVE: &str = "[module]\nname = \"probe\"\nversion = \"1.0.0\"\nlanguage = \"native\"\nabi = \"native\"\nentry = \"probe\"\n";
    // A module of scripts by its manifest, with this file in it.
    let with = |tag: &str, file: &str, bytes: &[u8]| {
        let dir = tree("probe", "1.0.0", tag);
        std::fs::create_dir_all(dir.join(file).parent().unwrap()).unwrap();
        std::fs::write(dir.join(file), bytes).unwrap();
        dir
    };
    let scripts = tree("probe", "1.0.0", "scripts");
    let elf = with(
        "elf",
        "vendor/helper.dat",
        b"\x7fELF\x02\x01\x01 and the rest of a library",
    );
    let named = with("named", "vendor/libhelper.so", b"not even a library");
    let says = with("says", "limen.toml", NATIVE.as_bytes());
    let nothing_installed = || {
        assert!(!home.join("modules/org1").exists());
        assert!(
            Lockfile::load(&home.join("limen.lock"))
                .unwrap_or_default()
                .modules
                .is_empty()
        );
        assert!(!home.join("organizations.json").exists());
    };
    // Nothing is agreed to: a refusal for native code comes before the
    // question about the organization.
    let anybody = || Registry::new(&home).with_keys(team_keys());
    let member = || anybody().in_workspace(DEV, Arc::new(Bearer("member-token")));

    // To anybody (the public address, as a later Limen will ask).
    website::let_organizations_through(true);
    for (dir, why) in [
        (&elf, "it holds vendor/helper.dat, native code (ELF)"),
        (
            &named,
            "it holds vendor/libhelper.so, a library by its name",
        ),
        (&says, "its manifest says it is a native module"),
    ] {
        web.publish_of(
            &org1,
            "probe",
            "1.0.0",
            dir,
            Some(&signed_as(&key, "org1", dir)),
        );
        let no = anybody().add("org1/probe").unwrap_err();
        let said = format!("{no:#}");
        assert!(
            no.downcast_ref::<OrganizationQuestion>().is_none(),
            "{said}"
        );
        assert!(
            said.contains("org1/probe 1.0.0 was not installed: public modules from organizations cannot contain native code")
                && said.contains(why),
            "{said}"
        );
        nothing_installed();
    }
    // Scripts, and the website has a library published for it.
    web.publish_of(
        &org1,
        "probe",
        "1.0.0",
        &scripts,
        Some(&signed_as(&key, "org1", &scripts)),
    );
    let at = "/site/api/v1/modules/org1/probe/versions/latest";
    let document = web.document(at);
    let with_library = document.replace(
        r#""assets":[]"#,
        r#""assets":[{"os":"linux","arch":"x86_64","filename":"libprobe.so","size":1,"sha256":"00"}]"#,
    );
    assert_ne!(document, with_library);
    let exact = "/site/api/v1/modules/org1/probe/versions/1.0.0";
    web.put(at, 200, with_library.clone());
    web.put(exact, 200, with_library);
    let no = anybody().add("org1/probe").unwrap_err();
    assert!(
        format!("{no:#}").contains("the website has a library for it, libprobe.so"),
        "{no:#}"
    );
    nothing_installed();
    // The same module with no library and no native code: asked about.
    web.put(at, 200, document.clone());
    web.put(exact, 200, document);
    let asked = anybody().add("org1/probe").unwrap_err();
    assert!(
        asked.downcast_ref::<OrganizationQuestion>().is_some(),
        "{asked:#}"
    );
    website::let_organizations_through(false);

    // To a member: a public version is as public there, and "private"
    // said of it is believed of the workspace's own address only.
    let publish_in = |dir: &std::path::Path, visibility: &str| {
        web.publish_in(
            DEV,
            &org1,
            "probe",
            "1.0.0",
            dir,
            Some(&signed_as(&key, "org1", dir)),
            visibility,
        );
    };
    publish_in(&elf, "public");
    let no = member().add("org1/probe").unwrap_err();
    assert!(
        format!("{no:#}").contains("cannot contain native code"),
        "{no:#}"
    );
    nothing_installed();
    // A private version may hold it: the question, and then installed.
    publish_in(&elf, "private");
    let asked = member().add("org1/probe").unwrap_err();
    assert!(
        asked.downcast_ref::<OrganizationQuestion>().is_some(),
        "{asked:#}"
    );
    let agreed = || {
        member().agreeing(Agreement {
            workspace_id: org1.id.clone(),
            fingerprints: vec![key.fingerprint.to_string()],
        })
    };
    agreed().add("org1/probe").unwrap();
    assert!(
        home.join("modules/org1/probe/1.0.0/vendor/helper.dat")
            .exists()
    );
    // And may be a native module: installed (the website here has no
    // library for this machine; it is installed as its sources).
    agreed().remove("org1/probe").unwrap();
    publish_in(&says, "private");
    agreed().add("org1/probe").unwrap();
    let lock = Lockfile::load(&home.join("limen.lock")).unwrap();
    assert_eq!(
        lock.by_id("org1/probe").unwrap().version_in(Some(DEV)),
        "1.0.0"
    );
}

/// A module with these lines after its `[module]`.
fn needing(name: &str, version: &str, whose: &str, lines: &str) -> std::path::PathBuf {
    let dir = tree(name, version, whose);
    let manifest = std::fs::read_to_string(dir.join("limen.toml")).unwrap();
    std::fs::write(dir.join("limen.toml"), format!("{manifest}{lines}")).unwrap();
    dir
}

/// An organization's module may need the team's, and another
/// organization's: each is installed by its own owner's rules — the
/// team's by the team's keys, the other organization's by its own keys
/// and after its own question. One the user is not shown is an error that
/// names both modules, and nothing is installed.
#[test]
fn a_dependency_on_another_owners_module_goes_by_that_owners_rules() {
    let (_held, web) = site();
    let home = tmp("ws-deps");
    set_registry_cache_dir(home.clone());
    website::let_organizations_through(false);
    web.open_to_anybody();
    web.members_only("/site/api/v1/workspaces/", "member-token");
    let (org1, org2) = (Org::new("org1", "Org One"), Org::new("org2", "Org Two"));
    let (key1, key2) = (Signer::new("org1"), Signer::new("org2"));
    web.keys_of(&org1, &[(&key1, "active")]);
    web.keys_of(&org2, &[(&key2, "active")]);
    // The team's `ws-tool`, and org2's module of the same name: two
    // modules, both needed by org1's panel.
    let teams = tree("ws-tool", "1.0.0", "team");
    web.release("ws-tool", "", "1.0.0", &teams);
    web.offers("ws-tool", &[("1.0.0", None)]);
    let publish = |org: &Org, key: &Signer, name: &str, version: &str, dir: &std::path::Path| {
        web.publish_in(
            DEV,
            org,
            name,
            version,
            dir,
            Some(&signed_as(key, &org.slug, dir)),
            "private",
        );
    };
    for version in ["1.0.0", "1.4.0", "2.0.0"] {
        publish(
            &org2,
            &key2,
            "ws-tool",
            version,
            &tree("ws-tool", version, "org2"),
        );
    }
    web.offers_in(DEV, &org2, "ws-tool", &["1.0.0", "1.4.0", "2.0.0"]);
    let panel = needing(
        "ws-panel",
        "1.0.0",
        "org1",
        "\n[dependencies]\nws-tool = \">=1.0\"\n\"org2/ws-tool\" = \">=1.0, <2\"\n",
    );
    publish(&org1, &key1, "ws-panel", "1.0.0", &panel);
    let installed = || {
        let lock = Lockfile::load(&home.join("limen.lock")).unwrap_or_default();
        let mut all: Vec<String> = lock
            .modules
            .iter()
            .map(|e| format!("{} {}", e.full_name(), e.version_in(Some(DEV))))
            .collect();
        all.sort();
        all
    };
    let yes = |org: &Org, key: &Signer| Agreement {
        workspace_id: org.id.clone(),
        fingerprints: vec![key.fingerprint.to_string()],
    };
    let member = || {
        Registry::new(&home)
            .with_keys(team_keys())
            .in_workspace(DEV, Arc::new(Bearer("member-token")))
    };

    // Asked about org1, and then — org1 agreed to — about org2: its own
    // question, with its own keys. Nothing is installed until both.
    let asked = member().add("org1/ws-panel").unwrap_err();
    let question = asked.downcast_ref::<OrganizationQuestion>().expect("asked");
    assert_eq!(
        (question.slug.as_str(), question.module.as_str()),
        ("org1", "org1/ws-panel")
    );
    let asked = member()
        .agreeing(yes(&org1, &key1))
        .add("org1/ws-panel")
        .unwrap_err();
    let question = asked
        .downcast_ref::<OrganizationQuestion>()
        .expect("asked again");
    assert_eq!(
        (question.slug.as_str(), question.module.as_str()),
        ("org2", "org2/ws-tool")
    );
    assert_eq!(question.signed_by, key2.fingerprint);
    assert!(question.first);
    // org1's yes is no answer for org2, nor org1's key a key of org2.
    let asked = member()
        .agreeing(yes(&org1, &key1))
        .agreeing(yes(&org2, &key1))
        .add("org1/ws-panel")
        .unwrap_err();
    assert!(
        asked.downcast_ref::<OrganizationQuestion>().is_some(),
        "{asked:#}"
    );
    assert_eq!(installed(), Vec::<String>::new());
    assert!(!home.join("organizations.json").exists());

    // Both agreed to: the three are installed — the newest of org2's
    // that the panel allows, and the team's beside it under its own name.
    let report = member()
        .agreeing(yes(&org1, &key1))
        .agreeing(yes(&org2, &key2))
        .add("org1/ws-panel")
        .unwrap();
    assert_eq!(report.installed.len(), 3);
    assert_eq!(
        installed(),
        [
            "barracuda/ws-tool 1.0.0",
            "org1/ws-panel 1.0.0",
            "org2/ws-tool 1.4.0"
        ]
    );
    let read = |at: &str| std::fs::read_to_string(home.join("modules").join(at)).unwrap();
    assert_eq!(
        read("barracuda/ws-tool/1.0.0/main.py"),
        "# team's ws-tool 1.0.0\n"
    );
    assert_eq!(
        read("org2/ws-tool/1.4.0/main.py"),
        "# org2's ws-tool 1.4.0\n"
    );
    let agreed = Organizations::load(&home).unwrap();
    assert!(
        agreed.confirmed(&org1.id, key1.fingerprint)
            && agreed.confirmed(&org2.id, key2.fingerprint)
    );
    // The team's was asked for as anybody asks; org2's as a member.
    assert_eq!(
        with_a_token(web, "/modules/barracuda/"),
        Vec::<String>::new()
    );
    assert!(!with_a_token(web, "/modules/org2/ws-tool").is_empty());

    // The dependency signed by somebody who is not its owner — org1's key
    // on org2's module: refused, with nothing installed.
    let home2 = tmp("ws-deps-2");
    let forged = tree("ws-tool", "1.5.0", "forged");
    web.publish_in(
        DEV,
        &org2,
        "ws-tool",
        "1.5.0",
        &forged,
        Some(&signed_as(&key1, "org2", &forged)),
        "private",
    );
    web.offers_in(DEV, &org2, "ws-tool", &["1.0.0", "1.4.0", "1.5.0", "2.0.0"]);
    let other = || {
        Registry::new(&home2)
            .with_keys(team_keys())
            .in_workspace(DEV, Arc::new(Bearer("member-token")))
            .agreeing(yes(&org1, &key1))
            .agreeing(yes(&org2, &key2))
            .agreeing(yes(&org2, &key1))
    };
    let no = other().add("org1/ws-panel").unwrap_err();
    assert!(no.downcast_ref::<NotTheOwners>().is_some(), "{no:#}");
    assert!(!home2.join("limen.lock").exists() && !home2.join("modules/org1").exists());
    web.offers_in(DEV, &org2, "ws-tool", &["1.0.0", "1.4.0", "2.0.0"]);

    // A module the workspace is not shown: said with both, before
    // anything is installed — the team's dependency neither.
    let hidden = needing(
        "ws-panel",
        "1.1.0",
        "org1",
        "\n[dependencies]\nws-tool = \">=1.0\"\n\"org3/ws-secret\" = \"*\"\n",
    );
    publish(&org1, &key1, "ws-panel", "1.1.0", &hidden);
    web.put(
        &format!("/site/api/v1/workspaces/{DEV}/modules/org3/ws-secret"),
        404,
        r#"{"error":"module_not_found","error_description":"x"}"#,
    );
    let no = other().add("org1/ws-panel").unwrap_err();
    assert_eq!(
        format!("{no:#}"),
        "org1/ws-panel 1.1.0 needs org3/ws-secret *, and org3/ws-secret is not a module the \
         current workspace is shown. Nothing was installed"
    );
    assert!(
        !home2.join("limen.lock").exists() && !home2.join("modules").join("barracuda").exists()
    );
    assert!(!home2.join(".tmp").exists());
    // And an update that would bring such a version leaves what is here.
    let report = member().update(Some("org1/ws-panel")).unwrap();
    assert_eq!(report.refused.len(), 1, "{:?}", report.notes);
    assert!(format!("{:#}", report.refused[0].1).contains("org3/ws-secret is not a module"));
    assert_eq!(
        installed(),
        [
            "barracuda/ws-tool 1.0.0",
            "org1/ws-panel 1.0.0",
            "org2/ws-tool 1.4.0"
        ]
    );

    // No version of the other owner's that will do: said, with both.
    let narrow = needing(
        "ws-panel",
        "1.2.0",
        "org1",
        "\n[dependencies]\n\"org2/ws-tool\" = \">=3\"\n",
    );
    publish(&org1, &key1, "ws-panel", "1.2.0", &narrow);
    let no = format!("{:#}", other().add("org1/ws-panel").unwrap_err());
    assert!(
        no.contains("org1/ws-panel 1.2.0 needs org2/ws-tool >=3")
            && no.contains("no such version of org2/ws-tool (it has 1.0.0, 1.4.0, 2.0.0)"),
        "{no}"
    );
}

const BRANCH: &str = "id-b1";

/// Development runs 0.3.0 of a module and Branch 1 runs 0.2.34: each
/// workspace has its own version on record, both are on the disk, and
/// which is loaded is the workspace's — with nothing asked of anybody.
#[test]
fn each_workspace_runs_its_own_version_and_switching_downloads_nothing() {
    let (_held, web) = site();
    let home = tmp("ws-versions");
    set_registry_cache_dir(home.clone());
    website::let_organizations_through(false);
    web.open_to_anybody();
    web.members_only("/site/api/v1/workspaces/", "member-token");
    let org1 = Org::new("org1", "Org One");
    let key = Signer::new("org1");
    web.keys_of(&org1, &[(&key, "active")]);
    let publish = |workspace: &str, version: &str| {
        let dir = tree("ws-switch", version, "org1");
        let signature = signed_as(&key, "org1", &dir);
        web.publish_in(
            workspace,
            &org1,
            "ws-switch",
            version,
            &dir,
            Some(&signature),
            "private",
        );
    };
    publish(DEV, "0.3.0");
    publish(BRANCH, "0.2.34");
    // And a module of the team's, which is the same everywhere.
    web.catalogue(&[("ws-same", "", "1.0.0")]);
    web.release("ws-same", "", "1.0.0", &module("ws-same", "1.0.0"));
    let in_workspace = |id: &str| member_of(&home, "member-token", &org1, &key).of_workspace(id);
    let (dev, branch, nowhere) = (
        in_workspace(DEV),
        in_workspace(BRANCH),
        Registry::new(&home).with_keys(team_keys()),
    );
    let loaded = |workspace: Option<&str>| -> Vec<String> {
        let modules = home.join("modules");
        let mut dirs: Vec<String> = loadable(&home, workspace)
            .dirs
            .iter()
            .map(|dir| {
                dir.strip_prefix(&modules)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        dirs.sort();
        dirs
    };
    let entry = || {
        let lock = Lockfile::load(&home.join("limen.lock")).unwrap();
        lock.by_id("org1/ws-switch").cloned().unwrap()
    };
    let on_record = || -> Vec<String> {
        let mut all: Vec<String> = entry()
            .installed
            .iter()
            .map(|i| i.version.clone())
            .collect();
        all.sort();
        all
    };

    dev.add("ws-same").unwrap();
    dev.add("org1/ws-switch").unwrap();
    // Installed in Development, it runs there — and nowhere else: not
    // with no workspace, and not in Branch 1, which has no version of it.
    assert_eq!(
        entry().active,
        None,
        "no version of it is the same everywhere"
    );
    assert_eq!(
        loaded(Some(DEV)),
        ["barracuda/ws-same/1.0.0", "org1/ws-switch/0.3.0"]
    );
    assert_eq!(loaded(Some(BRANCH)), ["barracuda/ws-same/1.0.0"]);
    assert_eq!(loaded(None), ["barracuda/ws-same/1.0.0"]);

    // Branch 1's own: installed beside it. Development's is not touched.
    branch.add("org1/ws-switch").unwrap();
    assert_eq!(on_record(), ["0.2.34", "0.3.0"]);
    assert_eq!(entry().version_in(Some(DEV)), "0.3.0");
    assert_eq!(entry().version_in(Some(BRANCH)), "0.2.34");
    assert_eq!(entry().version_in(None), "");

    // Switching there and back: what is loaded is the workspace's, both
    // are on the disk all along, and nobody is asked for anything.
    let asked = web.requests("").len();
    for _ in 0..2 {
        assert_eq!(
            loaded(Some(DEV)),
            ["barracuda/ws-same/1.0.0", "org1/ws-switch/0.3.0"]
        );
        assert_eq!(
            loaded(Some(BRANCH)),
            ["barracuda/ws-same/1.0.0", "org1/ws-switch/0.2.34"]
        );
    }
    assert_eq!(loaded(None), ["barracuda/ws-same/1.0.0"]);
    assert_eq!(
        loaded(Some("id-somewhere-else")),
        ["barracuda/ws-same/1.0.0"]
    );
    // What a move changes: this module, and not the team's.
    let lock = Lockfile::load(&home.join("limen.lock")).unwrap();
    assert_eq!(
        lock.changed_between(Some(DEV), Some(BRANCH)),
        ["org1/ws-switch"]
    );
    assert_eq!(lock.changed_between(Some(DEV), None), ["org1/ws-switch"]);
    assert_eq!(
        lock.changed_between(Some(DEV), Some(DEV)),
        Vec::<String>::new()
    );
    // Each registry says of the module what is so in its workspace.
    let e = entry();
    assert_eq!(dev.runs(&e).map(|i| i.version), Some("0.3.0".to_string()));
    assert_eq!(
        branch.runs(&e).map(|i| i.version),
        Some("0.2.34".to_string())
    );
    assert_eq!(nowhere.runs(&e), None);
    assert!(dev.dir_of(&e).unwrap().ends_with("org1/ws-switch/0.3.0"));
    assert!(
        branch
            .dir_of(&e)
            .unwrap()
            .ends_with("org1/ws-switch/0.2.34")
    );
    assert!(nowhere.dir_of(&e).is_none() && !dev.missing(&e) && !branch.missing(&e));
    for reg in [&dev, &branch, &nowhere] {
        let checked = reg.verify().unwrap();
        assert!(
            checked.iter().all(|item| item.status == VerifyStatus::Ok),
            "{checked:?}"
        );
    }
    assert_eq!(
        web.requests("").len(),
        asked,
        "nothing was asked of the website"
    );

    // An update in Branch 1 leaves Development alone. The version Branch
    // 1 had is kept, to go back to.
    publish(BRANCH, "0.2.35");
    let report = branch.update(None).unwrap();
    assert_eq!(
        report.installed.len(),
        1,
        "{:?} {:?}",
        report.notes,
        report.refused
    );
    assert_eq!(entry().version_in(Some(BRANCH)), "0.2.35");
    assert_eq!(entry().version_in(Some(DEV)), "0.3.0");
    assert_eq!(on_record(), ["0.2.34", "0.2.35", "0.3.0"]);
    assert_eq!(
        loaded(Some(DEV)),
        ["barracuda/ws-same/1.0.0", "org1/ws-switch/0.3.0"]
    );
    // And the next one there lets go of 0.2.34 — never of 0.3.0, which
    // Development runs, though it is older than nothing here.
    publish(BRANCH, "0.2.36");
    branch.update(None).unwrap();
    assert_eq!(on_record(), ["0.2.35", "0.2.36", "0.3.0"]);
    assert!(!home.join("modules/org1/ws-switch/0.2.34").exists());
    assert!(
        home.join("modules/org1/ws-switch/0.3.0/limen.toml")
            .is_file()
    );
    // Nothing newer for Development: it says so, and has what it had.
    let report = dev.update(None).unwrap();
    assert!(report.installed.is_empty(), "{:?}", report.notes);
    assert_eq!(entry().version_in(Some(DEV)), "0.3.0");

    // Tidying at the next start keeps every version on record.
    dev.tidy().unwrap();
    assert_eq!(on_record(), ["0.2.35", "0.2.36", "0.3.0"]);
    for version in on_record() {
        assert!(
            home.join("modules/org1/ws-switch")
                .join(version)
                .join("limen.toml")
                .is_file()
        );
    }
}

/// "Never downgrade" is a rule of one workspace. Within it a lower
/// version is never an update, and is not what a module asked for by
/// name comes to. Between workspaces a lower version is simply that
/// workspace's: what another one runs is not compared with.
#[test]
fn never_downgrade_is_a_rule_of_one_workspace() {
    let (_held, web) = site();
    let home = tmp("ws-floor");
    set_registry_cache_dir(home.clone());
    website::let_organizations_through(false);
    web.open_to_anybody();
    web.members_only("/site/api/v1/workspaces/", "member-token");
    let org1 = Org::new("org1", "Org One");
    let key = Signer::new("org1");
    web.keys_of(&org1, &[(&key, "active")]);
    let publish = |workspace: &str, version: &str| {
        let dir = tree("ws-floor", version, "org1");
        let signature = signed_as(&key, "org1", &dir);
        web.publish_in(
            workspace,
            &org1,
            "ws-floor",
            version,
            &dir,
            Some(&signature),
            "private",
        );
    };
    let in_workspace = |id: &str| member_of(&home, "member-token", &org1, &key).of_workspace(id);
    let (dev, branch) = (in_workspace(DEV), in_workspace(BRANCH));
    let version_in = |workspace: &str| -> String {
        let lock = Lockfile::load(&home.join("limen.lock")).unwrap();
        let entry = lock.by_id("org1/ws-floor").unwrap();
        entry.version_in(Some(workspace)).to_string()
    };
    let said = |report: &limen_registry::InstallReport, what: &str| {
        assert!(
            report.installed.is_empty() && report.refused.is_empty(),
            "{:?}",
            report.refused
        );
        assert!(
            report.notes.iter().any(|n| n.contains(what)),
            "{:?}",
            report.notes
        );
    };

    publish(DEV, "0.3.0");
    dev.add("org1/ws-floor").unwrap();
    // Branch 1 has a lower one, and that is its version: not a downgrade
    // of anything, though Development runs a newer one.
    publish(BRANCH, "0.2.34");
    let report = branch.add("org1/ws-floor").unwrap();
    assert_eq!(report.installed.len(), 1, "{:?}", report.notes);
    assert_eq!(
        (version_in(DEV), version_in(BRANCH)),
        ("0.3.0".into(), "0.2.34".into())
    );

    // Within Development the website's newest is now lower: the version
    // installed was taken back — or the website lies. Neither an update
    // nor the module asked for by name goes down.
    publish(DEV, "0.2.0");
    said(
        &dev.update(None).unwrap(),
        "org1/ws-floor: no longer available to you; not updated. It stays as it is, and runs",
    );
    said(
        &dev.add("org1/ws-floor").unwrap(),
        "0.3.0 is installed, and the website's newest is 0.2.0, which is older",
    );
    assert_eq!(version_in(DEV), "0.3.0");
    // Within Branch 1 the floor is Branch 1's own, 0.2.34: a version
    // between the two is an update there — it is not held to be "older
    // than 0.3.0" — and a lower one is not.
    publish(BRANCH, "0.2.40");
    let report = branch.update(None).unwrap();
    assert_eq!(
        report.installed.len(),
        1,
        "{:?} {:?}",
        report.notes,
        report.refused
    );
    assert_eq!(
        (version_in(DEV), version_in(BRANCH)),
        ("0.3.0".into(), "0.2.40".into())
    );
    publish(BRANCH, "0.2.1");
    said(
        &branch.update(None).unwrap(),
        "org1/ws-floor: no longer available to you; not updated",
    );
    said(
        &branch.add("org1/ws-floor").unwrap(),
        "0.2.40 is installed, and the website's newest is 0.2.1, which is older",
    );
    assert_eq!(
        (version_in(DEV), version_in(BRANCH)),
        ("0.3.0".into(), "0.2.40".into())
    );

    // Asked for as that version, the older one is installed: in the
    // workspace it was asked in, and in no other.
    let report = dev.add("org1/ws-floor@0.2.0").unwrap();
    assert_eq!(report.installed.len(), 1, "{:?}", report.notes);
    assert_eq!(
        (version_in(DEV), version_in(BRANCH)),
        ("0.2.0".into(), "0.2.40".into())
    );
    // The one it had is kept, to go back to.
    assert!(
        home.join("modules/org1/ws-floor/0.3.0/limen.toml")
            .is_file()
    );
}

/// A dependency is resolved among the versions of the same workspace:
/// each workspace's version of a module needs what it needs of the
/// versions that run there, and what another workspace runs is not asked
/// — except of a version that is the same everywhere, which is theirs too.
#[test]
fn a_dependency_is_resolved_among_the_versions_of_the_same_workspace() {
    let (_held, web) = site();
    let home = tmp("ws-needs");
    set_registry_cache_dir(home.clone());
    website::let_organizations_through(false);
    web.open_to_anybody();
    web.members_only("/site/api/v1/workspaces/", "member-token");
    let org1 = Org::new("org1", "Org One");
    let key = Signer::new("org1");
    web.keys_of(&org1, &[(&key, "active")]);
    let publish = |workspace: &str, name: &str, version: &str, dir: &std::path::Path| {
        let signature = signed_as(&key, "org1", dir);
        web.publish_in(
            workspace,
            &org1,
            name,
            version,
            dir,
            Some(&signature),
            "private",
        );
    };
    let lib = |workspace: &str, versions: &[&str]| {
        for version in versions {
            publish(
                workspace,
                "ws-lib",
                version,
                &tree("ws-lib", version, "org1"),
            );
        }
        web.offers_in(workspace, &org1, "ws-lib", versions);
    };
    // The team's module, the same in every workspace.
    let base = |versions: &[&str]| {
        for version in versions {
            web.release("ws-base", "", version, &tree("ws-base", version, "team"));
        }
        let offered: Vec<(&str, Option<&str>)> = versions.iter().map(|v| (*v, None)).collect();
        web.offers("ws-base", &offered);
        web.catalogue(&[("ws-base", "", versions.last().unwrap())]);
    };
    base(&["1.0.0"]);
    // Development's version of the application needs the library from
    // 0.3 on and the team's module below 2; Branch 1's needs the library
    // below 0.3, and nothing of the team's.
    lib(DEV, &["0.3.0"]);
    lib(BRANCH, &["0.2.5"]);
    let app = |version: &str, needs: &str| needing("ws-app", version, "org1", needs);
    publish(
        DEV,
        "ws-app",
        "0.3.0",
        &app(
            "0.3.0",
            "\n[dependencies]\n\"org1/ws-lib\" = \">=0.3\"\nws-base = \">=1.0, <2\"\n",
        ),
    );
    publish(
        BRANCH,
        "ws-app",
        "0.2.34",
        &app(
            "0.2.34",
            "\n[dependencies]\n\"org1/ws-lib\" = \">=0.2, <0.3\"\n",
        ),
    );
    let in_workspace = |id: &str| member_of(&home, "member-token", &org1, &key).of_workspace(id);
    let (dev, branch) = (in_workspace(DEV), in_workspace(BRANCH));
    let runs_in = |workspace: &str| -> Vec<String> {
        let lock = Lockfile::load(&home.join("limen.lock")).unwrap();
        let mut all: Vec<String> = lock
            .modules
            .iter()
            .filter_map(|e| Some(format!("{} {}", e.id(), e.active_version(Some(workspace))?)))
            .collect();
        all.sort();
        all
    };

    // Each workspace's application comes with the library of that
    // workspace, in the version it allows.
    let report = dev.add("org1/ws-app").unwrap();
    assert_eq!(report.installed.len(), 3, "{:?}", report.notes);
    assert_eq!(
        runs_in(DEV),
        ["org1/ws-app 0.3.0", "org1/ws-lib 0.3.0", "ws-base 1.0.0"]
    );
    // Development's library is no library of Branch 1: the one Branch 1
    // has is installed for it, though the 0.3.0 on the disk is not one
    // Branch 1's application allows — and though Development's
    // application does not allow the 0.2.5 that Branch 1 gets.
    let report = branch.add("org1/ws-app").unwrap();
    assert_eq!(report.installed.len(), 2, "{:?}", report.notes);
    assert_eq!(
        runs_in(BRANCH),
        ["org1/ws-app 0.2.34", "org1/ws-lib 0.2.5", "ws-base 1.0.0"]
    );
    assert_eq!(
        runs_in(DEV),
        ["org1/ws-app 0.3.0", "org1/ws-lib 0.3.0", "ws-base 1.0.0"]
    );

    // A newer library in Development: Branch 1's application, which
    // would not have it, is not asked. Development's allows it.
    lib(DEV, &["0.3.0", "0.4.0"]);
    let report = dev.update(Some("org1/ws-lib")).unwrap();
    assert_eq!(
        report.installed.len(),
        1,
        "{:?} {:?}",
        report.notes,
        report.refused
    );
    assert_eq!(
        runs_in(DEV),
        ["org1/ws-app 0.3.0", "org1/ws-lib 0.4.0", "ws-base 1.0.0"]
    );
    assert_eq!(
        runs_in(BRANCH),
        ["org1/ws-app 0.2.34", "org1/ws-lib 0.2.5", "ws-base 1.0.0"]
    );
    // The same library version in Branch 1 is refused by Branch 1's
    // application — that Development's would allow it is no answer.
    lib(BRANCH, &["0.2.5", "0.4.0"]);
    let report = branch.update(Some("org1/ws-lib")).unwrap();
    assert!(report.installed.is_empty(), "{:?}", report.installed.len());
    let (_, refused) = report.refused.first().expect("refused");
    assert!(
        format!("{refused:#}").contains("does not go with org1/ws-app 0.2.34"),
        "{refused:#}"
    );
    assert_eq!(
        runs_in(BRANCH),
        ["org1/ws-app 0.2.34", "org1/ws-lib 0.2.5", "ws-base 1.0.0"]
    );

    // The team's module is the same version everywhere, so it answers to
    // every workspace's modules: from Branch 1, where nothing needs it,
    // it is still not taken from Development's application.
    base(&["1.0.0", "2.0.0"]);
    let not_updated = |registry: &Registry| -> String {
        let report = registry.update(Some("ws-base")).unwrap();
        assert!(report.installed.is_empty() && report.refused.is_empty());
        report.notes.join("\n")
    };
    for registry in [&branch, &dev, &Registry::new(&home).with_keys(team_keys())] {
        let said = not_updated(registry);
        assert!(
            said.contains("ws-base 2.0.0 does not go with org1/ws-app 0.3.0"),
            "{said}"
        );
    }
    let said = not_updated(&branch);
    assert!(
        said.contains("runs in another workspace")
            && said.contains("the same version in every workspace"),
        "{said}"
    );
    assert_eq!(
        runs_in(DEV),
        ["org1/ws-app 0.3.0", "org1/ws-lib 0.4.0", "ws-base 1.0.0"]
    );
    // One that every workspace's modules allow is installed, for all.
    base(&["1.0.0", "1.5.0"]);
    let report = branch.update(Some("ws-base")).unwrap();
    assert_eq!(
        report.installed.len(),
        1,
        "{:?} {:?}",
        report.notes,
        report.refused
    );
    assert_eq!(
        runs_in(DEV),
        ["org1/ws-app 0.3.0", "org1/ws-lib 0.4.0", "ws-base 1.5.0"]
    );
    assert_eq!(
        runs_in(BRANCH),
        ["org1/ws-app 0.2.34", "org1/ws-lib 0.2.5", "ws-base 1.5.0"]
    );
}
