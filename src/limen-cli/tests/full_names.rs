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
