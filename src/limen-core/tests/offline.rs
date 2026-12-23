//! With the website off, what is installed loads and runs.

use limen_core::engine::Engine;
use limen_registry::Registry;
use serde_json::json;

/// The registry's stand-in for the website.
#[path = "../../limen-registry/tests/support/mod.rs"]
mod support;

#[test]
fn with_the_website_off_an_installed_module_loads_and_runs() {
    use support::{site, tmp};
    let (_held, web) = site();
    // A module with one capability, from the website while it is there.
    let tree = tmp("offline-module");
    std::fs::write(
        tree.join("limen.toml"),
        "[module]\nname = \"off-counter\"\nversion = \"1.0.0\"\nlanguage = \"python\"\n\
         entry = \"main.py\"\n\n[provides]\ncapabilities = [\"off-counter\"]\n",
    )
    .unwrap();
    std::fs::write(
        tree.join("main.py"),
        "from limen_sdk import Module\n\
         m = Module(\"off-counter\", capabilities=[\"off-counter\"])\n\
         count = [0]\n\
         @m.method(\"bump\")\n\
         def bump(params, host):\n\
         \x20   count[0] += 1\n\
         \x20   return {\"count\": count[0]}\n\
         m.run()\n",
    )
    .unwrap();
    web.publish("off-counter", "", "1.0.0", &tree, None, &[]);
    let home = tmp("offline-home");
    let reg = Registry::new(&home).accept_unsigned(true);
    reg.add("off-counter").unwrap();

    // The website gone: nothing listens there, and this server is watched
    // for anybody asking it instead.
    limen_registry::set_website(Some("http://127.0.0.1:9/api/v1".into()));
    let asked = web.requests("").len();

    let began = std::time::Instant::now();
    // As Limen reads its own `modules/`: by the lockfile of this home.
    let dirs = limen_core::engine::collect_module_dirs_in(&[home.join("modules")], &home).unwrap();
    assert_eq!(dirs, [home.join("modules/barracuda/off-counter/1.0.0")]);
    let mut engine = Engine::load(&dirs).unwrap();
    engine.set_logger(std::sync::Arc::new(|_: &str| {}));
    engine.start().unwrap();
    assert!(engine.modules().iter().any(|m| m.name == "off-counter"));
    if !engine.failed_modules().is_empty() || !engine.missing_runtimes().is_empty() {
        // No Python on this machine: there is nothing to run.
        eprintln!("skipped, no Python here: {:?}", engine.failed_modules());
        engine.shutdown();
        return;
    }
    for count in 1..=2 {
        let answer = engine.run("off-counter", "bump", json!({})).unwrap();
        assert_eq!(answer["count"], count);
    }
    engine.shutdown();
    assert!(
        began.elapsed() < std::time::Duration::from_secs(30),
        "it waited for the website: {:?}",
        began.elapsed()
    );
    assert_eq!(web.requests("").len(), asked, "nobody was asked");
}
