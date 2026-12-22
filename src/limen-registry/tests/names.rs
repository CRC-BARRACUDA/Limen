//! A name that becomes a path: the one the user types, the one a manifest
//! declares, the one the lockfile holds. None of them leads out of
//! `modules/`, and nothing is deleted by one that would.

mod support;

use std::path::{Path, PathBuf};

use limen_registry::*;
use support::{module, site, tmp};

/// Limen's home with something to lose in it and beside it, inside a
/// directory of the test's own — so that a name that got out would be seen,
/// and would have deleted nothing of anybody's.
struct Fenced {
    fence: PathBuf,
    home: PathBuf,
}

impl Fenced {
    fn new() -> Self {
        let fence = tmp("fence");
        let home = fence.join("home");
        std::fs::create_dir_all(home.join("modules/barracuda/kept/1.0.0")).unwrap();
        std::fs::write(home.join("vault.json"), "{\"secrets\":1}").unwrap();
        std::fs::write(home.join("trust.json"), "{}").unwrap();
        std::fs::write(
            home.join("modules/barracuda/kept/1.0.0/limen.toml"),
            "[module]\nname = \"kept\"\nversion = \"1.0.0\"\nlanguage = \"python\"\nentry = \"main.py\"\n",
        )
        .unwrap();
        std::fs::write(
            home.join("limen.lock"),
            "version = 3\n\n[[module]]\nname = \"kept\"\nsource = \"website\"\nactive = \"1.0.0\"\n\n\
             [module.owner]\nkind = \"team\"\n\n[[module.installed]]\nversion = \"1.0.0\"\ndigest = \"sha256:00\"\n",
        )
        .unwrap();
        std::fs::create_dir_all(fence.join("beside/deep")).unwrap();
        std::fs::write(fence.join("beside/deep/file"), "x").unwrap();
        Fenced { fence, home }
    }

