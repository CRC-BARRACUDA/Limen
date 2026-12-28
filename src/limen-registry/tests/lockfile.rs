//! What is installed, on record: the format, what an older Limen makes of
//! it, and one writer at a time.

use std::collections::BTreeMap;

use limen_registry::*;

mod support;
use support::{before, tmp};

fn installed(version: &str) -> Installed {
    Installed {
        version: version.into(),
        digest: format!("sha256:{version}"),
        signed_by: "CRC-BARRACUDA".into(),
        fingerprint: "8D151FD231907502BBFA528E140ABA21244518B8".into(),
        commit: "abc1234".into(),
        branch: format!("v{version}"),
        only_in: Vec::new(),
    }
}

fn entry(name: &str, source: &str) -> LockEntry {
    LockEntry {
        name: name.into(),
        source: source.into(),
        repo: if source == "git" {
            "someone/limen-x".into()
        } else {
            String::new()
        },
        path: if source == "path" {
            "/some/dir".into()
        } else {
            String::new()
        },
        active: Some("1.2.0".into()),
        owner: (source == "website").then_some(LockOwner::Team),
        active_in: BTreeMap::new(),
        installed: vec![installed("1.2.0")],
    }
}

/// One of every kind of entry this Limen writes or keeps.
fn every_kind() -> Lockfile {
    let mut lock = Lockfile::default();
    lock.upsert(entry("from-website", "website"));
    lock.upsert(entry("local", "path"));
    lock.upsert(entry("from-github", "git"));
    let mut of_workspace = entry("org1-scan", "website");
    of_workspace.owner = Some(LockOwner::Workspace {
        id: "6f1c2a9e".into(),
        slug: "org1".into(),
    });
    of_workspace.active = None;
    of_workspace
        .active_in
        .insert("6f1c2a9e".into(), "1.2.0".into());
    of_workspace.installed.push(installed("1.3.0"));
    lock.upsert(of_workspace);
    lock
}

#[test]
fn the_file_comes_back_as_it_was_written() {
    let path = tmp("lock").join("limen.lock");
    every_kind().save(&path).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.starts_with("version = 3\n"), "{text}");

    let back = Lockfile::load(&path).unwrap();
    assert_eq!(back.version, LOCKFILE_FORMAT);
    assert!(!back.unmigrated);
    let mut written = every_kind().modules;
    written.sort_by(|a, b| a.name.cmp(&b.name));
    assert_eq!(back.modules, written);

    let website = back.entry("from-website").unwrap();
    assert_eq!(
        (website.version(), website.digest(), website.signed_by()),
        ("1.2.0", "sha256:1.2.0", "CRC-BARRACUDA")
    );
    assert_eq!(
        website.current().unwrap().fingerprint,
        "8D151FD231907502BBFA528E140ABA21244518B8"
    );
    assert_eq!((website.branch(), website.commit()), ("v1.2.0", "abc1234"));
    assert_eq!(website.owner, Some(LockOwner::Team));

    // Written whole, by a temporary file and a rename: nothing left beside it.
    let beside: Vec<_> = std::fs::read_dir(path.parent().unwrap())
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert_eq!(beside, ["limen.lock"]);
}

#[test]
fn what_runs_is_the_workspaces_choice_then_the_general_one_then_nothing() {
    let mut module = entry("m", "website");
    module.installed.push(installed("2.0.0"));
    module.active_in.insert("ws-1".into(), "2.0.0".into());
    // The workspace's own choice, where it made one.
    assert_eq!(module.active_version(Some("ws-1")), Some("2.0.0"));
    // No choice of its own, or no workspace: the one for everybody.
    assert_eq!(module.active_version(Some("ws-2")), Some("1.2.0"));
    assert_eq!(module.active_version(None), Some("1.2.0"));

    // `active` may be missing: then it runs only where a workspace chose it…
    module.active = None;
    assert_eq!(module.active_version(Some("ws-1")), Some("2.0.0"));
    // …and elsewhere it is not loaded.
    assert_eq!(module.active_version(Some("ws-2")), None);
    assert_eq!(module.active_version(None), None);
    assert_eq!(
        (module.version(), module.digest(), module.current()),
        ("", "", None)
    );

    // That survives the file: an entry with no `active` line is read back
    // with none.
    let path = tmp("lock").join("limen.lock");
    let mut lock = Lockfile::default();
    lock.upsert(module.clone());
    lock.save(&path).unwrap();
    assert!(
        !std::fs::read_to_string(&path)
            .unwrap()
            .contains("\nactive = ")
    );
    assert_eq!(Lockfile::load(&path).unwrap().modules, [module]);
}

