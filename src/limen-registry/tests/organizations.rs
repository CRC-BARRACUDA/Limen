//! An organization's module: it is that organization's, by a key on its own
//! list over the statement that names it, or it is not installed — and it is
//! not installed until the user has said yes to that organization and to
//! the key.
//!
//! The install of such a module is not open in a Limen that is given out
//! (`website::organizations_installable`); these tests let it through.

mod support;

use std::sync::Arc;

use limen_registry::*;
use limen_sign::testing::Signer;
use support::{Fake, Org, copy, module, signed_as, signed_as_the_team, site, team, tmp};

/// The website and a registry in a new home, with organizations let
/// through for as long as the website is held.
fn start(tag: &str) -> (std::sync::MutexGuard<'static, ()>, &'static Fake, Registry) {
    let (held, web) = site();
    let home = tmp(tag);
    set_registry_cache_dir(home.clone());
    (held, web, registry(&home))
}

fn registry(home: &std::path::Path) -> Registry {
    Registry::new(home).with_keys(support::team_keys())
}

fn home_of(reg: &Registry) -> std::path::PathBuf {
    reg.modules_dir().parent().unwrap().to_path_buf()
}

/// A module's tree, called `name` at `version`, with something of
/// `whose` in it.
fn tree(name: &str, version: &str, whose: &str) -> std::path::PathBuf {
    let dir = tmp(&format!("tree-{whose}-{name}-{version}"));
    copy(&module(name, version), &dir);
    std::fs::write(
        dir.join("main.py"),
        format!("# {whose}'s {name} {version}\n"),
    )
    .unwrap();
    dir
}

fn yes(org: &Org, keys: &[&Signer]) -> Agreement {
    Agreement {
        workspace_id: org.id.clone(),
        fingerprints: keys.iter().map(|k| k.fingerprint.to_string()).collect(),
    }
}

fn question(no: &anyhow::Error) -> &OrganizationQuestion {
    no.downcast_ref::<OrganizationQuestion>()
        .unwrap_or_else(|| panic!("a question: {no:#}"))
}

fn not_the_owners(no: &anyhow::Error) -> &NotTheOwners {
    no.downcast_ref::<NotTheOwners>()
        .unwrap_or_else(|| panic!("refused as not the owner's: {no:#}"))
}

/// Nothing of `org`'s is in `reg`'s home: no files, no entry.
fn nothing_of(reg: &Registry, org: &Org) {
    assert!(
        !reg.modules_dir().join(&org.slug).exists(),
        "{}'s directory",
        org.slug
    );
    let lock = Lockfile::load(&reg.lock_path()).unwrap();
    assert!(
        lock.modules.iter().all(|m| m.organization().is_none()),
        "{:?}",
        lock.modules
    );
}

