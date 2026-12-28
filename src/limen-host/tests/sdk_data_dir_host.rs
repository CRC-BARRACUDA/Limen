//! `data_dir` from a JavaScript and a Lua module, asked of the host itself:
//! the folder Python is given — `state/modules/<name>` under Limen's folder,
//! an organization's module its own — made when it is asked for, and the
//! module's to write in.
//!
//! One test, in a file of its own: it points `LIMEN_HOME` somewhere else for
//! the whole process. A language whose interpreter is not on this machine is
//! not checked, and that is said.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use limen_host::*;
use serde_json::json;

fn on_path(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path)
            .any(|dir| dir.join(name).is_file() || dir.join(format!("{name}.exe")).is_file())
    })
}

const JS: &str = "const fs = require(\"fs\");\n\
    const path = require(\"path\");\n\
    const { Module } = require(\"limen\");\n\
    const m = new Module(\"NAME\", [\"CAPABILITY\"]);\n\
    m.method(\"keep\", (params, host) => {\n\
    \x20 const dir = host.dataDir();\n\
    \x20 fs.writeFileSync(path.join(dir, \"kept.txt\"), params.value);\n\
    \x20 return { data: dir };\n\
    });\n\
    m.method(\"kept\", (params, host) => {\n\
    \x20 const dir = host.dataDir();\n\
    \x20 return { data: dir, value: fs.readFileSync(path.join(dir, \"kept.txt\"), \"utf8\") };\n\
    });\n\
    m.run();\n";

const LUA: &str = "local L = require(\"limen\")\n\
    local m = L.Module(\"NAME\", { \"CAPABILITY\" })\n\
    m:method(\"keep\", function(params, host)\n\
    \x20 local dir = host:data_dir()\n\
    \x20 local f = assert(io.open(dir .. \"/kept.txt\", \"w\"))\n\
    \x20 f:write(params.value)\n\
    \x20 f:close()\n\
    \x20 return { data = dir }\n\
    end)\n\
    m:method(\"kept\", function(params, host)\n\
    \x20 local dir = host:data_dir()\n\
    \x20 local f = assert(io.open(dir .. \"/kept.txt\", \"r\"))\n\
    \x20 local value = f:read(\"*a\")\n\
    \x20 f:close()\n\
    \x20 return { data = dir, value = value }\n\
    end)\n\
    m:run()\n";

fn module(dir: &Path, name: &str, capability: &str, language: &str) -> PathBuf {
    let (entry, source) = match language {
        "js" => ("main.js", JS),
        _ => ("main.lua", LUA),
    };
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(
        dir.join("limen.toml"),
        format!(
            "[module]\nname = \"{name}\"\nversion = \"1.0.0\"\nlanguage = \"{language}\"\n\
             entry = \"{entry}\"\n\n[provides]\ncapabilities = [\"{capability}\"]\n"
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join(entry),
        source
            .replace("NAME", name)
            .replace("CAPABILITY", capability),
    )
    .unwrap();
    dir.to_path_buf()
}

#[test]
fn a_javascript_and_a_lua_module_are_given_the_folder_python_is() {
    let home = std::env::temp_dir().join(format!("limen-host-sdk-home-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    // This test binary's alone: the data folders are under Limen's home.
    unsafe { std::env::set_var("LIMEN_HOME", &home) };

    // The team's module and an organization's of the same name, in each
    // language there is an interpreter for.
    let mut modules = Vec::new();
    let mut checked = Vec::new();
    for (language, interpreter) in [("js", "node"), ("lua", "lua")] {
        if !on_path(interpreter) {
            eprintln!("not checked: there is no {interpreter} on this machine");
            continue;
        }
        let name = format!("keeper-{language}");
        modules.push((
            module(
                &home.join(format!("modules/barracuda/{name}/1.0.0")),
                &name,
                &format!("keeper.{language}"),
                language,
            ),
            None,
        ));
        modules.push((
            module(
                &home.join(format!("modules/org1/{name}/1.0.0")),
                &name,
                &format!("keeper.{language}.org1"),
                language,
            ),
            Some("org1".to_string()),
        ));
        checked.push(language);
    }
    if modules.is_empty() {
        return;
    }
    let mut host = Host::load_of(&modules).unwrap();
    host.set_logger(Arc::new(|_: &str| {}));
    host.start().unwrap();
    assert!(
        host.missing_runtimes().is_empty() && host.failed_modules().is_empty(),
        "{:?}",
        host.failed_modules()
    );

    for language in checked {
        let name = format!("keeper-{language}");
        let teams = home.join("state/modules").join(&name);
        let org1 = home.join("state/organizations/org1").join(&name);
        // Nothing is there until it is asked for.
        assert!(!teams.exists() && !org1.exists(), "{language}");
        for (capability, value, folder) in [
            (format!("keeper.{language}"), "the team's", &teams),
            (format!("keeper.{language}.org1"), "org1's", &org1),
        ] {
            let said = host
                .invoke(&capability, "keep", json!({ "value": value }))
                .unwrap();
            assert_eq!(
                said["data"].as_str().map(PathBuf::from).as_ref(),
                Some(folder),
                "{capability}"
            );
            assert!(folder.is_dir(), "{capability}: made when asked for");
            // The module wrote in it, and finds it again.
            assert_eq!(
                std::fs::read_to_string(folder.join("kept.txt")).unwrap(),
                value,
                "{capability}"
            );
            let said = host.invoke(&capability, "kept", json!({})).unwrap();
            assert_eq!(said["value"], json!(value), "{capability}");
            assert_eq!(
                said["data"].as_str().map(PathBuf::from).as_ref(),
                Some(folder),
                "{capability}"
            );
        }
        // Outside the module's own directory, which an update replaces whole.
        for folder in [&teams, &org1] {
            assert!(!folder.starts_with(home.join("modules")), "{language}");
        }
    }
    drop(host);
    let _ = std::fs::remove_dir_all(&home);
}