/// The must-hold: Limen 0.36.0, meeting this file, stops with an error and
/// writes nothing. Its `add`, `update` and `remove` each begin with
/// `Lockfile::load(..)?` — before any file is touched — and its `load` is
/// `toml::from_str` into the types copied in `support::before`.
#[test]
fn limen_0_36_0_cannot_read_a_file_with_entries_and_so_does_not_rewrite_it() {
    let path = tmp("lock").join("limen.lock");
    every_kind().save(&path).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    let read = toml::from_str::<before::Lockfile>(&text);
    let err = read.expect_err(
        "0.36.0 read a file of the new format: it would write it back without the owner",
    );
    assert!(err.to_string().contains("missing field"), "{err}");

    // Each kind of entry alone stops it too — not only the file as a whole.
    for one in every_kind().modules {
        let mut lock = Lockfile::default();
        let name = one.name.clone();
        lock.upsert(one);
        lock.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            toml::from_str::<before::Lockfile>(&text).is_err(),
            "0.36.0 reads the entry of {name}:\n{text}"
        );
        // None of the three fields it requires is on an entry.
        for line in text
            .lines()
            .take_while(|l| !l.starts_with("[module.") && !l.starts_with("[[module."))
        {
            assert!(
                !["version =", "reference =", "digest ="]
                    .iter()
                    .any(|k| line.starts_with(k))
                    || line == "version = 3",
                "{line}"
            );
        }
    }
}

/// With no entries there is nothing for 0.36.0 to stumble on: it reads an
/// empty list, and may write the file back as version 1. What it then
/// installs is laid out its way — and is told from this Limen's by the
/// entries, not by the number.
#[test]
fn a_file_with_no_entries_is_empty_to_0_36_0_and_what_it_writes_is_seen_as_old() {
    let path = tmp("lock").join("limen.lock");
    Lockfile::default().save(&path).unwrap();
    let empty: before::Lockfile = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert!(empty.modules.is_empty());

    // 0.36.0 writes it back, as its `save` does: version 1, still empty.
    std::fs::write(&path, before::text(&[])).unwrap();
    let back = Lockfile::load(&path).unwrap();
    assert!(
        back.modules.is_empty() && !back.unmigrated,
        "nothing in it: nothing to move"
    );

    // And installs a module.
    let theirs = before::entry(
        "late",
        "0.3.0",
        "git",
        "CRC-BARRACUDA/limen-late",
        "sha256:ab",
        "CRC-BARRACUDA",
    );
    std::fs::write(&path, before::text(std::slice::from_ref(&theirs))).unwrap();
    // (The text spelled out in `support` is what its own writer gives.)
    let by_its_writer = toml::to_string_pretty(&before::Lockfile {
        version: 1,
        modules: vec![theirs],
    })
    .unwrap();
    assert_eq!(
        toml::from_str::<toml::Table>(&by_its_writer).unwrap(),
        toml::from_str::<toml::Table>(&std::fs::read_to_string(&path).unwrap()).unwrap()
    );
    let old = Lockfile::load(&path).unwrap();
    assert!(
        old.unmigrated,
        "an entry of the old shape: the modules are still to be moved"
    );
    let late = old.entry("late").unwrap();
    assert_eq!(
        (late.source.as_str(), late.repo.as_str(), late.version()),
        ("git", "CRC-BARRACUDA/limen-late", "0.3.0")
    );
    assert_eq!(
        (
            late.digest(),
            late.signed_by(),
            late.branch(),
            late.commit()
        ),
        ("sha256:ab", "CRC-BARRACUDA", "v0.3.0", "abc1234")
    );
    assert_eq!(
        late.current().unwrap().fingerprint,
        "",
        "0.36.0 did not keep it"
    );
    // Not written back in the new format before the modules are moved.
    let err = old.save(&path).unwrap_err().to_string();
    assert!(err.contains("old format"), "{err}");
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .starts_with("version = 1\n")
    );

    // A local copy of 0.36.0's is one here too; anything else was a repository.
    let local = before::entry("mine", "0.1.0", "path", "/home/me/mine", "sha256:cd", "");
    std::fs::write(&path, before::text(&[local])).unwrap();
    let mine = Lockfile::load(&path).unwrap().modules.remove(0);
    assert_eq!(
        (mine.source.as_str(), mine.path.as_str(), mine.repo.as_str()),
        ("path", "/home/me/mine", "")
    );
}