/// The first module of an organization is not installed until the user
/// says yes — to the organization and to its keys, by fingerprint. Then it
/// stands beside the team's module of the same name, and the next module
/// of that organization asks nothing.
#[test]
fn the_first_module_of_an_organization_asks_and_the_next_does_not() {
    let (_held, web, reg) = start("org-first");
    let org1 = Org::new("org1", "Org One");
    let (key, old, leaked) = (
        Signer::new("org1"),
        Signer::new("org1 old"),
        Signer::new("org1 leaked"),
    );
    web.keys_of(
        &org1,
        &[
            (&key, "active"),
            (&old, "retired"),
            (&leaked, "compromised"),
        ],
    );
    let theirs = tree("probe", "1.0.0", "org1");
    web.publish_of(
        &org1,
        "probe",
        "1.0.0",
        &theirs,
        Some(&signed_as(&key, "org1", &theirs)),
    );
    // The team's module of the same name, installed first.
    let teams = tree("probe", "1.0.0", "team");
    web.release("probe", "", "1.0.0", &teams);
    reg.add("probe").unwrap();

    // Asked for, and nobody has agreed to anything: a question, with the
    // keys to look at — the whole list, less the one that is compromised.
    let no = reg.add("org1/probe").unwrap_err();
    let asked = question(&no);
    assert!(asked.first);
    assert_eq!(
        (asked.name.as_str(), asked.slug.as_str()),
        ("Org One", "org1")
    );
    assert_eq!(asked.workspace_id, org1.id);
    assert_eq!(
        (asked.module.as_str(), asked.version.as_str()),
        ("org1/probe", "1.0.0")
    );
    assert_eq!(asked.signed_by, key.fingerprint);
    let fingerprints: Vec<&str> = asked.keys.iter().map(|k| k.fingerprint.as_str()).collect();
    assert_eq!(fingerprints, [key.fingerprint, old.fingerprint]);
    assert_eq!(asked.keys[1].state, "retired");
    let said = no.to_string();
    assert!(
        said.contains("published by Org One (org1), not by the Barracuda team")
            && said.contains(key.fingerprint),
        "{said}"
    );
    // Nothing installed, and nothing recorded: "no" is as if never asked.
    nothing_of(&reg, &org1);
    assert!(!home_of(&reg).join("organizations.json").exists());
    assert!(
        question(&reg.add("org1/probe").unwrap_err()).first,
        "asked again"
    );

    // A yes to another organization, or to keys that are not the one that
    // signed, is not a yes to this.
    let other = Org::new("org2", "Org Two");
    for not_this in [yes(&other, &[&key]), yes(&org1, &[&old]), yes(&org1, &[])] {
        let no = registry(&home_of(&reg))
            .agreeing(not_this)
            .add("org1/probe")
            .unwrap_err();
        question(&no);
    }
    nothing_of(&reg, &org1);

    // Yes, to both keys shown: installed, as org1's, beside the team's.
    let report = registry(&home_of(&reg))
        .agreeing(yes(&org1, &[&key, &old, &leaked]))
        .add("org1/probe")
        .unwrap();
    assert_eq!(report.installed.len(), 1);
    let entry = &report.installed[0];
    assert_eq!(entry.full_name(), "org1/probe");
    assert_eq!(
        entry.owner,
        Some(LockOwner::Workspace {
            id: org1.id.clone(),
            slug: "org1".into()
        })
    );
    assert_eq!(entry.installed[0].fingerprint, key.fingerprint);
    let read = |owner: &str| {
        std::fs::read_to_string(reg.modules_dir().join(owner).join("probe/1.0.0/main.py")).unwrap()
    };
    assert_eq!(read("org1"), "# org1's probe 1.0.0\n");
    assert_eq!(read("barracuda"), "# team's probe 1.0.0\n");
    let lock = Lockfile::load(&reg.lock_path()).unwrap();
    assert_eq!(lock.entry("probe").unwrap().owner, Some(LockOwner::Team));

    // On record: the organization, and the keys that were shown and
    // agreed to — not one that was named and never on the question.
    let on_record = Organizations::load(&home_of(&reg)).unwrap();
    let org = on_record.get(&org1.id).expect("agreed to");
    assert_eq!((org.slug.as_str(), org.name.as_str()), ("org1", "Org One"));
    assert!(on_record.confirmed(&org1.id, key.fingerprint));
    assert!(on_record.confirmed(&org1.id, old.fingerprint));
    assert!(!on_record.confirmed(&org1.id, leaked.fingerprint));
    assert_eq!(org.keys.len(), 2);

    // Another module of theirs, and a newer version of this one, signed
    // with a confirmed key: no question — the retired key's too.
    let second = tree("sysinfo", "0.9.0", "org1");
    web.publish_of(
        &org1,
        "sysinfo",
        "0.9.0",
        &second,
        Some(&signed_as(&old, "org1", &second)),
    );
    let report = reg.add("org1/sysinfo").unwrap();
    assert_eq!(report.installed[0].full_name(), "org1/sysinfo");
    let newer = tree("probe", "1.1.0", "org1");
    web.publish_of(
        &org1,
        "probe",
        "1.1.0",
        &newer,
        Some(&signed_as(&key, "org1", &newer)),
    );
    reg.add("org1/probe").unwrap();
    assert_eq!(
        std::fs::read_to_string(reg.modules_dir().join("org1/probe/1.1.0/main.py")).unwrap(),
        "# org1's probe 1.1.0\n"
    );
    assert_eq!(
        read("barracuda"),
        "# team's probe 1.0.0\n",
        "the team's is as it was"
    );
}

