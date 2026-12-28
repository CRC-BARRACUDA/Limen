//! Dependencies between modules: a name and the versions of it that will
//! do, met by what is installed or by what the website offers — and two
//! modules that do not go together said to be so, by name.

mod support;

use limen_registry::*;
use support::{Fake, module, site, test_keys, tmp};

const P: &str = "/site/api/v1";

fn registry() -> Registry {
    Registry::new(tmp("home"))
        .with_keys(test_keys())
}

/// A module's tree whose manifest goes on with `more`.
fn module_with(name: &str, version: &str, more: &str) -> std::path::PathBuf {
    let dir = module(name, version);
    let manifest = std::fs::read_to_string(dir.join("limen.toml")).unwrap();
    std::fs::write(dir.join("limen.toml"), format!("{manifest}\n{more}\n")).unwrap();
    dir
}

/// The website has these versions of `name`, oldest first: each with what
/// its manifest goes on with, and the Limen it asks for.
fn published(web: &Fake, name: &str, versions: &[(&str, &str, Option<&str>)]) {
    for (version, more, limen) in versions {
        let more = match limen {
            Some(limen) => format!("limen = \"{limen}\"\n{more}"),
            None => more.to_string(),
        };
        // `limen` belongs to `[module]`, which is where the tree's manifest
        // ends: what follows it is the rest.
        let dir = module_with(name, version, &more);
        web.release(name, "", version, &dir);
    }
    let listed: Vec<_> = versions.iter().map(|(v, _, limen)| (*v, *limen)).collect();
    web.offers(name, &listed);
}

/// What is installed, as `name version`, by name.
fn installed(reg: &Registry) -> Vec<String> {
    let mut all: Vec<String> = reg
        .list()
        .unwrap()
        .iter()
        .map(|e| format!("{} {}", e.full_name(), e.version()))
        .collect();
    all.sort();
    all
}

fn error(result: anyhow::Result<InstallReport>) -> String {
    format!("{:#}", result.unwrap_err())
}

/// The requests that went anywhere but the website's API.
fn asked_elsewhere(web: &Fake) -> Vec<String> {
    web.asked("")
        .into_iter()
        .filter(|path| !path.starts_with(P))
        .collect()
}

#[test]
fn a_dependency_is_installed_at_the_newest_version_that_will_do() {
    let (_held, web) = site();
    limen_proto::set_limen_version(Some("1.0.0"));
    published(
        web,
        "d1-base",
        &[
            ("0.1.0", "", None),
            ("0.2.0", "", None),
            ("0.3.0", "", None),
            // Allowed, newer, and for another Limen than this one.
            ("0.3.5", "", Some(">=9")),
            ("0.4.0", "", None),
        ],
    );
    published(
        web,
        "d1-panel",
        &[("1.0.0", "[dependencies]\nd1-base = \">=0.2, <0.4\"\n", None)],
    );
    let reg = registry();
    let report = reg.add("d1-panel").unwrap();
    assert_eq!(report.installed.len(), 2);
    assert_eq!(
        installed(&reg),
        ["barracuda/d1-base 0.3.0", "barracuda/d1-panel 1.0.0"]
    );
    assert!(
        reg.modules_dir()
            .join("barracuda/d1-base/0.3.0/limen.toml")
            .is_file()
    );
    // Only the version that was chosen was downloaded.
    let downloads = web.asked("/modules/barracuda/d1-base/versions/");
    assert!(
        downloads.iter().all(|path| path.contains("/0.3.0")),
        "{downloads:?}"
    );

    // The owner written out is the same module: the team's.
    published(
        web,
        "d1-other",
        &[(
            "1.0.0",
            "[dependencies]\n\"barracuda/d1-base\" = \"^0.3\"\n",
            None,
        )],
    );
    let before = web.asked("/modules/barracuda/d1-base").len();
    let report = reg.add("d1-other").unwrap();
    assert_eq!(
        report.installed.len(),
        1,
        "what is here will do: left as it is"
    );
    assert_eq!(
        web.asked("/modules/barracuda/d1-base").len(),
        before,
        "and the website is not asked about it"
    );
    assert_eq!(asked_elsewhere(web), Vec::<String>::new());
    limen_proto::set_limen_version(None);
}

