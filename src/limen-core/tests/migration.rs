//! A home as Limen 0.36.0 leaves it, met by this Limen: the modules are
//! moved to a directory of their version, and nothing a user has is lost by
//! it — no module, no secret, no approval, nothing a module keeps in its own
//! directory. Whole, cut short after every step, with no network, and with
//! another Limen at it.
//!
//! Everything is in a temporary home; the vault's keychain is a map; the
//! website and GitHub are the registry's stand-in on this machine.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use limen_core::engine::collect_module_dirs_in;
use limen_core::vault::{Kdf, KeyStore, Vault, VaultError, claim_for_module, module_ns};
use limen_registry::{
    Lockfile, Migration, Registry, Standing, TrustStore, VerifyStatus, digest_dir, migrate,
    migrate_as,
};

#[path = "../../limen-registry/tests/support/mod.rs"]
mod support;
use support::{Reply, before, site, tmp};

const P: &str = "/site/api/v1";

#[derive(Clone, Default)]
struct MemKeys(Arc<Mutex<HashMap<String, String>>>);

impl KeyStore for MemKeys {
    fn get(&self, id: &str) -> Option<String> {
        self.0.lock().unwrap().get(id).cloned()
    }
    fn set(&mut self, id: &str, value: &str) -> Result<(), VaultError> {
        self.0.lock().unwrap().insert(id.into(), value.into());
        Ok(())
    }
    fn delete(&mut self, id: &str) {
        self.0.lock().unwrap().remove(id);
    }
}

/// Every file under `dir`, by its path from there.
fn tree(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, into: &mut BTreeMap<String, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, into);
            } else {
                let name = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                into.insert(name, std::fs::read(&path).unwrap());
            }
        }
    }
    let mut found = BTreeMap::new();
    walk(dir, dir, &mut found);
    found
}

fn write_module(dir: &Path, name: &str, version: &str, native: bool) {
    std::fs::create_dir_all(dir.join("src")).unwrap();
    let (language, entry) = if native {
        ("native", name)
    } else {
        ("python", "main.py")
    };
    std::fs::write(
        dir.join("limen.toml"),
        format!("[module]\nname = \"{name}\"\nversion = \"{version}\"\nlanguage = \"{language}\"\nentry = \"{entry}\"\n"),
    )
    .unwrap();
    if native {
        // The library 0.36.0 downloaded into the module, beside its source.
        std::fs::write(
            dir.join(format!("lib{name}.so")),
            format!("\x7fELF {name} {version}"),
        )
        .unwrap();
        std::fs::write(dir.join("src/lib.rs"), "// source\n").unwrap();
    } else {
        std::fs::write(dir.join("main.py"), format!("# {name} {version}\n")).unwrap();
        std::fs::write(dir.join("src/app.py"), "# app\n").unwrap();
    }
}

/// The name a module's manifest gives it.
fn name_in(dir: &Path) -> String {
    let manifest = std::fs::read_to_string(dir.join("limen.toml")).unwrap();
    let line = manifest.lines().find(|l| l.starts_with("name = ")).unwrap();
    line.trim_start_matches("name = ")
        .trim_matches('"')
        .to_string()
}

/// The secret each module keeps in the vault.
const SECRETS: &[&str] = &[
    "devices", "sysinfo", "hello", "thirdp", "programs", "local", "byhand", "odd",
];

/// A home as 0.36.0 leaves it.
struct Old {
    home: PathBuf,
    /// Its lockfile, byte for byte.
    lock: String,
    /// Each module's files, by the module's name.
    files: BTreeMap<String, BTreeMap<String, Vec<u8>>>,
    /// Each module's digest, as 0.36.0 recorded it.
    digests: BTreeMap<String, String>,
    trust: Vec<u8>,
    keys: MemKeys,
}