/// A module is its owner's or it is not installed: signed by the team, by
/// another organization, by a key that left the list, by nobody, or over
/// another statement — refused, whatever the user agreed to.
#[test]
fn what_is_not_signed_by_its_owner_is_never_installed() {
    let (_held, web, reg) = start("org-refused");
    let (org1, org2) = (Org::new("org1", "Org One"), Org::new("org2", "Org Two"));
    let (key1, key2, leaked) = (
        Signer::new("org1"),
        Signer::new("org2"),
        Signer::new("leaked"),
    );
    web.keys_of(&org1, &[(&key1, "active"), (&leaked, "compromised")]);
    web.keys_of(&org2, &[(&key2, "active")]);
    let theirs = tree("probe", "1.0.0", "org1");
    // The user has agreed to everything there is to agree to.
    let agreeing = |reg: &Registry| {
        registry(&home_of(reg))
            .agreeing(yes(&org1, &[&key1, &key2, &leaked, team()]))
            .agreeing(yes(&org2, &[&key1, &key2, &leaked, team()]))
    };
    let refused = |signature: Option<Vec<u8>>, why: &str| {
        web.publish_of(&org1, "probe", "1.0.0", &theirs, signature.as_deref());
        let no = agreeing(&reg).add("org1/probe").unwrap_err();
        let said = not_the_owners(&no);
        assert_eq!(
            (said.module.as_str(), said.version.as_str()),
            ("org1/probe", "1.0.0")
        );
        assert!(said.why.contains(why), "{}", said.why);
        nothing_of(&reg, &org1);
        assert!(
            !home_of(&reg).join("organizations.json").exists(),
            "nothing was agreed to by it"
        );
    };

    // The team's key — over the organization's statement, and over the
    // team's own form of it.
    refused(
        Some(signed_as(team(), "org1", &theirs)),
        "not on the list of signing keys of the organization Org One",
    );
    refused(Some(signed_as_the_team(team(), &theirs)), "not on the list");
    // Another organization's key.
    refused(Some(signed_as(&key2, "org1", &theirs)), "not on the list");
    // Its own key, over the team's form of the statement, and over
    // another organization's: a signature made for something else.
    refused(Some(signed_as_the_team(&key1, &theirs)), "does not match");
    refused(Some(signed_as(&key1, "org2", &theirs)), "does not match");
    // A key that is on its list as compromised, and no signature at all.
    refused(Some(signed_as(&leaked, "org1", &theirs)), "not on the list");
    refused(None, "no signature");
    // Files other than the ones that were signed.
    let other = tree("probe", "1.0.0", "somebody");
    refused(Some(signed_as(&key1, "org1", &other)), "does not match");

    // One organization lists another's public key as its own, and hands
    // out that one's signed module under its own name: the statement
    // names org1, and it is not org2's.
    web.keys_of(&org2, &[(&key2, "active"), (&key1, "active")]);
    web.publish_of(
        &org2,
        "probe",
        "1.0.0",
        &theirs,
        Some(&signed_as(&key1, "org1", &theirs)),
    );
    let no = agreeing(&reg).add("org2/probe").unwrap_err();
    assert!(not_the_owners(&no).why.contains("does not match"), "{no:#}");
    nothing_of(&reg, &org2);

    // The website gives a module of another owner for the one asked for.
    web.publish_of(
        &org2,
        "swapped",
        "1.0.0",
        &theirs,
        Some(&signed_as(&key2, "org2", &theirs)),
    );
    let document = web.document("/site/api/v1/modules/org2/swapped/versions/latest");
    web.put(
        "/site/api/v1/modules/org1/swapped/versions/latest",
        200,
        document,
    );
    let no = format!("{:#}", agreeing(&reg).add("org1/swapped").unwrap_err());
    assert!(
        no.contains("asked for org1/swapped latest, answered with org2/"),
        "{no}"
    );
    nothing_of(&reg, &org1);
    // Its keys cannot be had: not installed, and not on anybody's word.
    let org3 = Org::new("org3", "Org Three");
    web.publish_of(
        &org3,
        "probe",
        "1.0.0",
        &theirs,
        Some(&signed_as(&key1, "org3", &theirs)),
    );
    let no = agreeing(&reg).add("org3/probe").unwrap_err();
    assert!(
        format!("{no:#}")
            .contains("signing keys of the organization Org Three could not be fetched"),
        "{no:#}"
    );
    nothing_of(&reg, &org3);

    // And the team's module is not an organization's: signed by an
    // organization's key it is refused as it always was.
    let teams = tree("probe", "1.0.0", "team");
    web.publish(
        "probe",
        "",
        "1.0.0",
        &teams,
        Some(&signed_as_the_team(&key1, &teams)),
        &[],
    );
    let no = agreeing(&reg).add("probe").unwrap_err();
    assert!(no.downcast_ref::<UnsignedModules>().is_some(), "{no:#}");
    assert!(Lockfile::load(&reg.lock_path()).unwrap().modules.is_empty());
}

