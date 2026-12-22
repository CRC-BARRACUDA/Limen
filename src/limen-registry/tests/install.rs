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
    let dir = reg.modules_dir().join(&name).join(&version);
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
        ("website", "the Limen team")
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
            .join("signed-demo/1.2.3/limen.toml")
            .is_file()
    );
    assert_eq!(
        reg.dir_of(entry),
        Some(reg.modules_dir().join("signed-demo/1.2.3"))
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
            &format!("{P}/modules/signed-demo/versions/latest"),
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
        assert!(reg.list().unwrap().is_empty() && !reg.modules_dir().join("signed-demo").exists());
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
    web.say(&format!("{P}/modules/signed-demo/versions/1.2.3/source"), vec![Reply::new(502, "<html>Bad Gateway</html>")]);

    let reg = registry();
    let err = format!("{:#}", reg.add("signed-demo").unwrap_err());
    assert!(
        err.contains("downloading signed-demo 1.2.3") && err.contains("the website is unavailable"),
        "{err}"
    );
    assert!(reg.list().unwrap().is_empty() && !reg.modules_dir().join("signed-demo").exists());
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
    for accept in [false, true] {
        let reg = registry().accept_unsigned(accept);
        let err = format!("{:#}", reg.add("signed-demo").unwrap_err());
        assert!(err.contains("refused"), "{err}");
        assert!(reg.list().unwrap().is_empty(), "a wrong signature is not a question");
    }

    // No signature: held back, to be asked about — not installed on its own.
    web.publish("signed-demo", slug, "1.2.3", &fixture("signed-module"), None, &[]);
    let reg = registry();
    let held = reg.add("signed-demo").unwrap_err();
    assert!(held.downcast_ref::<UnsignedModules>().is_some(), "{held:#}");
    assert!(reg.list().unwrap().is_empty());

    // A signature by a key that is not one of the trusted ones: the same.
    // (To Limen's own keys, the test key is a stranger.)
    web.publish("signed-demo", slug, "1.2.3", &fixture("signed-module"), Some(&signature()), &[]);
    let reg = Registry::new(tmp("home"));
    let held = reg.add("signed-demo").unwrap_err();
    let unsigned = held.downcast_ref::<UnsignedModules>().expect("held back");
    assert!(unsigned.modules[0].unknown_key.is_some());

    // A good signature, of another version: replayed onto 1.2.4.
    let replayed = tmp("replayed");
    std::fs::copy(fixture("signed-module").join("main.py"), replayed.join("main.py")).unwrap();
    let manifest = std::fs::read_to_string(fixture("signed-module").join("limen.toml")).unwrap();
    std::fs::write(replayed.join("limen.toml"), manifest.replace("1.2.3", "1.2.4")).unwrap();
    web.catalogue(&[("signed-demo", slug, "1.2.4")]);
    web.publish("signed-demo", slug, "1.2.4", &replayed, Some(&signature()), &[]);
    let reg = registry().accept_unsigned(true);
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
    web.publish("mover", slug, "0.1.0", &module("mover", "0.1.0"), None, &[]);
    let reg = registry().accept_unsigned(true);
    assert_eq!(reg.add("mover").unwrap().installed[0].version(), "0.1.0");

    // Nothing newer in the catalogue: one question, nothing downloaded.
    let report = reg.update(Some("mover")).unwrap();
    assert!(report.installed.is_empty());
    assert_eq!(report.notes, ["mover: nothing newer released"]);

    // Newer: taken, from the website.
    web.catalogue(&[("mover", slug, "0.2.0")]);
    web.publish("mover", slug, "0.2.0", &module("mover", "0.2.0"), None, &[]);
    let report = reg.update(Some("mover")).unwrap();
    assert_eq!(report.installed[0].version(), "0.2.0");
    assert_eq!(report.notes, ["mover: release 0.2.0, from the website"]);

    // A website offering an older one: not an update.
    web.catalogue(&[("mover", slug, "0.1.0")]);
    assert!(reg.update(Some("mover")).unwrap().installed.is_empty());

    // The old version's directory went once the new one was in place.
    let versions = |reg: &Registry| {
        let mut found: Vec<_> = std::fs::read_dir(reg.modules_dir().join("mover"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        found.sort();
        found
    };
    assert_eq!(versions(&reg), ["0.2.0"]);

    // The website down: said, and nothing else is asked in its place.
    web.say(&format!("{P}/modules"), vec![Reply::new(500, "")]);
    let err = format!("{:#}", reg.update(Some("mover")).unwrap_err());
    assert!(err.contains("the website is unavailable"), "{err}");
    assert_eq!(reg.list().unwrap()[0].version(), "0.2.0");
    assert_eq!(versions(&reg), ["0.2.0"]);

    assert_eq!(asked_elsewhere(web), Vec::<String>::new());
}

/// Nothing is fetched from a repository — a dependency neither. A module
/// that names one is not installed, and it is said which.
#[test]
fn a_dependency_on_a_repository_is_refused() {
    let (_held, web) = site();
    let base = "someone/limen-web-base";
    for dependency in [
        format!("base = \"{base}\""),
        format!("base = {{ repo = \"{base}\" }}"),
    ] {
        let consumer = module("needs", "1.0.0");
        let manifest = std::fs::read_to_string(consumer.join("limen.toml")).unwrap();
        std::fs::write(
            consumer.join("limen.toml"),
            format!("{manifest}\n[dependencies]\n{dependency}\n"),
        )
        .unwrap();
        web.catalogue(&[("needs", "", "1.0.0")]);
        web.publish("needs", "", "1.0.0", &consumer, None, &[]);

        let reg = registry().accept_unsigned(true);
        let err = format!("{:#}", reg.add("needs").unwrap_err());
        assert!(
            err.contains("dependency base of needs")
                && err.contains(base)
                && err.contains("names a repository"),
            "{err}"
        );
        assert!(
            reg.list().unwrap().is_empty(),
            "the module that asked for it is not installed either"
        );
        assert!(!reg.modules_dir().parent().unwrap().join(".tmp").exists());
    }
    assert_eq!(asked_elsewhere(web), Vec::<String>::new());
}

/// `owner/repo` and a URL are no longer a way to install: refused, with the
/// catalogue's name for the module when the website knows the repository.
#[test]
fn a_repository_is_refused_and_the_name_is_suggested() {
    let (_held, web) = site();
    web.catalogue(&[("other", "CRC-BARRACUDA/limen-other", "1.0.0")]);
    let reg = registry().accept_unsigned(true);
    for reference in [
        "someone/limen-web-outside",
        "someone/limen-web-outside@v0.3.0",
        "https://github.com/someone/limen-web-outside",
        "git@github.com:someone/limen-web-outside.git",
        "https://gitlab.com/someone/outside.git",
    ] {
        let err = format!("{:#}", reg.add(reference).unwrap_err());
        assert!(
            err.contains("installing from a repository is no longer supported")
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
            err.contains("no longer supported")
                && err.contains("The module in that repository is other in the catalogue"),
            "{err}"
        );
    }
    // The website not answering does not change the refusal.
    web.say(&format!("{P}/modules"), vec![Reply::new(503, "")]);
    let err = format!("{:#}", reg.add("CRC-BARRACUDA/limen-other").unwrap_err());
    assert!(err.contains("no longer supported"), "{err}");

    assert!(reg.list().unwrap().is_empty());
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
    web.publish("nat", slug, "1.0.0", &dir, None, &[(&filename, library.clone(), Some(signed.clone()))]);

    // The source has no signature here, so it is asked about; said yes, the
    // library is in place under the name the host looks for.
    let reg = registry().accept_unsigned(true);
    reg.add("nat").unwrap();
    let placed = reg.modules_dir().join("nat/1.0.0").join(format!(
        "{}nat{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    ));
    assert_eq!(std::fs::read(&placed).unwrap(), library);
    assert!(
        !reg.modules_dir()
            .join("nat/1.0.0/.native-download")
            .exists()
    );

    // A library that is not the one its signature was made over refuses the
    // whole module, whatever the user said.
    let mut other = library.clone();
    other[0] ^= 1;
    web.publish("nat", slug, "1.0.0", &dir, None, &[(&filename, other, Some(signed))]);
    let reg = registry().accept_unsigned(true);
    let err = format!("{:#}", reg.add("nat").unwrap_err());
    assert!(err.contains("refused"), "{err}");
    assert!(reg.list().unwrap().is_empty());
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
        &format!("{P}/modules/signed-demo/versions/9.9.9"),
        vec![Reply::new(404, r#"{"error":"version_not_found"}"#)],
    );
    let err = format!("{:#}", registry().add("signed-demo@9.9.9").unwrap_err());
    assert!(err.contains("the catalogue has no version 9.9.9 of signed-demo"), "{err}");

    // A name the catalogue does not have is not tried as anything else.
    web.say(&format!("{P}/modules/nosuch/versions/latest"), vec![Reply::new(404, r#"{"error":"module_not_found"}"#)]);
    let err = format!("{:#}", registry().add("nosuch").unwrap_err());
    assert!(err.contains("no such module in the catalogue: nosuch"), "{err}");

    // The website's module comes from the website: when it cannot be
    // asked, that is said, and nothing else is tried.
    web.say(&format!("{P}/modules/signed-demo/versions/latest"), vec![Reply::new(503, r#"{"error":"registry_unavailable"}"#)]);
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
    web.publish("lag", slug, "0.1.0", &module("lag", "0.1.0"), None, &[]);
    let reg = registry().accept_unsigned(true);
    reg.add("lag").unwrap();

    // 0.2.0 is listed, then the website stops answering: the update is an
    // error, and what is installed stays as it is.
    web.catalogue(&[("lag", slug, "0.2.0")]);
    web.say(&format!("{P}/modules/lag/versions/0.2.0"), vec![Reply::new(502, "")]);
    let err = format!("{:#}", reg.update(Some("lag")).unwrap_err());
    assert!(
        err.contains("asking for lag 0.2.0") && err.contains("the website is unavailable"),
        "{err}"
    );
    assert_eq!(reg.list().unwrap()[0].version(), "0.1.0");
    assert!(
        reg.modules_dir().join("lag/0.1.0/limen.toml").is_file()
            && !reg.modules_dir().join("lag/0.2.0").exists()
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
    let installed = reg.modules_dir().join("signed-demo/1.2.3");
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
fn an_organizations_module_is_not_installed_by_this_limen() {
    let (_held, web) = site();
    let at = format!("{P}/modules/org1-scan/versions");
    let document = r#"{"name":"org1-scan","owner":{"kind":"workspace","id":"w1","slug":"org1","name":"One"},
        "version":"2.0.0","visibility":"public","signature":null,"source":{"size":1,"sha256":"00"},"assets":[]}"#;
    web.put(&format!("{at}/latest"), 200, document);
    web.put(&format!("{at}/2.0.0"), 200, document);

    // By name, from the command line or from a card: said, and nothing
    // fetched — the website may publish such modules before a Limen that
    // knows about organizations is out.
    for err in [
        registry().add("org1-scan").unwrap_err(),
        registry()
            .add_by_name("org1-scan", Some("2.0.0"))
            .unwrap_err(),
    ] {
        let err = format!("{err:#}");
        assert!(
            err.contains("published by the organization One")
                && err.contains("needs a newer Limen"),
            "{err}"
        );
    }
    assert!(
        web.asked(&format!("{at}/2.0.0/source")).is_empty(),
        "nothing was downloaded"
    );
    assert!(web.asked(&format!("{at}/latest/source")).is_empty());

    // An owner of a kind not known here, or none said: the same.
    web.put(
        &format!("{P}/modules/later/versions/latest"),
        200,
        r#"{"name":"later","owner":{"kind":"federation"},"version":"1.0.0","source":{"size":1,"sha256":"00"}}"#,
    );
    let err = format!("{:#}", registry().add("later").unwrap_err());
    assert!(
        err.contains("a kind this Limen does not know (federation)"),
        "{err}"
    );

    // The background check offers no update to one of them either, though
    // a module of that name is installed from somewhere.
    web.put(
        &format!("{P}/modules"),
        200,
        r#"{"modules":[{"name":"org1-scan","owner":{"kind":"workspace","id":"w1","slug":"org1","name":"One"},
            "version":"9.0.0","visibility":"public"}]}"#,
    );
    web.put(
        "/api/repos/someone/limen-org1-scan/releases/latest",
        404,
        "{}",
    );
    let mine = vec![(
        "org1-scan".to_string(),
        "someone/limen-org1-scan".to_string(),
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
    web.publish("norepo", "", "1.0.0", &module("norepo", "1.0.0"), None, &[]);
    let reg = registry().accept_unsigned(true);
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
    let first = reg.modules_dir().join("norepo/1.0.0");
    assert!(first.join("limen.toml").is_file());
    assert_eq!(reg.verify().unwrap()[0].status, VerifyStatus::Ok);

    // What the module wrote in its own directory since — in `tools/`, which
    // is no part of its digest, and beside it.
    std::fs::create_dir_all(first.join("tools")).unwrap();
    std::fs::write(first.join("tools/settings.json"), "{}").unwrap();
    std::fs::write(first.join("topology.db"), "x").unwrap();

    // The background check finds its update by the name alone.
    web.catalogue(&[("norepo", "", "1.1.0")]);
    web.publish("norepo", "", "1.1.0", &module("norepo", "1.1.0"), None, &[]);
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
    // runs; the old one's directory is gone, with everything in it —
    // nothing is carried over.
    let second = reg.modules_dir().join("norepo/1.1.0");
    assert!(second.join("limen.toml").is_file() && !first.exists());
    assert!(!second.join("tools").exists() && !second.join("topology.db").exists());
    let entry = reg.list().unwrap().remove(0);
    assert_eq!(
        (
            entry.active.as_deref(),
            entry.installed.len(),
            entry.installed[0].version.as_str()
        ),
        (Some("1.1.0"), 1, "1.1.0")
    );
    assert_eq!(reg.dir_of(&entry), Some(second.clone()));
    assert!(!reg.modules_dir().parent().unwrap().join(".tmp").exists());

    // An old version that could not be deleted then — a running module had
    // its library open — goes at the next start. Nothing else in there does.
    std::fs::create_dir_all(&first).unwrap();
    std::fs::write(first.join("limen.toml"), "left behind").unwrap();
    std::fs::create_dir_all(reg.modules_dir().join("norepo/notes")).unwrap();
    reg.tidy().unwrap();
    assert!(!first.exists() && second.join("limen.toml").is_file());
    assert!(
        reg.modules_dir().join("norepo/notes").is_dir(),
        "not a version's directory: not Limen's to delete"
    );

    assert!(reg.remove("norepo").unwrap());
    assert!(!reg.modules_dir().join("norepo").exists() && reg.list().unwrap().is_empty());
    assert_eq!(asked_elsewhere(web), Vec::<String>::new());
}

/// A download that breaks leaves nothing where a module is looked for: what
/// was installed stays, whole, and stays the one that runs.
#[test]
fn a_broken_download_leaves_what_was_installed() {
    let (_held, web) = site();
    web.catalogue(&[("frail", "", "1.0.0")]);
    web.publish("frail", "", "1.0.0", &module("frail", "1.0.0"), None, &[]);
    let reg = registry().accept_unsigned(true);
    reg.add_by_name("frail", None).unwrap();
    let before = digest_dir(&reg.modules_dir().join("frail/1.0.0")).unwrap();
    let lock = std::fs::read(reg.lock_path()).unwrap();

    // 2.0.0 is listed; its archive is not what its checksum says.
    web.catalogue(&[("frail", "", "2.0.0")]);
    web.publish("frail", "", "2.0.0", &module("frail", "2.0.0"), None, &[]);
    web.put(
        &format!("{P}/modules/frail/versions/2.0.0/source"),
        200,
        b"not the archive".to_vec(),
    );
    let err = format!("{:#}", reg.update(Some("frail")).unwrap_err());
    assert!(err.contains("frail"), "{err}");
    assert_eq!(
        std::fs::read(reg.lock_path()).unwrap(),
        lock,
        "the lockfile was not written"
    );
    assert_eq!(
        digest_dir(&reg.modules_dir().join("frail/1.0.0")).unwrap(),
        before
    );
    let there: Vec<_> = std::fs::read_dir(reg.modules_dir().join("frail"))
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
    let reg = registry().accept_unsigned(true);
    installed_from_repository(&reg, fork, &module("forked", "1.0.0"), "");
    let files = digest_dir(&reg.modules_dir().join("forked/1.0.0")).unwrap();

    // The website lists `forked` as the team's, newer.
    web.catalogue(&[("forked", "CRC-BARRACUDA/limen-forked", "9.0.0")]);
    web.publish(
        "forked",
        "CRC-BARRACUDA/limen-forked",
        "9.0.0",
        &module("forked", "9.0.0"),
        None,
        &[],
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
    let entry = reg.list().unwrap().remove(0);
    assert_eq!(
        (entry.source.as_str(), entry.repo.as_str(), entry.version()),
        ("git", fork, "1.0.0")
    );
    assert_eq!(
        digest_dir(&reg.modules_dir().join("forked/1.0.0")).unwrap(),
        files
    );
    assert_eq!(reg.standing(&entry), Standing::FromGitHub);
    assert!(!reg.modules_dir().join("forked/9.0.0").exists());
    assert_eq!(asked_elsewhere(web), Vec::<String>::new());
}

/// A local copy is the one directory `modules/<name>/`, as it always was;
/// it and the website's module take each other's place whole.
#[test]
fn a_local_copy_keeps_the_one_level_form() {
    let (_held, web) = site();
    web.catalogue(&[("swap", "", "2.0.0")]);
    web.publish("swap", "", "2.0.0", &module("swap", "2.0.0"), None, &[]);
    let reg = registry().accept_unsigned(true);
    let local = module("swap", "0.9.0");

    reg.add(local.to_str().unwrap()).unwrap();
    let entry = reg.list().unwrap().remove(0);
    assert_eq!(
        (entry.source.as_str(), entry.path.as_str(), entry.version()),
        ("path", local.to_str().unwrap(), "0.9.0")
    );
    assert!(reg.modules_dir().join("swap/limen.toml").is_file());
    assert_eq!(reg.dir_of(&entry), Some(reg.modules_dir().join("swap")));
    assert_eq!(reg.verify().unwrap()[0].status, VerifyStatus::Ok);

    // The website's takes its place: a directory of its version, and none
    // of the local copy's files beside it.
    let report = reg.add_by_name("swap", None).unwrap();
    assert!(
        report
            .notes
            .iter()
            .any(|n| n.contains("replaced the local copy")),
        "{:?}",
        report.notes
    );
    assert!(reg.modules_dir().join("swap/2.0.0/limen.toml").is_file());
    assert!(
        !reg.modules_dir().join("swap/limen.toml").exists()
            && !reg.modules_dir().join("swap/main.py").exists()
    );

    // And back: one level, and no directory of a version left in it.
    let report = reg.add(local.to_str().unwrap()).unwrap();
    assert!(
        report
            .notes
            .iter()
            .any(|n| n.contains("this local copy replaced the one from the Limen team")),
        "{:?}",
        report.notes
    );
    assert!(
        reg.modules_dir().join("swap/limen.toml").is_file()
            && !reg.modules_dir().join("swap/2.0.0").exists()
    );
    assert_eq!(reg.list().unwrap()[0].source, "path");
    reg.tidy().unwrap();
    assert!(
        reg.modules_dir().join("swap/main.py").is_file(),
        "tidying does not touch a local copy"
    );
}

/// The version becomes a directory's name: one that cannot be is refused
/// before anything is put in place.
#[test]
fn a_version_that_cannot_be_a_directory_is_not_installed() {
    let (_held, web) = site();
    // The website takes semantic versions only; this is what Limen does if
    // it is ever given another.
    let version = format!("1.0.0-{}", "a".repeat(100));
    web.publish("odd", "", &version, &module("odd", &version), None, &[]);
    let reg = registry().accept_unsigned(true);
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
