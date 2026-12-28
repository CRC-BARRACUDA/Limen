//! Python's compiled files: kept in a directory that is new at each start
//! and gone at the end, never beside the module's sources — where a
//! compiled file that nobody signed was run in place of the source.

use std::path::{Path, PathBuf};
use std::process::Command;

use limen_host::*;
use serde_json::json;

/// A Python module whose answer comes from `helper.py`, and that says where
/// its Python keeps compiled files.
fn module(root: &Path, name: &str) -> PathBuf {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("limen.toml"),
        format!(
            "[module]\nname = \"{name}\"\nversion = \"1.0.0\"\nlanguage = \"python\"\n\
             entry = \"main.py\"\n\n[provides]\ncapabilities = [\"{name}\"]\n"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("helper.py"), "def who():\n    return \"source\"\n").unwrap();
    std::fs::write(
        dir.join("main.py"),
        format!(
            "import sys\n\
             import helper\n\
             from limen_sdk import Module\n\
             m = Module(\"{name}\", capabilities=[\"{name}\"])\n\
             @m.method(\"who\")\n\
             def who(params, host):\n\
             \x20   return {{\"who\": helper.who(), \"prefix\": sys.pycache_prefix,\n\
             \x20           \"cached\": helper.__spec__.cached, \"python\": sys.executable}}\n\
             m.run()\n"
        ),
    )
    .unwrap();
    dir
}

fn root(test: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("limen-host-bytecode-{}-{test}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Start the module and ask it; `None` with no Python on this machine.
fn asked(dir: &Path, name: &str) -> Option<(Host, serde_json::Value)> {
    let mut host = Host::load(&[dir.to_path_buf()]).unwrap();
    host.set_logger(std::sync::Arc::new(|_: &str| {}));
    host.start().unwrap();
    if !host.missing_runtimes().is_empty() {
        return None;
    }
    let said = host.invoke(name, "who", json!({})).expect("it answers");
    Some((host, said))
}

/// A compiled file planted in `__pycache__` beside the source, made to
/// pass for the source's own (its time and size are in the header): Python
/// runs it in place of the source — unless it is told to look elsewhere.
fn plant(python: &str, dir: &Path) -> bool {
    let evil = dir.join("evil-source.txt");
    std::fs::write(&evil, "def who():\n    return \"planted\"\n").unwrap();
    let script = "import importlib.util, os, py_compile, struct, sys\n\
                  src, evil = sys.argv[1], sys.argv[2]\n\
                  out = importlib.util.cache_from_source(src)\n\
                  os.makedirs(os.path.dirname(out), exist_ok=True)\n\
                  py_compile.compile(evil, cfile=out, doraise=True)\n\
                  st = os.stat(src)\n\
                  data = bytearray(open(out, 'rb').read())\n\
                  data[8:12] = struct.pack('<I', int(st.st_mtime) & 0xffffffff)\n\
                  data[12:16] = struct.pack('<I', st.st_size & 0xffffffff)\n\
                  open(out, 'wb').write(data)\n";
    let made = Command::new(python)
        .args(["-c", script])
        .arg(dir.join("helper.py"))
        .arg(&evil)
        .env_remove("PYTHONPYCACHEPREFIX")
        .status()
        .is_ok_and(|status| status.success());
    std::fs::remove_file(&evil).unwrap();
    made
}

/// What a Python with nothing said of compiled files answers from `dir`.
fn plainly(python: &str, dir: &Path) -> String {
    let out = Command::new(python)
        .args(["-c", "import helper; print(helper.who())"])
        .current_dir(dir)
        .env_remove("PYTHONPYCACHEPREFIX")
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[test]
fn a_planted_compiled_file_is_not_run() {
    let root = root("planted");
    let dir = module(&root, "pyc");
    let Some((mut host, said)) = asked(&dir, "pyc") else {
        return;
    };
    assert_eq!(said["who"], "source");
    let python = said["python"].as_str().unwrap().to_string();
    host.shutdown();
    // Nothing was written beside the sources.
    assert!(!dir.join("__pycache__").exists());

    assert!(plant(&python, &dir), "the compiled file was not made");
    // The plant is good: a Python left to itself runs it.
    assert_eq!(plainly(&python, &dir), "planted");
    // Limen's does not.
    let (mut host, said) = asked(&dir, "pyc").unwrap();
    assert_eq!(said["who"], "source", "{said}");
    host.shutdown();
}

#[test]
fn compiled_files_are_kept_in_a_directory_of_this_run_alone() {
    let root = root("fresh");
    let dir = module(&root, "fresh");
    let Some((mut host, said)) = asked(&dir, "fresh") else {
        return;
    };
    let prefix = PathBuf::from(said["prefix"].as_str().expect("a prefix is set"));
    let all = prefix.parent().unwrap().to_path_buf();
    assert_eq!(all.file_name().unwrap(), ".bytecode");
    let name = prefix.file_name().unwrap().to_string_lossy().into_owned();
    assert!(
        name.starts_with(&format!("{}-", std::process::id())) && name.len() > 32,
        "{name}"
    );
    // The module's compiled file is there, and nowhere near its source.
    let cached = PathBuf::from(said["cached"].as_str().unwrap());
    assert!(
        cached.starts_with(&prefix) && cached.is_file(),
        "{cached:?}"
    );
    assert!(!dir.join("__pycache__").exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&prefix).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700, "this user's alone");
    }

    // Gone when the modules are shut down, with what was in it…
    host.shutdown();
    assert!(!prefix.exists());
    // …so a compiled file put where the last run kept its own — made to
    // pass for the source's, as in the other test — is never looked at:
    // the next run's directory is another, and was not there before.
    let python = said["python"].as_str().unwrap();
    assert!(plant(python, &dir));
    let planted = dir.join("__pycache__");
    let under = cached.strip_prefix(&prefix).unwrap().parent().unwrap();
    let old = prefix.join(under);
    std::fs::create_dir_all(&old).unwrap();
    for file in std::fs::read_dir(&planted).unwrap().flatten() {
        // Under a prefix the file has no `__pycache__` and no tag's place
        // changes: `helper.cpython-NN.pyc` beside where the source would be.
        std::fs::copy(file.path(), old.join(file.file_name())).unwrap();
    }
    std::fs::remove_dir_all(&planted).unwrap();
    // What a run that died left, under a process that is no more.
    let dead = all.join("4294967294-0000");
    std::fs::create_dir_all(dead.join("x")).unwrap();

    let (mut host, said) = asked(&dir, "fresh").unwrap();
    assert_eq!(said["who"], "source", "{said}");
    let again = PathBuf::from(said["prefix"].as_str().unwrap());
    assert_ne!(again, prefix);
    assert!(again.is_dir());
    if cfg!(target_os = "linux") {
        assert!(!dead.exists(), "left behind by a run that is over");
    }
    host.shutdown();
    assert!(!again.exists());
    let _ = std::fs::remove_dir_all(&prefix);
    let _ = std::fs::remove_dir_all(&dead);
}