/// A key the user has not confirmed is asked about, by itself: the
/// organization is known, the key is new.
#[test]
fn a_new_key_of_a_known_organization_is_asked_about() {
    let (_held, web, reg) = start("org-new-key");
    let org1 = Org::new("org1", "Org One");
    let (key, new) = (Signer::new("org1"), Signer::new("org1 new"));
    web.keys_of(&org1, &[(&key, "active")]);
    let first = tree("probe", "1.0.0", "org1");
    web.publish_of(
        &org1,
        "probe",
        "1.0.0",
        &first,
        Some(&signed_as(&key, "org1", &first)),
    );
    registry(&home_of(&reg))
        .agreeing(yes(&org1, &[&key]))
        .add("org1/probe")
        .unwrap();

    // A new key appears on the list, and the next version is signed with it.
    web.keys_of(&org1, &[(&key, "active"), (&new, "active")]);
    let second = tree("probe", "2.0.0", "org1");
    web.publish_of(
        &org1,
        "probe",
        "2.0.0",
        &second,
        Some(&signed_as(&new, "org1", &second)),
    );
    let no = reg.add("org1/probe").unwrap_err();
    let asked = question(&no);
    assert!(!asked.first, "the organization is known");
    let fingerprints: Vec<&str> = asked.keys.iter().map(|k| k.fingerprint.as_str()).collect();
    assert_eq!(fingerprints, [new.fingerprint], "the new key only");
    assert_eq!(asked.signed_by, new.fingerprint);
    assert!(
        no.to_string()
            .contains("a key of Org One (org1) that you have not confirmed"),
        "{no}"
    );
    // What was installed is still what runs.
    let lock = Lockfile::load(&reg.lock_path()).unwrap();
    assert_eq!(lock.by_id("org1/probe").unwrap().version(), "1.0.0");
    assert!(!reg.modules_dir().join("org1/probe/2.0.0").exists());
    assert!(
        !Organizations::load(&home_of(&reg))
            .unwrap()
            .confirmed(&org1.id, new.fingerprint)
    );

    // The old key's fingerprint is not an answer to the new one.
    let no = registry(&home_of(&reg))
        .agreeing(yes(&org1, &[&key]))
        .add("org1/probe")
        .unwrap_err();
    assert!(!question(&no).first);
    // The new one's is.
    registry(&home_of(&reg))
        .agreeing(yes(&org1, &[&new]))
        .add("org1/probe")
        .unwrap();
    let lock = Lockfile::load(&reg.lock_path()).unwrap();
    assert_eq!(lock.by_id("org1/probe").unwrap().version(), "2.0.0");
    let on_record = Organizations::load(&home_of(&reg)).unwrap();
    assert!(
        on_record.confirmed(&org1.id, new.fingerprint)
            && on_record.confirmed(&org1.id, key.fingerprint)
    );
}

