//! The command line, started in a home as Limen 0.36.0 left it: any command
//! moves the modules first — and `supervise`, which runs one command for
//! another Limen as an administrator, touches nothing.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A home with one module installed the old way, and the lockfile as
/// 0.36.0 writes it.
fn old_home(tag: &str) -> (PathBuf, String) {
    let home = std::env::temp_dir().join(format!("limen-cli-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let module = home.join("modules/greeter");
    std::fs::create_dir_all(&module).unwrap();
    std::fs::write(
        module.join("limen.toml"),
        "[module]\nname = \"greeter\"\nversion = \"0.4.0\"\nlanguage = \"python\"\nentry = \"main.py\"\n\n[provides]\ncapabilities = [\"greeter.hello\"]\n",
    )
    .unwrap();
    std::fs::write(module.join("main.py"), "# stub\n").unwrap();
    let lock = "version = 1\n\n[[module]]\nname = \"greeter\"\nversion = \"0.4.0\"\nsource = \"git\"\n\
                reference = \"someone/limen-greeter\"\ndigest = \"sha256:00\"\nbranch = \"v0.4.0\"\ncommit = \"abc1234\"\n"
        .to_string();
    std::fs::write(home.join("limen.lock"), &lock).unwrap();
    (home, lock)
}

/// `limen-cli` with these arguments, with `home` as Limen's home and as the
/// directory it is run in — so that no `./modules` of anybody's is found.
fn limen(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_limen-cli"))
        .args(args)
        .env("LIMEN_HOME", home)
        // Nothing here asks the network anything; were it to, not the real one.
        .env("LIMEN_WEBSITE_URL", "http://127.0.0.1:9")
        .current_dir(home)
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn supervise_moves_nothing() {
    let (home, lock) = old_home("supervise");
    // Nobody listens there: it has no Limen to work for, and ends.
    let out = limen(
        &home,
        &["supervise", "--connect", "127.0.0.1:9", "--", "true"],
    );
    assert!(!out.status.success(), "{}", text(&out.stderr));
    assert!(
        !text(&out.stderr).contains("moved"),
        "{}",
        text(&out.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(home.join("limen.lock")).unwrap(),
        lock
    );
    assert!(
        home.join("modules/greeter/limen.toml").is_file() && !home.join("modules/github").exists()
    );
    assert!(!home.join("limen.lock.v1").exists() && !home.join("limen.lock.busy").exists());
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn any_other_command_moves_the_modules_first() {
    let (home, lock) = old_home("list");
    let out = limen(&home, &["list"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("moved 1 installed module(s)"),
        "{}",
        text(&out.stderr)
    );
    // Listed as what it is: an older Limen's install from GitHub.
    let listed = text(&out.stdout);
    let line = listed
        .lines()
        .find(|l| l.starts_with("github/greeter"))
        .unwrap_or_else(|| panic!("{listed}"));
    let columns: Vec<&str> = line.split_whitespace().collect();
    assert_eq!(
        columns,
        [
            "github/greeter",
            "0.4.0",
            "git",
            "from",
            "GitHub",
            "someone/limen-greeter"
        ]
    );

    assert!(
        home.join("modules/github/greeter/0.4.0/main.py").is_file()
            && !home.join("modules/greeter").exists()
    );
    assert_eq!(
        std::fs::read_to_string(home.join("limen.lock.v1")).unwrap(),
        lock
    );
    assert!(
        std::fs::read_to_string(home.join("limen.lock"))
            .unwrap()
            .starts_with("version = 3\n")
    );

    // And it is found where it is now. The second start has nothing to say.
    let out = limen(&home, &["modules"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(
        text(&out.stdout).contains("greeter") && text(&out.stdout).contains("greeter.hello"),
        "{}",
        text(&out.stdout)
    );
    assert!(
        !text(&out.stderr).contains("moved"),
        "{}",
        text(&out.stderr)
    );
    let out = limen(&home, &["verify"]);
    assert!(
        !out.status.success() && text(&out.stdout).contains("MODIFIED github/greeter"),
        "the digest in this lockfile is made up: {}",
        text(&out.stdout)
    );

    // Removed: every version, and its entry.
    let out = limen(&home, &["remove", "greeter"]);
    assert!(
        out.status.success() && text(&out.stdout).contains("removed greeter"),
        "{}",
        text(&out.stderr)
    );
    assert!(!home.join("modules/github").exists());
    let _ = std::fs::remove_dir_all(&home);
}

/// `remove` deletes a directory by the name it is given. `..` was Limen's
/// whole folder — the vault with it.
#[test]
fn remove_deletes_nothing_by_a_name_that_is_a_path() {
    let (home, _) = old_home("remove");
    assert!(limen(&home, &["list"]).status.success());
    std::fs::write(home.join("vault.json"), "{}").unwrap();
    let outside = home.with_extension("outside");
    std::fs::create_dir_all(&outside).unwrap();
    for name in [
        "..",
        ".",
        "",
        "github/..",
        "../greeter",
        "..\\x",
        "greeter/..",
        "github/greeter/0.4.0",
        outside.to_str().unwrap(),
    ] {
        let out = limen(&home, &["remove", name]);
        assert!(
            !out.status.success(),
            "remove {name:?}: {}",
            text(&out.stdout)
        );
        assert!(
            text(&out.stderr).contains("is not a module's name: nothing was removed"),
            "{}",
            text(&out.stderr)
        );
        assert!(
            home.join("vault.json").is_file() && home.join("limen.lock").is_file(),
            "after remove {name:?}"
        );
        assert!(
            home.join("modules/github/greeter/0.4.0/main.py").is_file() && outside.is_dir(),
            "after remove {name:?}"
        );
    }
    let _ = std::fs::remove_dir_all(&home);
    let _ = std::fs::remove_dir_all(&outside);
}
