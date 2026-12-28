//! Two modules of one name, the team's and an organization's: each command
//! means the one it names. `sysinfo` is the team's; `org1/sysinfo` is that
//! organization's, and is never reached by less than its full name.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use limen_registry::{Installed, LockEntry, LockOwner, Lockfile, digest_dir};

fn tmp(tag: &str) -> PathBuf {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "limen-cli-{}-{tag}-{}",
        std::process::id(),
        N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn limen(home: &Path, args: &[&str]) -> (Output, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_limen-cli"))
        .args(args)
        .env("LIMEN_HOME", home)
        .env("LIMEN_WEBSITE_URL", "http://127.0.0.1:9")
        .current_dir(home)
        .output()
        .unwrap();
    let said = [out.stdout.as_slice(), out.stderr.as_slice()].concat();
    (out, String::from_utf8_lossy(&said).into_owned())
}

/// `owner/name` installed in `home`, providing `capability` and asking to
/// start processes — so that it has to be approved. `owner` is `None` for
/// the team's.
fn install(
    home: &Path,
    owner: Option<&str>,
    name: &str,
    version: &str,
    capability: &str,
) -> PathBuf {
    let dir = home
        .join("modules")
        .join(owner.unwrap_or("barracuda"))
        .join(name)
        .join(version);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("limen.toml"),
        format!(
            "[module]\nname = \"{name}\"\nversion = \"{version}\"\nlanguage = \"python\"\n\
             entry = \"main.py\"\n\n[provides]\ncapabilities = [\"{capability}\"]\n\n\
             [permissions]\nsubprocess = true\n"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("main.py"), format!("# {owner:?}\n")).unwrap();
    let path = home.join("limen.lock");
    let mut lock = Lockfile::load(&path).unwrap_or_default();
    lock.upsert(LockEntry {
        name: name.into(),
        source: "website".into(),
        repo: String::new(),
        path: String::new(),
        active: Some(version.into()),
        owner: Some(match owner {
            Some(slug) => LockOwner::Workspace {
                id: format!("id-of-{slug}"),
                slug: slug.into(),
            },
            None => LockOwner::Team,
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
    lock.save(&path).unwrap();
    dir
}

/// The team's `sysinfo` and `org1/sysinfo`, side by side.
fn home(tag: &str) -> PathBuf {
    let home = tmp(tag);
    install(&home, None, "sysinfo", "1.0.0", "sysinfo");
    install(&home, Some("org1"), "sysinfo", "7.0.0", "sysinfo.org1");
    home
}

/// The modules trust.json holds an approval for.
fn approved(home: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(home.join("trust.json")) else {
        return Vec::new();
    };
    let start = text.find("\"approvals\"").unwrap();
    let body = &text[start..];
    let end = body.find('}').unwrap();
    body[..end]
        .lines()
        .filter_map(|l| l.trim().strip_prefix('"'))
        .filter_map(|l| l.split('"').next())
        .filter(|n| *n != "approvals")
        .map(str::to_string)
        .collect()
}

/// What `permissions` says of each module: name → status.
fn status(home: &Path) -> Vec<(String, String)> {
    let (out, said) = limen(home, &["permissions"]);
    assert!(out.status.success(), "{said}");
    said.lines()
        .skip(1)
        .filter_map(|l| {
            let mut words = l.split_whitespace();
            Some((words.next()?.to_string(), words.next()?.to_string()))
        })
        .filter(|(name, _)| name.contains("sysinfo"))
        .collect::<std::collections::BTreeMap<_, _>>()
        .into_iter()
        .collect()
}

fn pairs(of: &[(&str, &str)]) -> Vec<(String, String)> {
    of.iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
}

#[test]
fn an_approval_is_of_the_module_named_and_not_of_its_namesake() {
    let home = home("approval");
    // Both are loaded, each under what it goes by; neither is approved.
    assert_eq!(
        status(&home),
        pairs(&[("org1/sysinfo", "UNTRUSTED"), ("sysinfo", "UNTRUSTED")])
    );

    // The organization's, by its full name: the team's is not approved by it.
    let (out, said) = limen(&home, &["trust", "org1/sysinfo"]);
    assert!(
        out.status.success() && said.contains("trusted org1/sysinfo"),
        "{said}"
    );
    assert_eq!(approved(&home), ["org1/sysinfo"]);
    assert_eq!(
        status(&home),
        pairs(&[("org1/sysinfo", "trusted"), ("sysinfo", "UNTRUSTED")])
    );

    // A name alone is the team's.
    let (out, said) = limen(&home, &["trust", "sysinfo"]);
    assert!(
        out.status.success() && said.contains("trusted sysinfo"),
        "{said}"
    );
    assert_eq!(approved(&home), ["org1/sysinfo", "sysinfo"]);
    assert_eq!(
        status(&home),
        pairs(&[("org1/sysinfo", "trusted"), ("sysinfo", "trusted")])
    );

    // Taken back from the organization's: the team's stands. And the other
    // way, the team's by its full name.
    let (out, said) = limen(&home, &["untrust", "org1/sysinfo"]);
    assert!(
        out.status.success() && said.contains("untrusted org1/sysinfo"),
        "{said}"
    );
    assert_eq!(approved(&home), ["sysinfo"]);
    let (_, said) = limen(&home, &["untrust", "org1/sysinfo"]);
    assert!(said.contains("org1/sysinfo was not trusted"), "{said}");
    assert_eq!(approved(&home), ["sysinfo"]);
    let (out, said) = limen(&home, &["trust", "org1/sysinfo"]);
    assert!(out.status.success(), "{said}");
    let (out, said) = limen(&home, &["untrust", "barracuda/sysinfo"]);
    assert!(
        out.status.success() && said.contains("untrusted sysinfo"),
        "{said}"
    );
    assert_eq!(approved(&home), ["org1/sysinfo"]);
    assert_eq!(
        status(&home),
        pairs(&[("org1/sysinfo", "trusted"), ("sysinfo", "UNTRUSTED")])
    );

    // An organization that has no such module: nothing is approved, and
    // not the team's in its place.
    let (out, said) = limen(&home, &["trust", "org2/sysinfo"]);
    assert!(
        !out.status.success() && said.contains("org2/sysinfo not found"),
        "{said}"
    );
    assert_eq!(approved(&home), ["org1/sysinfo"]);
}

/// Make the module in `dir` answer `whose` on the capability `sysinfo`.
fn answers(dir: &Path, whose: &str) {
    let manifest = std::fs::read_to_string(dir.join("limen.toml")).unwrap();
    let manifest = manifest.replace("[permissions]\nsubprocess = true\n", "");
    std::fs::write(dir.join("limen.toml"), manifest).unwrap();
    std::fs::write(
        dir.join("main.py"),
        format!(
            "from limen_sdk import Module\n\
             m = Module(\"sysinfo\", capabilities=[\"sysinfo\"])\n\
             @m.method(\"whose\")\n\
             def whose(params, host):\n\
             \x20   return {{\"whose\": \"{whose}\"}}\n\
             m.run()\n"
        ),
    )
    .unwrap();
    // These are the files that were installed: on record as that.
    let home = dir.ancestors().nth(4).unwrap();
    let path = home.join("limen.lock");
    let mut lock = Lockfile::load(&path).unwrap();
    for entry in &mut lock.modules {
        let here = home
            .join("modules")
            .join(entry.organization().unwrap_or("barracuda".into()))
            .join(&entry.name)
            .join(entry.version());
        if here == dir {
            entry.installed[0].digest = digest_dir(dir).unwrap();
        }
    }
    lock.save(&path).unwrap();
}

/// The team's `sysinfo` and an organization's fork that kept its
/// capability: one of them runs, the user says which, and it is remembered.
#[test]
fn the_user_picks_which_of_two_providers_runs() {
    let home = tmp("prefer");
    let teams = install(&home, None, "sysinfo", "1.0.0", "sysinfo");
    let org1 = install(&home, Some("org1"), "sysinfo", "7.0.0", "sysinfo");
    answers(&teams, "the team's");
    answers(&org1, "org1's");
    let whose = || {
        let (out, said) = limen(&home, &["run", "sysinfo", "whose"]);
        assert!(out.status.success(), "{said}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let settings = || std::fs::read_to_string(home.join("settings.json")).unwrap_or_default();

    // Nothing chosen: the team's runs, and it is said which does not and
    // how to change it. Looking chooses nothing.
    let (out, said) = limen(&home, &["prefer"]);
    assert!(out.status.success(), "{said}");
    assert!(
        said.contains("sysinfo: sysinfo runs, in place of org1/sysinfo")
            && said.contains("to run org1/sysinfo in its place: limen-cli prefer org1/sysinfo"),
        "{said}"
    );
    assert_eq!(settings(), "", "nothing was written");
    let first = whose();
    if !first.contains("whose") {
        // No Python on this machine to start the modules with.
        return;
    }
    assert!(first.contains("the team's"), "{first}");
    // The one put aside is named among those not loaded, with the command.
    let (_, said) = limen(&home, &["modules"]);
    assert!(
        said.contains("org1/sysinfo: capability sysinfo is already provided by **sysinfo**")
            && said.contains("limen-cli prefer org1/sysinfo"),
        "{said}"
    );

    // The organization's chosen: it runs, in this run and the next.
    let (out, said) = limen(&home, &["prefer", "org1/sysinfo"]);
    assert!(
        out.status.success()
            && said.contains("sysinfo: org1/sysinfo runs from now on, in place of sysinfo"),
        "{said}"
    );
    assert!(
        settings().contains("\"sysinfo\": \"org1/sysinfo\""),
        "{}",
        settings()
    );
    assert!(whose().contains("org1's"));
    assert!(whose().contains("org1's"));
    let (_, said) = limen(&home, &["prefer"]);
    assert!(
        said.contains("sysinfo: org1/sysinfo runs, in place of sysinfo"),
        "{said}"
    );

    // And changed back: a name alone is the team's, as is its full name.
    let (out, said) = limen(&home, &["prefer", "barracuda/sysinfo"]);
    assert!(
        out.status.success()
            && said.contains("sysinfo: sysinfo runs from now on, in place of org1/sysinfo"),
        "{said}"
    );
    assert!(whose().contains("the team's"));

    // A module nobody shares a capability with has nothing to choose, and
    // one that is not there is said to be that; neither changes the choice.
    let before = settings();
    install(&home, Some("org1"), "alone", "1.0.0", "alone");
    let (out, said) = limen(&home, &["prefer", "org1/alone"]);
    assert!(
        out.status.success() && said.contains("there is nothing to choose"),
        "{said}"
    );
    let (out, said) = limen(&home, &["prefer", "org2/sysinfo"]);
    assert!(
        !out.status.success() && said.contains("org2/sysinfo not found"),
        "{said}"
    );
    assert_eq!(settings(), before);
    let (out, said) = limen(&home, &["remove", "org1/alone"]);
    assert!(out.status.success(), "{said}");

    // The chosen one removed: the other runs, with nothing to be asked.
    let (out, said) = limen(&home, &["prefer", "org1/sysinfo"]);
    assert!(out.status.success(), "{said}");
    let (out, said) = limen(&home, &["remove", "org1/sysinfo"]);
    assert!(out.status.success(), "{said}");
    assert!(whose().contains("the team's"));
}

/// With nothing chosen the team's module is the one that runs — also when
/// the organization's short name comes before `barracuda` in the alphabet.
#[test]
fn with_no_choice_the_teams_runs_whatever_the_organization_is_called() {
    let home = tmp("prefer-order");
    install(&home, Some("acme"), "sysinfo", "7.0.0", "sysinfo");
    install(&home, None, "sysinfo", "1.0.0", "sysinfo");
    let (out, said) = limen(&home, &["prefer"]);
    assert!(out.status.success(), "{said}");
    assert!(
        said.contains("sysinfo: sysinfo runs, in place of acme/sysinfo"),
        "{said}"
    );
}

/// Every command takes the full name, and a name alone is the team's
/// module: with `sysinfo` and `org1/sysinfo` installed, nothing done to one
/// by its name reaches the other.
#[test]
fn a_name_alone_is_the_teams_in_every_command() {
    let home = tmp("names");
    let teams = install(&home, None, "sysinfo", "1.0.0", "sysinfo");
    let org1 = install(&home, Some("org1"), "sysinfo", "7.0.0", "org1.sysinfo");
    let entries = || -> Vec<String> {
        let lock = Lockfile::load(&home.join("limen.lock")).unwrap();
        let mut all: Vec<String> = lock.modules.iter().map(LockEntry::full_name).collect();
        all.sort();
        all
    };
    for name in ["sysinfo", "org1/sysinfo"] {
        let (out, said) = limen(&home, &["trust", name]);
        assert!(out.status.success(), "{said}");
    }
    let both = approved(&home);
    assert_eq!(both, ["org1/sysinfo", "sysinfo"]);

    // Listed and checked by their full names; both run, neither "in place
    // of" the other.
    let (out, said) = limen(&home, &["list"]);
    assert!(out.status.success(), "{said}");
    assert!(
        said.contains("barracuda/sysinfo") && said.contains("org1/sysinfo"),
        "{said}"
    );
    assert!(!said.contains("not run"), "{said}");
    let (out, said) = limen(&home, &["verify"]);
    assert!(out.status.success(), "{said}");
    assert!(
        said.contains("ok       barracuda/sysinfo") && said.contains("ok       org1/sysinfo"),
        "{said}"
    );

    // An update of the name alone is of the team's module: the
    // organization's is not asked about. (The website here is not there.)
    let (_, said) = limen(&home, &["update", "sysinfo"]);
    assert!(!said.contains("org1"), "{said}");
    // The organization's, by its full name, is asked about as the
    // organization's — the website here is not there, and that is what
    // is said — and never from the team's catalogue.
    let (out, said) = limen(&home, &["update", "org1/sysinfo"]);
    assert!(
        !out.status.success()
            && said.contains("org1/sysinfo: the website is unavailable")
            && said.contains("/modules/org1/sysinfo/versions/latest"),
        "{said}"
    );
    assert!(!said.contains("barracuda"), "{said}");
    assert!(org1.join("main.py").is_file() && teams.join("main.py").is_file());

    // Removed by the name alone: the team's goes, not "say which" and not
    // the organization's — which keeps its files, its entry, its approval.
    let (out, said) = limen(&home, &["remove", "sysinfo"]);
    assert!(
        out.status.success() && said.contains("removed sysinfo"),
        "{said}"
    );
    assert!(!teams.exists());
    assert!(org1.join("main.py").is_file());
    assert_eq!(entries(), ["org1/sysinfo"]);
    assert_eq!(
        approved(&home),
        both,
        "removing a module revokes nobody's approval"
    );

    // The name alone now names nothing, and is not taken for the other.
    let (out, said) = limen(&home, &["remove", "sysinfo"]);
    assert!(
        !out.status.success()
            && said.contains("There is org1/sysinfo")
            && said.contains("Nothing was removed"),
        "{said}"
    );
    let (out, said) = limen(&home, &["update", "sysinfo"]);
    assert!(
        !out.status.success() && said.contains("There is org1/sysinfo: name it in full"),
        "{said}"
    );
    assert!(org1.join("main.py").is_file());
    assert_eq!(entries(), ["org1/sysinfo"]);

    // The other way round: the organization's removed by its full name.
    let teams = install(&home, None, "sysinfo", "1.0.0", "sysinfo");
    let (out, said) = limen(&home, &["remove", "org1/sysinfo"]);
    assert!(
        out.status.success() && said.contains("removed org1/sysinfo"),
        "{said}"
    );
    assert!(!org1.exists());
    assert!(teams.join("main.py").is_file());
    assert_eq!(entries(), ["barracuda/sysinfo"]);
    // And the team's by its own full name.
    let (out, said) = limen(&home, &["remove", "barracuda/sysinfo"]);
    assert!(out.status.success(), "{said}");
    assert!(entries().is_empty());
}