/// The settings: who was agreed to, with which keys and which modules; and
/// taking it back, which forgets the keys, leaves the modules, and makes
/// the next install ask as the first time.
#[test]
fn an_agreement_is_shown_and_can_be_taken_back() {
    let (_held, web, reg) = start("org-settings");
    let (org1, org2) = (Org::new("org1", "Org One"), Org::new("org2", "Org Two"));
    let (key1, key2) = (Signer::new("org1"), Signer::new("org2"));
    web.keys_of(&org1, &[(&key1, "active")]);
    web.keys_of(&org2, &[(&key2, "active")]);
    assert_eq!(reg.organizations().unwrap(), OrganizationsShown::default());
    for (org, key, name) in [
        (&org1, &key1, "probe"),
        (&org1, &key1, "sysinfo"),
        (&org2, &key2, "probe"),
    ] {
        let dir = tree(name, "1.0.0", &org.slug);
        web.publish_of(
            org,
            name,
            "1.0.0",
            &dir,
            Some(&signed_as(key, &org.slug, &dir)),
        );
        registry(&home_of(&reg))
            .agreeing(yes(org, &[key]))
            .add(&format!("{}/{name}", org.slug))
            .unwrap();
    }

    let shown = reg.organizations().unwrap();
    assert!(shown.taken_back.is_empty());
    let slugs: Vec<&str> = shown
        .agreed
        .iter()
        .map(|o| o.organization.slug.as_str())
        .collect();
    assert_eq!(slugs, ["org1", "org2"]);
    let first = &shown.agreed[0];
    assert_eq!(
        (first.id.as_str(), first.organization.name.as_str()),
        (org1.id.as_str(), "Org One")
    );
    assert_eq!(first.modules, ["org1/probe", "org1/sysinfo"]);
    assert_eq!(
        first.organization.keys.keys().collect::<Vec<_>>(),
        [key1.fingerprint]
    );
    assert_eq!(shown.agreed[1].modules, ["org2/probe"]);

    // Somebody who was never agreed to: said, and nothing changes.
    let no = reg.withdraw("org3").unwrap_err().to_string();
    assert!(
        no.contains("org3 is not an organization you agreed to"),
        "{no}"
    );
    assert_eq!(reg.organizations().unwrap(), shown);

    // Taken back, by its short name: org1 and its keys are forgotten, its
    // modules stay where they are, and org2 is as it was.
    let gone = reg.withdraw("org1").unwrap();
    assert_eq!(gone.id, org1.id);
    let after = reg.organizations().unwrap();
    assert_eq!(after.agreed.len(), 1);
    assert_eq!(after.agreed[0], shown.agreed[1]);
    assert_eq!(after.taken_back, ["org1/probe", "org1/sysinfo"]);
    let on_record = Organizations::load(&home_of(&reg)).unwrap();
    assert!(!on_record.confirmed(&org1.id, key1.fingerprint));
    assert!(on_record.confirmed(&org2.id, key2.fingerprint));
    assert!(reg.modules_dir().join("org1/probe/1.0.0/main.py").exists());
    let lock = Lockfile::load(&reg.lock_path()).unwrap();
    assert!(reg.taken_back(lock.by_id("org1/probe").unwrap()));
    assert!(!reg.taken_back(lock.by_id("org2/probe").unwrap()));
    assert!(reg.withdraw("org1").is_err(), "once");

    // No version of it is taken now: a newer one, signed with the key that
    // was confirmed before, is asked about as the first time.
    let newer = tree("probe", "2.0.0", "org1");
    web.publish_of(
        &org1,
        "probe",
        "2.0.0",
        &newer,
        Some(&signed_as(&key1, "org1", &newer)),
    );
    let no = reg.add("org1/probe").unwrap_err();
    assert!(question(&no).first);
    assert!(!reg.modules_dir().join("org1/probe/2.0.0").exists());
    assert_eq!(lock.by_id("org1/probe").unwrap().version(), "1.0.0");

    // Agreed again, by workspace id this time it is taken back.
    registry(&home_of(&reg))
        .agreeing(yes(&org1, &[&key1]))
        .add("org1/probe")
        .unwrap();
    assert!(reg.organizations().unwrap().taken_back.is_empty());
    reg.withdraw(&org1.id).unwrap();
    assert_eq!(reg.organizations().unwrap().agreed.len(), 1);
}