impl Old {
    /// - `devices`: the team's, native — its library in it, a scanner and
    ///   settings under `tools/`, a database beside them;
    /// - `sysinfo`: the team's, a script, its repository written as a URL;
    /// - `hello`: from the team's repository, not signed;
    /// - `thirdp`: somebody else's module, from GitHub;
    /// - `programs`: somebody's fork, under the name of a module of the team's;
    /// - `odd`: a version that cannot be a directory's name;
    /// - `local`: a local copy; `byhand`: put in the folder by hand.
    fn new(tag: &str) -> Old {
        let home = tmp(tag);
        let modules = home.join("modules");
        write_module(&modules.join("devices"), "devices", "1.4.0", true);
        std::fs::create_dir_all(modules.join("devices/tools/scanner-2.1")).unwrap();
        std::fs::write(
            modules.join("devices/tools/scanner-2.1/scanner"),
            "#!/bin/sh\n",
        )
        .unwrap();
        std::fs::write(
            modules.join("devices/tools/settings.json"),
            r#"{"threads":"all-2"}"#,
        )
        .unwrap();
        write_module(&modules.join("sysinfo"), "sysinfo", "0.9.0", false);
        write_module(&modules.join("hello"), "hello", "0.1.0", false);
        write_module(&modules.join("thirdp"), "thirdp", "2.0.0", false);
        std::fs::create_dir_all(modules.join("thirdp/tools/rules")).unwrap();
        std::fs::write(
            modules.join("thirdp/tools/rules/custom.toml"),
            "mine = true\n",
        )
        .unwrap();
        write_module(&modules.join("programs"), "programs", "3.1.0", false);
        write_module(&modules.join("odd"), "odd", "1.0 beta", false);
        write_module(&modules.join("local"), "local", "0.0.1", false);
        write_module(&modules.join("byhand"), "byhand", "0.5.0", false);

        // The digests, as 0.36.0 took them at install: of the tree as it was
        // then, `tools/` left out.
        let digest = |name: &str| digest_dir(&modules.join(name)).unwrap();
        let entries = [
            before::entry(
                "devices",
                "1.4.0",
                "git",
                "CRC-BARRACUDA/limen-devices",
                &digest("devices"),
                "CRC-BARRACUDA",
            ),
            before::entry(
                "sysinfo",
                "0.9.0",
                "git",
                "https://github.com/crc-barracuda/limen-sysinfo.git",
                &digest("sysinfo"),
                "CRC-BARRACUDA",
            ),
            before::entry(
                "hello",
                "0.1.0",
                "git",
                "CRC-BARRACUDA/limen-hello",
                &digest("hello"),
                "",
            ),
            before::entry(
                "thirdp",
                "2.0.0",
                "git",
                "someone/limen-thirdp",
                &digest("thirdp"),
                "",
            ),
            before::entry(
                "programs",
                "3.1.0",
                "git",
                "someone/limen-programs",
                &digest("programs"),
                "",
            ),
            before::entry(
                "odd",
                "1.0 beta",
                "git",
                "someone/limen-odd",
                &digest("odd"),
                "",
            ),
            before::entry(
                "local",
                "0.0.1",
                "path",
                "/home/me/dev/local",
                &digest("local"),
                "",
            ),
        ];
        let lock = before::text(&entries);
        std::fs::write(home.join("limen.lock"), &lock).unwrap();

        // What the user approved, as 0.36.0 keeps it: a digest by name.
        let approvals: Vec<String> = ["devices", "thirdp", "programs", "byhand"]
            .iter()
            .map(|n| format!(r#""{n}":"{}""#, digest(n)))
            .collect();
        let trust = format!(r#"{{"approvals":{{{}}}}}"#, approvals.join(","));
        std::fs::write(home.join("trust.json"), &trust).unwrap();

        // Written by a module after it was installed and approved: beside
        // `tools/`, so it changed the digest — as net-mapper's database does.
        std::fs::write(modules.join("devices/topology.db"), "nodes").unwrap();

        std::fs::create_dir_all(home.join("state/modules/devices")).unwrap();
        std::fs::write(home.join("state/modules/devices/cache.json"), "{}").unwrap();

        // The vault: a secret a module. 0.36.0 keeps no record of whose a
        // compartment is.
        let keys = MemKeys::default();
        let mut vault = Vault::load(&home.join("vault.json"), Box::new(keys.clone())).unwrap();
        vault.create("correct horse", Kdf::TEST).unwrap();
        for name in SECRETS {
            vault
                .set(&module_ns(name), "api_key", &format!("secret-of-{name}"))
                .unwrap();
        }
        drop(vault);

        let files = std::fs::read_dir(&modules)
            .unwrap()
            .map(|e| e.unwrap().path())
            .map(|dir| (name_in(&dir), tree(&dir)))
            .collect();
        let digests = entries
            .iter()
            .map(|e| (e.name.clone(), e.digest.clone()))
            .collect();
        Old {
            home,
            lock,
            files,
            digests,
            trust: trust.into_bytes(),
            keys,
        }
    }

    fn modules(&self) -> PathBuf {
        self.home.join("modules")
    }

    /// The modules a Limen started here would load: name → directory.
    fn loaded(&self) -> BTreeMap<String, PathBuf> {
        let dirs = collect_module_dirs_in(&[self.modules()], &self.home).unwrap();
        let by_name: BTreeMap<String, PathBuf> =
            dirs.iter().map(|dir| (name_in(dir), dir.clone())).collect();
        assert_eq!(by_name.len(), dirs.len(), "a module twice: {dirs:?}");
        by_name
    }

    /// No module is lost and none has lost or gained a file: every one of
    /// them is found by the loader, with the files it had.
    fn nothing_lost(&self, when: &str) {
        let loaded = self.loaded();
        assert_eq!(
            loaded.keys().collect::<Vec<_>>(),
            self.files.keys().collect::<Vec<_>>(),
            "{when}"
        );
        for (name, dir) in &loaded {
            assert_eq!(
                &tree(dir),
                &self.files[name],
                "{when}: the files of {name} in {}",
                dir.display()
            );
        }
        assert_eq!(
            std::fs::read(self.home.join("trust.json")).unwrap(),
            self.trust,
            "{when}: trust.json"
        );
        assert_eq!(
            std::fs::read_to_string(self.home.join("state/modules/devices/cache.json")).unwrap(),
            "{}"
        );
    }

    /// Every module reaches for its secrets, as when one is run, and finds
    /// them — the vault's `claim` wipes a compartment whose owner changed.
    fn secrets_kept(&self, when: &str) {
        let mut vault =
            Vault::load(&self.home.join("vault.json"), Box::new(self.keys.clone())).unwrap();
        vault.unlock("correct horse").unwrap();
        for name in SECRETS {
            claim_for_module(&mut vault, name, &self.home).unwrap();
            assert_eq!(
                vault.get(&module_ns(name), "api_key").unwrap().as_deref(),
                Some(format!("secret-of-{name}").as_str()),
                "{when}: the secret of {name}"
            );
        }
        // And from the file, as the next start reads it.
        drop(vault);
        let mut vault =
            Vault::load(&self.home.join("vault.json"), Box::new(self.keys.clone())).unwrap();
        vault.unlock("correct horse").unwrap();
        for name in SECRETS {
            assert!(
                vault.get(&module_ns(name), "api_key").unwrap().is_some(),
                "{when}: the secret of {name}, read again"
            );
        }
    }

    /// What the user approved is still approved: the approval is of a
    /// module's files, and the files are the same wherever they are.
    fn approvals_kept(&self, when: &str) {
        let trust = TrustStore::load(&self.home).unwrap();
        let loaded = self.loaded();
        for name in ["thirdp", "programs", "byhand"] {
            let now = digest_dir(&loaded[name]).unwrap();
            assert!(
                trust.is_trusted(name, &now),
                "{when}: the approval of {name}"
            );
        }
        // `devices` wrote a database into its directory after it was
        // approved: not approved before the move, and no differently after.
        assert!(
            !trust.is_trusted("devices", &digest_dir(&loaded["devices"]).unwrap()),
            "{when}"
        );
    }

    /// The end of the move: where everything is, and what the lockfile says.
    fn moved(&self) {
        let modules = self.modules();
        for (name, version) in [
            ("devices", "1.4.0"),
            ("sysinfo", "0.9.0"),
            ("hello", "0.1.0"),
            ("thirdp", "2.0.0"),
            ("programs", "3.1.0"),
        ] {
            assert!(
                modules
                    .join(name)
                    .join(version)
                    .join("limen.toml")
                    .is_file(),
                "{name} {version}"
            );
            assert!(
                !modules.join(name).join("limen.toml").exists(),
                "{name} is still one level"
            );
            let inside: Vec<_> = std::fs::read_dir(modules.join(name))
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .collect();
            assert_eq!(inside, [version], "{name}");
        }
        // Not moved: a local copy, one put there by hand, one whose version
        // cannot be a directory.
        for name in ["local", "byhand", "odd"] {
            assert!(modules.join(name).join("limen.toml").is_file(), "{name}");
        }
        // Nothing left over from the move.
        let left: Vec<String> = std::fs::read_dir(&modules)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.starts_with('.'))
            .collect();
        assert!(left.is_empty(), "{left:?}");
        // What the modules keep in their own directory went with them.
        assert_eq!(
            std::fs::read_to_string(modules.join("devices/1.4.0/tools/settings.json")).unwrap(),
            r#"{"threads":"all-2"}"#
        );
        assert!(
            modules
                .join("devices/1.4.0/tools/scanner-2.1/scanner")
                .is_file()
        );
        assert!(modules.join("devices/1.4.0/libdevices.so").is_file());
        assert_eq!(
            std::fs::read_to_string(modules.join("devices/1.4.0/topology.db")).unwrap(),
            "nodes"
        );
        assert!(
            modules
                .join("thirdp/2.0.0/tools/rules/custom.toml")
                .is_file()
        );

        // The old lockfile, kept as it was.
        assert_eq!(
            std::fs::read_to_string(self.home.join("limen.lock.v1")).unwrap(),
            self.lock
        );

        // The new one: the same modules, each with what was known of it.
        let text = std::fs::read_to_string(self.home.join("limen.lock")).unwrap();
        assert!(text.starts_with("version = 2\n"), "{text}");
        let lock = Lockfile::load(&self.home.join("limen.lock")).unwrap();
        assert!(!lock.unmigrated);
        let names: Vec<&str> = lock.modules.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "devices", "hello", "local", "odd", "programs", "sysinfo", "thirdp"
            ]
        );
        for entry in &lock.modules {
            assert_eq!(entry.digest(), self.digests[&entry.name], "{}", entry.name);
            assert_eq!(entry.installed.len(), 1, "{}", entry.name);
            assert_eq!(
                entry.owner, None,
                "the move does not say whose a module is: {}",
                entry.name
            );
            assert_eq!(
                entry.current().unwrap().fingerprint,
                "",
                "0.36.0 did not keep it"
            );
        }
        let entry = |name: &str| lock.entry(name).unwrap();
        let devices = entry("devices");
        assert_eq!(
            (devices.source.as_str(), devices.repo.as_str()),
            ("git", "CRC-BARRACUDA/limen-devices")
        );
        assert_eq!(
            (devices.version(), devices.signed_by()),
            ("1.4.0", "CRC-BARRACUDA")
        );
        assert_eq!((devices.branch(), devices.commit()), ("v1.4.0", "abc1234"));
        assert_eq!(
            entry("sysinfo").repo,
            "https://github.com/crc-barracuda/limen-sysinfo.git"
        );
        assert_eq!(
            (entry("hello").signed_by(), entry("programs").repo.as_str()),
            ("", "someone/limen-programs")
        );
        let local = entry("local");
        assert_eq!(
            (local.source.as_str(), local.path.as_str(), local.version()),
            ("path", "/home/me/dev/local", "0.0.1")
        );
        assert_eq!(
            (entry("odd").source.as_str(), entry("odd").version()),
            ("git", "1.0 beta")
        );

        // The files are those that were installed: all but `devices`, which
        // changed its own before the move.
        let reg = Registry::new(&self.home);
        for item in reg.verify().unwrap() {
            let expected = if item.name == "devices" {
                "modified"
            } else {
                "ok"
            };
            let found = match item.status {
                VerifyStatus::Ok => "ok",
                VerifyStatus::Missing => "missing",
                VerifyStatus::Modified { .. } => "modified",
            };
            assert_eq!(found, expected, "{}", item.name);
        }
    }
}

