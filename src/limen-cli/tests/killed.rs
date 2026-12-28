//! A Limen killed at its work — `kill -9`, nothing run on the way out —
//! leaves what it was fetching, and a module's `tools/` it had set aside.
//! The next Limen clears the first and puts the second back.

#[path = "../../limen-registry/tests/support/mod.rs"]
mod support;

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use limen_sign::testing::Signer;
use support::{Fake, Org, Reply, module, signed_as, site, tmp};

fn cli(web: &Fake, home: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_limen-cli"));
    cmd.args(args)
        .env("LIMEN_HOME", home)
        .env("LIMEN_WEBSITE_URL", web.site_api())
        .env_remove("LIMEN_KEYCHAIN_FILE")
        .env_remove("LIMEN_PLATFORM_URL")
        .env_remove("LIMEN_PLATFORM_CLIENT_ID")
        .env_remove("LIMEN_TOKEN")
        .current_dir(home)
        .stdin(Stdio::null());
    cmd
}

fn limen(web: &Fake, home: &Path, args: &[&str]) -> (Output, String) {
    let out = cli(web, home, args).output().unwrap();
    let said = [out.stdout.as_slice(), out.stderr.as_slice()].concat();
    (out, String::from_utf8_lossy(&said).into_owned())
}

/// What is in `.tmp` of `home` that the process `pid` made, by name.
fn made_by(home: &Path, pid: u32) -> Vec<String> {
    std::fs::read_dir(home.join(".tmp"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(&format!("{pid}-")))
        .collect()
}

/// Whether the process `pid` has something it is fetching in `.tmp`.
fn fetching(home: &Path, pid: u32) -> bool {
    made_by(home, pid).iter().any(|name| {
        !name.ends_with("-tools")
            && std::fs::read_dir(home.join(".tmp").join(name))
                .is_ok_and(|mut inside| inside.next().is_some())
    })
}

/// Start `args`, wait until `there` holds — it is at its work — and kill
/// it as `kill -9` does. Its id.
fn killed_at_work(web: &Fake, home: &Path, args: &[&str], there: impl Fn(u32) -> bool) -> u32 {
    let mut child = cli(web, home, args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let pid = child.id();
    let until = Instant::now() + Duration::from_secs(30);
    while !there(pid) {
        assert!(
            child.try_wait().unwrap().is_none(),
            "{args:?} ended before it was at its work"
        );
        assert!(Instant::now() < until, "{args:?} never got to its work");
        std::thread::sleep(Duration::from_millis(20));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    pid
}

/// An answer that begins and then says nothing for a long while.
fn stalls() -> Vec<Reply> {
    vec![Reply::new(200, vec![7u8; 64]).slowly(20_000)]
}

#[test]
fn what_a_killed_download_left_is_cleared_by_the_next_limen() {
    let (_held, web) = site();
    let home = tmp("cli-killed-fetch");
    web.revoked(&[]);
    web.catalogue(&[("slow", "", "1.0.0")]);
    web.release("slow", "", "1.0.0", &module("slow", "1.0.0"));
    web.say(
        "/site/api/v1/modules/barracuda/slow/versions/1.0.0/source",
        stalls(),
    );
    let pid = killed_at_work(web, &home, &["add", "slow"], |pid| fetching(&home, pid));
    // Killed: what it was fetching is still there. And, as if it had been
    // at the lockfile: a file it was writing.
    assert!(!made_by(&home, pid).is_empty());
    let writing = home.join(format!(".limen.lock.{pid}.tmp"));
    std::fs::write(&writing, "half a lockfile").unwrap();

    // The next Limen, whatever it is asked.
    let (out, said) = limen(web, &home, &["list"]);
    assert!(out.status.success(), "{said}");
    assert!(!home.join(".tmp").exists(), "{:?}", made_by(&home, pid));
    assert!(!writing.exists());
    assert!(!home.join("modules/barracuda/slow").exists());
}

#[test]
fn a_tools_set_aside_by_a_killed_repair_is_put_back_by_the_next_limen() {
    let (_held, web) = site();
    let home = tmp("cli-killed-repair");
    let org1 = Org::new("org1", "Org One");
    let key = Signer::new("org1");
    web.keys_of(&org1, &[(&key, "active")]);
    web.revoked(&[]);
    let tree = module("scan", "1.0.0");
    let publish = || {
        web.publish_of(
            &org1,
            "scan",
            "1.0.0",
            &tree,
            Some(&signed_as(&key, "org1", &tree)),
        )
    };
    publish();
    let (out, said) = limen(
        web,
        &home,
        &["add", "org1/scan", "--trust-key", key.fingerprint],
    );
    assert!(out.status.success(), "{said}");
    // What the module fetched for itself, and a file of it edited since.
    let dir = home.join("modules/org1/scan/1.0.0");
    let rules: PathBuf = dir.join("tools/scanner/rules.db");
    std::fs::create_dir_all(rules.parent().unwrap()).unwrap();
    std::fs::write(&rules, "fetched by the module").unwrap();
    std::fs::write(dir.join("main.py"), "# edited\n").unwrap();

    // The repair, killed while it fetches: tools/ is set aside by then.
    web.say(
        "/site/api/v1/modules/org1/scan/versions/1.0.0/source",
        stalls(),
    );
    let set_aside = |pid: u32| {
        made_by(&home, pid).iter().any(|name| {
            name.ends_with("-tools") && home.join(".tmp").join(name).join("tools").is_dir()
        }) && fetching(&home, pid)
    };
    killed_at_work(web, &home, &["update", "org1/scan"], set_aside);
    assert!(!rules.exists(), "it was set aside");

    // The next Limen puts it back, says so, and clears the rest.
    let (out, said) = limen(web, &home, &["list"]);
    assert!(out.status.success(), "{said}");
    assert!(
        said.contains("its tools/, which a Limen that was stopped had set aside, was put back"),
        "{said}"
    );
    assert_eq!(
        std::fs::read_to_string(&rules).unwrap(),
        "fetched by the module"
    );
    assert!(!home.join(".tmp").exists());
    // Said once: the next one has nothing to tell.
    let (_, said) = limen(web, &home, &["list"]);
    assert!(!said.contains("was put back"), "{said}");

    // And the repair, run to its end, keeps it.
    publish();
    let (out, said) = limen(web, &home, &["update", "org1/scan"]);
    assert!(out.status.success(), "{said}");
    assert_eq!(
        std::fs::read_to_string(dir.join("main.py")).unwrap(),
        "# stub\n"
    );
    assert_eq!(
        std::fs::read_to_string(&rules).unwrap(),
        "fetched by the module"
    );
    assert!(!home.join(".tmp").exists());
}