/// Nobody is signed in, and no workspace is the current one: an
/// organization's public module is installed after the user agreed to
/// that organization — asked once. After that its updates and its other
/// modules come with no question, and no token is sent anywhere.
#[test]
fn with_no_sign_in_an_organizations_public_module_is_installed_after_agreeing_once() {
    let (_held, web, reg) = start("org-open");
    let home = home_of(&reg);
    let org1 = Org::new("org1", "Org One");
    let key = Signer::new("org1");
    web.keys_of(&org1, &[(&key, "active")]);
    web.revoked(&[]);
    let publish = |name: &str, version: &str| {
        let theirs = tree(name, version, "org1");
        web.publish_of(
            &org1,
            name,
            version,
            &theirs,
            Some(&signed_as(&key, "org1", &theirs)),
        );
    };
    publish("open", "1.0.0");
    let version = |name: &str| {
        let lock = Lockfile::load(&home.join("limen.lock")).unwrap();
        lock.by_id(&format!("org1/{name}"))
            .map(|e| e.version().to_string())
    };

    // No sign-in at all, and one with nobody in it: asked first, by the
    // organization's name and its keys, and nothing is installed.
    for nobody in [registry(&home), registry(&home).signed_in(Arc::new(Nobody))] {
        let no = nobody.add("org1/open").unwrap_err();
        let asked = question(&no);
        assert_eq!(asked.slug, "org1");
        assert_eq!(asked.name, "Org One");
        nothing_of(&nobody, &org1);
    }
    // Agreed: installed, and it runs with no workspace.
    let report = registry(&home)
        .agreeing(yes(&org1, &[&key]))
        .add("org1/open")
        .unwrap();
    assert_eq!(report.installed.len(), 1);
    assert_eq!(version("open").as_deref(), Some("1.0.0"));
    assert!(
        loadable(&home, None)
            .dirs
            .iter()
            .any(|dir| dir.ends_with("org1/open/1.0.0"))
    );
    // It is not the team's, and is never marked as that.
    let lock = Lockfile::load(&home.join("limen.lock")).unwrap();
    let entry = lock.by_id("org1/open").unwrap();
    assert_eq!(registry(&home).standing(entry), Standing::ThirdParty);
    // Not a workspace's own version: nothing about access is said of it.
    assert_eq!(registry(&home).not_updated(entry), None);

    // Agreed once: an update, and another module of theirs, with no
    // question — whoever is or is not signed in.
    publish("open", "1.1.0");
    web.put(
        "/site/api/v1/modules",
        200,
        format!(
            r#"{{"modules":[{{"name":"open","owner":{},"version":"1.1.0","visibility":"public","language":"python"}}]}}"#,
            org1.owner()
        ),
    );
    let newer = registry(&home).public_updates(true).unwrap();
    assert_eq!(newer.get("org1/open").map(String::as_str), Some("1.1.0"));
    let report = registry(&home)
        .signed_in(Arc::new(Nobody))
        .update(None)
        .unwrap();
    assert!(report.refused.is_empty(), "{:?}", report.refused);
    assert_eq!(report.installed.len(), 1, "{:?}", report.notes);
    assert_eq!(version("open").as_deref(), Some("1.1.0"));
    assert!(registry(&home).public_updates(true).unwrap().is_empty());
    publish("second", "0.1.0");
    assert_eq!(
        registry(&home).add("org1/second").unwrap().installed.len(),
        1
    );
    let report = registry(&home).update(None).unwrap();
    assert!(report.installed.is_empty() && report.refused.is_empty());
    assert!(
        report
            .notes
            .iter()
            .any(|n| n == "org1/open: nothing newer released"),
        "{:?}",
        report.notes
    );
    // Another organization is another question.
    let org2 = Org::new("org2", "Org Two");
    let key2 = Signer::new("org2");
    web.keys_of(&org2, &[(&key2, "active")]);
    let theirs = tree("open", "1.0.0", "org2");
    web.publish_of(
        &org2,
        "open",
        "1.0.0",
        &theirs,
        Some(&signed_as(&key2, "org2", &theirs)),
    );
    let no = registry(&home).add("org2/open").unwrap_err();
    assert_eq!(question(&no).slug, "org2");

    // The website takes the module away from everybody: it stays, runs,
    // and is not updated — said, and not a failure.
    for at in ["versions/latest", "versions/1.1.0"] {
        web.put(
            &format!("/site/api/v1/modules/org1/open/{at}"),
            404,
            r#"{"error":"module_not_found","error_description":"No such module."}"#,
        );
    }
    let report = registry(&home).update(Some("org1/open")).unwrap();
    assert!(report.refused.is_empty() && report.installed.is_empty());
    assert!(
        report.notes[0].contains("the website no longer has it for anybody"),
        "{:?}",
        report.notes
    );
    assert_eq!(version("open").as_deref(), Some("1.1.0"));

    // Nothing of all this was asked with a token.
    assert!(
        web.requests("/org1/")
            .iter()
            .chain(&web.requests("/id-of-org1/"))
            .all(|head| !head.contains("Authorization")),
        "no sign-in was sent"
    );
}

