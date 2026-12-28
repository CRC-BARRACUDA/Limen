//! Access that ended, as the window says it: the mark on a module that
//! runs and is not updated.

use limen_gui::app::not_updated_said;
use limen_gui::i18n;
use limen_registry::NotUpdated;

/// Each of the three ways has words of its own, in both languages, and
/// none of them says the module was revoked or does not work.
#[test]
fn the_mark_says_which_way_access_ended() {
    let all = [
        NotUpdated::SignedOut,
        NotUpdated::NoAccess,
        NotUpdated::Withdrawn,
    ];
    i18n::set_locale(i18n::Lang::En);
    let en: Vec<(String, String)> = all.into_iter().map(not_updated_said).collect();
    assert_eq!(en[0].0, "Not updated");
    assert_eq!(
        en[0].1,
        "Sign in to check for updates. The module works as it is."
    );
    assert!(
        en[1]
            .1
            .starts_with("You no longer have access to the workspace")
    );
    assert!(
        en[2]
            .1
            .starts_with("No longer available to you; not updated.")
    );
    i18n::set_locale(i18n::Lang::Uk);
    let uk: Vec<(String, String)> = all.into_iter().map(not_updated_said).collect();
    i18n::set_locale(i18n::Lang::En);
    for (i, ((mark, why), (mark_uk, why_uk))) in en.iter().zip(&uk).enumerate() {
        for said in [mark, why, mark_uk, why_uk] {
            assert!(!said.contains("module.") && !said.is_empty(), "{said}");
            assert!(!said.to_lowercase().contains("revoked"), "{said}");
        }
        assert_ne!(mark, mark_uk);
        assert_ne!(why, why_uk);
        // Three different things are said.
        assert!(en.iter().skip(i + 1).all(|(_, other)| other != why));
    }
}
