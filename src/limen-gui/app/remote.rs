//! The list of modules there are to install, as the website's answers and
//! silences change it.

use std::collections::HashMap;

use limen_registry::RemoteModule;

use crate::worker::NoAnswer;

/// The list on the Modules page, and what is known of it: the app's own
/// fields, for as long as one answer is taken in.
pub(crate) struct Listing<'a> {
    pub modules: &'a mut Vec<RemoteModule>,
    /// When each card arrived, for its entrance.
    pub arrivals: &'a mut HashMap<String, f64>,
    /// The list is the one the website gave last, not one it gives now.
    pub old: &'a mut bool,
    /// Why the website gave nothing, while that is so.
    pub problem: &'a mut Option<NoAnswer>,
}

impl Listing<'_> {
    /// The website lists `module`, now.
    pub(crate) fn found(&mut self, module: RemoteModule, now: f64) {
        // It answers again: what it gave last makes way for what it gives.
        if std::mem::take(self.old) {
            self.modules.clear();
            self.arrivals.clear();
        }
        // Append, keep alphabetical, and stamp arrival for the entrance.
        if !self.modules.iter().any(|m| m.name == module.name) {
            self.arrivals.insert(module.name.clone(), now);
            self.modules.push(module);
            self.modules.sort_by(|a, b| a.name.cmp(&b.name));
        }
        *self.problem = None;
    }

    /// The website gave no list; `listed` is the one it gave last, as it
    /// was kept. Shown as old — and with none kept there is nothing to show.
    pub(crate) fn remembered(&mut self, listed: Vec<RemoteModule>) {
        // No entrance of their own: they were here before.
        self.arrivals.clear();
        *self.old = !listed.is_empty();
        *self.modules = listed;
    }

    /// The asking is over: answered, or why not.
    pub(crate) fn done(&mut self, result: Result<(), NoAnswer>) {
        match result {
            Ok(()) => {
                // An answer with no module in it is an answer too.
                if std::mem::take(self.old) {
                    self.modules.clear();
                    self.arrivals.clear();
                }
                *self.problem = None;
            }
            Err(why) => *self.problem = Some(why),
        }
    }

    /// An install or update found the website away: the list on the screen
    /// is from before that, and is not to be installed from.
    pub(crate) fn website_down(&mut self, why: NoAnswer) {
        *self.old = !self.modules.is_empty();
        *self.problem = Some(why);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn module(name: &str) -> RemoteModule {
        RemoteModule {
            name: name.into(),
            title: None,
            repo: String::new(),
            description: None,
            url: String::new(),
            version: Some("1.0.0".into()),
            capabilities: vec![],
            tags: vec![],
            needs_limen: None,
            ..Default::default()
        }
    }

    #[derive(Default)]
    struct State {
        modules: Vec<RemoteModule>,
        arrivals: HashMap<String, f64>,
        old: bool,
        problem: Option<NoAnswer>,
    }

    impl State {
        fn listing(&mut self) -> Listing<'_> {
            Listing {
                modules: &mut self.modules,
                arrivals: &mut self.arrivals,
                old: &mut self.old,
                problem: &mut self.problem,
            }
        }

        fn names(&self) -> Vec<&str> {
            self.modules.iter().map(|m| m.name.as_str()).collect()
        }
    }

    fn away() -> NoAnswer {
        NoAnswer::Unavailable("no answer".into())
    }

    #[test]
    fn the_old_list_is_shown_until_the_website_answers_and_then_makes_way() {
        let mut s = State::default();
        s.listing().found(module("beta"), 1.0);
        s.listing().found(module("alpha"), 1.0);
        s.listing().done(Ok(()));
        assert_eq!(s.names(), ["alpha", "beta"]);
        assert!(!s.old && s.problem.is_none());

        // Asked again, and it is away: the list it gave last, as old.
        s.listing()
            .remembered(vec![module("alpha"), module("beta")]);
        s.listing().done(Err(away()));
        assert_eq!(s.names(), ["alpha", "beta"]);
        assert!(s.old && s.arrivals.is_empty());
        assert_eq!(s.problem, Some(away()));

        // Still away, and busy now: the same list, the newer reason.
        s.listing()
            .remembered(vec![module("alpha"), module("beta")]);
        s.listing().done(Err(NoAnswer::Busy));
        assert!(s.old);
        assert_eq!(s.problem, Some(NoAnswer::Busy));

        // It answers, with other modules: none of the old ones stays.
        s.listing().found(module("gamma"), 9.0);
        assert_eq!(s.names(), ["gamma"]);
        assert!(!s.old && s.problem.is_none());
        s.listing().done(Ok(()));
        assert_eq!(s.names(), ["gamma"]);
        assert_eq!(s.arrivals.get("gamma"), Some(&9.0));
    }

    #[test]
    fn an_answer_with_no_modules_empties_the_old_list() {
        let mut s = State::default();
        s.listing().remembered(vec![module("alpha")]);
        s.listing().done(Err(away()));
        s.listing().done(Ok(()));
        assert!(s.names().is_empty() && !s.old && s.problem.is_none());
    }

    #[test]
    fn with_no_list_kept_nothing_is_called_old() {
        let mut s = State::default();
        s.listing().remembered(vec![]);
        s.listing().done(Err(away()));
        assert!(s.names().is_empty() && !s.old);
        assert_eq!(s.problem, Some(away()));
    }

    #[test]
    fn an_install_that_found_the_website_away_makes_the_list_old() {
        let mut s = State::default();
        s.listing().found(module("alpha"), 1.0);
        s.listing().done(Ok(()));
        s.listing().website_down(away());
        assert!(s.old);
        assert_eq!(
            (s.names(), s.problem.clone()),
            (vec!["alpha"], Some(away()))
        );
        // With nothing listed there is nothing to call old.
        let mut s = State::default();
        s.listing().website_down(NoAnswer::Busy);
        assert!(!s.old && s.problem == Some(NoAnswer::Busy));
    }
}