/// The files of `now` that are not as in `before`, by name. (The vault is
/// left out: a module reaching for its secrets puts itself on record.)
fn changed(before: &BTreeMap<String, Vec<u8>>, now: &BTreeMap<String, Vec<u8>>) -> Vec<String> {
    let names: std::collections::BTreeSet<&String> = before.keys().chain(now.keys()).collect();
    names
        .into_iter()
        .filter(|name| name.as_str() != "vault.json" && before.get(*name) != now.get(*name))
        .cloned()
        .collect()
}

/// What a move that went through says.
fn done(outcome: Migration) -> limen_registry::Moved {
    match outcome {
        Migration::Done(moved) => moved,
        other => panic!("the move did not go through: {other:?}"),
    }
}

#[test]
fn the_whole_move_loses_nothing_and_asks_nothing_of_the_network() {
    let (_held, web) = site();
    limen_registry::set_registry_cache_dir(tmp("cache-move"));
    let old = Old::new("whole");
    old.nothing_lost("as 0.36.0 left it");
    // A lockfile left by an earlier move: written anew, not kept.
    std::fs::write(old.home.join("limen.lock.v1"), "from another time").unwrap();
    let asked = web.requests("").len();

    let moved = done(migrate_as(&old.home, false, None).unwrap());
    assert_eq!(
        moved.moved,
        ["devices", "hello", "programs", "sysinfo", "thirdp"]
    );
    assert_eq!(moved.left.len(), 1, "{:?}", moved.left);
    assert!(
        moved.left[0].0 == "odd" && moved.left[0].1.contains("cannot be a directory's name"),
        "{:?}",
        moved.left
    );
    assert!(moved.failed.is_empty());
    assert_eq!(
        web.requests("").len(),
        asked,
        "the move asked something of the network"
    );

    old.moved();
    old.nothing_lost("after the move");
    old.approvals_kept("after the move");
    old.secrets_kept("after the move");
    // Where each module is loaded from.
    let loaded = old.loaded();
    assert_eq!(loaded["devices"], old.modules().join("devices/1.4.0"));
    assert_eq!(loaded["local"], old.modules().join("local"));
    assert_eq!(loaded["odd"], old.modules().join("odd"));

    // Again: nothing to do, and nothing done.
    let lock = std::fs::read(old.home.join("limen.lock")).unwrap();
    assert_eq!(
        migrate_as(&old.home, false, None).unwrap(),
        Migration::NotNeeded
    );
    assert_eq!(migrate(&old.home).unwrap(), Migration::NotNeeded);
    assert_eq!(std::fs::read(old.home.join("limen.lock")).unwrap(), lock);
    old.moved();

    // What Limen says of each, the website not having been asked: the
    // team's repositories are "not checked yet", nothing is "official" on
    // the lockfile's word, and the rest are from GitHub.
    let reg = Registry::new(&old.home);
    let standing = |reg: &Registry| -> BTreeMap<String, Standing> {
        reg.list()
            .unwrap()
            .iter()
            .map(|e| (e.name.clone(), reg.standing(e)))
            .collect()
    };
    let now = standing(&reg);
    assert_eq!(now["devices"], Standing::Unchecked);
    assert_eq!(now["sysinfo"], Standing::Unchecked);
    assert_eq!(now["hello"], Standing::Unchecked);
    assert_eq!(now["thirdp"], Standing::FromGitHub);
    assert_eq!(now["programs"], Standing::FromGitHub);
    assert_eq!(now["local"], Standing::Local);
    assert_eq!(web.requests("").len(), asked, "nor did looking at them");

    // The website answers. It lists `devices`, `sysinfo`, `hello` and
    // `programs` as the team's: the first three were installed from the
    // team's repositories and become its modules; `programs` here is
    // somebody's fork and does not. One answer serves the update check too.
    let listing = r#"{"modules":[
        {"name":"devices","owner":{"kind":"team"},"repo":"CRC-BARRACUDA/limen-devices","version":"1.5.0","language":"native"},
        {"name":"sysinfo","owner":{"kind":"team"},"version":"0.9.0","language":"python"},
        {"name":"hello","owner":{"kind":"team"},"version":"0.1.0","language":"python"},
        {"name":"programs","owner":{"kind":"team"},"repo":"CRC-BARRACUDA/limen-programs","version":"4.0.0","language":"python"},
        {"name":"thirdp","owner":{"kind":"workspace","id":"w1","slug":"org1","name":"One"},"version":"9.0.0"}
    ]}"#;
    web.say(
        &format!("{P}/modules"),
        vec![Reply::new(200, listing).header("ETag", "\"moved\"")],
    );
    web.put("/api/repos/someone/limen-thirdp/releases/latest", 404, "{}");
    web.put(
        "/api/repos/someone/limen-programs/releases/latest",
        404,
        "{}",
    );
    web.put("/api/repos/someone/limen-odd/releases/latest", 404, "{}");
    let installed: Vec<(String, String, String)> = reg
        .list()
        .unwrap()
        .iter()
        .filter(|e| e.source != "path")
        .map(|e| (e.name.clone(), e.repo.clone(), e.version().to_string()))
        .collect();
    let listings = web.asked(&format!("{P}/modules")).len();
    let (updates, mut converted) = reg.check_updates(&installed).unwrap();
    assert_eq!(
        web.asked(&format!("{P}/modules")).len(),
        listings + 1,
        "one request for both"
    );
    converted.sort();
    assert_eq!(converted, ["devices", "hello", "sysinfo"]);
    assert_eq!(updates.len(), 1, "{updates:?}");
    assert_eq!(updates["devices"], "1.5.0");

    let lock = Lockfile::load(&old.home.join("limen.lock")).unwrap();
    for name in ["devices", "hello", "sysinfo"] {
        let entry = lock.entry(name).unwrap();
        assert_eq!(
            (entry.source.as_str(), entry.repo.as_str()),
            ("website", ""),
            "{name}"
        );
        assert_eq!(entry.owner, Some(limen_registry::LockOwner::Team), "{name}");
        // Only the entry changed: the version, its digest and who signed it
        // are as they were.
        assert_eq!(entry.digest(), old.digests[name], "{name}");
    }
    assert_eq!(lock.entry("devices").unwrap().signed_by(), "CRC-BARRACUDA");
    assert_eq!(
        lock.entry("programs").unwrap().source,
        "git",
        "a fork is not the team's by its name"
    );
    assert_eq!(lock.entry("thirdp").unwrap().source, "git");
    let now = standing(&reg);
    // Signed by the team, and its files unchanged: official.
    assert_eq!(now["sysinfo"], Standing::Official);
    // Signed, and its files changed since (its own database): as before.
    assert_eq!(now["devices"], Standing::Modified);
    // Never signed: not official for having been listed.
    assert_eq!(now["hello"], Standing::ThirdParty);
    assert_eq!(now["programs"], Standing::FromGitHub);
    assert_eq!(now["thirdp"], Standing::FromGitHub);

    // Nothing moved, nothing fetched; and the secrets are there for the
    // modules that are the team's now, as for the rest.
    old.nothing_lost("after the entries became the website's");
    old.approvals_kept("after the entries became the website's");
    old.secrets_kept("after the entries became the website's");
    assert!(web.asked("/tarball").is_empty() && web.asked("/source").is_empty());
}