#[test]
fn a_file_of_a_later_format_is_refused_and_left_alone() {
    let path = tmp("lock").join("limen.lock");
    let later = "version = 4\n\n[[module]]\nname = \"m\"\nsource = \"website\"\nactive = \"1.0.0\"\nheld = true\n";
    std::fs::write(&path, later).unwrap();
    let err = format!("{:#}", Lockfile::load(&path).unwrap_err());
    assert!(
        err.contains("format 4")
            && err.contains("newer Limen")
            && err.contains("Nothing was changed"),
        "{err}"
    );

    // Nothing that changes what is installed goes on from there.
    let home = path.parent().unwrap();
    let reg = Registry::new(home);
    for refused in [
        reg.remove("m").map(|_| ()),
        reg.update(None).map(|_| ()),
        reg.add(support::module("other", "1.0.0").to_str().unwrap())
            .map(|_| ()),
        reg.tidy(),
        migrate(home).map(|_| ()),
    ] {
        let err = format!("{:#}", refused.unwrap_err());
        assert!(err.contains("newer Limen"), "{err}");
    }
    assert_eq!(std::fs::read_to_string(&path).unwrap(), later);
    assert!(!home.join("modules").join("other").exists() && !home.join("limen.lock.v1").exists());
}

#[test]
fn upsert_replaces_and_remove_deletes() {
    let mut lock = Lockfile::default();
    let at = |version: &str| {
        let mut m = entry("m", "website");
        m.active = Some(version.into());
        m.installed = vec![installed(version)];
        m
    };
    lock.upsert(at("0.1.0"));
    lock.upsert(at("0.2.0"));
    assert_eq!(lock.modules.len(), 1);
    assert_eq!(lock.modules[0].version(), "0.2.0");
    assert!(lock.remove("barracuda", "m"));
    assert!(!lock.remove("barracuda", "m"));
    assert!(lock.modules.is_empty());
}

/// Whose a module's secrets are: the team's module was on record by its
/// repository and is `team` now, and that is one owner — the vault wipes a
/// compartment whose owner changed.
#[test]
fn the_teams_repository_and_the_team_are_one_owner_of_a_compartment() {
    let team = entry("m", "website").vault_owner().unwrap();
    assert_eq!(team, "team");
    for repo in [
        "CRC-BARRACUDA/limen-m",
        "https://github.com/crc-barracuda/limen-m.git",
        "git@github.com:CRC-BARRACUDA/limen-m.git",
    ] {
        assert!(same_owner(repo, &team), "{repo} on record, the team's now");
        assert!(
            same_owner(&team, repo),
            "the team's on record, {repo} now: the old lockfile put back"
        );
    }
    assert!(same_owner(
        "someone/limen-m",
        "https://github.com/someone/limen-m"
    ));
    // Anybody else's is not the team's, either way round.
    assert!(!same_owner("someone/limen-m", &team) && !same_owner(&team, "someone/limen-m"));
    assert!(!same_owner("someone/limen-m", "other/limen-m"));

    // A workspace is its id; a local copy claims nothing.
    // It goes by its owner and name, and by nothing less.
    let kinds = every_kind();
    assert!(kinds.entry("org1-scan").is_none() && kinds.by_id("org1-scan").is_none());
    let of_workspace = kinds
        .by_id("org1/org1-scan")
        .unwrap()
        .vault_owner()
        .unwrap();
    assert_eq!(of_workspace, "workspace:6f1c2a9e");
    assert!(same_owner(&of_workspace, "workspace:6f1c2a9e"));
    assert!(!same_owner(&of_workspace, &team) && !same_owner(&team, &of_workspace));
    assert!(
        !same_owner(&of_workspace, "workspace:other")
            && !same_owner("CRC-BARRACUDA/limen-m", &of_workspace)
    );
    assert_eq!(entry("m", "path").vault_owner(), None);
    assert_eq!(
        entry("m", "git").vault_owner().as_deref(),
        Some("someone/limen-x")
    );
}