#[test]
fn an_installed_dependency_that_is_too_old_is_brought_to_one_that_will_do() {
    let (_held, web) = site();
    published(web, "d2-base", &[("0.1.0", "", None)]);
    let reg = registry();
    reg.add("d2-base").unwrap();

    published(
        web,
        "d2-base",
        &[
            ("0.1.0", "", None),
            ("0.2.0", "", None),
            ("1.0.0", "", None),
        ],
    );
    published(
        web,
        "d2-panel",
        &[("1.0.0", "[dependencies]\nd2-base = \"^0.2\"\n", None)],
    );
    reg.add("d2-panel").unwrap();
    assert_eq!(
        installed(&reg),
        ["barracuda/d2-base 0.2.0", "barracuda/d2-panel 1.0.0"]
    );
    assert!(
        reg.modules_dir().join("barracuda/d2-base/0.1.0").exists(),
        "the version it took the place of is kept, to go back to"
    );
}

#[test]
fn nothing_is_installed_when_the_website_has_no_version_that_will_do() {
    let (_held, web) = site();
    limen_proto::set_limen_version(Some("1.0.0"));
    published(
        web,
        "d3-base",
        &[("0.1.0", "", None), ("0.2.0", "", Some(">=2.0.0"))],
    );
    published(
        web,
        "d3-panel",
        &[("1.0.0", "[dependencies]\nd3-base = \">=0.2\"\n", None)],
    );
    let reg = registry();
    let said = error(reg.add("d3-panel"));
    assert_eq!(
        said,
        "d3-panel 1.0.0 needs d3-base >=0.2, and the website has no such version of d3-base \
         for this Limen (it has 0.1.0, 0.2.0, 1 of them not for this Limen): d3-base 0.2.0 \
         needs Limen >=2.0.0; this is Limen 1.0.0. Update Limen first"
    );
    // None that would do on any Limen: said as it was.
    published(
        web,
        "d3-strict",
        &[("1.0.0", "[dependencies]\nd3-base = \">=0.3\"\n", None)],
    );
    assert_eq!(
        error(reg.add("d3-strict")),
        "d3-strict 1.0.0 needs d3-base >=0.3, and the website has no such version of d3-base \
         (it has 0.1.0, 0.2.0, 1 of them not for this Limen)"
    );
    assert!(installed(&reg).is_empty(), "nor the module that asked");
    assert!(!reg.modules_dir().parent().unwrap().join(".tmp").exists());

    // A module the catalogue does not have at all.
    web.put(
        &format!("{P}/modules/barracuda/d3-nowhere"),
        404,
        r#"{"error":"module_not_found","message":"No such module."}"#,
    );
    published(
        web,
        "d3-lost",
        &[("1.0.0", "[dependencies]\nd3-nowhere = \"*\"\n", None)],
    );
    assert_eq!(
        error(reg.add("d3-lost")),
        "d3-lost 1.0.0 needs d3-nowhere *, and the catalogue has no module d3-nowhere"
    );
    assert!(installed(&reg).is_empty());
    limen_proto::set_limen_version(None);
}

#[test]
fn two_modules_that_do_not_go_together_are_both_named() {
    let (_held, web) = site();
    published(web, "d4-base", &[("0.2.0", "", None), ("0.3.0", "", None)]);
    published(
        web,
        "d4-old",
        &[("1.0.0", "[dependencies]\nd4-base = \"<0.3\"\n", None)],
    );
    published(
        web,
        "d4-new",
        &[("2.0.0", "[dependencies]\nd4-base = \">=0.3\"\n", None)],
    );
    let reg = registry();
    reg.add("d4-old").unwrap();
    assert_eq!(
        installed(&reg),
        ["barracuda/d4-base 0.2.0", "barracuda/d4-old 1.0.0"]
    );

    // One that is installed, and one that is asked for.
    let err = reg.add("d4-new").unwrap_err();
    assert!(err.is::<DependencyConflict>(), "{err:#}");
    assert_eq!(
        format!("{err:#}"),
        "d4-new 2.0.0 needs d4-base >=0.3 and d4-old 1.0.0 needs d4-base <0.3: the website has \
         no version of d4-base that is both (it has 0.2.0, 0.3.0)"
    );
    assert_eq!(
        installed(&reg),
        ["barracuda/d4-base 0.2.0", "barracuda/d4-old 1.0.0"],
        "nothing changed"
    );

    // Two in one install: what one of them brought is not what the other
    // can do with.
    published(
        web,
        "d4-strict",
        &[("1.0.0", "[dependencies]\nd4-base = \"<0.3\"\n", None)],
    );
    published(
        web,
        "d4-both",
        &[(
            "1.0.0",
            "[dependencies]\nd4-base = \">=0.3\"\nd4-strict = \"*\"\n",
            None,
        )],
    );
    let reg = registry();
    let err = reg.add("d4-both").unwrap_err();
    assert!(err.is::<DependencyConflict>(), "{err:#}");
    assert_eq!(
        format!("{err:#}"),
        "d4-strict 1.0.0 needs d4-base <0.3, and d4-base 0.3.0 is being installed because \
         d4-both 1.0.0 needs d4-base >=0.3: no version of d4-base is both"
    );
    assert!(installed(&reg).is_empty());
    assert!(!reg.modules_dir().parent().unwrap().join(".tmp").exists());
}