/// A crash can come after any change to the disk. Whenever it comes, every
/// module still loads with its files, the secrets and approvals are there,
/// and the next start finishes the move — to the same end.
#[test]
fn a_move_cut_short_after_any_step_is_finished_by_the_next_start() {
    let (_held, _web) = site();
    limen_registry::set_registry_cache_dir(tmp("cache-cut"));
    limen_registry::set_website(None);
    let whole = Old::new("cut-whole");
    done(migrate_as(&whole.home, false, None).unwrap());
    let end = std::fs::read_to_string(whole.home.join("limen.lock")).unwrap();

    let mut steps = 0;
    loop {
        steps += 1;
        let old = Old::new("cut");
        let when = format!("cut short after step {steps}");
        match migrate_as(&old.home, false, Some(steps)) {
            // Past the last step: it went through.
            Ok(outcome) => {
                done(outcome);
                break;
            }
            Err(e) => assert!(e.to_string().contains("as asked"), "{when}: {e:#}"),
        }
        // The lockfile is written last: it is still 0.36.0's, whole.
        assert_eq!(
            std::fs::read_to_string(old.home.join("limen.lock")).unwrap(),
            old.lock,
            "{when}"
        );
        assert!(
            Lockfile::load(&old.home.join("limen.lock"))
                .unwrap()
                .unmigrated,
            "{when}"
        );
        // What a start in this state finds — one that cannot finish the
        // move, another user's.
        assert_eq!(
            migrate_as(&old.home, true, None).unwrap(),
            Migration::NotOwner,
            "{when}"
        );
        old.nothing_lost(&when);
        old.approvals_kept(&when);
        old.secrets_kept(&when);
        // Nothing is installed, updated or removed on top of half a move.
        let err = format!(
            "{:#}",
            Registry::new(&old.home).remove("thirdp").unwrap_err()
        );
        assert!(err.contains("have to be moved first"), "{when}: {err}");

        // The next start.
        let moved = done(migrate_as(&old.home, false, None).unwrap());
        assert!(moved.failed.is_empty(), "{when}: {:?}", moved.failed);
        old.moved();
        assert_eq!(
            std::fs::read_to_string(old.home.join("limen.lock")).unwrap(),
            end,
            "{when}"
        );
        old.nothing_lost(&format!("{when}, then finished"));
        old.approvals_kept(&format!("{when}, then finished"));
        old.secrets_kept(&format!("{when}, then finished"));
    }
    // The copy of the lockfile, then three changes a module moved.
    assert_eq!(steps - 1, 1 + 5 * 3, "the steps of the move");
}

