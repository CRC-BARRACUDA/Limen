//! `data_dir` means one thing in every SDK that is not compiled against the
//! host: the folder the host names, and nothing — `None`, `null`, `nil` —
//! where there is none: the host refused, or named no folder.
//!
//! Each SDK is run as a module would be, by its own interpreter, with this
//! test in the host's place on the other end of its pipes. A language whose
//! interpreter is not on this machine is not checked, and that is said.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{Value, json};

fn sdk(language: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../sdk")
        .join(language)
}

/// The first of `names` that is a program on the PATH.
fn on_path(names: &[&'static str]) -> Option<&'static str> {
    let path = std::env::var_os("PATH")?;
    names.iter().copied().find(|name| {
        std::env::split_paths(&path)
            .any(|dir| dir.join(name).is_file() || dir.join(format!("{name}.exe")).is_file())
    })
}

/// A module that says what `data_dir` gave it, and the host's end of it.
struct Module {
    child: Child,
    to: ChildStdin,
    from: BufReader<ChildStdout>,
    asked: usize,
}

impl Module {
    fn start(tag: &str, mut interpreter: Command, file: &str, source: &str) -> Module {
        let dir = std::env::temp_dir().join(format!("limen-host-sdk-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(file), source).unwrap();
        let mut child = interpreter
            .arg(dir.join(file))
            .current_dir(&dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let to = child.stdin.take().unwrap();
        let from = BufReader::new(child.stdout.take().unwrap());
        Module {
            child,
            to,
            from,
            asked: 0,
        }
    }

    fn say(&mut self, message: Value) {
        writeln!(self.to, "{message}").unwrap();
        self.to.flush().unwrap();
    }

    fn hear(&mut self) -> Value {
        loop {
            let mut line = String::new();
            let read = self.from.read_line(&mut line).unwrap();
            assert!(read > 0, "the module closed its end");
            if !line.trim().is_empty() {
                return serde_json::from_str(&line).expect("a line of JSON");
            }
        }
    }

    /// Call its `where`, answering what it asks for its folder with
    /// `answer` — a `result` or an `error`: what the method returned.
    fn asked_where(&mut self, id: u64, answer: &Value) -> Value {
        self.say(json!({
            "jsonrpc": "2.0", "id": id, "method": "invoke",
            "params": { "method": "where", "params": {} }
        }));
        loop {
            let message = self.hear();
            let Some(method) = message.get("method").and_then(Value::as_str) else {
                assert_eq!(message["id"], json!(id), "{message}");
                assert!(message.get("error").is_none_or(Value::is_null), "{message}");
                return message["result"].clone();
            };
            let mut reply = json!({ "jsonrpc": "2.0", "id": message["id"] });
            if method == "host.data_dir" {
                self.asked += 1;
                for (key, value) in answer.as_object().unwrap() {
                    reply[key] = value.clone();
                }
            } else {
                reply["result"] = Value::Null;
            }
            self.say(reply);
        }
    }

    fn stop(mut self) {
        self.say(json!({ "jsonrpc": "2.0", "id": 99, "method": "shutdown", "params": {} }));
        drop(self.to);
        let _ = self.child.wait();
    }
}

/// The folder the host names is what the module gets; a refusal, no answer
/// and an empty one are all "there is none" — and none of them stops the
/// module, which is asked again afterwards and answers.
fn means_what_it_does_in_python(mut module: Module, language: &str) {
    let folder = "/somewhere/Limen/state/modules/keeper";
    let none = json!({ "none": true });
    let steps = [
        (
            json!({ "error": { "code": -32600, "message": "no folder for this name" } }),
            None,
        ),
        (json!({ "result": folder }), Some(folder)),
        (json!({ "result": null }), None),
        (json!({ "result": "" }), None),
        (json!({ "result": folder }), Some(folder)),
    ];
    for (at, (answer, expected)) in steps.iter().enumerate() {
        let said = module.asked_where(at as u64 + 1, answer);
        match expected {
            Some(folder) => assert_eq!(
                said,
                json!({ "none": false, "dir": folder }),
                "{language}, answered {answer}"
            ),
            // `dir` is null, or not there at all: a language with no null
            // in its tables leaves it out.
            None => {
                assert_eq!(said["none"], none["none"], "{language}, answered {answer}");
                assert!(
                    said.get("dir").is_none_or(Value::is_null),
                    "{language}: {said}"
                );
            }
        }
    }
    assert_eq!(
        module.asked,
        steps.len(),
        "{language}: the host is asked each time"
    );
    module.stop();
}

#[test]
fn data_dir_in_the_javascript_sdk() {
    let Some(node) = on_path(&["node"]) else {
        eprintln!("not checked: there is no node on this machine");
        return;
    };
    let mut interpreter = Command::new(node);
    interpreter.env("NODE_PATH", sdk("js"));
    let module = Module::start(
        "js",
        interpreter,
        "main.js",
        "const { Module } = require(\"limen\");\n\
         const m = new Module(\"keeper\", [\"keeper\"]);\n\
         m.method(\"where\", (params, host) => {\n\
         \x20 const dir = host.dataDir();\n\
         \x20 return { none: dir === null, dir };\n\
         });\n\
         m.run();\n",
    );
    means_what_it_does_in_python(module, "JavaScript");
}

#[test]
fn data_dir_in_the_lua_sdk() {
    // LuaJIT reads the SDK as Lua does, where there is no Lua.
    let Some(lua) = on_path(&["lua", "lua5.4", "luajit"]) else {
        eprintln!("not checked: there is no lua on this machine");
        return;
    };
    let mut interpreter = Command::new(lua);
    interpreter.env("LUA_PATH", format!("{}/?.lua;;", sdk("lua").display()));
    let module = Module::start(
        "lua",
        interpreter,
        "main.lua",
        "local L = require(\"limen\")\n\
         local m = L.Module(\"keeper\", { \"keeper\" })\n\
         m:method(\"where\", function(params, host)\n\
         \x20 local dir = host:data_dir()\n\
         \x20 return { none = (dir == nil), dir = dir }\n\
         end)\n\
         m:run()\n",
    );
    means_what_it_does_in_python(module, "Lua");
}

/// The one the others are held to.
#[test]
fn data_dir_in_the_python_sdk() {
    let Some(python) = on_path(&["python3", "python"]) else {
        eprintln!("not checked: there is no python on this machine");
        return;
    };
    let mut interpreter = Command::new(python);
    interpreter
        .env("PYTHONPATH", sdk("python"))
        .env("PYTHONDONTWRITEBYTECODE", "1");
    let module = Module::start(
        "python",
        interpreter,
        "main.py",
        "from limen_sdk import Module\n\
         m = Module(\"keeper\", capabilities=[\"keeper\"])\n\
         @m.method(\"where\")\n\
         def where(params, host):\n\
         \x20   dir = host.data_dir()\n\
         \x20   return {\"none\": dir is None, \"dir\": dir}\n\
         m.run()\n",
    );
    means_what_it_does_in_python(module, "Python");
}
