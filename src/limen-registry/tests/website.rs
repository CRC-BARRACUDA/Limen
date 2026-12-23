//! Asking the website: what it answers, and which failure each answer is.

mod support;

use std::time::{Duration, Instant};

use limen_registry::website::{self, Wait, WebError};
use support::{site, tmp, Reply};

const P: &str = "/site/api/v1";
/// The team, as an owner in an address.
const B: &str = "barracuda";
/// And as the website names it in an answer.
const TEAM: &str = r#"{"kind":"team","slug":"barracuda","name":"Barracuda"}"#;

fn missing(code: &str) -> Reply {
    Reply::new(404, format!(r#"{{"error":"{code}","error_description":"No such thing."}}"#))
}

fn version_of(name: &str, version: &str, sha256: &str) -> String {
    format!(
        r#"{{"name":"{name}","owner":{TEAM},"repo":"CRC-BARRACUDA/limen-{name}","version":"{version}","commit":"abc1234",
            "manifest_toml":"","manifest":{{}},"digest":"sha256:00","signature":"aGVsbG8=","signed_by":"X",
            "source":{{"url":"https://elsewhere.example/steal","size":5,"sha256":"{sha256}"}},
            "assets":[{{"os":"linux","arch":"x86_64","filename":"{name}-linux-x86_64.so",
                        "url":"https://elsewhere.example/steal","size":3,"sha256":"{sha256}","signature":"aGVsbG8="}}],
            "published_at":"2026-12-20T10:18:29Z"}}"#
    )
}

/// sha256 of `hello`.
const HELLO: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";

#[test]
fn the_catalogue_is_read_and_asked_again_with_its_etag() {
    let (_held, web) = site();
    limen_registry::set_registry_cache_dir(tmp("cache"));
    let body = r#"{"modules":[{"name":"probe","repo":"CRC-BARRACUDA/limen-probe","version":"1.0.0",
        "language":"native","abi":"native","os":[],"tags":["test"],"capabilities":["probe.run"],
        "locales":{"en":{"title":"Probe","description":"Probes."},"uk":{"title":"Зонд"}},
        "platforms":[{"os":"linux","arch":"x86_64"}],"published_at":"2026-12-20T10:18:29Z","new_field":1}]}"#;
    web.say(&format!("{P}/modules"), vec![Reply::new(200, body).header("ETag", "\"v1\"")]);

    let listed = website::catalogue(Wait::Yes).unwrap();
    assert_eq!(listed.len(), 1);
    let probe = &listed[0];
    assert_eq!((probe.name.as_str(), probe.repo.as_str(), probe.version.as_str()), ("probe", "CRC-BARRACUDA/limen-probe", "1.0.0"));
    assert_eq!(probe.locales["uk"].title.as_deref(), Some("Зонд"));
    assert_eq!(probe.locales["uk"].description, None);
    assert_eq!(probe.platforms[0].arch, "x86_64");

    // Again: the server is told what is held, says "unchanged", and the same
    // list comes back from what was kept.
    assert_eq!(website::catalogue(Wait::Yes).unwrap(), listed);
    let requests = web.requests(&format!("{P}/modules"));
    assert!(requests.last().unwrap().contains("If-None-Match: \"v1\""), "{requests:?}");
    // Nobody is signed in to anything here: no request says who asks.
    assert!(!requests.last().unwrap().to_lowercase().contains("authorization"));
}