/// With no network at all — the website unreachable, not merely unasked —
/// the move goes through and every module loads: it is moved now, and made
/// the website's entry later.
#[test]
fn with_the_website_unreachable_the_modules_are_moved_and_load() {
    let (_held, web) = site();
    limen_registry::set_registry_cache_dir(tmp("cache-offline"));
    // Nothing listens there.
    limen_registry::set_website(Some("http://127.0.0.1:9/api/v1".into()));
    let asked = web.requests("").len();
    let old = Old::new("offline");
    let began = std::time::Instant::now();
    done(migrate(&old.home).unwrap());
    assert!(
        began.elapsed() < std::time::Duration::from_secs(5),
        "it waited for something"
    );
    old.moved();
    old.nothing_lost("offline");
    old.secrets_kept("offline");
    let reg = Registry::new(&old.home);
    reg.tidy().unwrap();
    old.moved();
    assert_eq!(reg.standing(&reg.list().unwrap()[0]), Standing::Unchecked);
    assert_eq!(web.requests("").len(), asked);

    // The check that runs in the background finds nobody to ask: nothing
    // changes, and the modules stay as they are.
    let lock = std::fs::read(old.home.join("limen.lock")).unwrap();
    web.put(
        "/api/repos/CRC-BARRACUDA/limen-devices/releases/latest",
        404,
        "{}",
    );
    let devices = vec![(
        "devices".to_string(),
        "CRC-BARRACUDA/limen-devices".to_string(),
        "1.4.0".to_string(),
    )];
    let (updates, converted) = reg.check_updates(&devices).unwrap();
    assert!(updates.is_empty() && converted.is_empty());
    assert_eq!(std::fs::read(old.home.join("limen.lock")).unwrap(), lock);
    old.nothing_lost("offline, after the check");
}

