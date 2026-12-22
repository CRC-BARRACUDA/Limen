//! Which source answers: the website first, GitHub when the website cannot
//! be asked.
//!
//! One place, so that the rule is one rule. Everything that fetches — the
//! module list, an install, an update, a dependency, Limen's own update — puts
//! its question to the website through [`ask`], and is told one of three
//! things: here is the answer; the website says no, and that is the answer;
//! or go to GitHub. Which failure leads where is the website client's to say
//! ([`WebError`]); what is kept here is the memory of it.
//!
//! **The memory.** After the website could not be asked, GitHub is the source
//! for [`STAY`] — five minutes — and the website is not tried at all, so an
//! outage costs one timeout and not one for every request of an install.
//! Then it is tried again. It is kept in this process: the GUI lives long
//! enough for it to matter, a command of `limen-cli` pays for at most one
//! failed attempt of its own.
//!
//! The source never decides what is trusted. Nothing here looks at a
//! signature, and nothing that does looks at where the bytes came from.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::website::{self, WebError};

/// How long GitHub stays the source after the website could not be asked.
pub const STAY: Duration = Duration::from_secs(5 * 60);

struct Memory {
    /// Why the website was left, and until when it is not asked again.
    left: Option<(String, Instant)>,
    /// Whether the last question put to the website was answered by it.
    answered: bool,
    stay: Duration,
}

static MEMORY: Mutex<Memory> = Mutex::new(Memory { left: None, answered: false, stay: STAY });

fn memory() -> std::sync::MutexGuard<'static, Memory> {
    MEMORY.lock().unwrap_or_else(|e| e.into_inner())
}

/// What became of a question put to the website.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tried<T> {
    /// The website answered.
    Website(T),
    /// The website's answer is a refusal, and it stands: there is no such
    /// thing ([`WebError::Missing`]), or try again later ([`WebError::Busy`]).
    /// GitHub is not asked.
    Refused(WebError),
    /// The website cannot be asked — now, or since a moment ago, or because
    /// it is turned off. Ask GitHub; `why` is for whoever is told.
    GitHub { why: String },
}

/// Put a question to the website, if it is the source just now. `question` is
/// not run at all while GitHub is: turned off, or left less than [`STAY`] ago.
pub fn ask<T>(question: impl FnOnce() -> Result<T, WebError>) -> Tried<T> {
    if website::api().is_none() {
        return Tried::GitHub { why: "the website is turned off".into() };
    }
    {
        let mut m = memory();
        match &m.left {
            Some((why, until)) if Instant::now() < *until => return Tried::GitHub { why: why.clone() },
            _ => m.left = None,
        }
    }
    match question() {
        Ok(answer) => {
            memory().answered = true;
            Tried::Website(answer)
        }
        Err(WebError::Unavailable(why)) => {
            let mut m = memory();
            m.answered = false;
            m.left = Some((why.clone(), Instant::now() + m.stay));
            Tried::GitHub { why }
        }
        // A refusal is the website answering.
        Err(refusal) => {
            memory().answered = true;
            Tried::Refused(refusal)
        }
    }
}

/// Which source is in use, for the screen and for `limen-cli`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// The website is asked first, and answered the last time it was.
    Website,
    /// The website is asked first; nothing has been asked of it yet.
    NotAskedYet,
    /// GitHub, because the website could not be asked: why, and how long
    /// until it is tried again.
    GitHub { why: String, again_in: Duration },
    /// GitHub only: the website is turned off in the settings.
    GitHubOnly,
}

/// Which source is in use now.
pub fn source() -> Source {
    if website::api().is_none() {
        return Source::GitHubOnly;
    }
    let m = memory();
    match &m.left {
        Some((why, until)) if Instant::now() < *until => {
            Source::GitHub { why: why.clone(), again_in: until.duration_since(Instant::now()) }
        }
        _ if m.answered => Source::Website,
        _ => Source::NotAskedYet,
    }
}

/// What came of asking the website now — see [`probe`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Probe {
    /// It answered: the website is the source. How many modules it lists.
    Website { modules: usize },
    /// It said "too many requests": still the source, and to be asked later.
    /// GitHub is not asked in its place.
    Busy,
    /// It could not be asked: GitHub is the source, and why.
    GitHub { why: String },
    /// It is turned off: GitHub is the only source.
    Off,
}

/// Ask the website for its catalogue now, to say which source answers: the
/// question `limen-cli source` puts. Asked afresh — what an earlier failure
/// left behind is forgotten first — and without waiting.
pub fn probe() -> Probe {
    if website::api().is_none() {
        return Probe::Off;
    }
    forget();
    match ask(|| website::team_modules(website::Wait::No)) {
        Tried::Website(listed) => Probe::Website { modules: listed.len() },
        Tried::Refused(_) => Probe::Busy,
        Tried::GitHub { why } => Probe::GitHub { why },
    }
}

/// Forget that the website was left: ask it again at the next question. For
/// when it is pointed somewhere else, or the user says to try again.
pub fn forget() {
    let mut m = memory();
    m.left = None;
    m.answered = false;
}

/// Stay on GitHub this long instead of [`STAY`]. For tests.
#[doc(hidden)]
pub fn set_stay(stay: Duration) {
    memory().stay = stay;
}
