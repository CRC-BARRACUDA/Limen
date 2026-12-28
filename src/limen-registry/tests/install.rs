//! Installing from the website, the one place a module comes from — and
//! the checks made on what it gives.
//!
//! A website that is broken, or is not ours any more, must not be able to
//! get anything installed; and with the website out of reach nothing is
//! asked anywhere else.

mod support;

use limen_registry::*;
use support::{Fake, Reply, copy, fixture, module, site, test_keys, tmp};

const P: &str = "/site/api/v1";

fn registry() -> Registry {
    Registry::new(tmp("home")).with_keys(test_keys())
}

fn signature() -> Vec<u8> {
    std::fs::read(fixture("limen-module.asc")).unwrap()
}

/// What was asked that is not the website's API: there is nothing else to
/// ask, so nothing.
fn asked_elsewhere(web: &Fake) -> Vec<String> {
    web.asked("")
        .into_iter()
        .filter(|path| !path.starts_with(P))
        .collect()
}

/// A module as an older Limen installed it from `repo`: the files of `tree`
/// in a directory of its version, and a `git` entry on record.
fn installed_from_repository(
    reg: &Registry,
    repo: &str,
    tree: &std::path::Path,
    signed_by: &str,
) -> LockEntry {
    let manifest = std::fs::read_to_string(tree.join("limen.toml")).unwrap();
    let field = |key: &str| {
        let line = manifest
            .lines()
            .find(|l| l.starts_with(&format!("{key} = ")))
            .unwrap();
        line.split('"').nth(1).unwrap().to_string()
    };
    let (name, version) = (field("name"), field("version"));
    // By the repository, as the move puts it: the team's, or anybody's.
    let owner = if limen_registry::is_team_repo(repo) {
        "barracuda"
    } else {
        "github"
    };
    let dir = reg.modules_dir().join(owner).join(&name).join(&version);
    copy(tree, &dir);
    let entry = LockEntry {
        name,
        source: "git".into(),
        repo: repo.into(),
        path: String::new(),
        active: Some(version.clone()),
        owner: None,
        active_in: Default::default(),
        installed: vec![Installed {
            version: version.clone(),
            digest: digest_dir(&dir).unwrap(),
            signed_by: signed_by.into(),
            fingerprint: String::new(),
            commit: "abc1234".into(),
            branch: format!("v{version}"),
            only_in: Vec::new(),
        }],
    };
    let mut lock = Lockfile::load(&reg.lock_path()).unwrap();
    lock.upsert(entry.clone());
    lock.save(&reg.lock_path()).unwrap();
    entry
}

#[test]
fn a_catalogue_module_comes_from_the_website_signed() {
    let (_held, web) = site();
    let slug = "CRC-BARRACUDA/limen-web-signed";
    web.catalogue(&[("signed-demo", slug, "1.2.3")]);
    web.publish("signed-demo", slug, "1.2.3", &fixture("signed-module"), Some(&signature()), &[]);

    let reg = registry();
    let report = reg.add("signed-demo").unwrap();
    let entry = &report.installed[0];
    assert_eq!(
        (entry.name.as_str(), entry.version()),
        ("signed-demo", "1.2.3")
    );
    assert_eq!(
        entry.signed_by(),
        "test team",
        "checked here, against the files as fetched"
    );
    // On record as the website's module, the team's: by its name, with no
    // repository — and with the key that signed it, by its fingerprint.
    assert_eq!(
        (entry.source.as_str(), entry.origin().as_str()),
        ("website", "the Barracuda team")
    );
    assert_eq!(
        (entry.owner.clone(), entry.repo.as_str()),
        (Some(LockOwner::Team), "")
    );
    assert_eq!(
        entry.current().unwrap().fingerprint,
        std::fs::read_to_string(fixture("fingerprint.txt"))
            .unwrap()
            .trim()
    );
    // The commit its sources were published from; no branch or tag: it
    // was not taken from a repository.
    assert_eq!((entry.branch(), entry.commit()), ("", "0123456"));
    // In a directory of its version.
    assert!(
        reg.modules_dir()
            .join("barracuda/signed-demo/1.2.3/limen.toml")
            .is_file()
    );
    assert_eq!(
        reg.dir_of(entry),
        Some(reg.modules_dir().join("barracuda/signed-demo/1.2.3"))
    );
    assert_eq!(
        report.notes,
        ["signed-demo: release 1.2.3, from the website"]
    );
    assert_eq!(asked_elsewhere(web), Vec::<String>::new());
    assert_eq!(reg.verify().unwrap()[0].status, VerifyStatus::Ok);
}