/// A Limen run by another user than the home's owner — root over a user's
/// home, by `sudo` — never makes the move: the files would change hands. It
/// says so, changes nothing, and the modules load from where they are.
#[test]
fn a_limen_run_by_another_user_says_so_and_changes_nothing() {
    let (_held, web) = site();
    let asked = web.requests("").len();
    let old = Old::new("another");
    let before = tree(&old.home);
    let outcome = migrate_as(&old.home, true, None).unwrap();
    assert_eq!(outcome, Migration::NotOwner);
    let said = outcome.lines().join("\n");
    assert!(
        said.contains("only by the user Limen's folder belongs to")
            && said.contains("Nothing was changed"),
        "{said}"
    );
    assert_eq!(
        changed(&before, &tree(&old.home)),
        Vec::<String>::new(),
        "something was written"
    );
    assert!(
        !old.home.join("limen.lock.v1").exists() && !limen_registry::busy_path(&old.home).exists()
    );
    old.nothing_lost("another user");
    old.secrets_kept("another user");

    // Installing, updating and removing wait for the move.
    let reg = Registry::new(&old.home);
    for refused in [
        reg.remove("thirdp").map(|_| ()),
        reg.add(old.modules().join("byhand").to_str().unwrap())
            .map(|_| ()),
    ] {
        let err = format!("{:#}", refused.unwrap_err());
        assert!(
            err.contains("have to be moved first") && err.contains("Nothing was changed"),
            "{err}"
        );
    }
    assert!(format!("{:#}", reg.update(None).unwrap_err()).contains("have to be moved first"));
    assert_eq!(
        web.requests("").len(),
        asked,
        "refused before anything was asked of anybody"
    );
    reg.tidy().unwrap();
    assert!(reg.convert(&[]).unwrap().is_empty());
    // Not even the file the lock is taken on: it would be that other
    // user's, in the owner's home.
    assert_eq!(changed(&before, &tree(&old.home)), Vec::<String>::new());

    // The owner's own Limen, next: moved.
    done(migrate_as(&old.home, false, None).unwrap());
    old.moved();
}

