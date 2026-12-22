//! What the module manager is told when the website gives nothing: why, and
//! the list it gave last.
//!
//! One test, in a file of its own: it points `LIMEN_HOME` somewhere else for
//! the whole process.

use std::time::Duration;

use limen_gui::worker::{Command, Event, NoAnswer, Worker};

/// The registry's stand-in for the website.
#[path = "../../limen-registry/tests/support/mod.rs"]
mod support;
use support::{Reply, site};

const LIST: &str = "/site/api/v1/modules";

/// The next event that `want` accepts; everything before it is let go.
fn wait<T>(worker: &Worker, mut want: impl FnMut(Event) -> Option<T>) -> T {
    loop {
        let evt = worker
            .rx
            .recv_timeout(Duration::from_secs(60))
            .expect("the worker answers");
        if let Event::Fatal(e) = &evt {
            panic!("the engine stopped: {e}");
        }
        if let Some(found) = want(evt) {
            return found;
        }
    }
}

/// What one asking for the list brought: the modules of a fresh answer, the
/// modules of the remembered one, and how it ended.
fn listed(worker: &Worker) -> (Vec<String>, Option<Vec<String>>, Result<(), NoAnswer>) {
    worker.send(Command::ListRemote);
    let (mut fresh, mut old) = (Vec::new(), None);
    let end = wait(worker, |e| match e {
        Event::RemoteFound(m) => {
            fresh.push(m.name);
            None
        }
        Event::RemoteRemembered(all) => {
            old = Some(all.into_iter().map(|m| m.name).collect());
            None
        }
        Event::RemoteDone(end) => Some(end),
        _ => None,
    });
    (fresh, old, end)
}

#[test]
fn a_website_that_is_away_is_said_so_with_the_list_it_gave_last() {
    let home = std::env::temp_dir().join(format!("limen-website-down-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(home.join("modules")).unwrap();
    // The only test in this binary, so nothing else reads it meanwhile.
    unsafe { std::env::set_var("LIMEN_HOME", &home) };
    limen_registry::set_registry_cache_dir(home.clone());

    let (_held, web) = site();
    web.catalogue(&[
        ("alpha", "CRC-BARRACUDA/limen-alpha", "1.0.0"),
        ("beta", "CRC-BARRACUDA/limen-beta", "2.0.0"),
    ]);
    let worker = Worker::spawn_bare(vec![home.join("modules")]);
    wait(&worker, |e| matches!(e, Event::Ready(_)).then_some(()));

    // It answers: the list, and nothing called old.
    let (fresh, old, end) = listed(&worker);
    assert_eq!(
        (fresh, old, end),
        (vec!["alpha".into(), "beta".into()], None, Ok(()))
    );

    // It is away: said as that, with the list as it was last given.
    web.put(LIST, 503, r#"{"error":"registry_unavailable"}"#);
    let (fresh, old, end) = listed(&worker);
    assert!(fresh.is_empty());
    assert_eq!(old, Some(vec!["alpha".to_string(), "beta".to_string()]));
    assert!(matches!(end, Err(NoAnswer::Unavailable(_))), "{end:?}");

    // An install meanwhile: not a failure of the module, the website away.
    // Nothing is installed, and what was asked is the website alone.
    web.put(
        "/site/api/v1/modules/barracuda/alpha/versions/latest",
        503,
        r#"{"error":"registry_unavailable"}"#,
    );
    worker.send(Command::AddModule {
        name: "alpha".into(),
        accept_unsigned: false,
    });
    let (name, update, why) = wait(&worker, |e| match e {
        Event::WebsiteDown { name, update, why } => Some((name, update, why)),
        Event::Status(status) => panic!("said only as a failure: {status}"),
        _ => None,
    });
    assert_eq!((name.as_str(), update), ("alpha", false));
    assert!(matches!(why, NoAnswer::Unavailable(_)), "{why:?}");
    let status = wait(&worker, |e| match e {
        Event::Status(status) => Some(status),
        _ => None,
    });
    assert!(status.starts_with("install failed"), "{status}");
    assert!(!home.join("modules").join("alpha").exists());

    // "Too many requests" is its own answer. (No waiting: it says zero.)
    web.say(LIST, vec![Reply::new(429, "{}").header("Retry-After", "0")]);
    let (_, old, end) = listed(&worker);
    assert_eq!(end, Err(NoAnswer::Busy));
    assert_eq!(old.map(|all| all.len()), Some(2));

    // It answers again, with what it has now: the old list is not kept.
    web.catalogue(&[("gamma", "CRC-BARRACUDA/limen-gamma", "3.0.0")]);
    let (fresh, old, end) = listed(&worker);
    assert_eq!((fresh, old, end), (vec!["gamma".into()], None, Ok(())));

    let elsewhere: Vec<String> = web
        .asked("")
        .into_iter()
        .filter(|path| !path.starts_with("/site/api/v1"))
        .collect();
    assert_eq!(elsewhere, Vec::<String>::new());
    let _ = std::fs::remove_dir_all(&home);
}