#[test]
fn a_module_is_not_moved_past_what_another_needs_of_it() {
    let (_held, web) = site();
    published(web, "d5-base", &[("0.2.0", "", None)]);
    published(
        web,
        "d5-old",
        &[("1.0.0", "[dependencies]\nd5-base = \"<0.3\"\n", None)],
    );
    let reg = registry();
    reg.add("d5-old").unwrap();

    // A newer one, which the module that needs it does not allow.
    published(web, "d5-base", &[("0.2.0", "", None), ("0.3.0", "", None)]);
    let goes = "d5-base 0.3.0 does not go with d5-old 1.0.0, which needs d5-base <0.3: not \
                installed. Update d5-old first, if a version of it allows d5-base 0.3.0";
    let err = reg.add_by_name("d5-base", Some("0.3.0")).unwrap_err();
    assert!(err.is::<DependencyConflict>(), "{err:#}");
    assert_eq!(format!("{err:#}"), goes);
    // An update says so, and goes on to the rest.
    web.catalogue(&[("d5-base", "", "0.3.0"), ("d5-old", "", "1.0.0")]);
    let report = reg.update(None).unwrap();
    assert!(report.installed.is_empty());
    assert_eq!(
        report.notes,
        [
            "d5-old: nothing newer released".to_string(),
            format!("d5-base: not updated: {goes}")
        ]
    );
    assert_eq!(
        installed(&reg),
        ["barracuda/d5-base 0.2.0", "barracuda/d5-old 1.0.0"]
    );

    // The other is released for it: one update brings both, whichever is
    // listed first.
    published(
        web,
        "d5-old",
        &[
            ("1.0.0", "[dependencies]\nd5-base = \"<0.3\"\n", None),
            ("1.1.0", "[dependencies]\nd5-base = \"<0.4\"\n", None),
        ],
    );
    web.catalogue(&[("d5-base", "", "0.3.0"), ("d5-old", "", "1.1.0")]);
    let report = reg.update(None).unwrap();
    assert_eq!(report.installed.len(), 2, "{:?}", report.notes);
    assert_eq!(
        installed(&reg),
        ["barracuda/d5-base 0.3.0", "barracuda/d5-old 1.1.0"]
    );
}