/// Two Limens started at once: one makes the move, the other waits for it
/// and finds it made.
#[test]
fn two_limens_starting_together_move_the_modules_once() {
    let old = Old::new("together");
    let outcomes: Vec<Migration> = std::thread::scope(|scope| {
        let starts: Vec<_> = (0..4)
            .map(|_| scope.spawn(|| migrate_as(&old.home, false, None).unwrap()))
            .collect();
        starts
            .into_iter()
            .map(|start| start.join().unwrap())
            .collect()
    });
    let made: Vec<&Migration> = outcomes
        .iter()
        .filter(|o| matches!(o, Migration::Done(_)))
        .collect();
    assert_eq!(made.len(), 1, "{outcomes:?}");
    assert!(
        outcomes
            .iter()
            .all(|o| matches!(o, Migration::Done(_) | Migration::NotNeeded)),
        "{outcomes:?}"
    );
    old.moved();
    old.nothing_lost("moved by one of four");
}

/// While another Limen holds the right to change the modules, this one
/// waits, says so, and has changed nothing.
#[test]
fn a_move_waits_for_another_limen_and_then_says_so() {
    let old = Old::new("held");
    let before = tree(&old.home);
    limen_registry::set_lock_wait(std::time::Duration::from_millis(300));
    let other = limen_registry::hold(&old.home).unwrap();
    let err = format!("{:#}", migrate_as(&old.home, false, None).unwrap_err());
    limen_registry::set_lock_wait(std::time::Duration::from_secs(10));
    assert!(
        err.contains("another Limen") && err.contains("nothing was changed"),
        "{err}"
    );
    assert_eq!(changed(&before, &tree(&old.home)), ["limen.lock.busy"]);
    assert!(limen_registry::migration_pending(&old.home));
    old.nothing_lost("while another Limen is at it");

    drop(other);
    done(migrate_as(&old.home, false, None).unwrap());
    old.moved();
}

/// A module that cannot be renamed — its files are held, the directory is
/// not ours to write — is named; nothing is lost, the lockfile stays the old
/// one, and trying again, with no restart between, finishes it.
#[cfg(unix)]
#[test]
fn a_module_that_cannot_be_moved_is_named_and_can_be_tried_again() {
    use std::os::unix::fs::PermissionsExt;
    let old = Old::new("stuck");
    let modules = old.modules();
    let mode =
        |m: u32| std::fs::set_permissions(&modules, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o555);
    // (Root renames in a read-only directory all the same: nothing to see.)
    if std::fs::create_dir(modules.join("probe")).is_ok() {
        mode(0o755);
        return;
    }
    let outcome = migrate_as(&old.home, false, None).unwrap();
    mode(0o755);
    let Migration::Incomplete(moved) = &outcome else {
        panic!("{outcome:?}")
    };
    let names: Vec<&str> = moved.failed.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["devices", "hello", "programs", "sysinfo", "thirdp"]);
    assert!(
        moved.failed[0].1.contains("moving") && moved.failed[0].1.contains("devices"),
        "{:?}",
        moved.failed[0]
    );
    assert!(moved.moved.is_empty());
    let said = outcome.lines().join("\n");
    assert!(
        said.contains("devices: could not be moved") && said.contains("nothing is lost"),
        "{said}"
    );
    assert_eq!(
        std::fs::read_to_string(old.home.join("limen.lock")).unwrap(),
        old.lock,
        "the lockfile is written last"
    );
    old.nothing_lost("with every module stuck");
    old.secrets_kept("with every module stuck");

    // One of them stuck, the others free: those are moved, that one is
    // named, and all of them load.
    // `thirdp` is where a move cut short left it, and something has taken
    // the place it is to go to.
    let stuck = modules.join("thirdp");
    std::fs::rename(&stuck, modules.join(".migrating-thirdp")).unwrap();
    std::fs::create_dir_all(stuck.join("2.0.0")).unwrap();
    std::fs::write(stuck.join("2.0.0/in-the-way"), "x").unwrap();
    let outcome = migrate_as(&old.home, false, None).unwrap();
    let Migration::Incomplete(moved) = &outcome else {
        panic!("{outcome:?}")
    };
    assert_eq!(moved.moved, ["devices", "hello", "programs", "sysinfo"]);
    assert_eq!(moved.failed.len(), 1);
    assert!(
        moved.failed[0].0 == "thirdp" && moved.failed[0].1.contains("in the way"),
        "{:?}",
        moved.failed
    );
    assert!(
        Lockfile::load(&old.home.join("limen.lock"))
            .unwrap()
            .unmigrated
    );
    // Halfway, it is loaded from where the move left it.
    assert_eq!(old.loaded()["thirdp"], modules.join(".migrating-thirdp"));
    std::fs::remove_dir_all(stuck.join("2.0.0")).unwrap();
    old.nothing_lost("with one module stuck halfway");
    old.secrets_kept("with one module stuck halfway");

    // What was in the way is gone: tried again, it goes through.
    let moved = done(migrate_as(&old.home, false, None).unwrap());
    assert_eq!(moved.moved, ["thirdp"]);
    old.moved();
    old.nothing_lost("tried again");
    old.approvals_kept("tried again");
}