#[test]
fn what_does_not_exist_is_told_from_what_is_not_a_registry() {
    let (_held, web) = site();
    // The registry's own "no": not a reason to go anywhere else.
    for code in ["module_not_found", "version_not_found", "asset_not_found", "release_not_found"] {
        web.say(&format!("{P}/modules/barracuda/gone"), vec![missing(code)]);
        let err = website::module(B, "gone", Wait::Yes).unwrap_err();
        assert!(matches!(&err, WebError::Missing { code: c, .. } if c == code), "{err:?}");
    }
    // A site with no registry — production, until this one is deployed.
    web.say(&format!("{P}/modules/barracuda/early"), vec![Reply::new(404, r#"{"error":"not_found","error_description":"Not found."}"#)]);
    assert!(matches!(website::module(B, "early", Wait::Yes), Err(WebError::Unavailable(_))));
    // A 404 that is no error of ours at all.
    web.say(&format!("{P}/modules/barracuda/page"), vec![Reply::new(404, "<html>nginx</html>")]);
    assert!(matches!(website::module(B, "page", Wait::Yes), Err(WebError::Unavailable(_))));
    // A captive portal: 200, and a page.
    web.say(&format!("{P}/modules/barracuda/portal"), vec![Reply::new(200, "<html>Sign in to the Wi-Fi</html>")]);
    assert!(matches!(website::module(B, "portal", Wait::Yes), Err(WebError::Unavailable(_))));
    // The website in trouble, in its own words and in anybody's.
    for (name, reply) in [
        ("down", Reply::new(503, r#"{"error":"registry_unavailable","error_description":"Later."}"#)),
        ("store", Reply::new(503, r#"{"error":"storage_unavailable"}"#)),
        ("broke", Reply::new(500, "oops")),
        ("gate", Reply::new(502, "<html>Bad Gateway</html>")),
    ] {
        web.say(&format!("{P}/modules/barracuda/{name}"), vec![reply]);
        assert!(matches!(website::module(B, name, Wait::Yes), Err(WebError::Unavailable(_))), "{name}");
    }
    // Nobody there at all.
    limen_registry::set_website(Some("http://127.0.0.1:9/api/v1".into()));
    assert!(matches!(website::module(B, "anything", Wait::Yes), Err(WebError::Unavailable(_))));
    // Turned off: as good as not there.
    limen_registry::set_website(None);
    assert!(matches!(website::catalogue(Wait::Yes), Err(WebError::Unavailable(_))));
}

#[test]
fn too_many_requests_is_waited_out_once_and_only_so_long() {
    let (_held, web) = site();
    let ok = format!(r#"{{"name":"m","owner":{TEAM},"repo":"CRC-BARRACUDA/limen-m","latest":"1.0.0","versions":[]}}"#);
    let ok = ok.as_str();
    let busy = |seconds: &str| Reply::new(429, r#"{"error":"rate_limited"}"#).header("Retry-After", seconds);

    // A short wait: waited, asked once more, answered.
    web.say(&format!("{P}/modules/barracuda/short"), vec![busy("1"), Reply::new(200, ok.replace("\"m\"", "\"short\""))]);
    let started = Instant::now();
    assert_eq!(website::module(B, "short", Wait::Yes).unwrap().latest.as_deref(), Some("1.0.0"));
    assert!(started.elapsed() >= Duration::from_secs(1), "it did wait");
    assert_eq!(web.asked(&format!("{P}/modules/barracuda/short")).len(), 2);

    // Still busy after the wait: stop. One retry, not a loop.
    web.say(&format!("{P}/modules/barracuda/twice"), vec![busy("1")]);
    assert_eq!(website::module(B, "twice", Wait::Yes), Err(WebError::Busy));
    assert_eq!(web.asked(&format!("{P}/modules/barracuda/twice")).len(), 2);

    // Asked to wait too long, not told how long, or told something unreadable:
    // stop at once.
    for (name, reply) in [
        ("long", busy("121")),
        ("silent", Reply::new(429, r#"{"error":"rate_limited"}"#)),
        ("dated", busy("Wed, 21 Oct 2026 07:28:00 GMT")),
    ] {
        web.say(&format!("{P}/modules/barracuda/{name}"), vec![reply]);
        let started = Instant::now();
        assert_eq!(website::module(B, name, Wait::Yes), Err(WebError::Busy), "{name}");
        assert!(started.elapsed() < Duration::from_secs(1), "{name}: no waiting");
        assert_eq!(web.asked(&format!("{P}/modules/barracuda/{name}")).len(), 1, "{name}");
    }

    // The background check does not wait at all.
    web.say(&format!("{P}/modules/barracuda/quiet"), vec![busy("1"), Reply::new(200, ok)]);
    let started = Instant::now();
    assert_eq!(website::module(B, "quiet", Wait::No), Err(WebError::Busy));
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(web.asked(&format!("{P}/modules/barracuda/quiet")).len(), 1);
}

#[test]
fn a_version_is_the_one_asked_for_and_its_files_come_from_the_website_itself() {
    let (_held, web) = site();
    web.put(&format!("{P}/modules/barracuda/probe/versions/latest"), 200, version_of("probe", "1.0.0", HELLO));
    web.put(&format!("{P}/modules/barracuda/probe/versions/1.0.0/source"), 200, "hello");
    web.put(&format!("{P}/modules/barracuda/probe/versions/1.0.0/assets/probe-linux-x86_64.so"), 200, "hello");

    let v = website::version(B, "probe", "latest", Wait::Yes).unwrap();
    assert_eq!((v.version.as_str(), v.commit.as_str()), ("1.0.0", "abc1234"));
    assert_eq!(v.statement_signature().as_deref(), Some(&b"hello"[..]));
    assert_eq!(v.assets[0].file_signature().as_deref(), Some(&b"hello"[..]));

    // The files are asked for where this client knows them to be: the
    // addresses in the answer are not followed.
    let dir = tmp("files");
    website::source(&v, &dir.join("source.tar.gz")).unwrap();
    website::asset(&v, &v.assets[0], &dir.join("lib.so")).unwrap();
    assert_eq!(std::fs::read(dir.join("source.tar.gz")).unwrap(), b"hello");
    assert_eq!(std::fs::read(dir.join("lib.so")).unwrap(), b"hello");

    // A download that is not the file it was said to be is not kept.
    web.put(&format!("{P}/modules/barracuda/probe/versions/1.0.0/source"), 200, "HELLO");
    assert!(matches!(website::source(&v, &dir.join("other.tar.gz")), Err(WebError::Unavailable(_))));
    assert!(!dir.join("other.tar.gz").exists());
    // A file the registry does not have: its "no", and no file of the error.
    web.say(&format!("{P}/modules/barracuda/probe/versions/1.0.0/source"), vec![missing("asset_not_found")]);
    assert!(matches!(website::source(&v, &dir.join("none.tar.gz")), Err(WebError::Missing { .. })));
    assert!(!dir.join("none.tar.gz").exists());

    // Another module, or another version, than the one asked for: no answer.
    web.put(&format!("{P}/modules/barracuda/wanted/versions/latest"), 200, version_of("other", "1.0.0", HELLO));
    assert!(matches!(website::version(B, "wanted", "latest", Wait::Yes), Err(WebError::Unavailable(_))));
    web.put(&format!("{P}/modules/barracuda/wanted/versions/1.0.0"), 200, version_of("wanted", "0.9.0", HELLO));
    assert!(matches!(website::version(B, "wanted", "1.0.0", Wait::Yes), Err(WebError::Unavailable(_))));
    // A file name that is a path is not asked for.
    let mut sly = v.clone();
    sly.assets[0].filename = "../../../limen/releases/latest".into();
    assert!(matches!(website::asset(&sly, &sly.assets[0], &dir.join("sly")), Err(WebError::Missing { .. })));
    // Nor a module's name that is one.
    assert!(matches!(website::module(B, "../limen", Wait::Yes), Err(WebError::Missing { .. })));
}

#[test]
fn the_module_list_is_the_catalogue_as_this_machine_can_use_it() {
    let (_held, web) = site();
    // Its own: what was read last is kept there, and is asked for below.
    // Without it the test went by whichever test had run before it.
    limen_registry::set_registry_cache_dir(tmp("cache-list"));
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
    let other_os = if os == "windows" { "linux" } else { "windows" };
    let entry = |name: &str, rest: &str| {
        format!(
            r#"{{"name":"{name}","owner":{{"kind":"team"}},"repo":"CRC-BARRACUDA/limen-{name}","version":"1.2.0",{rest}}}"#
        )
    };
    let body = format!(
        r#"{{"modules":[{},{},{},{},{}]}}"#,
        entry("zeta", r#""language":"python","tags":["t"],"capabilities":["z.run"],
            "locales":{"en":{"title":"Zeta","description":"In English."},"uk":{"title":"Зета"}}"#),
        entry("here", &format!(r#""language":"native","abi":"native","platforms":[{{"os":"{os}","arch":"{arch}"}}]"#)),
        entry("elsewhere", &format!(r#""language":"native","abi":"native","platforms":[{{"os":"{other_os}","arch":"{arch}"}}]"#)),
        entry("unbuilt", r#""language":"native","abi":"native","platforms":[]"#),
        entry("foreign", &format!(r#""language":"python","os":["{other_os}"]"#)),
    );
    web.put(&format!("{P}/modules"), 200, body);

    limen_proto::locale::set("uk");
    let listed = limen_registry::list_modules(Wait::Yes);
    limen_proto::locale::set("en");
    let listed = listed.unwrap();
    let names: Vec<&str> = listed.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, ["here", "zeta"], "sorted, and only what runs here");

    let zeta = &listed[1];
    assert_eq!(zeta.title.as_deref(), Some("Зета"), "in the language of the screen");
    assert_eq!(zeta.description.as_deref(), Some("In English."), "and in English where it has no words");
    assert_eq!(zeta.repo, "CRC-BARRACUDA/limen-zeta");
    assert_eq!(zeta.version.as_deref(), Some("1.2.0"));
    assert_eq!(zeta.url, "https://github.com/CRC-BARRACUDA/limen-zeta");
    assert_eq!((zeta.capabilities.as_slice(), zeta.tags.as_slice()), (&["z.run".to_string()][..], &["t".to_string()][..]));

    // Busy and down are the website's answers, and there is no other list:
    // what was read last is still there to show.
    web.say(&format!("{P}/modules"), vec![Reply::new(429, "{}")]);
    assert_eq!(
        limen_registry::list_modules(Wait::No).unwrap_err(),
        WebError::Busy
    );
    web.say(
        &format!("{P}/modules"),
        vec![Reply::new(503, r#"{"error":"registry_unavailable"}"#)],
    );
    assert!(
        matches!(limen_registry::list_modules(Wait::Yes), Err(WebError::Unavailable(why)) if why.contains("registry_unavailable"))
    );
    let kept: Vec<String> = limen_registry::remembered_modules()
        .into_iter()
        .map(|m| m.name)
        .collect();
    assert_eq!(kept, ["here", "zeta"]);
    assert!(
        web.asked("").iter().all(|path| path.starts_with(P)),
        "{:?}",
        web.asked("")
    );
}

#[test]
fn the_catalogue_is_read_as_the_website_writes_it_now() {
    use limen_registry::website::Owner;
    let (_held, web) = site();
    limen_registry::set_registry_cache_dir(tmp("cache-owners"));
    // As the website builds it: `repo` left out where there is none, an
    // owner and a visibility on every entry.
    let body = r#"{"modules":[
        {"name":"probe","owner":{"kind":"team"},"repo":"CRC-BARRACUDA/limen-probe","version":"1.0.0",
         "visibility":"public","language":"python","abi":"rpc","os":[],"tags":[],"capabilities":[],
         "locales":{},"platforms":[],"published_at":"2026-12-20T10:18:29Z"},
        {"name":"bare","owner":{"kind":"team"},"version":"0.1.0","visibility":"public","language":"python"},
        {"name":"scan","owner":{"kind":"workspace","id":"6f1c2a9e-0000-4000-8000-000000000001",
         "slug":"org1","name":"Organization One"},"version":"2.0.0","visibility":"public","language":"python"},
        {"name":"gone","owner":{"kind":"workspace","id":"6f1c2a9e-0000-4000-8000-000000000002",
         "slug":"org2","name":"Two","gone":true},"version":"1.0.0","visibility":"private","language":"python"},
        {"name":"later","owner":{"kind":"federation","id":"x"},"version":"1.0.0","language":"python"},
        {"name":"nobody","version":"1.0.0","language":"python"},
        {"name":"broken","owner":{"kind":"team"},"version":7},
        "not an entry at all"
    ]}"#;
    web.say(
        &format!("{P}/modules"),
        vec![Reply::new(200, body).header("ETag", "\"owners\"")],
    );

    // One entry that cannot be read costs that entry, not the catalogue.
    let all = website::catalogue(Wait::Yes).unwrap();
    let names: Vec<&str> = all.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(
        names,
        ["probe", "bare", "scan", "gone", "later", "nobody"]
    );
    assert_eq!(
        (all[1].repo.as_str(), all[1].visibility.as_str()),
        ("", "public")
    );
    assert!(all[0].owner.is_team());
    assert_eq!(
        all[2].owner,
        Owner::Workspace {
            id: "6f1c2a9e-0000-4000-8000-000000000001".into(),
            slug: "org1".into(),
            name: "Organization One".into(),
            gone: false
        }
    );
    assert!(matches!(&all[3].owner, Owner::Workspace { gone: true, .. }));
    assert_eq!(all[3].visibility, "private");
    assert_eq!(all[4].owner, Owner::Unknown("federation".into()));
    assert_eq!(
        all[5].owner,
        Owner::Unknown(String::new()),
        "no owner said: nobody's that is known here"
    );

    // What is shown and installed until Limen knows about organizations:
    // the team's, with a repository or without.
    let shown = |listed: Vec<website::CatalogueEntry>| {
        listed.into_iter().map(|m| m.name).collect::<Vec<_>>()
    };
    assert_eq!(
        shown(website::team_modules(Wait::Yes).unwrap()),
        ["probe", "bare"]
    );
    assert_eq!(
        shown(website::remembered_team_modules()),
        ["probe", "bare"],
        "from what was kept, the same"
    );
    let cards = limen_registry::list_modules(Wait::Yes).unwrap();
    let cards: Vec<(&str, &str, &str)> = cards
        .iter()
        .map(|m| (m.name.as_str(), m.repo.as_str(), m.url.as_str()))
        .collect();
    assert_eq!(
        cards,
        [
            ("bare", "", ""),
            (
                "probe",
                "CRC-BARRACUDA/limen-probe",
                "https://github.com/CRC-BARRACUDA/limen-probe",
            )
        ]
    );

    // A module and a version say whose they are too, and need no repository.
    web.put(
        &format!("{P}/modules/org1/scan"),
        200,
        r#"{"name":"scan","owner":{"kind":"workspace","id":"w1","slug":"org1","name":"One"},"repo":"",
            "latest":"2.0.0","versions":[{"version":"2.0.0","visibility":"public","platforms":[],"published_at":""}]}"#,
    );
    let module = website::module("org1", "scan", Wait::Yes).unwrap();
    assert_eq!(
        (module.repo.as_str(), module.latest.as_deref()),
        ("", Some("2.0.0"))
    );
    assert!(matches!(module.owner, Owner::Workspace { .. }));
    web.put(
        &format!("{P}/modules/org1/scan/versions/2.0.0"),
        200,
        r#"{"name":"scan","owner":{"kind":"workspace","id":"w1","slug":"org1","name":"One"},"version":"2.0.0",
            "visibility":"public","manifest_toml":"","manifest":{},"digest":"sha256:00","signature":null,
            "signed_by":"","source":{"url":"x","size":1,"sha256":"00"},"assets":[],"published_at":""}"#,
    );
    let version = website::version("org1", "scan", "2.0.0", Wait::Yes).unwrap();
    assert_eq!(
        (version.repo.as_str(), version.signature.as_deref()),
        ("", None)
    );
    assert_eq!(
        website::needs_newer_limen("scan", &version.owner).as_deref(),
        Some("scan is published by the organization One: installing it needs a newer Limen")
    );
    assert_eq!(website::needs_newer_limen("probe", &Owner::Team), None);
}

/// A module is asked for by its owner and its name, and the answer has to
/// be of that owner's module: the team's address answered with another
/// owner's module is not the team's module.
#[test]
fn a_module_is_asked_for_by_owner_and_name_and_answered_as_that() {
    let (_held, web) = site();
    let of = |owner: &str| {
        format!(
            r#"{{"name":"sysinfo","owner":{owner},"version":"1.0.0","limen":">=1.0.0",
                "source":{{"size":1,"sha256":"00"}},"assets":[]}}"#
        )
    };
    let org = r#"{"kind":"workspace","id":"w1","slug":"org1","name":"One"}"#;
    web.put(
        &format!("{P}/modules/barracuda/sysinfo/versions/1.0.0"),
        200,
        of(TEAM),
    );
    web.put(
        &format!("{P}/modules/org1/sysinfo/versions/1.0.0"),
        200,
        of(org),
    );
    let teams = website::version(B, "sysinfo", "1.0.0", Wait::Yes).unwrap();
    assert!(teams.owner.is_team());
    assert_eq!(teams.owner.slug(), Some("barracuda"));
    assert_eq!(teams.limen.as_deref(), Some(">=1.0.0"));
    let theirs = website::version("org1", "sysinfo", "1.0.0", Wait::Yes).unwrap();
    assert_eq!(theirs.owner.slug(), Some("org1"));

    // The answers the other way round: neither is taken.
    web.put(
        &format!("{P}/modules/barracuda/sysinfo/versions/1.0.0"),
        200,
        of(org),
    );
    web.put(
        &format!("{P}/modules/org1/sysinfo/versions/1.0.0"),
        200,
        of(TEAM),
    );
    for owner in [B, "org1"] {
        let err = website::version(owner, "sysinfo", "1.0.0", Wait::Yes).unwrap_err();
        assert!(
            matches!(&err, WebError::Unavailable(why) if why.contains("answered with")),
            "{err}"
        );
    }
    // A workspace that calls itself the team, or one of Limen's own
    // directories, is no owner at all.
    for slug in ["barracuda", "local", "github", "limen"] {
        let fake =
            format!(r#"{{"kind":"workspace","id":"w9","slug":"{slug}","name":"Barracuda"}}"#);
        web.put(
            &format!("{P}/modules/{slug}/sysinfo/versions/1.0.0"),
            200,
            of(&fake),
        );
        let err = website::version(slug, "sysinfo", "1.0.0", Wait::Yes).unwrap_err();
        assert!(matches!(err, WebError::Unavailable(_)), "{slug}: {err}");
    }
    // An owner or a name that is not one is not asked for at all.
    let asked = web.requests("").len();
    for (owner, name) in [("..", "sysinfo"), ("org1", ".."), ("a/b", "x"), ("", "x")] {
        assert!(website::version(owner, name, "1.0.0", Wait::Yes).is_err());
        assert!(website::module(owner, name, Wait::Yes).is_err());
    }
    assert_eq!(web.requests("").len(), asked);

    // The catalogue and a module's versions say which Limen each needs;
    // one that does not say needs none.
    web.put(
        &format!("{P}/modules/barracuda/sysinfo"),
        200,
        format!(
            r#"{{"name":"sysinfo","owner":{TEAM},"latest":"1.0.0",
                "versions":[{{"version":"1.0.0","limen":">=1.0.0"}},{{"version":"0.9.0"}}]}}"#
        ),
    );
    let module = website::module(B, "sysinfo", Wait::Yes).unwrap();
    let needs: Vec<Option<&str>> = module.versions.iter().map(|v| v.limen.as_deref()).collect();
    assert_eq!(needs, [Some(">=1.0.0"), None]);
    let listed: Vec<website::CatalogueEntry> = serde_json::from_str(&format!(
        r#"[{{"name":"a","owner":{TEAM},"version":"1.0.0","limen":">=1.2.0"}},
            {{"name":"b","owner":{TEAM},"version":"1.0.0"}}]"#
    ))
    .unwrap();
    assert_eq!(
        (listed[0].limen.as_deref(), listed[1].limen.as_deref()),
        (Some(">=1.2.0"), None)
    );
}
/// An open Limen asks once an hour, give or take a few minutes — so that
/// those started together do not ask together.
#[test]
fn the_next_check_is_an_hour_away_give_or_take() {
    let (least, most) = (Duration::from_secs(55 * 60), Duration::from_secs(65 * 60));
    assert_eq!(website::CHECK_EVERY, Duration::from_secs(3600));
    assert_eq!(website::next_check(0), least);
    assert_eq!(website::next_check(600), most);
    assert_eq!(website::next_check(601), least, "and round again");
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..200 {
        let wait = website::next_check(website::random());
        assert!(wait >= least && wait <= most, "{wait:?}");
        seen.insert(wait);
    }
    assert!(
        seen.len() > 20,
        "not the same wait every time: {}",
        seen.len()
    );
}

/// The hourly check costs the website nothing when nothing changed: Limen's
/// newest release is asked for with the `ETag` of the last answer, as the
/// catalogue is, and "unchanged" is read from what was kept.
#[test]
fn limens_newest_release_is_asked_with_its_etag() {
    let (_held, web) = site();
    limen_registry::set_registry_cache_dir(tmp("cache-release"));
    let latest = format!("{P}/limen/releases/latest");
    let release =
        |version: &str| format!(r#"{{"version":"{version}","notes":"New.","assets":[]}}"#);
    web.say(
        &latest,
        vec![Reply::new(200, release("9.1.0")).header("ETag", "\"r1\"")],
    );
    let first = website::limen_release("latest", Wait::No).unwrap();
    assert_eq!(first.version, "9.1.0");
    assert!(
        !web.requests(&latest)
            .last()
            .unwrap()
            .contains("If-None-Match"),
        "nothing was held the first time"
    );

    // Again: told what is held, answered "unchanged", read from what was kept.
    let again = website::limen_release("latest", Wait::No).unwrap();
    assert_eq!(again, first);
    assert!(
        web.requests(&latest)
            .last()
            .unwrap()
            .contains("If-None-Match: \"r1\"")
    );

    // A new release: a new answer, kept in its turn.
    web.say(
        &latest,
        vec![Reply::new(200, release("9.2.0")).header("ETag", "\"r2\"")],
    );
    assert_eq!(
        website::limen_release("latest", Wait::No).unwrap().version,
        "9.2.0"
    );
    assert_eq!(
        website::limen_release("latest", Wait::No).unwrap().version,
        "9.2.0"
    );
    assert!(
        web.requests(&latest)
            .last()
            .unwrap()
            .contains("If-None-Match: \"r2\"")
    );

    // A release asked for by its version is that one, asked plainly.
    let one = format!("{P}/limen/releases/9.1.0");
    web.put(&one, 200, release("9.1.0"));
    website::limen_release("9.1.0", Wait::No).unwrap();
    assert!(!web.requests(&one).last().unwrap().contains("If-None-Match"));
}

/// Between two checks, what is installed here may change — and which
/// modules have an update is then worked out from the catalogue as it was
/// last read, with no request.
#[test]
fn updates_between_checks_are_read_from_the_catalogue_as_last_read() {
    let (_held, web) = site();
    limen_registry::set_registry_cache_dir(tmp("cache-known"));
    let mine = |version: &str| vec![("kn-probe".to_string(), String::new(), version.to_string())];
    // Never read: nothing to go by, which is not "no updates".
    assert_eq!(limen_registry::known_updates(&mine("1.0.0")), None);

    web.put(
        &format!("{P}/modules"),
        200,
        r#"{"modules":[{"name":"kn-probe","owner":{"kind":"team"},"version":"1.2.0","language":"python"}]}"#,
    );
    // The check: asked, and kept.
    let asked = limen_registry::available_updates(&mine("1.0.0")).unwrap();
    assert_eq!(asked["kn-probe"], "1.2.0");
    let requests = web.asked(&format!("{P}/modules")).len();

    // The website's catalogue moves on, and is not asked: what was read
    // last is what is known.
    web.put(
        &format!("{P}/modules"),
        200,
        r#"{"modules":[{"name":"kn-probe","owner":{"kind":"team"},"version":"2.0.0","language":"python"}]}"#,
    );
    assert_eq!(
        limen_registry::known_updates(&mine("1.0.0")).unwrap()["kn-probe"],
        "1.2.0"
    );
    // The module updated here: no update left to offer.
    assert!(
        limen_registry::known_updates(&mine("1.2.0"))
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        web.asked(&format!("{P}/modules")).len(),
        requests,
        "no request was made for it"
    );
}