#[test]
fn the_repository_form_is_refused_with_the_line_to_change() {
    let (_held, web) = site();
    let reg = registry();
    for (lines, change) in [
        (
            "[dependencies]\nd6-base = \"CRC-BARRACUDA/limen-base\"\n",
            "[dependencies] d6-base = \"CRC-BARRACUDA/limen-base\" names a repository \
             (CRC-BARRACUDA/limen-base). A dependency is a module's name and the versions of it \
             that will do. Change the line to: d6-base = \"*\"",
        ),
        (
            "[dependencies]\nd6-base = \"CRC-BARRACUDA/limen-base@v0.2.1\"\n",
            "Change the line to: d6-base = \">=0.2.1\"",
        ),
        (
            "[dependencies]\nd6-base = { repo = \"CRC-BARRACUDA/limen-base\", version = \"v1.2.0\" }\n",
            "[dependencies] d6-base = { repo = \"CRC-BARRACUDA/limen-base\", version = \"v1.2.0\" } \
             names a repository (CRC-BARRACUDA/limen-base). A dependency is a module's name and \
             the versions of it that will do. Change the line to: d6-base = \">=1.2.0\"",
        ),
        (
            "[dependencies]\nd6-base = \"https://github.com/CRC-BARRACUDA/limen-base\"\n",
            "names a repository (https://github.com/CRC-BARRACUDA/limen-base)",
        ),
        // What is only offered, and installed when asked for, is read too:
        // it would be asked of a repository just the same.
        (
            "[optional.dependencies]\nd6-report = \"CRC-BARRACUDA/limen-report\"\n",
            "[optional.dependencies] d6-report = \"CRC-BARRACUDA/limen-report\" names a repository",
        ),
        (
            "[optional.dependencies]\nd6-report = { repo = \"CRC-BARRACUDA/limen-report\", provides = [\"report.build\"] }\n",
            "Change the line to: d6-report = { version = \"*\", provides = [\"report.build\"] }",
        ),
        // Neither a requirement nor a repository.
        (
            "[dependencies]\nd6-base = \"newest\"\n",
            "[dependencies] d6-base = \"newest\": \"newest\" is not a version requirement",
        ),
        (
            "[dependencies]\nd6-base = { }\n",
            "says neither which versions will do nor where the module is",
        ),
        // Owners that are nobody's, and a module named twice.
        (
            "[dependencies]\n\"local/d6-base\" = \"*\"\n",
            "`local` is no publisher's name",
        ),
        (
            "[dependencies]\n\"github/d6-base\" = \"*\"\n",
            "`github` is no publisher's name",
        ),
        (
            "[dependencies]\n\"limen/d6-base\" = \"*\"\n",
            "`limen` is no publisher's name",
        ),
        (
            "[dependencies]\nd6-base = \"*\"\n\"barracuda/d6-base\" = \">=1\"\n",
            "[dependencies] names d6-base twice, as barracuda/d6-base and as d6-base: keep one of the lines",
        ),
        // Another publisher's: asked for by its full name, and the
        // website shows nobody such a module.
        (
            "[dependencies]\n\"org1/d6-scan\" = \">=1.0\"\n",
            "org1/d6-scan is not a module you are shown. Nothing was installed",
        ),
    ] {
        published(web, "d6-needs", &[("1.0.0", lines, None)]);
        web.put(
            &format!("{P}/modules/org1/d6-scan"),
            404,
            r#"{"error":"module_not_found","error_description":"No such module."}"#,
        );
        let said = error(reg.add("d6-needs"));
        assert!(
            said.contains("d6-needs 1.0.0") && said.contains(change),
            "{lines}\n{said}"
        );
        assert!(installed(&reg).is_empty(), "{lines}");
        assert!(!reg.modules_dir().parent().unwrap().join(".tmp").exists());
    }
    // And from a directory, the same.
    let mine = module_with(
        "d6-mine",
        "0.1.0",
        "[dependencies]\nd6-base = \"CRC-BARRACUDA/limen-base\"\n",
    );
    let said = error(reg.add(mine.to_str().unwrap()));
    assert!(
        said.contains("Change the line to: d6-base = \"*\""),
        "{said}"
    );

    // What another publisher's module would be asked of nobody, and what is
    // optional and another publisher's does not keep the module out.
    published(
        web,
        "d6-opt",
        &[(
            "1.0.0",
            "[optional.dependencies]\n\"org1/d6-scan\" = \">=1.0\"\n",
            None,
        )],
    );
    reg.add("d6-opt").unwrap();
    assert!(web.asked("d6-base").is_empty());
    assert_eq!(asked_elsewhere(web), Vec::<String>::new());
}

#[test]
fn the_users_own_copy_is_what_a_dependency_is_met_by() {
    let (_held, web) = site();
    published(web, "d7-base", &[("0.2.0", "", None)]);
    published(
        web,
        "d7-panel",
        &[("1.0.0", "[dependencies]\nd7-base = \">=0.2\"\n", None)],
    );
    // Their own, at a version that will not do: it would go on running in
    // place of whatever was installed beside it.
    let reg = registry();
    reg.add(module("d7-base", "0.1.0").to_str().unwrap())
        .unwrap();
    let said = error(reg.add("d7-panel"));
    assert_eq!(
        said,
        "d7-panel 1.0.0 needs d7-base >=0.2, and your own copy local/d7-base (0.1.0) runs in \
         place of it. Remove that copy (limen-cli remove local/d7-base) or bring it to a version \
         that will do"
    );
    assert_eq!(installed(&reg), ["local/d7-base 0.1.0"]);

    // At one that will, it is the dependency: nothing is fetched for it.
    let reg = registry();
    reg.add(module("d7-base", "0.5.0").to_str().unwrap())
        .unwrap();
    reg.add("d7-panel").unwrap();
    assert_eq!(
        installed(&reg),
        ["barracuda/d7-panel 1.0.0", "local/d7-base 0.5.0"]
    );
}