/// Limen 0.36.0 run again after the move: it cannot read the lockfile, and
/// stops. Run on a home where nothing was installed, it reads an empty list
/// and may install its own way — which this Limen then moves, again, with a
/// new copy of the lockfile.
#[test]
fn what_0_36_0_installs_after_the_move_is_moved_again() {
    let home = tmp("again");
    // This Limen was here, with nothing installed.
    Lockfile::default().save(&home.join("limen.lock")).unwrap();
    std::fs::write(home.join("limen.lock.v1"), "the copy from the first move").unwrap();
    assert_eq!(
        migrate_as(&home, false, None).unwrap(),
        Migration::NotNeeded
    );
    assert_eq!(
        std::fs::read_to_string(home.join("limen.lock.v1")).unwrap(),
        "the copy from the first move"
    );

    // 0.36.0 installs `late` its way, and writes the lockfile back as its own.
    write_module(&home.join("modules/late"), "late", "0.3.0", false);
    let digest = digest_dir(&home.join("modules/late")).unwrap();
    let theirs = before::text(&[before::entry(
        "late",
        "0.3.0",
        "git",
        "CRC-BARRACUDA/limen-late",
        &digest,
        "CRC-BARRACUDA",
    )]);
    std::fs::write(home.join("limen.lock"), &theirs).unwrap();

    let moved = done(migrate_as(&home, false, None).unwrap());
    assert_eq!(moved.moved, ["late"]);
    assert!(home.join("modules/late/0.3.0/main.py").is_file());
    assert_eq!(
        std::fs::read_to_string(home.join("limen.lock.v1")).unwrap(),
        theirs,
        "written anew"
    );
    let lock = Lockfile::load(&home.join("limen.lock")).unwrap();
    assert_eq!(
        (lock.version, lock.modules.len(), lock.modules[0].digest()),
        (2, 1, digest.as_str())
    );
    assert_eq!(
        Registry::new(&home).verify().unwrap()[0].status,
        VerifyStatus::Ok
    );
}

/// A build of this Limen from before the move kept a record of whose a
/// compartment is, by the repository. The team's repository on record and
/// the team's module asking are one owner; a fork's secrets are not handed
/// to the team's module, nor the team's to a fork.
#[test]
fn a_compartment_on_record_by_repository_is_still_the_teams() {
    let old = Old::new("record");
    let open = || {
        let mut vault =
            Vault::load(&old.home.join("vault.json"), Box::new(old.keys.clone())).unwrap();
        vault.unlock("correct horse").unwrap();
        vault
    };
    // On record, as that build left it: each compartment, by repository.
    let mut vault = open();
    for name in ["devices", "sysinfo", "programs"] {
        claim_for_module(&mut vault, name, &old.home).unwrap();
    }
    drop(vault);

    done(migrate_as(&old.home, false, None).unwrap());
    let listed: Vec<limen_registry::website::CatalogueEntry> = serde_json::from_str(
        r#"[{"name":"devices","owner":{"kind":"team"},"version":"1.4.0"},
            {"name":"sysinfo","owner":{"kind":"team"},"version":"0.9.0"},
            {"name":"programs","owner":{"kind":"team"},"version":"4.0.0"}]"#,
    )
    .unwrap();
    let reg = Registry::new(&old.home);
    let mut converted = reg.convert(&listed).unwrap();
    converted.sort();
    assert_eq!(converted, ["devices", "sysinfo"]);
    // `devices` was recorded as `CRC-BARRACUDA/limen-devices`, `sysinfo` by
    // a URL in other letters: both are the team, which they are now.
    old.secrets_kept("on record by repository, the team's now");

    // The old lockfile put back — a user going back to 0.36.0 and forward
    // again: `team` is on record now for none of them (it is not written
    // over a record that stands), and nothing is wiped either way.
    std::fs::copy(old.home.join("limen.lock.v1"), old.home.join("limen.lock")).unwrap();
    old.secrets_kept("the old lockfile put back");

    // But a module of that name that is somebody else's does not get the
    // team's secrets: the fork removed, and the team's `programs` in its
    // place, finds the compartment emptied.
    let mut lock = Lockfile::load(&old.home.join("limen.lock.v1")).unwrap();
    lock.unmigrated = false;
    let programs = lock
        .modules
        .iter_mut()
        .find(|m| m.name == "programs")
        .unwrap();
    programs.source = "website".into();
    programs.owner = Some(limen_registry::LockOwner::Team);
    programs.repo.clear();
    lock.save(&old.home.join("limen.lock")).unwrap();
    let mut vault = open();
    claim_for_module(&mut vault, "programs", &old.home).unwrap();
    assert_eq!(
        vault.get(&module_ns("programs"), "api_key").unwrap(),
        None,
        "the fork's secret went to the team's module"
    );
    claim_for_module(&mut vault, "devices", &old.home).unwrap();
    assert!(
        vault
            .get(&module_ns("devices"), "api_key")
            .unwrap()
            .is_some()
    );
}