    /// Every file and directory inside the fence, with what the files hold.
    fn all(&self) -> Vec<(String, Vec<u8>)> {
        fn walk(dir: &Path, root: &Path, out: &mut Vec<(String, Vec<u8>)>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                let rel = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                if path.is_dir() {
                    out.push((rel, Vec::new()));
                    walk(&path, root, out);
                } else {
                    out.push((rel, std::fs::read(&path).unwrap()));
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.fence, &self.fence, &mut out);
        out.sort();
        // The file the lock is taken on is no loss and no change.
        out.retain(|(name, _)| !name.ends_with("limen.lock.busy"));
        out
    }
}

#[test]
fn removing_takes_a_modules_name_and_nothing_else() {
    let at = Fenced::new();
    let reg = Registry::new(&at.home);
    let before = at.all();
    let outside = at.fence.join("beside");
    let names = [
        "",
        ".",
        "..",
        "..\\x",
        "../beside",
        "kept/..",
        "../kept",
        "barracuda/..",
        "barracuda/kept/1.0.0",
        "/kept",
        "barracuda/",
        ".hidden",
        "C:x",
        outside.to_str().unwrap(),
    ];
    for name in names {
        let said = format!("{:#}", reg.remove(name).expect_err(name));
        assert!(
            said.contains("is not a module's name: nothing was removed"),
            "{name:?}: {said}"
        );
        assert_eq!(at.all(), before, "after `remove {name:?}`");
    }
    // A module's name that nothing is installed under — alone, or with an
    // owner: not an error, and nothing done. Nor is an owner's directory a
    // module to remove, though it is there under that very name.
    for name in [
        "nobody",
        "a/b",
        "kept/1.0.0",
        "github/kept",
        "barracuda",
        "local",
        "github",
    ] {
        assert!(!reg.remove(name).unwrap(), "{name}");
        assert_eq!(at.all(), before, "after `remove {name:?}`");
    }
}

#[test]
fn a_module_put_in_the_folder_by_hand_is_removed_by_its_name() {
    let at = Fenced::new();
    let reg = Registry::new(&at.home);
    std::fs::create_dir_all(at.home.join("modules/byhand")).unwrap();
    std::fs::write(
        at.home.join("modules/byhand/limen.toml"),
        "[module]\nname = \"byhand\"\n",
    )
    .unwrap();
    let lock = std::fs::read(at.home.join("limen.lock")).unwrap();

    assert!(
        reg.remove("byhand").unwrap(),
        "it was there, and is said to be removed"
    );
    assert!(!at.home.join("modules/byhand").exists());
    // It had no entry: the lockfile is as it was, and the others are there.
    assert_eq!(std::fs::read(at.home.join("limen.lock")).unwrap(), lock);
    assert!(
        at.home
            .join("modules/barracuda/kept/1.0.0/limen.toml")
            .is_file()
    );

    // And an installed one: every version, and its entry.
    assert!(reg.remove("kept").unwrap());
    assert!(!at.home.join("modules/barracuda").exists() && reg.list().unwrap().is_empty());
    assert!(at.home.join("vault.json").is_file() && at.fence.join("beside/deep/file").is_file());
}

/// The manifest's own name is a directory made, and one deleted first: `..`
/// would have been Limen's folder.
#[test]
fn a_module_whose_own_name_leads_elsewhere_is_not_installed() {
    let (_held, _web) = site();
    for name in ["..", ".", "a/b", "..\\\\x", ".hidden", "", "../beside"] {
        let at = Fenced::new();
        let reg = Registry::new(&at.home).accept_unsigned(true);
        let before = at.all();
        let said = match reg.add(module(name, "1.0.0").to_str().unwrap()) {
            Err(e) => format!("{e:#}"),
            Ok(report) => panic!("{name:?} was installed: {:?}", report.installed),
        };
        assert!(said.contains("cannot be installed"), "{name:?}: {said}");
        let mut after = at.all();
        // What was fetched to be looked at is cleared; its directory may stay.
        after.retain(|(path, _)| !path.starts_with("home/.tmp"));
        assert_eq!(after, before, "after installing a module called {name:?}");
    }
}

/// A lockfile that names what is not one directory's name is not read: no
/// code after it has such a path to follow.
#[test]
fn a_lockfile_with_a_name_that_leads_elsewhere_is_refused() {
    for name in ["..", ".", "", "a/b", "..\\\\x", "/etc", "C:x"] {
        for old in [true, false] {
            let entry = if old {
                format!(
                    "[[module]]\nname = \"{name}\"\nversion = \"1.0.0\"\nsource = \"git\"\nreference = \"o/r\"\ndigest = \"sha256:00\"\n"
                )
            } else {
                format!(
                    "[[module]]\nname = \"{name}\"\nsource = \"git\"\nrepo = \"o/r\"\nactive = \"1.0.0\"\n"
                )
            };
            let said = format!(
                "{:#}",
                Lockfile::parse(&format!("version = 2\n\n{entry}")).expect_err(name)
            );
            assert!(said.contains("is not a module's name"), "{name:?}: {said}");
        }
    }
    // With it in the home, nothing is moved, cleared or removed.
    let at = Fenced::new();
    let lock = at.home.join("limen.lock");
    let mut text = std::fs::read_to_string(&lock).unwrap();
    text.push_str(
        "\n[[module]]\nname = \"..\"\nsource = \"git\"\nrepo = \"o/r\"\nactive = \"modules\"\n",
    );
    std::fs::write(&lock, text).unwrap();
    let before = at.all();
    assert!(prepare(&at.home).is_err());
    assert!(Registry::new(&at.home).tidy().is_err());
    assert!(Registry::new(&at.home).remove("kept").is_err());
    assert_eq!(at.all(), before);

    // A name an older Limen could have installed — one directory's name,
    // though not one this Limen would make — is read, and found where it is.
    let odd = Lockfile::parse("version = 2\n\n[[module]]\nname = \"my module\"\nsource = \"git\"\nrepo = \"o/r\"\nactive = \"1.0 beta\"\n").unwrap();
    assert_eq!(
        version_dir(Path::new("/m"), &odd.modules[0], "1.0 beta"),
        Path::new("/m/my module"),
        "a version that is no directory's name is never joined on"
    );
    assert_eq!(
        version_dir(Path::new("/m"), &odd.modules[0], "../.."),
        Path::new("/m/my module")
    );
}

/// What an update could not delete is cleared at the next start — but by a
/// lockfile whose own version is on the disk. One put back by hand without
/// its directories names a version that is not there: what is there may be
/// the only copy, and stays.
#[test]
fn nothing_is_cleared_for_a_module_whose_recorded_version_is_not_there() {
    let at = Fenced::new();
    let reg = Registry::new(&at.home);
    let manifest = |version: &str| {
        let dir = at.home.join("modules/barracuda/kept").join(version);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("limen.toml"),
            format!("[module]\nname = \"kept\"\nversion = \"{version}\"\n"),
        )
        .unwrap();
        dir
    };
    // Recorded and there, with an older one beside it: the older one goes.
    let older = manifest("0.9.0");
    reg.tidy().unwrap();
    assert!(
        !older.exists()
            && at
                .home
                .join("modules/barracuda/kept/1.0.0/limen.toml")
                .is_file()
    );

    // The lockfile says 1.0.0; the disk has only 2.0.0.
    std::fs::remove_dir_all(at.home.join("modules/barracuda/kept/1.0.0")).unwrap();
    let only = manifest("2.0.0");
    let before = at.all();
    reg.tidy().unwrap();
    assert!(
        only.join("limen.toml").is_file(),
        "the only copy was deleted"
    );
    assert_eq!(at.all(), before);

    // The same through the whole start, from the old lockfile put back.
    std::fs::write(
        at.home.join("limen.lock"),
        "version = 1\n\n[[module]]\nname = \"kept\"\nversion = \"1.0.0\"\nsource = \"git\"\n\
         reference = \"CRC-BARRACUDA/limen-kept\"\ndigest = \"sha256:00\"\n",
    )
    .unwrap();
    assert!(matches!(prepare(&at.home).unwrap(), Migration::Done(_)));
    assert!(
        only.join("limen.toml").is_file(),
        "the only copy was deleted at the start"
    );
}

/// Limen's home is its user's own here: nobody else's, so the move is made.
#[test]
fn a_home_of_ones_own_is_not_another_users() {
    let at = Fenced::new();
    assert!(!run_by_another(&at.home));
    // One that is not there yet has nothing to move, and is nobody's.
    assert!(!run_by_another(&at.home.join("not-there")));
}