#[test]
fn a_path_is_still_a_dependency_for_a_module_being_written() {
    let (_held, _web) = site();
    let work = tmp("paths");
    let lib = work.join("d8-lib");
    let app = work.join("d8-app");
    support::copy(&module("d8-lib", "0.1.0"), &lib);
    support::copy(
        &module_with(
            "d8-app",
            "0.1.0",
            "[dependencies]\nd8-lib = { path = \"../d8-lib\" }\n",
        ),
        &app,
    );
    let reg = registry();
    reg.add(app.to_str().unwrap()).unwrap();
    assert_eq!(
        installed(&reg),
        ["local/d8-app 0.1.0", "local/d8-lib 0.1.0"]
    );
}

#[test]
fn an_optional_dependency_is_installed_by_name_when_asked_for() {
    let (_held, web) = site();
    published(
        web,
        "d9-report",
        &[
            ("0.1.0", "", None),
            ("0.2.0", "", None),
            ("1.0.0", "", None),
        ],
    );
    let owner = module_with(
        "d9-owner",
        "1.0.0",
        "[optional.capabilities]\n\"report.build\" = \">=0.1\"\n\n[optional.dependencies]\n\
         d9-report = { version = \"<1\", provides = [\"report.build\"] }\n\
         d9-old = \"CRC-BARRACUDA/limen-old\"\n\"org1/d9-scan\" = \"*\"\n",
    );
    let manifest = limen_proto::Manifest::from_dir(&owner).unwrap();
    let entry = |key: &str| manifest.optional.dependencies[key].dep();
    let reg = registry();

    let report = reg
        .add_dependency("d9-report", &entry("d9-report"), &owner)
        .unwrap();
    assert_eq!(report.installed.len(), 1);
    assert_eq!(installed(&reg), ["barracuda/d9-report 0.2.0"]);
    // Asked again: it is here, as wanted.
    let report = reg
        .add_dependency("d9-report", &entry("d9-report"), &owner)
        .unwrap();
    assert!(report.installed.is_empty() && report.notes.is_empty());

    let said = error(reg.add_dependency("d9-old", &entry("d9-old"), &owner));
    assert!(
        said.starts_with("d9-owner 1.0.0: [optional.dependencies] d9-old = ")
            && said.contains("Change the line to: d9-old = \"*\""),
        "{said}"
    );
    // Another publisher's is asked for by its full name: the website
    // shows nobody such a module, and that is said.
    web.put(
        &format!("{P}/modules/org1/d9-scan"),
        404,
        r#"{"error":"module_not_found","error_description":"No such module."}"#,
    );
    let said = error(reg.add_dependency("org1/d9-scan", &entry("org1/d9-scan"), &owner));
    assert!(
        said.contains("org1/d9-scan is not a module you are shown"),
        "{said}"
    );
    assert!(web.asked("d9-old").is_empty());
    assert_eq!(asked_elsewhere(web), Vec::<String>::new());
}

/// A module an older Limen installed has its dependencies written as
/// repositories. It is not asked to change: it stays, and what is installed
/// beside it is not held up by lines nobody can read as a requirement.
#[test]
fn an_installed_module_with_the_old_form_is_left_alone() {
    let (_held, web) = site();
    let reg = registry();
    let tree = module_with(
        "d10-legacy",
        "0.4.0",
        "[dependencies]\nd10-base = \"CRC-BARRACUDA/limen-d10-base\"\n",
    );
    let dir = reg.modules_dir().join("barracuda/d10-legacy/0.4.0");
    support::copy(&tree, &dir);
    let mut lock = Lockfile::load(&reg.lock_path()).unwrap();
    lock.upsert(LockEntry {
        name: "d10-legacy".into(),
        source: "git".into(),
        repo: "CRC-BARRACUDA/limen-d10-legacy".into(),
        path: String::new(),
        active: Some("0.4.0".into()),
        owner: None,
        active_in: Default::default(),
        installed: vec![Installed {
            version: "0.4.0".into(),
            digest: digest_dir(&dir).unwrap(),
            signed_by: String::new(),
            fingerprint: String::new(),
            commit: "abc1234".into(),
            branch: "v0.4.0".into(),
            only_in: Vec::new(),
        }],
    });
    lock.save(&reg.lock_path()).unwrap();

    published(web, "d10-base", &[("0.1.0", "", None), ("0.2.0", "", None)]);
    reg.add("d10-base").unwrap();
    assert_eq!(
        installed(&reg),
        ["barracuda/d10-base 0.2.0", "barracuda/d10-legacy 0.4.0"]
    );
    // And it still reads, as the host reads it to load it.
    assert!(limen_proto::Manifest::from_dir(&dir).is_ok());
}