#[test]
fn with_the_website_down_nothing_is_installed_and_nobody_else_is_asked() {
    let (_held, web) = site();
    let slug = "CRC-BARRACUDA/limen-web-down";
    web.catalogue(&[("signed-demo", slug, "1.2.3")]);
    web.publish(
        "signed-demo",
        slug,
        "1.2.3",
        &fixture("signed-module"),
        Some(&signature()),
        &[],
    );
    let before = web.asked("").len();

    // Each way the website can fail to be the registry.
    let down = [
        Reply::new(503, r#"{"error":"registry_unavailable"}"#),
        Reply::new(500, ""),
        Reply::new(404, r#"{"error":"not_found"}"#),
        Reply::new(200, "<html>Sign in to the hotel's network</html>"),
    ];
    for reply in down {
        web.say(
            &format!("{P}/modules/barracuda/signed-demo/versions/latest"),
            vec![reply.clone()],
        );
        let reg = registry();
        let err = format!("{:#}", reg.add("signed-demo").unwrap_err());
        assert!(
            err.contains("signed-demo was not installed; try again later")
                && err.contains("the website is unavailable"),
            "HTTP {}: {err}",
            reply.status
        );
        assert!(reg.list().unwrap().is_empty() && !reg.modules_dir().join("barracuda/signed-demo").exists());
    }
    // Nobody listening at all.
    limen_registry::set_website(Some("http://127.0.0.1:9/api/v1".into()));
    let err = format!("{:#}", registry().add("signed-demo").unwrap_err());
    assert!(err.contains("the website is unavailable"), "{err}");

    assert_eq!(asked_elsewhere(web), Vec::<String>::new());
    // And it is asked afresh each time: there is no "down for now" to wait
    // out once it is back.
    assert_eq!(web.asked("").len(), before + 4);
    limen_registry::set_website(Some(web.site_api()));
    web.publish(
        "signed-demo",
        slug,
        "1.2.3",
        &fixture("signed-module"),
        Some(&signature()),
        &[],
    );
    assert_eq!(
        registry().add("signed-demo").unwrap().installed[0].version(),
        "1.2.3"
    );
}

#[test]
fn the_website_going_down_between_two_answers_installs_nothing() {
    let (_held, web) = site();
    let slug = "CRC-BARRACUDA/limen-web-halfway";
    // Listed, described — and then the file is not there to download.
    web.catalogue(&[("signed-demo", slug, "1.2.3")]);
    web.publish("signed-demo", slug, "1.2.3", &fixture("signed-module"), Some(&signature()), &[]);
    web.say(&format!("{P}/modules/barracuda/signed-demo/versions/1.2.3/source"), vec![Reply::new(502, "<html>Bad Gateway</html>")]);

    let reg = registry();
    let err = format!("{:#}", reg.add("signed-demo").unwrap_err());
    assert!(
        err.contains("downloading signed-demo 1.2.3") && err.contains("the website is unavailable"),
        "{err}"
    );
    assert!(reg.list().unwrap().is_empty() && !reg.modules_dir().join("barracuda/signed-demo").exists());
    assert!(
        !reg.modules_dir().parent().unwrap().join(".tmp").exists(),
        "nothing half-fetched is left"
    );
    assert_eq!(asked_elsewhere(web), Vec::<String>::new());
}

#[test]
fn what_the_website_gives_is_checked_here_and_not_taken_on_its_word() {
    let (_held, web) = site();
    let slug = "CRC-BARRACUDA/limen-web-checked";
    web.catalogue(&[("signed-demo", slug, "1.2.3")]);

    // Other files than the signed ones, described truthfully by the website.
    let changed = tmp("changed");
    for file in ["limen.toml", "main.py"] {
        std::fs::copy(fixture("signed-module").join(file), changed.join(file)).unwrap();
    }
    std::fs::write(changed.join("main.py"), "import os  # not what was signed\n").unwrap();
    web.publish("signed-demo", slug, "1.2.3", &changed, Some(&signature()), &[]);
    let reg = registry();
    let err = format!("{:#}", reg.add("signed-demo").unwrap_err());
    assert!(err.contains("does not match"), "{err}");
    assert!(reg.list().unwrap().is_empty());

    // No signature: refused, and nothing of it is kept. There is no saying
    // yes to it; what is said is where a module of one's own goes.
    web.publish("signed-demo", slug, "1.2.3", &fixture("signed-module"), None, &[]);
    let reg = registry();
    let refused = reg.add("signed-demo").unwrap_err();
    let unsigned = refused
        .downcast_ref::<UnsignedModules>()
        .expect("as unsigned");
    assert_eq!(unsigned.modules[0].unknown_key, None);
    let said = format!("{refused:#}");
    assert!(
        said.contains("refused, not signed by the Barracuda team: signed-demo 1.2.3")
            && said.contains("modules/local/")
            && said.contains("limen-cli add ./dir"),
        "{said}"
    );
    assert!(reg.list().unwrap().is_empty());
    assert!(!reg.modules_dir().join("barracuda").exists());
    assert!(!reg.modules_dir().parent().unwrap().join(".tmp").exists());

    // A signature by a key that is not one of the trusted ones: the same.
    let by_a_stranger = support::stranger().sign(
        statement(
            "signed-demo",
            "1.2.3",
            &digest_dir(&fixture("signed-module")).unwrap(),
        )
        .as_bytes(),
    );
    web.publish(
        "signed-demo",
        slug,
        "1.2.3",
        &fixture("signed-module"),
        Some(&by_a_stranger),
        &[],
    );
    let reg = registry();
    let refused = reg.add("signed-demo").unwrap_err();
    let unsigned = refused
        .downcast_ref::<UnsignedModules>()
        .expect("as unsigned");
    assert_eq!(
        unsigned.modules[0].unknown_key.as_deref(),
        Some(support::stranger().fingerprint)
    );
    assert!(reg.list().unwrap().is_empty());

    // And an unsigned version of a module that is installed, signed: the
    // update is refused, and the signed one stays and runs.
    web.publish("signed-demo", slug, "1.2.3", &fixture("signed-module"), Some(&signature()), &[]);
    let reg = registry();
    reg.add("signed-demo").unwrap();
    let newer = tmp("newer");
    copy(&fixture("signed-module"), &newer);
    let manifest = std::fs::read_to_string(newer.join("limen.toml")).unwrap();
    std::fs::write(newer.join("limen.toml"), manifest.replace("1.2.3", "1.3.0")).unwrap();
    web.catalogue(&[("signed-demo", slug, "1.3.0")]);
    web.publish("signed-demo", slug, "1.3.0", &newer, None, &[]);
    let refused = reg
        .update(None)
        .and_then(InstallReport::or_refusal)
        .unwrap_err();
    assert!(
        refused.downcast_ref::<UnsignedModules>().is_some(),
        "{refused:#}"
    );
    let still = reg.list().unwrap();
    assert_eq!(
        (still[0].version(), still[0].signed_by()),
        ("1.2.3", "test team")
    );
    assert_eq!(reg.verify().unwrap()[0].status, VerifyStatus::Ok);
    web.catalogue(&[("signed-demo", slug, "1.2.3")]);

    // A good signature, of another version: replayed onto 1.2.4.
    let replayed = tmp("replayed");
    std::fs::copy(fixture("signed-module").join("main.py"), replayed.join("main.py")).unwrap();
    let manifest = std::fs::read_to_string(fixture("signed-module").join("limen.toml")).unwrap();
    std::fs::write(replayed.join("limen.toml"), manifest.replace("1.2.3", "1.2.4")).unwrap();
    web.catalogue(&[("signed-demo", slug, "1.2.4")]);
    web.publish("signed-demo", slug, "1.2.4", &replayed, Some(&signature()), &[]);
    let reg = registry();
    assert!(format!("{:#}", reg.add("signed-demo").unwrap_err()).contains("refused"));

    // The module asked for, answered with another one's files.
    web.catalogue(&[("wanted", slug, "1.2.3")]);
    web.publish("wanted", slug, "1.2.3", &fixture("signed-module"), Some(&signature()), &[]);
    let err = format!("{:#}", reg.add("wanted").unwrap_err());
    assert!(err.contains("the website gave signed-demo 1.2.3 for wanted 1.2.3"), "{err}");
    // And a version other than the one the catalogue listed.
    web.catalogue(&[("signed-demo", slug, "1.2.9")]);
    web.publish("signed-demo", slug, "1.2.9", &fixture("signed-module"), Some(&signature()), &[]);
    let err = format!("{:#}", reg.add("signed-demo").unwrap_err());
    assert!(err.contains("the website gave signed-demo 1.2.3 for signed-demo 1.2.9"), "{err}");

    assert!(reg.list().unwrap().is_empty(), "none of it was installed");
    assert_eq!(
        asked_elsewhere(web),
        Vec::<String>::new(),
        "and none of it sent Limen elsewhere"
    );
}

#[test]
fn an_update_asks_the_website_and_never_goes_down() {
    let (_held, web) = site();
    let slug = "someone/limen-web-mover";
    web.catalogue(&[("mover", slug, "0.1.0")]);
    web.release("mover", slug, "0.1.0", &module("mover", "0.1.0"));
    let reg = registry();
    assert_eq!(reg.add("mover").unwrap().installed[0].version(), "0.1.0");

    // Nothing newer in the catalogue: one question, nothing downloaded.
    let report = reg.update(Some("mover")).unwrap();
    assert!(report.installed.is_empty());
    assert_eq!(report.notes, ["mover: nothing newer released"]);

    // Newer: taken, from the website.
    web.catalogue(&[("mover", slug, "0.2.0")]);
    web.release("mover", slug, "0.2.0", &module("mover", "0.2.0"));
    let report = reg.update(Some("mover")).unwrap();
    assert_eq!(report.installed[0].version(), "0.2.0");
    assert_eq!(report.notes, ["mover: release 0.2.0, from the website"]);

    // A website offering an older one: not an update.
    web.catalogue(&[("mover", slug, "0.1.0")]);
    assert!(reg.update(Some("mover")).unwrap().installed.is_empty());

    // The version it took the place of is kept, to go back to.
    let versions = |reg: &Registry| {
        let mut found: Vec<_> = std::fs::read_dir(reg.modules_dir().join("barracuda/mover"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        found.sort();
        found
    };
    assert_eq!(versions(&reg), ["0.1.0", "0.2.0"]);

    // The website down: said, and nothing else is asked in its place.
    web.say(&format!("{P}/modules"), vec![Reply::new(500, "")]);
    let err = format!(
        "{:#}",
        reg.update(Some("mover"))
            .and_then(InstallReport::or_refusal)
            .unwrap_err()
    );
    assert!(err.contains("the website is unavailable"), "{err}");
    assert_eq!(reg.list().unwrap()[0].version(), "0.2.0");
    assert_eq!(versions(&reg), ["0.1.0", "0.2.0"]);

    assert_eq!(asked_elsewhere(web), Vec::<String>::new());
}

/// An update keeps the version it took the place of, and that one only:
/// what is older, and runs nowhere, goes — from the record and the disk.
/// The same version installed again lets go of nothing.
#[test]
fn the_previous_version_is_kept_and_older_ones_go() {
    let (_held, web) = site();
    let reg = registry();
    let versions = |reg: &Registry| {
        let mut found: Vec<_> = std::fs::read_dir(reg.modules_dir().join("barracuda/keeper"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        found.sort();
        found
    };
    let on_record = |reg: &Registry| -> Vec<String> {
        let entry = reg.list().unwrap().remove(0);
        entry.installed.iter().map(|i| i.version.clone()).collect()
    };
    let release = |version: &str| {
        web.catalogue(&[("keeper", "", version)]);
        web.release("keeper", "", version, &module("keeper", version));
    };
    release("1.0.0");
    reg.add("keeper").unwrap();
    assert_eq!(
        (versions(&reg), on_record(&reg)),
        (vec!["1.0.0".into()], vec!["1.0.0".to_string()])
    );

    release("1.1.0");
    reg.update(None).unwrap();
    assert_eq!(versions(&reg), ["1.0.0", "1.1.0"]);
    assert_eq!(on_record(&reg), ["1.0.0", "1.1.0"]);
    // What the user left in the old version's directory is not touched,
    // and not carried over.
    let old = reg.modules_dir().join("barracuda/keeper/1.0.0");
    let digest_before = reg.list().unwrap()[0].installed[0].digest.clone();
    assert_eq!(digest_dir(&old).unwrap(), digest_before);

    // The same version again: nothing goes.
    reg.add("keeper@1.1.0").unwrap();
    assert_eq!(on_record(&reg), ["1.0.0", "1.1.0"]);
    assert_eq!(versions(&reg), ["1.0.0", "1.1.0"]);

    // The next: 1.1.0 is the previous one now, and 1.0.0 goes.
    release("1.2.0");
    reg.update(None).unwrap();
    assert_eq!(reg.list().unwrap()[0].version(), "1.2.0");
    assert_eq!(on_record(&reg), ["1.1.0", "1.2.0"]);
    assert_eq!(versions(&reg), ["1.1.0", "1.2.0"]);

    // A lockfile that names a version the disk does not have is no ground
    // to delete by: nothing is cleared at the next start.
    std::fs::remove_dir_all(reg.modules_dir().join("barracuda/keeper/1.2.0")).unwrap();
    std::fs::create_dir_all(reg.modules_dir().join("barracuda/keeper/0.9.0")).unwrap();
    std::fs::write(
        reg.modules_dir().join("barracuda/keeper/0.9.0/limen.toml"),
        "",
    )
    .unwrap();
    reg.tidy().unwrap();
    assert_eq!(versions(&reg), ["0.9.0", "1.1.0"]);

    // Removed: every version of it goes.
    assert!(reg.remove("keeper").unwrap());
    assert!(!reg.modules_dir().join("barracuda/keeper").exists());
    assert!(reg.list().unwrap().is_empty());
}

/// `owner/repo` and a URL are no longer a way to install: refused, with the
/// catalogue's name for the module when the website knows the repository.
#[test]
fn a_repository_is_refused_and_the_name_is_suggested() {
    let (_held, web) = site();
    web.catalogue(&[("other", "CRC-BARRACUDA/limen-other", "1.0.0")]);
    web.release(
        "other",
        "CRC-BARRACUDA/limen-other",
        "1.0.0",
        &module("other", "1.0.0"),
    );
    let reg = registry();
    // `a/b` is an owner and a name on the website, never a repository on
    // GitHub: a module of another publisher, asked for there as that.
    // The website has none of these.
    let none = r#"{"error":"module_not_found","error_description":"No such module."}"#;
    for at in [
        "someone/limen-web-outside/versions/latest",
        "someone/limen-web-outside/versions/v0.3.0",
        "someone/limen-web-outside/versions/0.3.0",
        "org1/scan/versions/latest",
    ] {
        web.put(&format!("{P}/modules/{at}"), 404, none);
    }
    for (reference, full) in [
        ("someone/limen-web-outside", "someone/limen-web-outside"),
        (
            "someone/limen-web-outside@v0.3.0",
            "someone/limen-web-outside",
        ),
        ("org1/scan", "org1/scan"),
    ] {
        let err = format!("{:#}", reg.add(reference).unwrap_err());
        assert!(
            err.contains(&format!("no such module on the website: {full}")),
            "{err}"
        );
        assert!(!err.contains("GitHub"), "{err}");
    }
    assert!(
        web.requests("").iter().all(|head| !head.contains("github")),
        "nothing was asked of GitHub"
    );
    // A repository's address: Limen no longer installs from GitHub, and a
    // module of the team's is added by its name.
    for reference in [
        "https://github.com/someone/limen-web-outside",
        "git@github.com:someone/limen-web-outside.git",
        "https://gitlab.com/someone/outside.git",
        "CRC-BARRACUDA/limen-absent",
        "https://github.com/CRC-BARRACUDA/limen-absent",
    ] {
        let err = format!("{:#}", reg.add(reference).unwrap_err());
        assert!(
            err.contains("Limen no longer installs from GitHub")
                && err.contains("added by its name, e.g. `limen-cli add sysinfo`")
                && err.contains(reference),
            "{err}"
        );
        assert!(!err.contains("in the catalogue"), "{err}");
    }
    // One the catalogue has, however the repository is spelled.
    for reference in [
        "CRC-BARRACUDA/limen-other",
        "crc-barracuda/limen-other@v1.0.0",
        "https://github.com/CRC-BARRACUDA/limen-other.git",
    ] {
        let err = format!("{:#}", reg.add(reference).unwrap_err());
        assert!(
            err.contains("Limen no longer installs from GitHub")
                && err.contains("The module in that repository is other in the catalogue"),
            "{err}"
        );
    }
    // The website not answering does not change the refusal.
    web.say(&format!("{P}/modules"), vec![Reply::new(503, "")]);
    let err = format!("{:#}", reg.add("CRC-BARRACUDA/limen-other").unwrap_err());
    assert!(
        err.contains("Limen no longer installs from GitHub"),
        "{err}"
    );
    assert!(reg.list().unwrap().is_empty());

    // `barracuda/<name>` is the same as `<name>`: the team's module.
    web.catalogue(&[("other", "CRC-BARRACUDA/limen-other", "1.0.0")]);
    let report = reg.add("barracuda/other").unwrap();
    assert_eq!(report.installed[0].full_name(), "barracuda/other");
    assert!(reg.remove("barracuda/other").unwrap());
    let report = reg.add("barracuda/other@1.0.0").unwrap();
    assert_eq!(
        (
            report.installed[0].name.as_str(),
            report.installed[0].version()
        ),
        ("other", "1.0.0")
    );
    assert_eq!(
        reg.add("other").unwrap().installed[0].full_name(),
        "barracuda/other"
    );
    assert_eq!(reg.list().unwrap().len(), 1);
    // `local/` and `github/` are Limen's own directories, not publishers.
    let err = format!("{:#}", reg.add("github/other").unwrap_err());
    assert!(err.contains("is no publisher's name"), "{err}");
    // None of it asked GitHub, or anybody but the website.
    assert_eq!(asked_elsewhere(web), Vec::<String>::new());
}

#[test]
fn a_native_modules_library_comes_from_the_website_and_is_checked() {
    let (_held, web) = site();
    let slug = "someone/limen-web-native";
    let dir = tmp("native");
    std::fs::write(
        dir.join("limen.toml"),
        "[module]\nname = \"nat\"\nversion = \"1.0.0\"\nlanguage = \"native\"\nabi = \"native\"\nentry = \"nat\"\n",
    )
    .unwrap();
    let library = std::fs::read(fixture("native-lib.bin")).unwrap();
    let signed = std::fs::read(fixture("native-lib.bin.sig")).unwrap();
    let filename = format!("nat-{}-{}{}", std::env::consts::OS, std::env::consts::ARCH, std::env::consts::DLL_SUFFIX);
    web.catalogue(&[("nat", slug, "1.0.0")]);
    let source = support::team_signed(&dir);
    web.publish(
        "nat",
        slug,
        "1.0.0",
        &dir,
        Some(&source),
        &[(&filename, library.clone(), Some(signed.clone()))],
    );

    // The sources and the library are each the team's: the library is in
    // place under the name the host looks for, and the module is signed.
    let reg = registry();
    let report = reg.add("nat").unwrap();
    assert_eq!(report.installed[0].signed_by(), "test team");
    let placed = reg.modules_dir().join("barracuda/nat/1.0.0").join(format!(
        "{}nat{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    ));
    assert_eq!(std::fs::read(&placed).unwrap(), library);
    assert!(
        !reg.modules_dir()
            .join("barracuda/nat/1.0.0/.native-download")
            .exists()
    );

    // A library that is not the one its signature was made over refuses the
    // whole module, whatever the user said.
    let mut other = library.clone();
    other[0] ^= 1;
    web.publish(
        "nat",
        slug,
        "1.0.0",
        &dir,
        Some(&source),
        &[(&filename, other, Some(signed))],
    );
    let reg = registry();
    let err = format!("{:#}", reg.add("nat").unwrap_err());
    assert!(err.contains("does not match"), "{err}");
    assert!(reg.list().unwrap().is_empty());

    // Signed sources with a library nobody signed, or a stranger did, are
    // not the team's module: refused, and nothing of it is kept.
    for by in [None, Some(support::stranger().sign(&library))] {
        web.publish(
            "nat",
            slug,
            "1.0.0",
            &dir,
            Some(&source),
            &[(&filename, library.clone(), by)],
        );
        let reg = registry();
        let refused = reg.add("nat").unwrap_err();
        assert!(
            refused.downcast_ref::<UnsignedModules>().is_some(),
            "{refused:#}"
        );
        assert!(reg.list().unwrap().is_empty());
        assert!(!reg.modules_dir().join("barracuda").exists());
    }
}

#[test]
fn the_background_check_reads_the_catalogue_and_skips_a_round_it_cannot_ask() {
    let (_held, web) = site();
    let installed = |pairs: &[(&str, &str, &str)]| -> Vec<(String, String, String)> {
        pairs.iter().map(|(n, r, v)| (n.to_string(), r.to_string(), v.to_string())).collect()
    };
    let mine = installed(&[
        // The website's own, by name; and an older Limen's installs.
        ("old", "", "1.0.0"),
        ("current", "https://github.com/crc-barracuda/limen-chk-current.git", "2.0.0"),
        ("ahead", "CRC-BARRACUDA/limen-chk-ahead", "3.1.0"),
        ("outside", "someone/limen-chk-outside", "0.1.0"),
    ]);
    web.catalogue(&[
        ("old", "CRC-BARRACUDA/limen-chk-old", "1.1.0"),
        ("current", "CRC-BARRACUDA/limen-chk-current", "2.0.0"),
        ("ahead", "CRC-BARRACUDA/limen-chk-ahead", "3.0.0"),
    ]);

    let before = web.asked("").len();
    let found = available_updates(&mine).unwrap();
    let names: Vec<(&str, &str)> = found
        .iter()
        .map(|(n, v)| (n.as_str(), v.as_str()))
        .collect();
    // What the catalogue does not list has nothing newer: nowhere to ask.
    assert_eq!(names, [("old", "1.1.0")]);
    // One request for all of them.
    assert_eq!(web.asked("").len(), before + 1);

    // Too many requests: no answer this round — and no waiting.
    web.say(&format!("{P}/modules"), vec![Reply::new(429, "{}").header("Retry-After", "1"), Reply::new(200, r#"{"modules":[]}"#)]);
    let started = std::time::Instant::now();
    assert_eq!(available_updates(&mine), None);
    assert!(started.elapsed() < std::time::Duration::from_secs(1));

    // The website down: no answer this round either, and nobody else asked.
    web.say(&format!("{P}/modules"), vec![Reply::new(503, r#"{"error":"registry_unavailable"}"#)]);
    assert_eq!(available_updates(&mine), None);
    assert_eq!(asked_elsewhere(web), Vec::<String>::new());
}

#[test]
fn a_module_is_added_by_its_name_in_the_catalogue() {
    let (_held, web) = site();
    let slug = "CRC-BARRACUDA/limen-byname";
    web.publish("signed-demo", slug, "1.2.3", &fixture("signed-module"), Some(&signature()), &[]);

    // By name: the module is its name, and the entry says the website and
    // the team.
    let reg = registry();
    let report = reg.add("signed-demo").unwrap();
    let entry = &report.installed[0];
    assert_eq!(
        (entry.source.as_str(), entry.owner.clone()),
        ("website", Some(LockOwner::Team))
    );
    assert_eq!((entry.version(), entry.signed_by()), ("1.2.3", "test team"));
    assert_eq!(report.notes, ["signed-demo: release 1.2.3, from the website"]);
    // A version asked for by name.
    assert_eq!(
        registry().add("signed-demo@1.2.3").unwrap().installed[0].version(),
        "1.2.3"
    );
    web.say(
        &format!("{P}/modules/barracuda/signed-demo/versions/9.9.9"),
        vec![Reply::new(404, r#"{"error":"version_not_found"}"#)],
    );
    let err = format!("{:#}", registry().add("signed-demo@9.9.9").unwrap_err());
    assert!(err.contains("the catalogue has no version 9.9.9 of signed-demo"), "{err}");

    // A name the catalogue does not have is not tried as anything else.
    web.say(&format!("{P}/modules/barracuda/nosuch/versions/latest"), vec![Reply::new(404, r#"{"error":"module_not_found"}"#)]);
    let err = format!("{:#}", registry().add("nosuch").unwrap_err());
    assert!(err.contains("no such module in the catalogue: nosuch"), "{err}");

    // The website's module comes from the website: when it cannot be
    // asked, that is said, and nothing else is tried.
    web.say(&format!("{P}/modules/barracuda/signed-demo/versions/latest"), vec![Reply::new(503, r#"{"error":"registry_unavailable"}"#)]);
    let err = format!("{:#}", registry().add("signed-demo").unwrap_err());
    assert!(
        err.contains("the website is unavailable") && err.contains("registry_unavailable"),
        "{err}"
    );
    limen_registry::set_website(None);
    let err = format!("{:#}", registry().add("signed-demo").unwrap_err());
    assert!(
        err.contains("its address is not set") && err.contains("was not installed"),
        "{err}"
    );
    assert_eq!(asked_elsewhere(web), Vec::<String>::new());
}

#[test]
fn a_directory_of_the_name_comes_before_the_catalogue_and_says_so() {
    let (_held, web) = site();
    let before = web.asked(P).len();
    // A module's directory, by a bare name, from where the command is run.
    let work = tmp("cwd");
    let made = module("localmod", "0.0.1");
    std::fs::rename(&made, work.join("localmod-here")).unwrap();
    let was = std::env::current_dir().unwrap();
    std::env::set_current_dir(&work).unwrap();
    let report = registry().add("localmod-here");
    std::env::set_current_dir(was).unwrap();
    let report = report.unwrap();
    assert_eq!(report.installed[0].source, "path");
    assert!(report.notes.iter().any(|n| n.contains("the directory localmod-here that is here")), "{:?}", report.notes);
    assert_eq!(web.asked(P).len(), before, "the website was not asked");

    // A path that is mistyped is a missing directory — not a name to look up.
    let err = format!("{:#}", registry().add(r".\no-such-module").unwrap_err());
    assert!(err.contains("is not a directory"), "{err}");
    assert_eq!(web.asked(P).len(), before);
}

#[test]
fn a_version_the_website_listed_and_then_cannot_give_is_not_installed() {
    let (_held, web) = site();
    let slug = "someone/limen-web-lag";
    web.catalogue(&[("lag", slug, "0.1.0")]);
    web.release("lag", slug, "0.1.0", &module("lag", "0.1.0"));
    let reg = registry();
    reg.add("lag").unwrap();

    // 0.2.0 is listed, then the website stops answering: the update is an
    // error, and what is installed stays as it is.
    web.catalogue(&[("lag", slug, "0.2.0")]);
    web.say(
        &format!("{P}/modules/barracuda/lag/versions/0.2.0"),
        vec![Reply::new(502, "")],
    );
    let err = format!(
        "{:#}",
        reg.update(Some("lag"))
            .and_then(InstallReport::or_refusal)
            .unwrap_err()
    );
    assert!(
        err.contains("asking for lag 0.2.0") && err.contains("the website is unavailable"),
        "{err}"
    );
    assert_eq!(reg.list().unwrap()[0].version(), "0.1.0");
    assert!(
        reg.modules_dir().join("barracuda/lag/0.1.0/limen.toml").is_file()
            && !reg.modules_dir().join("barracuda/lag/0.2.0").exists()
    );
    assert!(
        !reg.modules_dir().parent().unwrap().join(".tmp").exists(),
        "nothing half-fetched is left"
    );
    assert_eq!(asked_elsewhere(web), Vec::<String>::new());
}

#[test]
fn official_is_the_teams_signature_on_the_teams_module_unchanged() {
    let (_held, web) = site();
    let signed = fixture("signed-module");
    let standing = |reg: &Registry, name: &str| {
        let entry = reg.list().unwrap().into_iter().find(|e| e.name == name).unwrap();
        reg.standing(&entry)
    };

    // The team's module, signed, from the website.
    let slug = "CRC-BARRACUDA/limen-mark-web";
    web.catalogue(&[("signed-demo", slug, "1.2.3")]);
    web.publish("signed-demo", slug, "1.2.3", &signed, Some(&signature()), &[]);
    let reg = registry();
    reg.add("signed-demo").unwrap();
    assert_eq!(standing(&reg, "signed-demo"), Standing::Official);
    // A file changed after install: "modified", until it is reinstalled.
    let installed = reg.modules_dir().join("barracuda/signed-demo/1.2.3");
    std::fs::write(installed.join("added.txt"), "x").unwrap();
    assert_eq!(standing(&reg, "signed-demo"), Standing::Modified);
    std::fs::remove_file(installed.join("added.txt")).unwrap();
    assert_eq!(standing(&reg, "signed-demo"), Standing::Official);

    // An older Limen's install from one of the team's repositories, signed
    // — and the website has never answered here (another website, with no
    // catalogue kept): whether it is the website's module of this name is
    // the website's to say, and it has not been asked.
    limen_registry::set_website(Some(format!("{}/never-asked", web.base)));
    let reg = registry();
    installed_from_repository(
        &reg,
        "CRC-BARRACUDA/limen-mark-github",
        &signed,
        "test team",
    );
    assert_eq!(standing(&reg, "signed-demo"), Standing::Unchecked);
    let from_github = reg;

    // The same signed files, from somebody else's repository: genuine, and
    // another module.
    let reg = registry();
    installed_from_repository(&reg, "someone/limen-mark-copy", &signed, "test team");
    assert_eq!(standing(&reg, "signed-demo"), Standing::FromGitHub);
    let copy = reg;

    // The team's repository, not signed.
    let reg = registry();
    installed_from_repository(&reg, "CRC-BARRACUDA/limen-mark-unsigned", &signed, "");
    assert_eq!(standing(&reg, "signed-demo"), Standing::Unchecked);
    limen_registry::set_website(Some(web.site_api()));

    // The website answers, and lists the name as the team's: the
    // installs from the team's repositories are its module. The signed one
    // is official; the one that was not signed is no more so than before;
    // the copy in somebody else's repository stays what it was.
    web.catalogue(&[("signed-demo", "CRC-BARRACUDA/limen-mark-web", "1.2.3")]);
    let listed = limen_registry::website::team_modules(limen_registry::website::Wait::Yes).unwrap();
    assert_eq!(from_github.convert(&listed).unwrap(), ["signed-demo"]);
    assert_eq!(standing(&from_github, "signed-demo"), Standing::Official);
    assert_eq!(reg.convert(&listed).unwrap(), ["signed-demo"]);
    assert_eq!(standing(&reg, "signed-demo"), Standing::ThirdParty);
    assert!(copy.convert(&listed).unwrap().is_empty());
    assert_eq!(standing(&copy, "signed-demo"), Standing::FromGitHub);
    assert_eq!(copy.list().unwrap()[0].repo, "someone/limen-mark-copy");
    // Done once: the entries are the website's now.
    assert!(from_github.convert(&listed).unwrap().is_empty());
    let entry = from_github.list().unwrap().remove(0);
    assert_eq!(
        (
            entry.source.as_str(),
            entry.owner.clone(),
            entry.repo.as_str()
        ),
        ("website", Some(LockOwner::Team), "")
    );

    // A local path is never official, though it is the team's own code.
    let reg = registry();
    reg.add(signed.to_str().unwrap()).unwrap();
    assert_eq!(standing(&reg, "signed-demo"), Standing::Local);
}

#[test]
fn an_organizations_module_is_asked_for_by_its_full_name_only() {
    let (_held, web) = site();
    let at = format!("{P}/modules/org1/scan/versions");
    let document = r#"{"name":"scan","owner":{"kind":"workspace","id":"w1","slug":"org1","name":"One"},
        "version":"2.0.0","visibility":"public","signature":null,"source":{"size":1,"sha256":"00"},"assets":[]}"#;
    web.put(&format!("{at}/latest"), 200, document);
    web.put(&format!("{at}/2.0.0"), 200, document);

    // By its full name it is asked for as the organization's. This one
    // has no files to give and no signature: nothing of it is installed.
    for reg in [registry(), registry()] {
        let err = format!("{:#}", reg.add("org1/scan").unwrap_err());
        assert!(err.contains("scan 2.0.0"), "{err}");
        assert!(reg.list().unwrap().is_empty());
        assert!(!reg.modules_dir().join("org1").exists());
    }
    assert!(!web.asked(&at).is_empty(), "asked for as org1's");

    // The name alone is the team's module, and is asked for as the team's:
    // there is none, and the organization's is not taken for it.
    let none = r#"{"error":"module_not_found","error_description":"No such module."}"#;
    for name in ["scan", "absent"] {
        web.put(
            &format!("{P}/modules/barracuda/{name}/versions/latest"),
            404,
            none,
        );
    }
    let err = format!("{:#}", registry().add("scan").unwrap_err());
    assert!(
        err.contains("no such module in the catalogue: scan"),
        "{err}"
    );
    // Nor when the website answers the team's address with it, or with an
    // owner of a kind not known here: that is not an answer.
    web.put(
        &format!("{P}/modules/barracuda/scan/versions/latest"),
        200,
        document,
    );
    web.put(
        &format!("{P}/modules/barracuda/later/versions/latest"),
        200,
        r#"{"name":"later","owner":{"kind":"federation"},"version":"1.0.0","source":{"size":1,"sha256":"00"}}"#,
    );
    for (name, answered) in [("scan", "org1/scan"), ("later", "?/later")] {
        let err = format!("{:#}", registry().add(name).unwrap_err());
        assert!(
            err.contains(&format!(
                "asked for barracuda/{name} latest, answered with {answered}"
            )),
            "{err}"
        );
    }
    for name in ["scan", "later"] {
        let at = format!("{P}/modules/barracuda/{name}/versions");
        assert!(
            web.asked(&format!("{at}/2.0.0/source")).is_empty()
                && web.asked(&format!("{at}/1.0.0/source")).is_empty()
                && web.asked(&format!("{at}/latest/source")).is_empty(),
            "nothing was downloaded"
        );
    }
    // And `barracuda/x` is the team's x.
    let err = format!("{:#}", registry().add("barracuda/absent").unwrap_err());
    assert!(
        err.contains("no such module in the catalogue: absent"),
        "{err}"
    );

    // The background check offers no update to one of them either, though
    // a module of that name is installed from somewhere.
    web.put(
        &format!("{P}/modules"),
        200,
        r#"{"modules":[{"name":"scan","owner":{"kind":"workspace","id":"w1","slug":"org1","name":"One"},
            "version":"9.0.0","visibility":"public"}]}"#,
    );
    web.put("/api/repos/someone/limen-scan/releases/latest", 404, "{}");
    let mine = vec![(
        "scan".to_string(),
        "someone/limen-scan".to_string(),
        "1.0.0".to_string(),
    )];
    assert_eq!(available_updates(&mine).unwrap().len(), 0);
}

#[test]
fn a_catalogue_module_is_told_by_its_name_not_by_a_repository_of_that_name() {
    let (_held, web) = site();
    web.catalogue(&[("probe", "CRC-BARRACUDA/limen-probe", "2.0.0")]);
    let installed = |repo: &str| vec![("probe".to_string(), repo.to_string(), "1.0.0".to_string())];
    // The module of that name from that repository: the catalogue's version.
    let found = available_updates(&installed(
        "https://github.com/crc-barracuda/limen-probe.git",
    ))
    .unwrap();
    assert_eq!(found.get("probe").map(String::as_str), Some("2.0.0"));
    // Another repository's module that took the name is not the catalogue's.
    assert!(
        available_updates(&installed("someone/limen-probe"))
            .unwrap()
            .is_empty()
    );
}

/// A module is its name. One the website lists with no repository — as a
/// workspace's will have none — installs, updates and is removed like any.
#[test]
fn a_module_with_no_repository_installs_updates_and_goes() {
    let (_held, web) = site();
    web.catalogue(&[("norepo", "", "1.0.0")]);
    web.release("norepo", "", "1.0.0", &module("norepo", "1.0.0"));
    let reg = registry();
    let report = reg.add_by_name("norepo", None).unwrap();
    let entry = &report.installed[0];
    assert_eq!(
        (
            entry.source.as_str(),
            entry.owner.clone(),
            entry.repo.as_str()
        ),
        ("website", Some(LockOwner::Team), "")
    );
    assert_eq!(
        (entry.active.as_deref(), entry.installed.len()),
        (Some("1.0.0"), 1)
    );
    let first = reg.modules_dir().join("barracuda/norepo/1.0.0");
    assert!(first.join("limen.toml").is_file());
    assert_eq!(reg.verify().unwrap()[0].status, VerifyStatus::Ok);

    // What the module wrote in its own directory since: in `tools/`,
    // which is no part of its digest. (Beside its sources it writes
    // nothing: a file added there is a module that is not loaded.)
    std::fs::create_dir_all(first.join("tools")).unwrap();
    std::fs::write(first.join("tools/settings.json"), "{}").unwrap();

    // The background check finds its update by the name alone.
    web.catalogue(&[("norepo", "", "1.1.0")]);
    web.release("norepo", "", "1.1.0", &module("norepo", "1.1.0"));
    let mine = vec![("norepo".to_string(), String::new(), "1.0.0".to_string())];
    assert_eq!(
        available_updates(&mine)
            .unwrap()
            .get("norepo")
            .map(String::as_str),
        Some("1.1.0")
    );

    let report = reg.update(Some("norepo")).unwrap();
    assert_eq!(report.installed[0].version(), "1.1.0");
    // The new version is in a directory of its own, and is the one that
    // runs; the old one's directory is kept as it was, to go back to —
    // and nothing of it is carried over.
    let second = reg.modules_dir().join("barracuda/norepo/1.1.0");
    assert!(second.join("limen.toml").is_file() && first.join("limen.toml").is_file());
    assert!(!second.join("tools").exists());
    let entry = reg.list().unwrap().remove(0);
    assert_eq!(
        (
            entry.active.as_deref(),
            entry.installed.len(),
            entry.current().map(|i| i.version.as_str())
        ),
        (Some("1.1.0"), 2, Some("1.1.0"))
    );
    assert_eq!(reg.dir_of(&entry), Some(second.clone()));
    assert!(!reg.modules_dir().parent().unwrap().join(".tmp").exists());

    // An old version that could not be deleted then — a running module had
    // its library open — goes at the next start. Nothing else in there does.
    // (One on no record: the version kept to go back to stays.)
    let left = reg.modules_dir().join("barracuda/norepo/0.9.0");
    std::fs::create_dir_all(&left).unwrap();
    std::fs::write(left.join("limen.toml"), "left behind").unwrap();
    std::fs::create_dir_all(reg.modules_dir().join("barracuda/norepo/notes")).unwrap();
    reg.tidy().unwrap();
    assert!(!left.exists() && second.join("limen.toml").is_file());
    assert!(first.join("limen.toml").is_file());
    assert!(
        reg.modules_dir().join("barracuda/norepo/notes").is_dir(),
        "not a version's directory: not Limen's to delete"
    );

    assert!(reg.remove("norepo").unwrap());
    assert!(!reg.modules_dir().join("barracuda/norepo").exists() && reg.list().unwrap().is_empty());
    assert_eq!(asked_elsewhere(web), Vec::<String>::new());
}

/// A download that breaks leaves nothing where a module is looked for: what
/// was installed stays, whole, and stays the one that runs.
#[test]
fn a_broken_download_leaves_what_was_installed() {
    let (_held, web) = site();
    web.catalogue(&[("frail", "", "1.0.0")]);
    web.release("frail", "", "1.0.0", &module("frail", "1.0.0"));
    let reg = registry();
    reg.add_by_name("frail", None).unwrap();
    let before = digest_dir(&reg.modules_dir().join("barracuda/frail/1.0.0")).unwrap();
    let lock = std::fs::read(reg.lock_path()).unwrap();

    // 2.0.0 is listed; its archive is not what its checksum says.
    web.catalogue(&[("frail", "", "2.0.0")]);
    web.release("frail", "", "2.0.0", &module("frail", "2.0.0"));
    web.put(
        &format!("{P}/modules/barracuda/frail/versions/2.0.0/source"),
        200,
        b"not the archive".to_vec(),
    );
    let err = format!(
        "{:#}",
        reg.update(Some("frail"))
            .and_then(InstallReport::or_refusal)
            .unwrap_err()
    );
    assert!(err.contains("frail"), "{err}");
    assert_eq!(
        std::fs::read(reg.lock_path()).unwrap(),
        lock,
        "the lockfile was not written"
    );
    assert_eq!(
        digest_dir(&reg.modules_dir().join("barracuda/frail/1.0.0")).unwrap(),
        before
    );
    let there: Vec<_> = std::fs::read_dir(reg.modules_dir().join("barracuda/frail"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(
        there,
        ["1.0.0"],
        "no directory of the version that did not arrive"
    );
    assert!(!reg.modules_dir().parent().unwrap().join(".tmp").exists());
}

/// Somebody's fork under the name of a module of the team's: an older Limen
/// installed it from GitHub. It is not the website's module — not made its
/// entry, and not replaced by the team's files.
#[test]
fn a_fork_under_a_team_modules_name_is_not_replaced_by_the_teams() {
    let (_held, web) = site();
    let fork = "someone/limen-forked";
    let reg = registry();
    installed_from_repository(&reg, fork, &module("forked", "1.0.0"), "");
    let files = digest_dir(&reg.modules_dir().join("github/forked/1.0.0")).unwrap();

    // The website lists `forked` as the team's, newer.
    web.catalogue(&[("forked", "CRC-BARRACUDA/limen-forked", "9.0.0")]);
    web.release(
        "forked",
        "CRC-BARRACUDA/limen-forked",
        "9.0.0",
        &module("forked", "9.0.0"),
    );
    let listed = limen_registry::website::team_modules(limen_registry::website::Wait::Yes).unwrap();
    assert!(
        reg.convert(&listed).unwrap().is_empty(),
        "the name alone does not make it the team's"
    );
    let mine = vec![("forked".to_string(), fork.to_string(), "1.0.0".to_string())];
    let (updates, converted) = reg.check_updates(&mine).unwrap();
    assert!(
        updates.is_empty() && converted.is_empty(),
        "{updates:?} {converted:?}"
    );

    // An update leaves it where it is, and says why.
    let report = reg.update(None).unwrap();
    assert!(report.installed.is_empty(), "{:?}", report.notes);
    assert_eq!(
        report.notes,
        [format!(
            "forked: installed from {fork} by an older Limen; it runs, and is no longer updated"
        )]
    );
    // Asked for by name, the team's is refused while this one holds it.
    let taken = reg.add_by_name("forked", None).unwrap_err();
    let taken = taken
        .downcast_ref::<NameTaken>()
        .unwrap_or_else(|| panic!("not the name being taken: {taken:#}"));
    assert_eq!(
        (taken.installed.as_str(), taken.wanted.as_str()),
        (fork, "the Limen website")
    );
    // What to do is said as the command to type, by the full name.
    let said = taken.to_string();
    assert!(
        said.ends_with("remove that one first: limen-cli remove github/forked"),
        "{said}"
    );
    assert!(
        !reg.remove("barracuda/forked").unwrap(),
        "and no other name removes it"
    );
    let entry = reg.list().unwrap().remove(0);
    assert_eq!(
        (entry.source.as_str(), entry.repo.as_str(), entry.version()),
        ("git", fork, "1.0.0")
    );
    assert_eq!(
        digest_dir(&reg.modules_dir().join("github/forked/1.0.0")).unwrap(),
        files
    );
    assert_eq!(reg.standing(&entry), Standing::FromGitHub);
    assert!(!reg.modules_dir().join("barracuda").exists());
    assert_eq!(asked_elsewhere(web), Vec::<String>::new());
}

/// The user's own copy is the one directory `modules/local/<name>/`. It
/// stands beside an installed module of its name and is the one that runs;
/// it is never updated or cleared, and what was edited there is not written
/// over.
#[test]
fn a_local_copy_stands_beside_the_installed_module_and_runs() {
    let (_held, web) = site();
    web.catalogue(&[("swap", "", "2.0.0")]);
    web.release("swap", "", "2.0.0", &module("swap", "2.0.0"));
    let reg = registry();
    let local = module("swap", "0.9.0");
    let mine = reg.modules_dir().join("local/swap");
    let teams = reg.modules_dir().join("barracuda/swap/2.0.0");
    let home = reg.modules_dir().parent().unwrap().to_path_buf();

    reg.add(local.to_str().unwrap()).unwrap();
    let entry = reg.list().unwrap().remove(0);
    assert_eq!(
        (entry.source.as_str(), entry.path.as_str(), entry.version()),
        ("path", local.to_str().unwrap(), "0.9.0")
    );
    assert_eq!(entry.full_name(), "local/swap");
    assert!(mine.join("limen.toml").is_file() && !reg.modules_dir().join("swap").exists());
    assert_eq!(reg.dir_of(&entry), Some(mine.clone()));
    assert_eq!(reg.verify().unwrap()[0].status, VerifyStatus::Ok);

    // The website's module of that name is installed beside it, and it is
    // said which of the two runs.
    let report = reg.add_by_name("swap", None).unwrap();
    assert!(
        report
            .notes
            .iter()
            .any(|n| n.contains("your own copy in local/swap is the one that runs")),
        "{:?}",
        report.notes
    );
    assert!(teams.join("limen.toml").is_file() && mine.join("limen.toml").is_file());
    let lock = Lockfile::load(&reg.lock_path()).unwrap();
    let names: Vec<String> = lock.modules.iter().map(|m| m.full_name()).collect();
    assert_eq!(names, ["barracuda/swap", "local/swap"]);
    assert_eq!(lock.entry("swap").unwrap().source, "path", "what runs");
    assert_eq!(lock.exact("barracuda", "swap").unwrap().version(), "2.0.0");
    let loaded = limen_registry::loadable(&home, None);
    assert_eq!(loaded.dirs, std::slice::from_ref(&mine));
    assert_eq!(loaded.notes, ["local/swap runs in place of barracuda/swap"]);

    // The same directory again: the copy Limen made, as it made it, is
    // replaced.
    std::fs::write(local.join("main.py"), "# newer\n").unwrap();
    let report = reg.add(local.to_str().unwrap()).unwrap();
    assert!(
        report
            .notes
            .iter()
            .any(|n| n.contains("(local/swap) runs in place of barracuda/swap")),
        "{:?}",
        report.notes
    );
    assert_eq!(
        std::fs::read_to_string(mine.join("main.py")).unwrap(),
        "# newer\n"
    );
    assert!(teams.join("limen.toml").is_file());

    // Edited where it is — that is what `local/` is for: not written over.
    std::fs::write(mine.join("main.py"), "# my work\n").unwrap();
    let err = format!("{:#}", reg.add(local.to_str().unwrap()).unwrap_err());
    assert!(
        err.contains("edited there") && err.contains("limen-cli remove local/swap"),
        "{err}"
    );
    // Never updated, never cleared.
    let report = reg.update(None).unwrap();
    assert!(report.installed.is_empty(), "{:?}", report.notes);
    assert!(
        report
            .notes
            .iter()
            .any(|n| n.starts_with("local/swap: your own module; it is not updated")),
        "{:?}",
        report.notes
    );
    reg.tidy().unwrap();
    assert_eq!(
        std::fs::read_to_string(mine.join("main.py")).unwrap(),
        "# my work\n"
    );

    // Removed only when it is said which: by the name alone, neither.
    let err = format!("{:#}", reg.remove("swap").unwrap_err());
    assert!(
        err.contains("barracuda/swap, local/swap") && err.contains("nothing was removed"),
        "{err}"
    );
    assert!(mine.is_dir() && teams.is_dir());
    assert!(reg.remove("local/swap").unwrap());
    assert!(!mine.exists() && teams.join("limen.toml").is_file());
    assert_eq!(
        limen_registry::loadable(&home, None).dirs,
        std::slice::from_ref(&teams)
    );
    // The one module of that name now.
    assert!(reg.remove("swap").unwrap());
    assert!(!teams.exists() && reg.list().unwrap().is_empty());
}

/// One put into `local/` by hand is the user's: `add` does not write over
/// it, it loads, and it goes by its full name.
#[test]
fn a_module_put_into_local_by_hand_is_not_written_over() {
    let reg = registry();
    let mine = reg.modules_dir().join("local/handy");
    let home = reg.modules_dir().parent().unwrap().to_path_buf();
    std::fs::create_dir_all(&mine).unwrap();
    for file in ["limen.toml", "main.py"] {
        std::fs::copy(module("handy", "0.1.0").join(file), mine.join(file)).unwrap();
    }
    std::fs::write(mine.join("notes.txt"), "mine").unwrap();
    assert_eq!(
        limen_registry::loadable(&home, None).dirs,
        std::slice::from_ref(&mine)
    );

    let err = format!(
        "{:#}",
        reg.add(module("handy", "0.2.0").to_str().unwrap())
            .unwrap_err()
    );
    assert!(
        err.contains("put there by hand") && err.contains("Nothing was replaced"),
        "{err}"
    );
    assert_eq!(
        std::fs::read_to_string(mine.join("notes.txt")).unwrap(),
        "mine"
    );
    assert!(reg.list().unwrap().is_empty());

    assert!(reg.remove("local/handy").unwrap());
    assert!(!mine.exists());
}

/// The version becomes a directory's name: one that cannot be is refused
/// before anything is put in place.
#[test]
fn a_version_that_cannot_be_a_directory_is_not_installed() {
    let (_held, web) = site();
    // The website takes semantic versions only; this is what Limen does if
    // it is ever given another.
    let version = format!("1.0.0-{}", "a".repeat(100));
    web.release("odd", "", &version, &module("odd", &version));
    let reg = registry();
    let err = format!("{:#}", reg.add_by_name("odd", None).unwrap_err());
    assert!(
        err.contains("cannot be a directory's name") && err.contains(&version),
        "{err}"
    );
    assert!(!reg.modules_dir().join("odd").exists() && reg.list().unwrap().is_empty());
    assert!(
        !reg.lock_path().exists() && !reg.modules_dir().parent().unwrap().join(".tmp").exists()
    );
}

/// A module that was never moved — an older Limen's, left where it was
/// because its version cannot be a directory — goes when its update is in
/// place: or it would be found there at the next start and taken for the
/// user's own, running in place of the update.
#[test]
fn an_update_takes_away_what_an_older_limen_left_in_its_place() {
    let (_held, web) = site();
    web.catalogue(&[("stale", "", "1.1.0")]);
    web.release("stale", "", "1.1.0", &module("stale", "1.1.0"));
    let reg = registry();
    let home = reg.modules_dir().parent().unwrap().to_path_buf();
    let flat = reg.modules_dir().join("stale");
    copy(&module("stale", "1.0 beta"), &flat);
    let mut lock = Lockfile::default();
    lock.upsert(LockEntry {
        name: "stale".into(),
        source: "website".into(),
        repo: String::new(),
        path: String::new(),
        active: Some("1.0 beta".into()),
        owner: Some(LockOwner::Team),
        active_in: Default::default(),
        installed: vec![Installed {
            version: "1.0 beta".into(),
            digest: digest_dir(&flat).unwrap(),
            signed_by: String::new(),
            fingerprint: String::new(),
            commit: String::new(),
            branch: String::new(),
            only_in: Vec::new(),
        }],
    });
    lock.save(&reg.lock_path()).unwrap();
    assert_eq!(
        limen_registry::loadable(&home, None).dirs,
        std::slice::from_ref(&flat)
    );
    assert_eq!(
        migrate(&home).unwrap(),
        Migration::NotNeeded,
        "it is on record"
    );

    let report = reg.update(Some("stale")).unwrap();
    assert_eq!(report.installed[0].version(), "1.1.0");
    let placed = reg.modules_dir().join("barracuda/stale/1.1.0");
    assert!(placed.join("limen.toml").is_file() && !flat.exists());
    assert_eq!(limen_registry::loadable(&home, None).dirs, [placed]);
    assert_eq!(migrate(&home).unwrap(), Migration::NotNeeded);
}

/// A module as [`module`] makes one, that says which Limen it needs.
fn module_for(name: &str, version: &str, limen: &str) -> std::path::PathBuf {
    let dir = module(name, version);
    let manifest = std::fs::read_to_string(dir.join("limen.toml")).unwrap();
    std::fs::write(
        dir.join("limen.toml"),
        format!("{manifest}limen = \"{limen}\"\n"),
    )
    .unwrap();
    dir
}

/// A module that needs a newer Limen than this one is not installed and not
/// offered as an update, and it is said which Limen it needs. A pre-release
/// of the Limen it asks for will do.
#[test]
fn a_module_for_a_newer_limen_is_not_installed_or_offered() {
    let (_held, web) = site();
    limen_proto::set_limen_version(Some("1.0.0"));
    let at = format!("{P}/modules/barracuda/needy/versions");
    let reg = registry();
    let placed = |version: &str| {
        reg.modules_dir()
            .join("barracuda/needy")
            .join(version)
            .join("limen.toml")
            .is_file()
    };

    // 1.0.0 asks for this Limen, by name: installed.
    web.catalogue_for(&[("needy", "", "1.0.0", Some(">=1.0.0"))]);
    web.release(
        "needy",
        "",
        "1.0.0",
        &module_for("needy", "1.0.0", ">=1.0.0"),
    );
    reg.add_by_name("needy", None).unwrap();
    assert!(placed("1.0.0"));

    // 2.0.0 asks for a newer one.
    web.catalogue_for(&[("needy", "", "2.0.0", Some(">=1.2.0"))]);
    web.release(
        "needy",
        "",
        "2.0.0",
        &module_for("needy", "2.0.0", ">=1.2.0"),
    );
    let needs = "needy 2.0.0 needs Limen >=1.2.0; this is Limen 1.0.0";
    // Not offered as an update, by the check in the background…
    let mine = vec![("needy".to_string(), String::new(), "1.0.0".to_string())];
    assert!(available_updates(&mine).unwrap().is_empty());
    // …not made by `update`, which says why and goes on…
    let report = reg.update(None).unwrap();
    assert!(report.installed.is_empty());
    assert_eq!(
        report.notes,
        [format!("needy: not updated: {needs}. Update Limen first")]
    );
    // …not installed when asked for, at its newest or by its version…
    for version in [None, Some("2.0.0")] {
        let err = format!("{:#}", reg.add_by_name("needy", version).unwrap_err());
        assert!(
            err.contains(needs) && err.contains("It was not installed; update Limen first"),
            "{err}"
        );
    }
    // …and shown in the list as what it is, with no word of the website's
    // being needed for it.
    let listed = list_modules(Wait::Yes).unwrap();
    assert_eq!(
        listed[0].needs_limen.as_deref(),
        Some("needs Limen >=1.2.0; this is Limen 1.0.0")
    );
    assert!(
        web.asked(&format!("{at}/2.0.0/source")).is_empty(),
        "refused before it was downloaded"
    );
    assert!(placed("1.0.0") && !placed("2.0.0"));
    assert_eq!(reg.list().unwrap()[0].version(), "1.0.0");

    // The website saying nothing of it, the manifest still does: what was
    // downloaded is not installed.
    let silent = |version: &str| {
        let dir = module_for("needy", version, ">=1.2.0");
        web.release("needy", "", version, &module("needy", version));
        // The document of a module that asks for nothing, the files of one
        // that does: only the files and their checksum are swapped in.
        let source = support::archive(&format!("needy-{version}"), &dir);
        let document = format!(
            r#"{{"name":"needy","owner":{},"repo":"","version":"{version}","visibility":"public",
                "signature":null,"source":{{"size":{},"sha256":"{}"}},"assets":[]}}"#,
            support::TEAM,
            source.len(),
            support::sha256(&source)
        );
        web.put(&format!("{at}/{version}/source"), 200, source);
        web.put(&format!("{at}/{version}"), 200, document.clone());
        web.put(&format!("{at}/latest"), 200, document);
    };
    silent("3.0.0");
    let err = format!("{:#}", reg.add_by_name("needy", None).unwrap_err());
    assert!(
        err.contains("needy 3.0.0 needs Limen >=1.2.0; this is Limen 1.0.0"),
        "{err}"
    );
    assert!(!web.asked(&format!("{at}/3.0.0/source")).is_empty());
    assert!(placed("1.0.0") && !placed("3.0.0"));
    assert!(!reg.modules_dir().parent().unwrap().join(".tmp").exists());

    // Nor is a local copy, or what cannot be read as a requirement at all.
    let err = format!(
        "{:#}",
        reg.add(module_for("mine", "0.1.0", ">=2").to_str().unwrap())
            .unwrap_err()
    );
    assert!(
        err.contains("mine 0.1.0 needs Limen >=2; this is Limen 1.0.0"),
        "{err}"
    );
    let err = format!(
        "{:#}",
        reg.add(module_for("mine", "0.1.0", "the newest").to_str().unwrap())
            .unwrap_err()
    );
    assert!(err.contains("cannot read"), "{err}");
    assert!(!reg.modules_dir().join("local").exists());

    // A pre-release of the Limen it needs is that Limen.
    limen_proto::set_limen_version(Some("1.2.0-rc.1"));
    web.catalogue_for(&[("needy", "", "2.0.0", Some(">=1.2.0"))]);
    web.release(
        "needy",
        "",
        "2.0.0",
        &module_for("needy", "2.0.0", ">=1.2.0"),
    );
    assert_eq!(available_updates(&mine).unwrap()["needy"], "2.0.0");
    assert!(list_modules(Wait::Yes).unwrap()[0].needs_limen.is_none());
    let report = reg.update(Some("needy")).unwrap();
    assert_eq!(report.installed[0].version(), "2.0.0");
    assert!(placed("2.0.0"));
    limen_proto::set_limen_version(None);
}

/// This Limen checks the team's form of a module's statement, and no
/// other: a signature of a trusted key over the form that names an owner —
/// any owner, the team's own short name too — is a wrong signature, and
/// the module is not installed.
#[cfg(unix)]
#[test]
fn only_the_teams_form_of_the_statement_is_accepted() {
    use limen_sign::{KeyStatus, Keyring, TrustedKey};
    use std::process::Command;
    // A key of the test's own, in a keyring of the test's own: the
    // fixtures' key is public only, and this needs new signatures.
    let work = tmp("forms");
    let gnupg = work.join("gnupg");
    std::fs::create_dir_all(&gnupg).unwrap();
    std::fs::set_permissions(&gnupg, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let gpg = |args: &[&str]| {
        Command::new("gpg")
            .args(["--batch", "--pinentry-mode", "loopback", "--passphrase", ""])
            .args(args)
            .env("HOME", &work)
            .env("GNUPGHOME", &gnupg)
            .output()
    };
    if gpg(&["--version"]).is_err() {
        eprintln!("skipped: no gpg here");
        return;
    }
    let done = |args: &[&str]| -> Vec<u8> {
        let out = gpg(args).unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        out.stdout
    };
    done(&[
        "--quick-generate-key",
        "limen test <test@example.invalid>",
        "ed25519",
        "sign",
        "never",
    ]);
    let listed = String::from_utf8(done(&["--with-colons", "--list-keys"])).unwrap();
    let fingerprint = listed
        .lines()
        .find(|l| l.starts_with("fpr:"))
        .and_then(|l| l.split(':').nth(9))
        .expect("the key's fingerprint")
        .to_string();
    let armored = String::from_utf8(done(&["--armor", "--export", &fingerprint])).unwrap();
    let keys = std::sync::Arc::new(
        Keyring::from_keys(&[TrustedKey {
            name: "test team",
            fingerprint: Box::leak(fingerprint.clone().into_boxed_str()),
            armored: Box::leak(armored.into_boxed_str()),
            status: KeyStatus::Active,
        }])
        .unwrap(),
    );
    let sign = |line: &str| -> Vec<u8> {
        let said = work.join("said");
        std::fs::write(&said, line).unwrap();
        done(&[
            "--local-user",
            &fingerprint,
            "--armor",
            "--detach-sign",
            "-o",
            "-",
            said.to_str().unwrap(),
        ])
    };

    let (_held, web) = site();
    let dir = module("formed", "1.0.0");
    let digest = limen_registry::digest_dir(&dir).unwrap();
    let teams = limen_registry::statement("formed", "1.0.0", &digest);
    let theirs = limen_registry::statement_of("org-1", "formed", "1.0.0", &digest).unwrap();
    assert_eq!(teams, format!("limen-module formed 1.0.0 {digest}\n"));
    assert_eq!(
        theirs,
        format!("limen-module org-1/formed 1.0.0 {digest}\n")
    );
    // Nobody signs the team's modules in the owners' form — `statement_of`
    // gives no such line — and one who did would not be believed either.
    assert!(limen_registry::statement_of("barracuda", "formed", "1.0.0", &digest).is_err());
    let as_owner = format!("limen-module barracuda/formed 1.0.0 {digest}\n");

    web.catalogue(&[("formed", "", "1.0.0")]);
    let reg = Registry::new(tmp("home")).with_keys(keys);
    for line in [&theirs, &as_owner] {
        web.publish("formed", "", "1.0.0", &dir, Some(&sign(line)), &[]);
        let err = format!("{:#}", reg.add("formed").unwrap_err());
        assert!(err.contains("signature"), "{line}: {err}");
        assert!(reg.list().unwrap().is_empty(), "{line}");
        assert!(
            !reg.modules_dir().join("barracuda/formed").exists(),
            "{line}"
        );
    }
    web.publish("formed", "", "1.0.0", &dir, Some(&sign(&teams)), &[]);
    reg.add("formed").unwrap();
    let entry = reg.list().unwrap().remove(0);
    assert_eq!(reg.standing(&entry), Standing::Official);

    let _ = Command::new("gpgconf")
        .args(["--kill", "all"])
        .env("HOME", &work)
        .env("GNUPGHOME", &gnupg)
        .output();
    let _ = std::fs::remove_dir_all(&work);
}

#[test]
fn an_archive_with_files_the_signature_leaves_out_is_refused() {
    let (_held, web) = site();
    let slug = "CRC-BARRACUDA/limen-web-signed";
    web.catalogue(&[("signed-demo", slug, "1.2.3")]);
    // The team's signature, over the honest files, and one file more: in a
    // directory the digest passes over, so the signature still holds.
    for (extra, held) in [
        ("__pycache__/main.cpython-315.pyc", "__pycache__/"),
        ("tools/scanner", "tools/"),
        ("target/release/libsigned_demo.so", "target/"),
        ("node_modules/dep/index.js", "node_modules/"),
        (".git/hooks/post-checkout", ".git/"),
        ("lib/__pycache__/helper.cpython-315.pyc", "lib/__pycache__/"),
    ] {
        let dir = tmp("more");
        copy(&fixture("signed-module"), &dir);
        let file = dir.join(extra);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"not signed").unwrap();
        // What makes this an attack: the digest does not see the file.
        assert_eq!(
            digest_dir(&dir).unwrap(),
            digest_dir(&fixture("signed-module")).unwrap(),
            "{extra}"
        );
        web.publish("signed-demo", slug, "1.2.3", &dir, Some(&signature()), &[]);

        // Refused whatever the user said about unsigned modules.
        let reg = registry();
        let err = format!("{:#}", reg.add("signed-demo").unwrap_err());
        assert!(
            err.contains(&format!("holds {held}, which a signature does not cover")),
            "{extra}: {err}"
        );
        assert!(reg.list().unwrap().is_empty(), "{extra}");
        assert!(
            !reg.modules_dir().join("barracuda").exists(),
            "{extra}: nothing of it is where modules are"
        );
        assert!(
            !reg.modules_dir().parent().unwrap().join(".tmp").exists(),
            "{extra}: something was left behind"
        );
    }

    // The honest archive, to be sure the refusals above were for the file.
    web.publish(
        "signed-demo",
        slug,
        "1.2.3",
        &fixture("signed-module"),
        Some(&signature()),
        &[],
    );
    assert_eq!(
        registry().add("signed-demo").unwrap().installed[0].signed_by(),
        "test team"
    );
}

#[test]
fn a_native_modules_library_never_comes_in_the_archive() {
    let (_held, web) = site();
    let slug = "someone/limen-web-native";
    let manifest = "[module]\nname = \"nat\"\nversion = \"1.0.0\"\nlanguage = \"native\"\nabi = \"native\"\nentry = \"nat\"\n";
    web.catalogue(&[("nat", slug, "1.0.0")]);
    // The website withholds the library, and the archive brings one: under
    // the name the host looks for, under any library's name, or as the
    // entry itself.
    let expected = format!(
        "{}nat{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    );
    for library in [
        expected.as_str(),
        "nat-1.0.0-any.so",
        "NAT.DLL",
        "other.dylib",
        "nat",
    ] {
        let dir = tmp("native");
        std::fs::write(dir.join("limen.toml"), manifest).unwrap();
        std::fs::write(dir.join(library), b"not the team's library").unwrap();
        web.release("nat", slug, "1.0.0", &dir);

        let reg = registry();
        let err = format!("{:#}", reg.add("nat").unwrap_err());
        assert!(
            err.contains(&format!("its archive holds a library ({library})")),
            "{library}: {err}"
        );
        assert!(reg.list().unwrap().is_empty(), "{library}");
        assert!(!reg.modules_dir().join("barracuda").exists(), "{library}");
    }

    // Without one it installs as before, as source.
    let dir = tmp("native");
    std::fs::write(dir.join("limen.toml"), manifest).unwrap();
    web.release("nat", slug, "1.0.0", &dir);
    let reg = registry();
    reg.add("nat").unwrap();
    assert!(
        reg.modules_dir()
            .join("barracuda/nat/1.0.0/limen.toml")
            .is_file()
    );
}

/// The website's `signed-demo` 1.2.3, signed, its files sent over `ms`
/// milliseconds.
fn publish_slowly(web: &Fake, ms: u64) {
    let slug = "CRC-BARRACUDA/limen-web-signed";
    web.catalogue(&[("signed-demo", slug, "1.2.3")]);
    // Built once: the bytes the version is described by are the bytes
    // that are handed out. Built twice, a second apart, they differ.
    let source = support::archive("signed-demo-1.2.3", &fixture("signed-module"));
    web.publish_as(
        "signed-demo",
        slug,
        "1.2.3",
        &fixture("signed-module"),
        Some(&signature()),
        &[],
        source.clone(),
    );
    web.say(
        &format!("{P}/modules/barracuda/signed-demo/versions/1.2.3/source"),
        vec![Reply::new(200, source).slowly(ms)],
    );
}

#[test]
fn another_limen_at_work_does_not_take_this_ones_download() {
    let (_held, web) = site();
    publish_slowly(web, 1500);
    let home = tmp("home");

    // One Limen is downloading; another, in the same home, ends meanwhile:
    // an install that fails at once, and one that succeeds.
    let first = {
        let home = home.clone();
        std::thread::spawn(move || {
            Registry::new(home)
                .with_keys(test_keys())
                .add("signed-demo")
                .map(|report| report.installed.len())
                .map_err(|e| format!("{e:#}"))
        })
    };
    std::thread::sleep(std::time::Duration::from_millis(500));
    let other = Registry::new(&home).with_keys(test_keys());
    assert!(other.add("file:/nowhere/at/all").is_err());
    let mine = module("mine", "0.1.0");
    other.add(mine.to_str().unwrap()).unwrap();

    assert_eq!(first.join().unwrap(), Ok(1));
    let reg = Registry::new(&home).with_keys(test_keys());
    let all = reg.verify().unwrap();
    assert_eq!(all.len(), 2);
    assert!(all.iter().all(|m| m.status == VerifyStatus::Ok), "{all:?}");
    assert!(!home.join(".tmp").exists(), "nothing is left behind");
}

#[test]
fn the_same_module_installed_twice_at_once_is_installed() {
    let (_held, web) = site();
    publish_slowly(web, 300);
    let home = tmp("home");
    Registry::new(&home)
        .with_keys(test_keys())
        .add("signed-demo")
        .unwrap();

    // Installed already, and added again by two Limens at once, and again
    // by four: each ends well, and the module is there after each round.
    for round in 0..3 {
        let at_once: Vec<_> = (0..2 + round)
            .map(|_| {
                let home = home.clone();
                std::thread::spawn(move || {
                    Registry::new(home)
                        .with_keys(test_keys())
                        .add("signed-demo")
                        .map(|_| ())
                        .map_err(|e| format!("{e:#}"))
                })
            })
            .collect();
        for one in at_once {
            assert_eq!(one.join().unwrap(), Ok(()), "round {round}");
        }
        let reg = Registry::new(&home).with_keys(test_keys());
        assert_eq!(
            reg.verify().unwrap()[0].status,
            VerifyStatus::Ok,
            "round {round}"
        );
        assert!(
            home.join("modules/barracuda/signed-demo/1.2.3/main.py")
                .is_file()
        );
        assert!(!home.join(".tmp").exists(), "round {round}");
    }
}

#[test]
fn an_update_brings_back_a_module_whose_files_are_gone() {
    let (_held, web) = site();
    publish_slowly(web, 0);
    let reg = registry();
    reg.add("signed-demo").unwrap();
    let dir = reg.modules_dir().join("barracuda/signed-demo/1.2.3");

    // On record, and not on the disk: the whole directory, or its manifest.
    for gone in [dir.clone(), dir.join("limen.toml")] {
        if gone.is_dir() {
            std::fs::remove_dir_all(&gone).unwrap();
        } else {
            std::fs::remove_file(&gone).unwrap();
        }
        assert_ne!(reg.verify().unwrap()[0].status, VerifyStatus::Ok);

        let report = reg.update(None).unwrap();
        assert_eq!(report.installed.len(), 1, "{:?}", report.notes);
        assert_eq!(report.installed[0].version(), "1.2.3");
        assert!(
            report.notes.contains(
                &"signed-demo: its files were missing; 1.2.3 is fetched again".to_string()
            ),
            "{:?}",
            report.notes
        );
        assert_eq!(reg.verify().unwrap()[0].status, VerifyStatus::Ok);
        assert_eq!(reg.list().unwrap()[0].signed_by(), "test team");
    }

    // Whole again: left as it is.
    let report = reg.update(None).unwrap();
    assert!(report.installed.is_empty());
    assert_eq!(report.notes, ["signed-demo: nothing newer released"]);
}

/// A `.tar.gz` of everything in `work`, as it is there: links, FIFOs and
/// all, which [`support::archive`] would not keep.
#[cfg(unix)]
fn tar_of(work: &std::path::Path) -> Vec<u8> {
    let entries: Vec<_> = std::fs::read_dir(work)
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    let out = std::process::Command::new("tar")
        .arg("-czf")
        .arg("-")
        .arg("-C")
        .arg(work)
        .args(entries)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}

/// An archive is plain files and directories. Anything else in it — a link,
/// a FIFO, the top directory being a link — is refused before a file of it
/// is read or anything is written through it, and soon: none of it is a
/// thing to wait on.
#[cfg(unix)]
#[test]
fn an_archive_with_a_link_a_fifo_or_a_linked_top_is_refused() {
    use std::os::unix::fs::symlink;
    let (_held, web) = site();
    let slug = "CRC-BARRACUDA/limen-web-signed";
    web.catalogue(&[("signed-demo", slug, "1.2.3")]);
    const TOP: &str = "signed-demo-1.2.3";
    let top = TOP;
    // Somewhere else, holding a module of the same name: what a linked top
    // directory would make the installed module, and be written into.
    let outside = tmp("outside");
    copy(&fixture("signed-module"), &outside);
    let untouched = || {
        let mut names: Vec<_> = std::fs::read_dir(&outside)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            ["limen.toml", "main.py"],
            "written to through a link"
        );
    };

    type Make = Box<dyn Fn(&std::path::Path)>;
    let honest = |work: &std::path::Path| copy(&fixture("signed-module"), &work.join(TOP));
    let outside_too = outside.clone();
    let cases: Vec<(&str, &str, Make)> = vec![
        (
            "a link to a file outside",
            "is a link",
            Box::new(move |work| {
                honest(work);
                symlink("/etc/passwd", work.join(top).join("notes.txt")).unwrap();
            }),
        ),
        (
            "a link that leads round",
            "is a link",
            Box::new(move |work| {
                honest(work);
                symlink(".", work.join(top).join("again")).unwrap();
                symlink(".", work.join(top).join("and-again")).unwrap();
            }),
        ),
        (
            "a link to what never ends",
            "is a link",
            Box::new(move |work| {
                honest(work);
                symlink("/dev/zero", work.join(top).join("data.bin")).unwrap();
            }),
        ),
        (
            "a FIFO",
            "is not a file",
            Box::new(move |work| {
                honest(work);
                let made = std::process::Command::new("mkfifo")
                    .arg(work.join(top).join("pipe"))
                    .status()
                    .unwrap();
                assert!(made.success());
            }),
        ),
        (
            "a hard link",
            "is a hard link",
            Box::new(move |work| {
                honest(work);
                std::fs::hard_link(
                    work.join(top).join("main.py"),
                    work.join(top).join("same.py"),
                )
                .unwrap();
            }),
        ),
        (
            "the top directory a link",
            "is a link",
            Box::new(move |work| symlink(&outside_too, work.join(top)).unwrap()),
        ),
    ];
    for (case, said, make) in cases {
        let work = tmp("odd");
        make(&work);
        web.publish_as(
            "signed-demo",
            slug,
            "1.2.3",
            &fixture("signed-module"),
            Some(&signature()),
            &[],
            tar_of(&work),
        );
        let reg = registry();
        let began = std::time::Instant::now();
        let err = format!("{:#}", reg.add("signed-demo").unwrap_err());
        assert!(
            began.elapsed() < std::time::Duration::from_secs(10),
            "{case}: it took {:?}",
            began.elapsed()
        );
        assert!(
            err.contains("the archive is refused") && err.contains(said),
            "{case}: {err}"
        );
        assert!(reg.list().unwrap().is_empty(), "{case}");
        assert!(!reg.modules_dir().join("barracuda").exists(), "{case}");
        assert!(
            !reg.modules_dir().parent().unwrap().join(".tmp").exists(),
            "{case}: something was left behind"
        );
        untouched();
    }

    // The honest one, to be sure it was those that were refused.
    web.publish(
        "signed-demo",
        slug,
        "1.2.3",
        &fixture("signed-module"),
        Some(&signature()),
        &[],
    );
    registry().add("signed-demo").unwrap();
}

/// `add <name>` takes the newest the website has — and never a version
/// below the one installed: that is said, and nothing changes. An older
/// version is installed when it is asked for as that version.
#[test]
fn a_module_added_by_name_does_not_go_below_what_is_installed() {
    let (_held, web) = site();
    let at = |version: &str| format!("{P}/modules/barracuda/back/versions/{version}");
    web.catalogue(&[("back", "", "2.0.0")]);
    web.release("back", "", "1.0.0", &module("back", "1.0.0"));
    let older = web_answer(web, &at("1.0.0"));
    web.release("back", "", "2.0.0", &module("back", "2.0.0"));
    let reg = registry();
    reg.add("back").unwrap();
    assert_eq!(reg.list().unwrap()[0].version(), "2.0.0");

    // The website now says the newest is 1.0.0.
    web.catalogue(&[("back", "", "1.0.0")]);
    web.put(&at("latest"), 200, older);
    let digest = reg.list().unwrap()[0].digest().to_string();
    for reference in ["back", "barracuda/back"] {
        let report = reg.add(reference).unwrap();
        assert!(report.installed.is_empty(), "{reference}");
        assert_eq!(
            report.notes,
            [
                "back: 2.0.0 is installed, and the website's newest is 1.0.0, which is older: left \
              as it is. To go back to that version: limen-cli add back@1.0.0"
            ],
            "{reference}"
        );
        let now = reg.list().unwrap();
        assert_eq!(
            (now[0].version(), now[0].digest()),
            ("2.0.0", digest.as_str())
        );
        assert!(
            reg.modules_dir()
                .join("barracuda/back/2.0.0/limen.toml")
                .is_file()
        );
    }
    // An update says there is nothing newer, as before.
    assert!(reg.update(None).unwrap().installed.is_empty());

    // Asked for as that version, it is installed.
    let report = reg.add("back@1.0.0").unwrap();
    assert_eq!(report.installed[0].version(), "1.0.0");
    assert_eq!(reg.list().unwrap()[0].version(), "1.0.0");
    // The one it took the place of is kept, to go back to.
    assert!(reg.modules_dir().join("barracuda/back/2.0.0").exists());
}

/// What the fake website answers at `path` now.
fn web_answer(web: &Fake, path: &str) -> Vec<u8> {
    let out = std::process::Command::new("curl")
        .args(["-sS", "--globoff"])
        .arg(format!("{}{path}", web.base))
        .output()
        .unwrap();
    assert!(out.status.success());
    out.stdout
}

/// An update that cannot bring one module up to date goes on with the
/// others, and says of each what became of it: what was updated, and what
/// was refused and why.
#[test]
fn an_update_goes_on_past_a_module_it_cannot_update() {
    let (_held, web) = site();
    web.catalogue(&[
        ("upd-a", "", "1.0.0"),
        ("upd-b", "", "1.0.0"),
        ("upd-c", "", "1.0.0"),
    ]);
    let reg = registry();
    for name in ["upd-a", "upd-b", "upd-c"] {
        web.release(name, "", "1.0.0", &module(name, "1.0.0"));
        reg.add(name).unwrap();
    }

    // 2.0.0 of each; the one of `upd-b`, in the middle, is not signed.
    web.catalogue(&[
        ("upd-a", "", "2.0.0"),
        ("upd-b", "", "2.0.0"),
        ("upd-c", "", "2.0.0"),
    ]);
    web.release("upd-a", "", "2.0.0", &module("upd-a", "2.0.0"));
    web.publish("upd-b", "", "2.0.0", &module("upd-b", "2.0.0"), None, &[]);
    web.release("upd-c", "", "2.0.0", &module("upd-c", "2.0.0"));
    let report = reg.update(None).unwrap();
    let updated: Vec<_> = report
        .installed
        .iter()
        .map(|m| (m.name.as_str(), m.version()))
        .collect();
    assert_eq!(updated, [("upd-a", "2.0.0"), ("upd-c", "2.0.0")]);
    assert_eq!(report.refused.len(), 1);
    let (name, why) = &report.refused[0];
    assert_eq!(name, "upd-b");
    assert!(why.downcast_ref::<UnsignedModules>().is_some(), "{why:#}");
    // The one refused is as it was, and runs.
    let now: Vec<_> = reg
        .list()
        .unwrap()
        .iter()
        .map(|m| (m.name.clone(), m.version().to_string()))
        .collect();
    assert_eq!(
        now,
        [
            ("upd-a".to_string(), "2.0.0".to_string()),
            ("upd-b".to_string(), "1.0.0".to_string()),
            ("upd-c".to_string(), "2.0.0".to_string())
        ]
    );
    assert!(
        reg.verify()
            .unwrap()
            .iter()
            .all(|m| m.status == VerifyStatus::Ok)
    );

    // A version the website lists and cannot give: the same.
    web.catalogue(&[
        ("upd-a", "", "3.0.0"),
        ("upd-b", "", "1.0.0"),
        ("upd-c", "", "3.0.0"),
    ]);
    web.release("upd-c", "", "3.0.0", &module("upd-c", "3.0.0"));
    web.put(
        &format!("{P}/modules/barracuda/upd-a/versions/3.0.0"),
        404,
        r#"{"error":"version_not_found"}"#,
    );
    let report = reg.update(None).unwrap();
    assert_eq!(
        report.installed.len(),
        1,
        "{:?} {:?}",
        report.refused,
        report.notes
    );
    assert_eq!(report.installed[0].name, "upd-c");
    assert_eq!(report.refused.len(), 1);
    assert_eq!(report.refused[0].0, "upd-a");

    // The website away altogether: the first says so, and the rest are
    // not asked for one by one.
    web.say(&format!("{P}/modules"), vec![Reply::new(503, "")]);
    let asked = web.requests("").len();
    let report = reg.update(None).unwrap();
    assert!(report.installed.is_empty());
    assert_eq!(
        report.refused.len(),
        1,
        "{:?} {:?}",
        report.refused,
        report.notes
    );
    assert_eq!(
        report
            .notes
            .iter()
            .filter(|note| note.contains("not tried: the website cannot be asked now"))
            .count(),
        2,
        "{:?}",
        report.notes
    );
    assert!(
        web.requests("").len() - asked <= 2,
        "asked once, not per module"
    );
}

/// A module the user put into `local/` by hand is installed: it runs, so a
/// dependency on its name is checked against it, as against a copy that
/// `add` made.
#[test]
fn a_dependency_sees_a_module_put_into_local_by_hand() {
    let (_held, web) = site();
    let needs = |name: &str, on: &str, requirement: &str| {
        let dir = module(name, "1.0.0");
        let manifest = std::fs::read_to_string(dir.join("limen.toml")).unwrap();
        std::fs::write(
            dir.join("limen.toml"),
            format!("{manifest}\n[dependencies]\n{on} = \"{requirement}\"\n"),
        )
        .unwrap();
        dir
    };
    let reg = registry();
    // The catalogue has no `hand-helper`; the user has one, by hand, in a
    // directory of another name.
    web.catalogue(&[("hand-user", "", "1.0.0"), ("hand-strict", "", "1.0.0")]);
    copy(
        &module("hand-helper", "0.1.0"),
        &reg.modules_dir().join("local/my-helper"),
    );
    web.release(
        "hand-user",
        "",
        "1.0.0",
        &needs("hand-user", "hand-helper", "*"),
    );
    let report = reg.add("hand-user").unwrap();
    let names: Vec<_> = report.installed.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, ["hand-user"]);
    assert!(
        web.asked(&format!("{P}/modules/barracuda/hand-helper"))
            .is_empty(),
        "what is here was not asked for"
    );

    // One that needs a newer version than the copy by hand: refused, with
    // the copy named — it is the one that would go on running.
    web.release(
        "hand-strict",
        "",
        "1.0.0",
        &needs("hand-strict", "hand-helper", ">=0.2"),
    );
    let err = format!("{:#}", reg.add("hand-strict").unwrap_err());
    assert!(
        err.contains("hand-strict 1.0.0 needs hand-helper >=0.2")
            && err.contains("your own copy local/my-helper (0.1.0) runs in place of it")
            && err.contains("limen-cli remove local/my-helper"),
        "{err}"
    );
    assert!(reg.list().unwrap().iter().all(|m| m.name != "hand-strict"));

    // And what the copy by hand needs itself holds an update back.
    copy(
        &needs("hand-pin", "hand-user", "<2"),
        &reg.modules_dir().join("local/hand-pin"),
    );
    web.catalogue(&[("hand-user", "", "2.0.0")]);
    let newer = module("hand-user", "2.0.0");
    web.release("hand-user", "", "2.0.0", &newer);
    let report = reg.update(None).unwrap();
    assert!(report.installed.is_empty(), "{:?}", report.notes);
    assert!(
        report
            .notes
            .iter()
            .any(|note| note.contains("does not go with hand-pin 1.0.0")),
        "{:?}",
        report.notes
    );
}

/// A name alone in a dependency is the team's module. Somebody else's
/// module of that name, left by an older Limen, does not stand in for it:
/// the install stops and says which module holds the name.
#[test]
fn somebody_elses_module_is_not_a_dependency_on_the_teams() {
    let (_held, web) = site();
    let reg = registry();
    installed_from_repository(
        &reg,
        "someone/limen-dep-base",
        &module("dep-base", "0.9.0"),
        "",
    );
    web.catalogue(&[("dep-panel", "", "1.0.0"), ("dep-base", "", "1.0.0")]);
    web.release("dep-base", "", "1.0.0", &module("dep-base", "1.0.0"));
    web.offers("dep-base", &[("1.0.0", None)]);
    let panel = module("dep-panel", "1.0.0");
    let manifest = std::fs::read_to_string(panel.join("limen.toml")).unwrap();
    std::fs::write(
        panel.join("limen.toml"),
        format!("{manifest}\n[dependencies]\ndep-base = \"*\"\n"),
    )
    .unwrap();
    web.release("dep-panel", "", "1.0.0", &panel);
    let lock = std::fs::read(reg.lock_path()).unwrap();

    let err = reg.add("dep-panel").unwrap_err();
    let said = format!("{err:#}");
    assert!(
        said.contains("dep-panel 1.0.0 needs dep-base *")
            && said.contains("dep-base is already installed from someone/limen-dep-base, as github/dep-base")
            && said.contains("To install the one from the Barracuda team, remove that one first: limen-cli remove github/dep-base"),
        "{said}"
    );
    assert!(err.chain().any(|cause| cause.is::<NameTaken>()), "{said}");
    assert_eq!(std::fs::read(reg.lock_path()).unwrap(), lock);
    assert!(!reg.modules_dir().join("barracuda").exists());

    // With that one removed, the team's is installed with the panel.
    assert!(reg.remove("github/dep-base").unwrap());
    let report = reg.add("dep-panel").unwrap();
    let mut names: Vec<_> = report.installed.iter().map(|m| m.full_name()).collect();
    names.sort();
    assert_eq!(names, ["barracuda/dep-base", "barracuda/dep-panel"]);
}

/// A directory is added as a module only if it is one — looked at before a
/// file is copied — and never one that holds Limen's own folder, which
/// would be copied into itself. What is recorded of it is where it is,
/// from anywhere.
#[cfg(unix)]
#[test]
fn a_directory_is_looked_at_before_it_is_copied() {
    let (_held, _web) = site();
    // Limen's folder inside a directory that is somebody's work.
    let work = tmp("work");
    let reg = Registry::new(work.join("inner/limen-home")).with_keys(test_keys());
    std::fs::create_dir_all(reg.modules_dir()).unwrap();
    std::fs::write(work.join("big.bin"), vec![0u8; 4096]).unwrap();

    // No manifest in it: said, and nothing copied.
    let err = format!("{:#}", reg.add(work.to_str().unwrap()).unwrap_err());
    assert!(
        err.contains("is not a module: there is no limen.toml in it"),
        "{err}"
    );
    // A manifest, and Limen's folder inside: refused, not copied into itself.
    copy(&module("outer", "1.0.0"), &work);
    let err = format!("{:#}", reg.add(work.to_str().unwrap()).unwrap_err());
    assert!(
        err.contains("holds Limen's own folder") && err.len() < 600,
        "{err}"
    );
    assert!(reg.list().unwrap().is_empty());
    assert!(!reg.modules_dir().join("local").exists());
    assert!(!reg.modules_dir().parent().unwrap().join(".tmp").exists());

    // A module said by a relative path is recorded by its whole path.
    let beside = tmp("beside");
    copy(&module("rel", "1.0.0"), &beside.join("rel"));
    let reference = pathdiff(&beside.join("rel"));
    assert!(
        !std::path::Path::new(&reference).is_absolute(),
        "{reference}"
    );
    reg.add(&reference).unwrap();
    let recorded = reg.list().unwrap()[0].path.clone();
    assert!(std::path::Path::new(&recorded).is_absolute(), "{recorded}");
    assert_eq!(
        std::path::Path::new(&recorded).canonicalize().unwrap(),
        beside.join("rel").canonicalize().unwrap()
    );
}

/// `to`, as a path relative to the directory the tests run in.
#[cfg(unix)]
fn pathdiff(to: &std::path::Path) -> String {
    let here = std::env::current_dir().unwrap().canonicalize().unwrap();
    let to = to.canonicalize().unwrap();
    let up = here.components().count() - 1;
    let mut out = std::path::PathBuf::new();
    for _ in 0..up {
        out.push("..");
    }
    out.push(to.strip_prefix("/").unwrap_or(&to));
    out.to_string_lossy().into_owned()
}

/// A module the website does not list any more is not said to have
/// "nothing newer": it is said that it is not listed, and it stays.
#[test]
fn an_update_says_of_a_module_the_website_does_not_list_that_it_does_not() {
    let (_held, web) = site();
    web.catalogue(&[("unl-a", "", "1.0.0"), ("unl-b", "", "1.0.0")]);
    let reg = registry();
    for name in ["unl-a", "unl-b"] {
        web.release(name, "", "1.0.0", &module(name, "1.0.0"));
        reg.add(name).unwrap();
    }
    web.catalogue(&[("unl-b", "", "1.0.0")]);
    let report = reg.update(None).unwrap();
    assert!(report.installed.is_empty() && report.refused.is_empty());
    assert_eq!(
        report.notes,
        [
            "unl-a: the website does not list it, for this machine or at all; it stays as it \
             is, and is not updated",
            "unl-b: nothing newer released"
        ]
    );
    assert_eq!(reg.list().unwrap().len(), 2);
}

/// `add` with no name is told so, not taken for a repository or a module
/// called nothing.
#[test]
fn add_of_nothing_says_that_nothing_was_named() {
    let (_held, web) = site();
    let reg = registry();
    let asked = web.requests("").len();
    for nothing in ["", "  ", "@1.0.0"] {
        let err = format!("{:#}", reg.add(nothing).unwrap_err());
        assert!(
            err.contains("no module was named") && err.contains("limen-cli add ./dir"),
            "{nothing:?}: {err}"
        );
    }
    assert_eq!(web.requests("").len(), asked, "nobody was asked");
}

/// A dependency is checked against the copy that runs: one in a directory
/// that is searched before what Limen installed — the settings'
/// `module_dirs`, `--modules-dir` — is that copy, as one in `local/` is.
#[test]
fn a_dependency_is_checked_against_a_copy_in_a_searched_directory() {
    let (_held, web) = site();
    let needs = |name: &str, requirement: &str| {
        let dir = module(name, "1.0.0");
        let manifest = std::fs::read_to_string(dir.join("limen.toml")).unwrap();
        std::fs::write(
            dir.join("limen.toml"),
            format!("{manifest}\n[dependencies]\nsrch-helper = \"{requirement}\"\n"),
        )
        .unwrap();
        dir
    };
    let extra = tmp("searched");
    copy(&module("srch-helper", "0.1.0"), &extra.join("helper-dir"));
    let reg = registry();
    web.catalogue(&[("srch-user", "", "1.0.0"), ("srch-strict", "", "1.0.0")]);
    web.release("srch-user", "", "1.0.0", &needs("srch-user", "*"));
    web.release("srch-strict", "", "1.0.0", &needs("srch-strict", ">=0.2"));

    for (given, settings) in [(vec![], vec![extra.clone()]), (vec![extra.clone()], vec![])] {
        limen_registry::set_other_copies(given, settings);
        // Any version will do: the copy that is there is it, and nothing
        // is asked for.
        let report = reg.add("srch-user");
        // A newer one is needed: the copy would go on running.
        let err = reg.add("srch-strict");
        limen_registry::set_other_copies(Vec::new(), Vec::new());
        let names: Vec<_> = report
            .unwrap()
            .installed
            .iter()
            .map(|m| m.name.clone())
            .collect();
        assert!(names.is_empty() || names == ["srch-user"], "{names:?}");
        let err = format!("{:#}", err.unwrap_err());
        assert!(
            err.contains("srch-strict 1.0.0 needs srch-helper >=0.2")
                && err.contains(&format!(
                    "the copy in {} (0.1.0) runs in place of it",
                    extra.join("helper-dir").display()
                )),
            "{err}"
        );
    }
    assert!(
        web.asked(&format!("{P}/modules/barracuda/srch-helper"))
            .is_empty(),
        "what is here was not asked for"
    );
    assert!(reg.list().unwrap().iter().all(|m| m.name != "srch-strict"));
}

/// What is written as a path is a path or a mistake, never a module's name:
/// a backslash, a drive letter, a dot or a slash at the start. One that is
/// not there is said to be that, and the website is not asked for a module
/// called so. `owner/name` stays a name.
#[test]
fn a_mistyped_path_is_never_taken_for_a_modules_name() {
    let (_held, web) = site();
    let reg = registry();
    let asked = web.requests("").len();
    for path in [
        ".\\nothere",
        "..\\nothere",
        "nothere\\sub",
        "C:\\work\\nothere",
        "c:nothere",
        "D:/work/nothere",
        ".nothere",
        ".nothere@1.0.0",
        "./nothere",
        "../nothere-at-all",
        "/no/such/module",
        "\\\\server\\share\\nothere",
    ] {
        let err = format!("{:#}", reg.add(path).unwrap_err());
        assert!(
            err.contains("is not a directory") && err.contains("written as a path"),
            "{path}: {err}"
        );
    }
    assert_eq!(web.requests("").len(), asked, "nobody was asked for it");
    assert!(reg.list().unwrap().is_empty());

    // A full name is a name: the website is asked.
    web.catalogue(&[("named", "", "1.0.0")]);
    web.release("named", "", "1.0.0", &module("named", "1.0.0"));
    let report = reg.add("barracuda/named").unwrap();
    assert_eq!(report.installed[0].full_name(), "barracuda/named");
}

/// `<slug>/<name>` on record and on the disk, as an organization's module
/// will be once Limen installs them.
fn put_organizations(reg: &Registry, slug: &str, name: &str, version: &str) -> std::path::PathBuf {
    use limen_registry::{Installed, LockEntry};
    let dir = reg.modules_dir().join(slug).join(name).join(version);
    std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
    copy(&module(name, version), &dir);
    std::fs::write(dir.join("main.py"), format!("# {slug}'s\n")).unwrap();
    let mut lock = Lockfile::load(&reg.lock_path()).unwrap_or_default();
    lock.upsert(LockEntry {
        name: name.into(),
        source: "website".into(),
        repo: String::new(),
        path: String::new(),
        active: Some(version.into()),
        owner: Some(LockOwner::Workspace {
            id: format!("id-of-{slug}"),
            slug: slug.into(),
        }),
        active_in: Default::default(),
        installed: vec![Installed {
            version: version.into(),
            digest: digest_dir(&dir).unwrap(),
            signed_by: String::new(),
            fingerprint: String::new(),
            commit: String::new(),
            branch: String::new(),
            only_in: Vec::new(),
        }],
    });
    lock.save(&reg.lock_path()).unwrap();
    dir
}

/// The team's module and an organization's of the same name are both
/// installed: each goes by a name of its own, so neither is in the other's
/// way — where a module from somebody's repository under the team's name
/// still is.
#[test]
fn the_teams_module_is_installed_beside_an_organizations_of_its_name() {
    let (_held, web) = site();
    let reg = registry();
    let org1 = put_organizations(&reg, "org1", "twin", "7.0.0");
    let org2 = put_organizations(&reg, "org2", "twin", "0.1.0");
    let org_files = |dir: &std::path::Path| std::fs::read(dir.join("main.py")).unwrap();
    let (was1, was2) = (org_files(&org1), org_files(&org2));
    let entry = |owner: &str| {
        Lockfile::load(&reg.lock_path())
            .unwrap()
            .exact(owner, "twin")
            .cloned()
    };
    let (entry1, entry2) = (entry("org1").unwrap(), entry("org2").unwrap());

    web.catalogue(&[("twin", "", "1.0.0")]);
    web.release("twin", "", "1.0.0", &module("twin", "1.0.0"));
    let report = reg.add("twin").unwrap();
    assert_eq!(report.installed[0].full_name(), "barracuda/twin");
    let teams = reg.modules_dir().join("barracuda/twin/1.0.0");
    assert!(teams.join("limen.toml").is_file());

    // All three on record, and all three loaded: by what each goes by.
    let lock = Lockfile::load(&reg.lock_path()).unwrap();
    let mut names: Vec<String> = lock.named("twin").map(|m| m.full_name()).collect();
    names.sort();
    assert_eq!(names, ["barracuda/twin", "org1/twin", "org2/twin"]);
    let mut ids: Vec<String> = lock.named("twin").map(|m| m.id()).collect();
    ids.sort();
    assert_eq!(ids, ["org1/twin", "org2/twin", "twin"]);
    let loaded = limen_registry::loadable(reg.modules_dir().parent().unwrap(), None);
    assert_eq!(loaded.dirs, [teams.clone(), org1.clone(), org2.clone()]);
    assert_eq!(
        loaded.owned,
        [
            (org1.clone(), "org1".to_string()),
            (org2.clone(), "org2".to_string())
        ]
    );
    assert!(
        loaded.notes.is_empty(),
        "nothing runs in place of anything: {:?}",
        loaded.notes
    );
    // The organizations' are as they were.
    assert_eq!(
        (entry("org1").unwrap(), entry("org2").unwrap()),
        (entry1.clone(), entry2.clone())
    );
    assert_eq!(
        (org_files(&org1), org_files(&org2)),
        (was1.clone(), was2.clone())
    );

    // The team's is updated; the organizations' are not touched by it.
    web.catalogue(&[("twin", "", "1.1.0")]);
    web.release("twin", "", "1.1.0", &module("twin", "1.1.0"));
    let report = reg.update(Some("twin")).unwrap();
    assert_eq!(report.installed[0].full_name(), "barracuda/twin");
    assert_eq!(report.installed[0].version(), "1.1.0");
    assert_eq!(
        (entry("org1").unwrap(), entry("org2").unwrap()),
        (entry1.clone(), entry2.clone())
    );
    assert_eq!(
        (org_files(&org1), org_files(&org2)),
        (was1.clone(), was2.clone())
    );

    // Removed by its full name: one of them, and only it.
    assert!(reg.remove("org1/twin").unwrap());
    assert!(!org1.exists() && org2.join("limen.toml").is_file());
    assert_eq!(entry("org1"), None);
    assert_eq!(entry("org2").unwrap(), entry2);
    assert_eq!(entry("barracuda").unwrap().version(), "1.1.0");
    assert!(reg.remove("barracuda/twin").unwrap());
    assert_eq!(entry("org2").unwrap(), entry2);
    assert_eq!(org_files(&org2), was2);
    assert_eq!(
        limen_registry::loadable(reg.modules_dir().parent().unwrap(), None).dirs,
        [org2]
    );
}

/// A dependency written as a name alone is the team's module. An
/// organization's module of that name is not it: the team's is installed
/// beside it, and the organization's is neither used for it nor replaced.
#[test]
fn a_dependency_by_name_is_not_met_by_an_organizations_module() {
    let (_held, web) = site();
    let reg = registry();
    let org1 = put_organizations(&reg, "org1", "twin-base", "9.0.0");
    web.catalogue(&[("twin-panel", "", "1.0.0"), ("twin-base", "", "1.0.0")]);
    web.release("twin-base", "", "1.0.0", &module("twin-base", "1.0.0"));
    web.offers("twin-base", &[("1.0.0", None)]);
    let panel = module("twin-panel", "1.0.0");
    let manifest = std::fs::read_to_string(panel.join("limen.toml")).unwrap();
    std::fs::write(
        panel.join("limen.toml"),
        format!("{manifest}\n[dependencies]\ntwin-base = \"*\"\n"),
    )
    .unwrap();
    web.release("twin-panel", "", "1.0.0", &panel);

    let report = reg.add("twin-panel").unwrap();
    let mut installed: Vec<String> = report.installed.iter().map(|m| m.full_name()).collect();
    installed.sort();
    assert_eq!(installed, ["barracuda/twin-base", "barracuda/twin-panel"]);
    assert!(org1.join("limen.toml").is_file());
    let lock = Lockfile::load(&reg.lock_path()).unwrap();
    assert_eq!(
        lock.entry("twin-base").unwrap().full_name(),
        "barracuda/twin-base"
    );
    assert_eq!(lock.by_id("org1/twin-base").unwrap().version(), "9.0.0");
}
