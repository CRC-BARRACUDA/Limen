//! A home as Limen 0.36.0 leaves it, met by this Limen: the modules are
//! moved to a directory of their owner and version, the user's own to
//! `local/`, and nothing a user has is lost by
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
        // By the lockfile, never by the name: the team's repositories to
        // `barracuda/`, anybody else's to `github/` — `programs`, a fork
        // under a team module's name, among them.
        for (owner, name, version) in [
            ("barracuda", "devices", "1.4.0"),
            ("barracuda", "sysinfo", "0.9.0"),
            ("barracuda", "hello", "0.1.0"),
            ("github", "thirdp", "2.0.0"),
            ("github", "programs", "3.1.0"),
        ] {
            let home = modules.join(owner).join(name);
            assert!(
                home.join(version).join("limen.toml").is_file(),
                "{owner}/{name} {version}"
            );
            assert!(
                !modules.join(name).exists(),
                "{name} is still directly in modules/"
            );
            let inside: Vec<_> = std::fs::read_dir(&home)
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .collect();
            assert_eq!(inside, [version], "{name}");
        }
        // The user's own, with no version: a local copy — called `local`,
        // as the directory it goes into — and one put there by hand.
        for name in ["local", "byhand"] {
            assert!(
                modules
                    .join("local")
                    .join(name)
                    .join("limen.toml")
                    .is_file(),
                "{name}"
            );
        }
        assert!(!modules.join("local/limen.toml").exists() && !modules.join("byhand").exists());
        // Not moved: one whose version cannot be a directory.
        assert!(modules.join("odd/limen.toml").is_file());
        // Nothing else directly in `modules/`, and nothing left over.
        let mut there: Vec<String> = std::fs::read_dir(&modules)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        there.sort();
        assert_eq!(there, ["barracuda", "github", "local", "odd"]);
        // What the modules keep in their own directory went with them.
        let devices = modules.join("barracuda/devices/1.4.0");
        assert_eq!(
            std::fs::read_to_string(devices.join("tools/settings.json")).unwrap(),
            r#"{"threads":"all-2"}"#
        );
        assert!(devices.join("tools/scanner-2.1/scanner").is_file());
        assert!(devices.join("libdevices.so").is_file());
        assert_eq!(
            std::fs::read_to_string(devices.join("topology.db")).unwrap(),
            "nodes"
        );
        assert!(
            modules
                .join("github/thirdp/2.0.0/tools/rules/custom.toml")
                .is_file()
        );

        // The old lockfile, kept as it was.
        assert_eq!(
            std::fs::read_to_string(self.home.join("limen.lock.v1")).unwrap(),
            self.lock
        );

        // The new one: the same modules, each with what was known of it.
        let text = std::fs::read_to_string(self.home.join("limen.lock")).unwrap();
        assert!(text.starts_with("version = 3\n"), "{text}");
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
                VerifyStatus::Modified { .. } | VerifyStatus::Added { .. } => "modified",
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
    // What was fetched before this test began, by another in this run.
    let fetched = web.asked("/tarball").len() + web.asked("/source").len();

    let moved = done(migrate_as(&old.home, false, None).unwrap());
    assert_eq!(
        moved.moved,
        [
            "barracuda/devices",
            "barracuda/hello",
            "local/local",
            "github/programs",
            "barracuda/sysinfo",
            "github/thirdp"
        ]
    );
    assert_eq!(moved.adopted, ["byhand"], "what was put there by hand");
    assert_eq!(moved.left.len(), 1, "{:?}", moved.left);
    assert!(
        moved.left[0].0 == "github/odd" && moved.left[0].1.contains("cannot be a directory's name"),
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
    assert_eq!(
        loaded["devices"],
        old.modules().join("barracuda/devices/1.4.0")
    );
    assert_eq!(
        loaded["programs"],
        old.modules().join("github/programs/3.1.0")
    );
    assert_eq!(loaded["local"], old.modules().join("local/local"));
    assert_eq!(loaded["byhand"], old.modules().join("local/byhand"));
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
    assert_eq!(
        web.asked("/tarball").len() + web.asked("/source").len(),
        fetched,
        "nothing was fetched"
    );
}