/// The organization that published an installed module is gone: the
/// module stays and runs, is marked "the publisher no longer exists",
/// and an update says so and fails nothing. A public module has a page
/// on the website where it is reported; Limen asks nothing there.
#[test]
fn a_gone_publisher_is_said_and_the_module_runs_on() {
    let (_held, web, reg) = start("org-gone");
    let home = home_of(&reg);
    let org1 = Org::new("org1", "Org One");
    let key = Signer::new("org1");
    web.keys_of(&org1, &[(&key, "active")]);
    web.revoked(&[]);
    let theirs = tree("left", "1.0.0", "org1");
    web.publish_of(
        &org1,
        "left",
        "1.0.0",
        &theirs,
        Some(&signed_as(&key, "org1", &theirs)),
    );
    let listed = |gone: bool| {
        let owner = match gone {
            true => org1.owner().replacen('{', r#"{"gone":true,"#, 1),
            false => org1.owner(),
        };
        web.put(
            "/site/api/v1/modules",
            200,
            format!(
                r#"{{"modules":[{{"name":"left","owner":{owner},"version":"1.0.0","visibility":"public","language":"python"}}]}}"#
            ),
        );
        limen_registry::list_modules(Wait::Yes).unwrap()
    };
    registry(&home)
        .agreeing(yes(&org1, &[&key]))
        .add("org1/left")
        .unwrap();
    let entry = || {
        let lock = Lockfile::load(&home.join("limen.lock")).unwrap();
        lock.by_id("org1/left").unwrap().clone()
    };

    // Its page, where it is reported: on the website, by owner and name.
    let page = registry(&home).report_page(&entry()).unwrap();
    assert_eq!(
        page,
        format!(
            "{}/modules/org1/left",
            web.site_api().replace("/api/v1", "")
        )
    );
    assert_eq!(limen_registry::module_page("org1", "../left"), None);

    // The publisher is there: nothing is said of the module.
    assert!(!listed(false)[0].owner.as_ref().unwrap().gone);
    assert!(!registry(&home).publisher_gone(&entry()));
    assert_eq!(registry(&home).not_updated(&entry()), None);

    // Gone, by the website's list: marked, with nobody signed in and in
    // no workspace; it runs as it did.
    assert!(listed(true)[0].owner.as_ref().unwrap().gone);
    assert!(
        web.asked("").iter().all(|path| !path.ends_with("/report")),
        "Limen reports nothing itself"
    );
    for reg in [registry(&home), registry(&home).signed_in(Arc::new(Nobody))] {
        assert!(reg.publisher_gone(&entry()));
        assert_eq!(reg.not_updated(&entry()), Some(NotUpdated::PublisherGone));
    }
    assert!(
        loadable(&home, None)
            .dirs
            .iter()
            .any(|dir| dir.ends_with("org1/left/1.0.0"))
    );
    // An update: said, in the same words, and not a failure — whether
    // the website still has the module or not.
    let said = "org1/left: the publisher no longer exists; there will be no updates. It stays \
                as it is, and runs";
    web.put(
        "/site/api/v1/modules/org1/left/versions/latest",
        200,
        web.document("/site/api/v1/modules/org1/left/versions/1.0.0")
            .replacen(r#""owner":{"#, r#""owner":{"gone":true,"#, 1),
    );
    let report = registry(&home).update(Some("org1/left")).unwrap();
    assert!(report.refused.is_empty() && report.installed.is_empty());
    assert_eq!(report.notes, [said]);
    web.put(
        "/site/api/v1/modules/org1/left/versions/latest",
        404,
        r#"{"error":"module_not_found","error_description":"No such module."}"#,
    );
    let report = registry(&home).update(Some("org1/left")).unwrap();
    assert!(report.refused.is_empty() && report.installed.is_empty());
    assert_eq!(report.notes, [said]);
    assert_eq!(entry().version(), "1.0.0");
}

struct Nobody;

impl website::SignedIn for Nobody {
    fn token(&self) -> Result<String, MemberError> {
        Err(MemberError::NotSignedIn("nobody".into()))
    }
    fn renewed(&self) -> Result<String, MemberError> {
        Err(MemberError::NotSignedIn("nobody".into()))
    }
}