/// One Limen at a time changes what is installed: the second waits, briefly,
/// and then says so — and has changed nothing.
#[test]
fn a_second_limen_waits_for_the_first_and_then_says_it_is_busy() {
    let home = tmp("busy");
    set_lock_wait(std::time::Duration::from_millis(300));
    let mut lock = Lockfile::default();
    lock.upsert(entry("m", "path"));
    lock.save(&home.join("limen.lock")).unwrap();
    std::fs::create_dir_all(home.join("modules/m")).unwrap();
    let before = std::fs::read(home.join("limen.lock")).unwrap();

    let first = hold(&home).unwrap();
    let reg = Registry::new(&home);
    let began = std::time::Instant::now();
    let err = format!("{:#}", reg.remove("m").unwrap_err());
    assert!(
        began.elapsed() >= std::time::Duration::from_millis(250),
        "it waited first"
    );
    assert!(
        err.contains("another Limen") && err.contains("nothing was changed"),
        "{err}"
    );
    let err = format!(
        "{:#}",
        reg.add(support::module("n", "1.0.0").to_str().unwrap())
            .unwrap_err()
    );
    assert!(err.contains("another Limen"), "{err}");
    assert_eq!(std::fs::read(home.join("limen.lock")).unwrap(), before);
    assert!(home.join("modules/m").is_dir() && !home.join("modules/n").exists());
    assert!(
        !home.join(".tmp").exists(),
        "what the refused install fetched is gone"
    );

    // The first one done: the second goes through.
    drop(first);
    assert!(reg.remove("m").unwrap());
    assert!(reg.list().unwrap().is_empty());
    set_lock_wait(std::time::Duration::from_secs(10));
}

/// The file the lock is taken on may be one this user cannot write — left
/// by a Limen run as an administrator. It is locked all the same.
#[cfg(unix)]
#[test]
fn the_lock_is_taken_on_a_file_that_can_only_be_read() {
    use std::os::unix::fs::PermissionsExt;
    let home = tmp("readonly-busy");
    std::fs::write(busy_path(&home), "").unwrap();
    std::fs::set_permissions(busy_path(&home), std::fs::Permissions::from_mode(0o444)).unwrap();
    let first = hold(&home).unwrap();
    // And it is a lock: a second taker waits.
    let second = std::thread::scope(|scope| {
        let waiting = scope.spawn(|| hold(&home).map(|_| std::time::Instant::now()));
        std::thread::sleep(std::time::Duration::from_millis(100));
        let released = std::time::Instant::now();
        drop(first);
        (released, waiting.join().unwrap())
    });
    let (released, taken) = second;
    assert!(
        taken.unwrap() >= released,
        "the second was let in while the first held it"
    );
}