/// 0.36.0 let Python write `__pycache__` beside a module's sources, and
/// it is in every home it left. It goes from the modules that are the
/// website's, with nothing said and nothing lost: they load, and are what
/// was installed. In a module from somebody's repository it stays where
/// it is — and is not read: Python is told to look elsewhere.
#[test]
fn a_pycache_that_0_36_0_left_is_removed_and_nothing_is_said() {
    let (_held, web) = site();
    limen_registry::set_registry_cache_dir(tmp("cache-pycache"));
    let old = Old::new("pycache");
    for name in ["sysinfo", "hello", "thirdp"] {
        let cache = old.modules().join(name).join("__pycache__");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(cache.join("main.cpython-313.pyc"), "compiled by 0.36.0").unwrap();
    }
    done(migrate_as(&old.home, false, None).unwrap());
    old.moved();
    let listing = r#"{"modules":[
        {"name":"devices","owner":{"kind":"team"},"repo":"CRC-BARRACUDA/limen-devices","version":"1.4.0","language":"native"},
        {"name":"sysinfo","owner":{"kind":"team"},"version":"0.9.0","language":"python"},
        {"name":"hello","owner":{"kind":"team"},"version":"0.1.0","language":"python"}
    ]}"#;
    web.say(
        &format!("{P}/modules"),
        vec![Reply::new(200, listing).header("ETag", "\"pycache\"")],
    );
    for repo in ["thirdp", "programs", "odd"] {
        web.put(
            &format!("/api/repos/someone/limen-{repo}/releases/latest"),
            404,
            "{}",
        );
    }
    let reg = Registry::new(&old.home);
    let installed: Vec<(String, String, String)> = reg
        .list()
        .unwrap()
        .iter()
        .filter(|e| e.source != "path")
        .map(|e| (e.name.clone(), e.repo.clone(), e.version().to_string()))
        .collect();
    reg.check_updates(&installed).unwrap();

    let there = limen_registry::loadable(&old.home, None);
    assert!(there.changed.is_empty(), "{:?}", there.changed);
    assert!(
        !there.notes.iter().any(|note| note.contains("__pycache__")),
        "{:?}",
        there.notes
    );
    let loaded = old.loaded();
    for name in ["sysinfo", "hello", "thirdp", "devices"] {
        assert!(loaded.contains_key(name), "{name} is not loaded");
    }
    // The website's: gone. Somebody's repository: as it was.
    assert!(!loaded["sysinfo"].join("__pycache__").exists());
    assert!(!loaded["hello"].join("__pycache__").exists());
    assert!(
        loaded["thirdp"]
            .join("__pycache__/main.cpython-313.pyc")
            .is_file()
    );
    // And nothing else went with it.
    for name in ["sysinfo", "hello"] {
        assert_eq!(&tree(&loaded[name]), &old.files[name], "{name}");
    }
    let standing: BTreeMap<String, Standing> = reg
        .list()
        .unwrap()
        .iter()
        .map(|e| (e.name.clone(), reg.standing(e)))
        .collect();
    assert_eq!(standing["sysinfo"], Standing::Official);
    for item in reg.verify().unwrap() {
        if ["sysinfo", "hello"].contains(&item.name.as_str()) {
            assert_eq!(item.status, VerifyStatus::Ok, "{}", item.name);
        }
    }
    old.approvals_kept("after the compiled files went");
    old.secrets_kept("after the compiled files went");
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
    // How many of the cuts came after the lockfile was written.
    let mut written = 0;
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
        // The lockfile is written after the last module is in its place:
        // until then it is still 0.36.0's, whole. What comes after it is
        // the user's own going to `local/`, which no record hangs on.
        let recorded = !Lockfile::load(&old.home.join("limen.lock"))
            .unwrap()
            .unmigrated;
        if recorded {
            written += 1;
        } else {
            assert_eq!(
                std::fs::read_to_string(old.home.join("limen.lock")).unwrap(),
                old.lock,
                "{when}"
            );
            // What a start in this state finds — one that cannot finish
            // the move, another user's.
            assert_eq!(
                migrate_as(&old.home, true, None).unwrap(),
                Migration::NotOwner,
                "{when}"
            );
            // Nothing is installed, updated or removed on top of half a move.
            let err = format!(
                "{:#}",
                Registry::new(&old.home).remove("thirdp").unwrap_err()
            );
            assert!(err.contains("have to be moved first"), "{when}: {err}");
        }
        old.nothing_lost(&when);
        old.approvals_kept(&when);
        old.secrets_kept(&when);

        // The next start.
        match migrate_as(&old.home, false, None).unwrap() {
            Migration::Done(moved) => {
                assert!(moved.failed.is_empty(), "{when}: {:?}", moved.failed)
            }
            // Cut short after the very last change: nothing was left to do.
            Migration::NotNeeded => assert!(recorded, "{when}"),
            other => panic!("{when}: {other:?}"),
        }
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
    // The copy of the lockfile; `local`, which is where a directory has to
    // be, put aside; for each of the six modules the directory it goes
    // into made, and the module renamed; the lockfile. Then the one put
    // there by hand.
    assert_eq!(steps - 1, 1 + 1 + 6 * 2 + 1 + 1, "the steps of the move");
    assert_eq!(written, 2, "cuts after the lockfile was written");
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
    let devices = vec![(
        "devices".to_string(),
        "CRC-BARRACUDA/limen-devices".to_string(),
        "1.4.0".to_string(),
    )];
    assert_eq!(reg.check_updates(&devices), None, "no answer this round");
    assert_eq!(std::fs::read(old.home.join("limen.lock")).unwrap(), lock);
    assert_eq!(web.requests("").len(), asked, "and nobody else was asked");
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
    assert_eq!(
        names,
        [
            // Where the directory of the user's own modules has to be.
            "local",
            "barracuda/devices",
            "barracuda/hello",
            "local/local",
            "github/programs",
            "barracuda/sysinfo",
            "github/thirdp"
        ]
    );
    assert!(
        moved.failed[0].1.contains("moving") && moved.failed[1].1.contains("barracuda"),
        "{:?}",
        moved.failed
    );
    assert!(moved.moved.is_empty());
    let said = outcome.lines().join("\n");
    assert!(
        said.contains("barracuda/devices: could not be moved") && said.contains("nothing is lost"),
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
    std::fs::rename(modules.join("thirdp"), modules.join(".migrating-thirdp")).unwrap();
    let stuck = modules.join("github/thirdp");
    std::fs::create_dir_all(stuck.join("2.0.0")).unwrap();
    std::fs::write(stuck.join("2.0.0/in-the-way"), "x").unwrap();
    let outcome = migrate_as(&old.home, false, None).unwrap();
    let Migration::Incomplete(moved) = &outcome else {
        panic!("{outcome:?}")
    };
    assert_eq!(
        moved.moved,
        [
            "barracuda/devices",
            "barracuda/hello",
            "local/local",
            "github/programs",
            "barracuda/sysinfo"
        ]
    );
    assert_eq!(moved.failed.len(), 1);
    assert!(
        moved.failed[0].0 == "github/thirdp" && moved.failed[0].1.contains("in the way"),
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
    assert_eq!(moved.moved, ["github/thirdp"]);
    assert_eq!(moved.adopted, ["byhand"]);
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
    assert_eq!(moved.moved, ["barracuda/late"]);
    assert!(home.join("modules/barracuda/late/0.3.0/main.py").is_file());
    assert_eq!(
        std::fs::read_to_string(home.join("limen.lock.v1")).unwrap(),
        theirs,
        "written anew"
    );
    let lock = Lockfile::load(&home.join("limen.lock")).unwrap();
    assert_eq!(
        (lock.version, lock.modules.len(), lock.modules[0].digest()),
        (3, 1, digest.as_str())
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

/// The modules a Limen started in `home` would load: name → directory.
fn loaded_in(home: &Path) -> BTreeMap<String, PathBuf> {
    let dirs = collect_module_dirs_in(&[home.join("modules")], home).unwrap();
    let by_name: BTreeMap<String, PathBuf> =
        dirs.iter().map(|dir| (name_in(dir), dir.clone())).collect();
    assert_eq!(by_name.len(), dirs.len(), "a module twice: {dirs:?}");
    by_name
}

/// Not only once: at every start, a module put directly into `modules/` is
/// the user's own and goes to `local/` — never to `barracuda/`, whatever it
/// calls itself. A symbolic link, a git checkout, and one whose place is
/// taken stay where they are, load, and are named. Nothing outside Limen's
/// own `modules/` is rearranged.
#[cfg(unix)]
#[test]
fn what_is_put_into_modules_by_hand_goes_to_local_at_every_start() {
    let home = tmp("byhand");
    let modules = home.join("modules");
    Lockfile::default().save(&home.join("limen.lock")).unwrap();
    assert_eq!(migrate(&home).unwrap(), Migration::NotNeeded);

    // Calls itself as a module of the team's does.
    write_module(&modules.join("sysinfo"), "sysinfo", "9.9.9", false);
    // Called as a directory Limen keeps: there is none yet.
    write_module(&modules.join("github"), "github", "0.1.0", false);
    // A checkout: its relative paths would break.
    write_module(&modules.join("checkout"), "checkout", "0.1.0", false);
    std::fs::create_dir_all(modules.join("checkout/.git")).unwrap();
    // A link to a module kept elsewhere.
    let elsewhere = home.join("elsewhere/linked");
    write_module(&elsewhere, "linked", "0.1.0", false);
    std::os::unix::fs::symlink(&elsewhere, modules.join("linked")).unwrap();
    // One whose place in `local/` is taken.
    write_module(&modules.join("taken"), "taken", "2.0.0", false);
    write_module(&modules.join("local/taken"), "taken", "1.0.0", false);
    // Not a module: not Limen's to move.
    std::fs::create_dir_all(modules.join("notes")).unwrap();
    std::fs::write(modules.join("notes/todo.txt"), "x").unwrap();
    // Another directory of modules, as `module_dirs` or `--modules-dir` names.
    let extra = home.join("extra");
    write_module(&extra.join("mine"), "mine", "0.1.0", false);
    let extra_before = tree(&extra);

    let outcome = migrate(&home).unwrap();
    let moved = done(outcome.clone());
    assert_eq!(moved.adopted, ["github", "sysinfo"]);
    assert!(moved.moved.is_empty() && moved.failed.is_empty());
    let left: BTreeMap<&str, &str> = moved
        .left
        .iter()
        .map(|(name, why)| (name.as_str(), why.as_str()))
        .collect();
    assert_eq!(
        left,
        BTreeMap::from([
            ("checkout", "it is a git checkout"),
            ("linked", "it is a symbolic link"),
            ("taken", "local/taken is taken"),
        ])
    );
    let said = outcome.lines().join("\n");
    assert!(
        said.contains("from modules/ to modules/local/: github, sysinfo")
            && said.contains("checkout: left where it was: it is a git checkout")
            && said.contains("taken: left where it was: local/taken is taken"),
        "{said}"
    );
    assert!(!modules.join("barracuda").exists(), "never the team's");
    assert!(modules.join("notes/todo.txt").is_file());
    assert!(
        modules
            .join("linked")
            .symlink_metadata()
            .unwrap()
            .file_type()
            .is_symlink()
            && modules.join("checkout/.git").is_dir()
    );
    assert_eq!(
        std::fs::read_to_string(modules.join("local/taken/main.py")).unwrap(),
        "# taken 1.0.0\n",
        "what was there is not written over"
    );
    assert!(modules.join("taken/main.py").is_file());

    // All of them load, from where they are; of the two called `taken`,
    // the one in `local/`, and it is said.
    let loaded = loaded_in(&home);
    assert_eq!(loaded["sysinfo"], modules.join("local/sysinfo"));
    assert_eq!(loaded["github"], modules.join("local/github"));
    assert_eq!(loaded["checkout"], modules.join("checkout"));
    assert_eq!(loaded["linked"], modules.join("linked"));
    assert_eq!(loaded["taken"], modules.join("local/taken"));
    assert_eq!(loaded.len(), 5);
    assert_eq!(
        limen_registry::loadable(&home, None).notes,
        ["local/taken runs in place of modules/taken"]
    );
    // The lockfile has nothing of them: they are not installed modules.
    assert!(
        Lockfile::load(&home.join("limen.lock"))
            .unwrap()
            .modules
            .is_empty()
    );
    assert_eq!(
        limen_registry::left_in_place(&home).len(),
        3,
        "what stays is named"
    );

    // The next start: the three are named again, and nothing is changed.
    let before = tree(&home);
    let again = done(migrate(&home).unwrap());
    assert!(again.adopted.is_empty() && again.moved.is_empty());
    assert_eq!(again.left, moved.left);
    assert_eq!(changed(&before, &tree(&home)), Vec::<String>::new());

    // Another root is read as it always was, and is not rearranged.
    let dirs = collect_module_dirs_in(&[modules.clone(), extra.clone()], &home).unwrap();
    assert!(dirs.contains(&extra.join("mine")), "{dirs:?}");
    assert_eq!(tree(&extra), extra_before);
    assert!(!extra.join("local").exists());

    // And the place freed: at the next start it goes there.
    std::fs::remove_dir_all(modules.join("local/taken")).unwrap();
    assert_eq!(done(migrate(&home).unwrap()).adopted, ["taken"]);
    assert_eq!(loaded_in(&home)["taken"], modules.join("local/taken"));
}

/// A home laid out as `modules/<name>/<version>/`, with a lockfile of
/// format 2 — a build of this Limen that was never released — is moved by
/// the same move, whole or cut short.
#[test]
fn a_home_laid_out_by_version_alone_is_moved_too() {
    let make = |tag: &str| {
        let home = tmp(tag);
        let modules = home.join("modules");
        write_module(&modules.join("sysinfo/1.0.0"), "sysinfo", "1.0.0", false);
        write_module(&modules.join("thirdp/2.0.0"), "thirdp", "2.0.0", false);
        write_module(&modules.join("mine"), "mine", "0.1.0", false);
        let digest = |at: &str| digest_dir(&modules.join(at)).unwrap();
        let lock = format!(
            "version = 2\n\n\
             [[module]]\nname = \"mine\"\nsource = \"path\"\npath = \"/home/me/mine\"\nactive = \"0.1.0\"\n\n\
             [[module.installed]]\nversion = \"0.1.0\"\ndigest = \"{}\"\n\n\
             [[module]]\nname = \"sysinfo\"\nsource = \"website\"\nactive = \"1.0.0\"\n\n\
             [module.owner]\nkind = \"team\"\n\n\
             [[module.installed]]\nversion = \"1.0.0\"\ndigest = \"{}\"\nsigned_by = \"CRC-BARRACUDA\"\n\n\
             [[module]]\nname = \"thirdp\"\nsource = \"git\"\nrepo = \"someone/limen-thirdp\"\nactive = \"2.0.0\"\n\n\
             [[module.installed]]\nversion = \"2.0.0\"\ndigest = \"{}\"\n",
            digest("mine"),
            digest("sysinfo/1.0.0"),
            digest("thirdp/2.0.0")
        );
        std::fs::write(home.join("limen.lock"), &lock).unwrap();
        (home, lock)
    };
    let check = |home: &Path| {
        let modules = home.join("modules");
        let loaded = loaded_in(home);
        assert_eq!(loaded["sysinfo"], modules.join("barracuda/sysinfo/1.0.0"));
        assert_eq!(loaded["thirdp"], modules.join("github/thirdp/2.0.0"));
        assert_eq!(loaded["mine"], modules.join("local/mine"));
        let mut there: Vec<String> = std::fs::read_dir(&modules)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        there.sort();
        assert_eq!(there, ["barracuda", "github", "local"]);
        let text = std::fs::read_to_string(home.join("limen.lock")).unwrap();
        assert!(text.starts_with("version = 3\n"), "{text}");
        for item in Registry::new(home).verify().unwrap() {
            assert_eq!(item.status, VerifyStatus::Ok, "{}", item.name);
        }
        // The copy is of 0.36.0's lockfile, for 0.36.0: none of this one.
        assert!(!home.join("limen.lock.v1").exists());
    };

    let (home, _) = make("v2");
    assert!(limen_registry::migration_pending(&home));
    assert_eq!(loaded_in(&home).len(), 3, "before the move");
    let moved = done(migrate_as(&home, false, None).unwrap());
    assert_eq!(
        moved.moved,
        ["local/mine", "barracuda/sysinfo", "github/thirdp"]
    );
    check(&home);
    assert_eq!(migrate(&home).unwrap(), Migration::NotNeeded);

    let mut steps = 0;
    loop {
        steps += 1;
        let (home, lock) = make("v2-cut");
        if migrate_as(&home, false, Some(steps)).is_ok() {
            break;
        }
        assert_eq!(loaded_in(&home).len(), 3, "cut short after step {steps}");
        // The lockfile is written last: until then it is the old one.
        if limen_registry::migration_pending(&home) {
            assert_eq!(
                std::fs::read_to_string(home.join("limen.lock")).unwrap(),
                lock
            );
            done(migrate_as(&home, false, None).unwrap());
        } else {
            assert_eq!(
                migrate_as(&home, false, None).unwrap(),
                Migration::NotNeeded
            );
        }
        check(&home);
    }
    assert!(steps > 6, "{steps}");
}

/// Modules that are called as the directories Limen keeps — on record or
/// put there by hand — are in the way of them. They are put aside first, so
/// that nothing is made inside a module, and end where they belong.
#[test]
fn a_module_called_as_an_owners_directory_is_moved_out_of_its_way() {
    let make = |tag: &str| {
        let home = tmp(tag);
        let modules = home.join("modules");
        // Somebody's module called `barracuda`; the team's called `github`;
        // one of the user's own called `local`; and an ordinary one of each.
        write_module(&modules.join("barracuda"), "barracuda", "1.0.0", false);
        write_module(&modules.join("github"), "github", "2.0.0", false);
        write_module(&modules.join("local"), "local", "0.1.0", false);
        write_module(&modules.join("sysinfo"), "sysinfo", "0.9.0", false);
        write_module(&modules.join("thirdp"), "thirdp", "3.0.0", false);
        let digest = |name: &str| digest_dir(&modules.join(name)).unwrap();
        let lock = before::text(&[
            before::entry(
                "barracuda",
                "1.0.0",
                "git",
                "someone/barracuda",
                &digest("barracuda"),
                "",
            ),
            before::entry(
                "github",
                "2.0.0",
                "git",
                "CRC-BARRACUDA/limen-github",
                &digest("github"),
                "CRC-BARRACUDA",
            ),
            before::entry(
                "sysinfo",
                "0.9.0",
                "git",
                "CRC-BARRACUDA/limen-sysinfo",
                &digest("sysinfo"),
                "CRC-BARRACUDA",
            ),
            before::entry(
                "thirdp",
                "3.0.0",
                "git",
                "someone/limen-thirdp",
                &digest("thirdp"),
                "",
            ),
        ]);
        std::fs::write(home.join("limen.lock"), &lock).unwrap();
        let files: BTreeMap<String, BTreeMap<String, Vec<u8>>> = std::fs::read_dir(&modules)
            .unwrap()
            .map(|e| e.unwrap().path())
            .map(|dir| (name_in(&dir), tree(&dir)))
            .collect();
        (home, files)
    };
    let whole = |home: &Path, files: &BTreeMap<String, BTreeMap<String, Vec<u8>>>, when: &str| {
        let loaded = loaded_in(home);
        assert_eq!(
            loaded.keys().collect::<Vec<_>>(),
            files.keys().collect::<Vec<_>>(),
            "{when}"
        );
        for (name, dir) in &loaded {
            assert_eq!(&tree(dir), &files[name], "{when}: the files of {name}");
        }
    };
    let check = |home: &Path| {
        let modules = home.join("modules");
        let loaded = loaded_in(home);
        assert_eq!(
            loaded["barracuda"],
            modules.join("github/barracuda/1.0.0"),
            "by the lockfile, not by the name"
        );
        assert_eq!(loaded["github"], modules.join("barracuda/github/2.0.0"));
        assert_eq!(loaded["local"], modules.join("local/local"));
        assert_eq!(loaded["sysinfo"], modules.join("barracuda/sysinfo/0.9.0"));
        assert_eq!(loaded["thirdp"], modules.join("github/thirdp/3.0.0"));
        let mut there: Vec<String> = std::fs::read_dir(&modules)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        there.sort();
        assert_eq!(there, ["barracuda", "github", "local"]);
        for item in Registry::new(home).verify().unwrap() {
            assert_eq!(item.status, VerifyStatus::Ok, "{}", item.name);
        }
    };

    let (home, files) = make("owners");
    whole(&home, &files, "as 0.36.0 left it");
    let moved = done(migrate_as(&home, false, None).unwrap());
    assert!(
        moved.failed.is_empty() && moved.left.is_empty(),
        "{moved:?}"
    );
    assert_eq!(moved.adopted, ["local"]);
    check(&home);
    whole(&home, &files, "after the move");

    let mut steps = 0;
    loop {
        steps += 1;
        let (home, files) = make("owners-cut");
        let when = format!("cut short after step {steps}");
        if migrate_as(&home, false, Some(steps)).is_ok() {
            break;
        }
        whole(&home, &files, &when);
        match migrate_as(&home, false, None).unwrap() {
            Migration::Done(moved) => assert!(moved.failed.is_empty(), "{when}: {moved:?}"),
            Migration::NotNeeded => {}
            other => panic!("{when}: {other:?}"),
        }
        check(&home);
        whole(&home, &files, &format!("{when}, then finished"));
    }
}

// --------------------------------------------------------------------------- //
// Full names: an organization's module beside the team's of the same name.
// Nothing of the team's or the user's own is moved for it.
// --------------------------------------------------------------------------- //

/// `<slug>/<name>` installed in `home`, as Limen will install an
/// organization's module: its directory, and its entry in the lockfile.
fn put_organizations(home: &Path, slug: &str, name: &str, version: &str) -> PathBuf {
    use limen_registry::{Installed, LockEntry, LockOwner};
    let dir = home.join("modules").join(slug).join(name).join(version);
    write_module(&dir, name, version, false);
    // Another module than the team's, whatever it is called.
    std::fs::write(
        dir.join("main.py"),
        format!("# {slug}'s {name} {version}\n"),
    )
    .unwrap();
    let mut lock = Lockfile::load(&home.join("limen.lock")).unwrap();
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
    lock.save(&home.join("limen.lock")).unwrap();
    dir
}

/// What the modules of `home` go by when they are loaded: name → directory.
fn goes_by_in(home: &Path) -> BTreeMap<String, PathBuf> {
    let found = limen_core::engine::collect_owned_in(&[home.join("modules")], home).unwrap();
    let host = limen_host::Host::load_of(&found).unwrap();
    assert!(host.in_place().is_empty(), "{:?}", host.in_place());
    host.module_specs()
        .iter()
        .map(|m| (m.name.clone(), m.cwd.clone()))
        .collect()
}

/// `home` has the team's `name` installed, with a secret, an approval and a
/// file in its data folder. An organization's module of the same name is
/// put beside it, used, and removed: the team's has what it had, where it
/// had it, at every step — and the organization's had its own.
fn an_organizations_module_stands_beside(home: &Path, keys: &MemKeys, name: &str, when: &str) {
    let open = || {
        let mut vault = Vault::load(&home.join("vault.json"), Box::new(keys.clone())).unwrap();
        vault.unlock("correct horse").unwrap();
        vault
    };
    let own = format!("org1/{name}");
    let teams_entry = || {
        Lockfile::load(&home.join("limen.lock"))
            .unwrap()
            .exact("barracuda", name)
            .cloned()
            .unwrap_or_else(|| panic!("{when}: barracuda/{name} is on record"))
    };

    // As it is before: what the team's module has.
    let before = goes_by_in(home);
    let teams_dir = before[name].clone();
    let teams_files = tree(&teams_dir);
    let teams_digest = digest_dir(&teams_dir).unwrap();
    let entry = teams_entry();
    let mut trust = TrustStore::load(home).unwrap();
    trust.approve_version(name, entry.version(), &teams_digest);
    trust.save(home).unwrap();
    let data = home.join("state/modules").join(name);
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("made-by-the-user.json"), "the team's").unwrap();
    let mut vault = open();
    claim_for_module(&mut vault, name, home).unwrap();
    vault
        .set(&module_ns(name), "api_key", "the team's")
        .unwrap();
    drop(vault);
    let approvals = TrustStore::load(home).unwrap().approvals().clone();
    let the_teams_is_as_it_was = |at: &str| {
        let at = format!("{when}, {at}");
        assert_eq!(teams_entry(), entry, "{at}: the lockfile's entry");
        assert_eq!(tree(&teams_dir), teams_files, "{at}: its files");
        assert_eq!(
            std::fs::read_to_string(data.join("made-by-the-user.json")).unwrap(),
            "the team's",
            "{at}: its data"
        );
        let trust = TrustStore::load(home).unwrap();
        assert!(trust.is_trusted(name, &teams_digest), "{at}: its approval");
        for (module, digest) in &approvals {
            assert_eq!(
                trust.approvals().get(module),
                Some(digest),
                "{at}: the approval of {module}"
            );
        }
        let mut vault = open();
        claim_for_module(&mut vault, name, home).unwrap();
        assert_eq!(
            vault.get(&module_ns(name), "api_key").unwrap().as_deref(),
            Some("the team's"),
            "{at}: its secret"
        );
        assert_eq!(
            migrate(home).unwrap(),
            Migration::NotNeeded,
            "{at}: nothing to move"
        );
    };
    the_teams_is_as_it_was("before");

    // The organization's, beside it.
    let org_dir = put_organizations(home, "org1", name, "7.0.0");
    let loaded = goes_by_in(home);
    assert_eq!(
        loaded.get(name),
        Some(&teams_dir),
        "{when}: the team's still runs"
    );
    assert_eq!(
        loaded.get(&own),
        Some(&org_dir),
        "{when}: and the organization's beside it"
    );
    assert_eq!(loaded.len(), before.len() + 1, "{when}: {loaded:?}");
    the_teams_is_as_it_was("with the organization's installed");

    // The organization's module is started and keeps what a module keeps:
    // it reaches for its compartment by what it goes by.
    let mut vault = open();
    claim_for_module(&mut vault, &own, home).unwrap();
    assert_eq!(
        vault.get(&module_ns(&own), "api_key").unwrap(),
        None,
        "{when}: it finds nothing of the team's"
    );
    vault.set(&module_ns(&own), "api_key", "org1's").unwrap();
    drop(vault);
    let org_digest = digest_dir(&org_dir).unwrap();
    let mut trust = TrustStore::load(home).unwrap();
    assert!(
        !trust.is_trusted(&own, &teams_digest),
        "{when}: the team's approval is not org1's"
    );
    trust.approve_version(&own, "7.0.0", &org_digest);
    trust.save(home).unwrap();
    let trust = TrustStore::load(home).unwrap();
    assert!(trust.is_trusted(&own, &org_digest));
    assert!(
        !trust.is_trusted(name, &org_digest),
        "{when}: org1's approval is not the team's"
    );
    the_teams_is_as_it_was("with the organization's in use");
    let mut vault = open();
    claim_for_module(&mut vault, &own, home).unwrap();
    assert_eq!(
        vault.get(&module_ns(&own), "api_key").unwrap().as_deref(),
        Some("org1's")
    );
    drop(vault);

    // Removed, with what it kept: the team's is left alone.
    assert!(Registry::new(home).remove(&own).unwrap());
    assert!(!org_dir.exists());
    let mut vault = open();
    vault.remove_ns(&module_ns(&own)).unwrap();
    drop(vault);
    let mut trust = TrustStore::load(home).unwrap();
    assert!(trust.revoke(&own));
    trust.save(home).unwrap();
    assert_eq!(
        goes_by_in(home),
        before,
        "{when}: what loads is what loaded before"
    );
    the_teams_is_as_it_was("with the organization's removed");

    // And the other way: the team's removed, the organization's stays.
    let org_dir = put_organizations(home, "org1", name, "7.0.0");
    let mut vault = open();
    claim_for_module(&mut vault, &own, home).unwrap();
    vault.set(&module_ns(&own), "api_key", "org1's").unwrap();
    drop(vault);
    assert!(
        Registry::new(home)
            .remove(&format!("barracuda/{name}"))
            .unwrap()
    );
    let loaded = goes_by_in(home);
    assert_eq!(loaded.get(&own), Some(&org_dir), "{when}: {loaded:?}");
    assert!(!loaded.contains_key(name), "{when}: {loaded:?}");
    let mut vault = open();
    claim_for_module(&mut vault, &own, home).unwrap();
    assert_eq!(
        vault.get(&module_ns(&own), "api_key").unwrap().as_deref(),
        Some("org1's")
    );
    // The secret the team's module left behind is not the organization's
    // to find, and is not wiped for it: nobody of that name runs.
    assert_eq!(
        vault.get(&module_ns(name), "api_key").unwrap().as_deref(),
        Some("the team's"),
        "{when}: what the team's module left"
    );
    drop(vault);

    // The name alone is the team's module, which is gone: it is never the
    // organization's that is removed for it.
    let no = Registry::new(home).remove(name).unwrap_err().to_string();
    assert!(
        no.contains(&format!("There is org1/{name}")) && no.contains("Nothing was removed"),
        "{when}: {no}"
    );
    assert_eq!(
        goes_by_in(home).get(&own),
        Some(&org_dir),
        "{when}: it stays"
    );
}

/// In a home as 0.36.0 left it, moved by this Limen.
#[test]
fn full_names_move_nothing_in_a_home_0_36_0_left() {
    let old = Old::new("fullnames-old");
    done(migrate_as(&old.home, false, None).unwrap());
    old.moved();
    old.nothing_lost("moved");
    old.secrets_kept("moved");
    old.approvals_kept("moved");
    let lock = std::fs::read(old.home.join("limen.lock")).unwrap();

    // `devices` is the team's there: native, with data, a secret, tools.
    an_organizations_module_stands_beside(&old.home, &old.keys, "devices", "0.36.0's home");

    // Every other module of that home: where it was, with what it had.
    let secrets: Vec<&str> = SECRETS
        .iter()
        .copied()
        .filter(|n| *n != "devices")
        .collect();
    let mut vault = Vault::load(&old.home.join("vault.json"), Box::new(old.keys.clone())).unwrap();
    vault.unlock("correct horse").unwrap();
    for name in secrets {
        claim_for_module(&mut vault, name, &old.home).unwrap();
        assert_eq!(
            vault.get(&module_ns(name), "api_key").unwrap().as_deref(),
            Some(format!("secret-of-{name}").as_str()),
            "the secret of {name}"
        );
    }
    assert_eq!(
        std::fs::read_to_string(old.home.join("state/modules/devices/cache.json")).unwrap(),
        "{}"
    );
    // The lockfile, before anything of the organization's: the same file
    // that the move wrote, but for the team's `devices`, removed at the end.
    let now = Lockfile::load(&old.home.join("limen.lock")).unwrap();
    let was = Lockfile::parse(&String::from_utf8(lock).unwrap()).unwrap();
    for entry in &was.modules {
        if entry.name != "devices" {
            assert_eq!(now.exact(&entry.owner_dir(), &entry.name), Some(entry));
        }
    }
}

/// In a home as 0.36.0 left it, moved by this Limen, a version for each
/// workspace: an organization's module — called as the team's `devices`
/// is — installed in two workspaces at two versions, updated in one until
/// its older versions go, and the folders tidied. Nothing 0.36.0 left is
/// touched by any of it: no module, no file, no secret, no approval, no
/// line of the lockfile; and every one of them loads in each workspace.
#[test]
fn a_version_for_each_workspace_loses_nothing_in_a_home_0_36_0_left() {
    use limen_registry::{Agreement, loadable};
    use limen_sign::testing::Signer;
    use support::{Bearer, Org, copy, module, signed_as};
    const DEV: &str = "id-dev";
    const BRANCH: &str = "id-b1";

    let (_held, web) = site();
    let old = Old::new("perws-old");
    done(migrate_as(&old.home, false, None).unwrap());
    old.moved();
    let home = old.home.clone();
    let lock_as_moved = Lockfile::load(&home.join("limen.lock")).unwrap();

    web.open_to_anybody();
    web.members_only("/site/api/v1/workspaces/", "member-token");
    web.revoked(&[]);
    // The website lists none of the modules 0.36.0 installed.
    web.catalogue(&[]);
    let org1 = Org::new("org1", "Org One");
    let key = Signer::new("org1");
    web.keys_of(&org1, &[(&key, "active")]);
    let publish = |workspace: &str, version: &str| {
        let dir = tmp(&format!("perws-devices-{version}"));
        copy(&module("devices", version), &dir);
        let signature = signed_as(&key, "org1", &dir);
        web.publish_in(
            workspace,
            &org1,
            "devices",
            version,
            &dir,
            Some(&signature),
            "private",
        );
    };
    let in_workspace = |id: &str| {
        Registry::new(&home)
            .with_keys(support::team_keys())
            .in_workspace(id, Arc::new(Bearer("member-token")))
            .agreeing(Agreement {
                workspace_id: org1.id.clone(),
                fingerprints: vec![key.fingerprint.to_string()],
            })
    };
    // What a Limen started in `workspace` would load of Limen's own
    // folder, by the directory under it.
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
    let of_0_36_0 = loaded(None);
    assert_eq!(of_0_36_0.len(), old.files.len(), "{of_0_36_0:?}");
    let with = |theirs: &str| {
        let mut all = of_0_36_0.clone();
        all.push(theirs.to_string());
        all.sort();
        all
    };
    let as_0_36_0_left_it = |when: &str| {
        old.nothing_lost(when);
        old.secrets_kept(when);
        old.approvals_kept(when);
        let now = Lockfile::load(&home.join("limen.lock")).unwrap();
        for entry in &lock_as_moved.modules {
            assert_eq!(
                now.exact(&entry.owner_dir(), &entry.name),
                Some(entry),
                "{when}: the lockfile's entry of {}",
                entry.full_name()
            );
        }
        assert_eq!(loaded(None), of_0_36_0, "{when}: with no workspace");
    };
    as_0_36_0_left_it("moved");

    // Two workspaces, two versions of org1/devices.
    let (dev, branch) = (in_workspace(DEV), in_workspace(BRANCH));
    publish(DEV, "0.3.0");
    publish(BRANCH, "0.2.34");
    dev.add("org1/devices").unwrap();
    branch.add("org1/devices").unwrap();
    assert_eq!(loaded(Some(DEV)), with("org1/devices/0.3.0"));
    assert_eq!(loaded(Some(BRANCH)), with("org1/devices/0.2.34"));
    as_0_36_0_left_it("an organization's namesake in two workspaces");

    // Updated in one, twice: its oldest version goes. The folders tidied,
    // as at a start, from each workspace and from none.
    for version in ["0.2.40", "0.2.41"] {
        publish(BRANCH, version);
        let report = branch.update(Some("org1/devices")).unwrap();
        assert_eq!(report.installed.len(), 1, "{:?}", report.notes);
    }
    assert!(!home.join("modules/org1/devices/0.2.34").exists());
    for reg in [
        &dev,
        &branch,
        &Registry::new(&home).with_keys(support::team_keys()),
    ] {
        reg.tidy().unwrap();
    }
    assert_eq!(loaded(Some(DEV)), with("org1/devices/0.3.0"));
    assert_eq!(loaded(Some(BRANCH)), with("org1/devices/0.2.41"));
    as_0_36_0_left_it("updated and tidied");

    // The organization's removed from one workspace, then altogether.
    branch.remove("org1/devices").unwrap();
    as_0_36_0_left_it("removed from one workspace");
    dev.remove("org1/devices").unwrap();
    as_0_36_0_left_it("removed");
    assert_eq!(loaded(Some(DEV)), of_0_36_0);
    assert_eq!(
        Lockfile::load(&home.join("limen.lock"))
            .unwrap()
            .modules
            .len(),
        lock_as_moved.modules.len()
    );
}

/// In a home this Limen — 1.0.0-rc.1 — made: the team's module installed
/// from the website, on record as the team's in the vault.
#[test]
fn full_names_move_nothing_in_a_home_1_0_0_rc_1_made() {
    let (_held, web) = site();
    let home = tmp("fullnames-rc1");
    let reg = Registry::new(&home).with_keys(support::team_keys());
    let source = support::module("sysinfo", "0.9.0");
    web.catalogue(&[("sysinfo", "", "0.9.0")]);
    web.release("sysinfo", "", "0.9.0", &source);
    let report = reg.add("sysinfo").unwrap();
    assert_eq!(report.installed[0].full_name(), "barracuda/sysinfo");
    assert!(
        home.join("modules/barracuda/sysinfo/0.9.0/limen.toml")
            .is_file()
    );

    let keys = MemKeys::default();
    let mut vault = Vault::load(&home.join("vault.json"), Box::new(keys.clone())).unwrap();
    vault.create("correct horse", Kdf::TEST).unwrap();
    // On record as the team's, as rc.1 leaves it once the module ran.
    claim_for_module(&mut vault, "sysinfo", &home).unwrap();
    drop(vault);
    let asked = web.requests("").len();

    an_organizations_module_stands_beside(&home, &keys, "sysinfo", "1.0.0-rc.1's home");
    assert_eq!(
        web.requests("").len(),
        asked,
        "and nobody was asked anything"
    );
}

/// A module the user put there by hand, called as an organization's
/// installed module is: it is the user's own, by the plain name, and does
/// not take — or lose — the compartment of a module Limen installed.
#[test]
fn a_plain_name_is_never_an_organizations_module() {
    let home = tmp("fullnames-plain");
    std::fs::create_dir_all(home.join("modules")).unwrap();
    Lockfile::default().save(&home.join("limen.lock")).unwrap();
    put_organizations(&home, "org1", "sysinfo", "7.0.0");
    let keys = MemKeys::default();
    let mut vault = Vault::load(&home.join("vault.json"), Box::new(keys.clone())).unwrap();
    vault.create("correct horse", Kdf::TEST).unwrap();
    // The team's `sysinfo` was here once, on record, and left its secret.
    vault
        .claim(&module_ns("sysinfo"), "team", limen_registry::same_owner)
        .unwrap();
    vault
        .set(&module_ns("sysinfo"), "api_key", "the team's")
        .unwrap();

    // Whoever now runs as plain `sysinfo` — a copy the user made — is not
    // on record at all: the organization's entry says nothing of it.
    claim_for_module(&mut vault, "sysinfo", &home).unwrap();
    assert_eq!(
        vault
            .get(&module_ns("sysinfo"), "api_key")
            .unwrap()
            .as_deref(),
        Some("the team's"),
        "not wiped on the word of another module's entry"
    );
    // And the organization's takes its own, which is empty.
    claim_for_module(&mut vault, "org1/sysinfo", &home).unwrap();
    assert_eq!(
        vault.get(&module_ns("org1/sysinfo"), "api_key").unwrap(),
        None
    );
    let lock = Lockfile::load(&home.join("limen.lock")).unwrap();
    assert!(lock.by_id("sysinfo").is_none());
    assert_eq!(
        lock.by_id("org1/sysinfo").map(|e| e.full_name()).as_deref(),
        Some("org1/sysinfo")
    );
    assert_eq!(limen_registry::goes_by("barracuda/sysinfo"), "sysinfo");
    assert_eq!(limen_registry::goes_by("local/sysinfo"), "sysinfo");
    assert_eq!(limen_registry::goes_by("org1/sysinfo"), "org1/sysinfo");
}