/// Whose directory a module is kept in is the entry's to say, never the
/// name's: by where it came from.
#[test]
fn the_owner_is_by_the_entry_and_never_by_the_name() {
    let git = |name: &str, repo: &str| {
        let mut m = entry(name, "git");
        m.repo = repo.into();
        m
    };
    let mut of_workspace = entry("scan", "website");
    of_workspace.owner = Some(LockOwner::Workspace {
        id: "6f1c2a9e".into(),
        slug: "org1".into(),
    });
    let mut of_team = entry("scan", "website");
    of_team.owner = Some(LockOwner::Team);
    for (module, full) in [
        (of_team.clone(), "barracuda/scan"),
        (git("scan", "CRC-BARRACUDA/limen-scan"), "barracuda/scan"),
        (
            git("scan", "https://github.com/crc-barracuda/limen-scan.git"),
            "barracuda/scan",
        ),
        // A fork that kept the name, and one that calls itself the team's.
        (git("scan", "someone/limen-scan"), "github/scan"),
        (git("barracuda", "someone/barracuda"), "github/barracuda"),
        (entry("barracuda", "path"), "local/barracuda"),
        (entry("scan", "path"), "local/scan"),
        (of_workspace.clone(), "org1/scan"),
    ] {
        assert_eq!(module.full_name(), full);
    }

    // Three modules of one name are three entries, and the one that runs
    // is the user's own, then the team's.
    let mut lock = Lockfile::default();
    lock.upsert(of_workspace);
    lock.upsert(of_team);
    assert_eq!(lock.entry("scan").unwrap().full_name(), "barracuda/scan");
    lock.upsert(entry("scan", "path"));
    assert_eq!(lock.modules.len(), 3);
    assert_eq!(lock.entry("scan").unwrap().full_name(), "local/scan");
    assert_eq!(lock.exact("org1", "scan").unwrap().source, "website");
    assert!(lock.exact("github", "scan").is_none());
    let path = tmp("lock").join("limen.lock");
    lock.save(&path).unwrap();
    let back = Lockfile::load(&path).unwrap();
    let names: Vec<String> = back.modules.iter().map(|m| m.full_name()).collect();
    assert_eq!(names, ["barracuda/scan", "local/scan", "org1/scan"]);
    assert!(lock.remove("local", "scan") && !lock.remove("local", "scan"));
    assert_eq!(lock.modules.len(), 2);

    // An owner that is not one directory's name is not read.
    let said = format!(
        "{:#}",
        Lockfile::parse(
            "version = 3\n\n[[module]]\nname = \"scan\"\nsource = \"website\"\n\n\
             [module.owner]\nkind = \"workspace\"\nid = \"w\"\nslug = \"../..\"\n"
        )
        .unwrap_err()
    );
    assert!(said.contains("is not a module's name"), "{said}");
}

/// A file of format 2 — written by a build of this Limen that was never
/// released, with the modules in `modules/<name>/<version>/` — is read, and
/// its modules are still to be moved.
#[test]
fn a_file_of_format_2_is_read_and_its_modules_are_still_to_be_moved() {
    let text = "version = 2\n\n[[module]]\nname = \"m\"\nsource = \"website\"\nactive = \"1.0.0\"\n\n\
                [module.owner]\nkind = \"team\"\n\n[[module.installed]]\nversion = \"1.0.0\"\ndigest = \"sha256:00\"\n";
    let lock = Lockfile::parse(text).unwrap();
    assert!(lock.unmigrated);
    assert_eq!(lock.modules[0].full_name(), "barracuda/m");
    // With nothing installed there is nothing to move.
    assert!(!Lockfile::parse("version = 2\n").unwrap().unmigrated);
    assert!(
        !Lockfile::parse(&text.replace("version = 2", "version = 3"))
            .unwrap()
            .unmigrated
    );
}

/// Limen's folder that cannot be written to is said to be that, with the
/// system's reason — not that a file in it is not there.
#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_written_to_is_said_to_be_that() {
    use std::os::unix::fs::PermissionsExt;
    let home = support::tmp("read-only");
    std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o555)).unwrap();
    // An administrator writes anywhere: nothing to see then.
    if std::fs::write(home.join("probe"), "").is_ok() {
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o755)).unwrap();
        return;
    }
    let err = match limen_registry::hold(&home) {
        Ok(_) => panic!("held in a folder that cannot be written to"),
        Err(e) => format!("{e:#}"),
    };
    std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(
        err.contains("cannot be written to") && err.contains("ermission denied"),
        "{err}"
    );
    assert!(!err.contains("No such file"), "{err}");
}
