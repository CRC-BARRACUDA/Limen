//! The Limen module contract.
//!
//! Every module — whether a Python script over stdio or a native `.dll` loaded
//! in-process — speaks the same protocol defined here. This crate is the single
//! source of truth for:
//!
//! * [`rpc`] — the JSON-RPC 2.0 message types exchanged over the transport, and
//! * [`manifest`] — the `limen.toml` schema that declares a module's identity,
//!   the capabilities it *provides*, and the capabilities it *requires* from
//!   other modules.
//!
//! Keeping this crate dependency-light means module authors (and future
//! language SDKs) can depend on it without pulling in the host runtime.

pub mod abi;
pub mod date;
pub mod locale;
pub mod manifest;
pub mod proc;
pub mod rpc;

pub use abi::ABI_VERSION;
pub use proc::NoConsole;
pub use manifest::{
    os_matches, optional_deps_for, Abi, DepSpec, DetailedDep, DetailedOptionalDep, Language, Manifest,
    ModuleMeta, Optional, OptionalDep, Permissions, Provides, Requires,
};
pub use manifest::{Dependency, dependency, read_version, version_satisfies};
pub use manifest::{limen_satisfies, limen_version, needs_another_limen, set_limen_version};
pub use rpc::{Message, Request, Response, RpcError};

/// `text` as it may be written to a terminal: every control character but a
/// line's end and a tab, and every character that turns the direction of
/// the text around, written out as `\u{1b}` — to be seen, and not obeyed.
///
/// What a website answers and what a manifest says are somebody else's
/// words. With an escape sequence in them a terminal moves the cursor,
/// clears the line that asked a question, or sets its title: nothing that
/// is printed may do that.
pub fn printable(text: &str) -> std::borrow::Cow<'_, str> {
    let odd = |c: char| {
        (c.is_control() && c != '\n' && c != '\t')
            || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    if !text.chars().any(odd) {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len() + 16);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            // A line's end as Windows writes it is a line's end.
            '\r' if chars.peek() == Some(&'\n') => {}
            c if odd(c) => out.extend(c.escape_unicode()),
            c => out.push(c),
        }
    }
    std::borrow::Cow::Owned(out)
}

/// `eprintln!`, through [`printable`]: for a line that names something a
/// website or a manifest said.
#[macro_export]
macro_rules! say {
    ($($arg:tt)*) => {
        ::std::eprintln!("{}", $crate::printable(&::std::format!($($arg)*)))
    };
}

#[cfg(test)]
mod printable_tests {
    use super::printable;

    #[test]
    fn nothing_a_terminal_obeys_is_left_in_what_is_printed() {
        // As it is, and not copied, when there is nothing in it.
        let plain = "sysinfo 1.2.3\n\tnetwork: example.org — ок";
        assert!(matches!(printable(plain), std::borrow::Cow::Borrowed(_)));
        assert_eq!(printable(plain), plain);

        // Clear the line and go back to its start; a title; a bell; C1.
        assert_eq!(printable("a\u{1b}[2K\rb"), "a\\u{1b}[2K\\u{d}b");
        assert_eq!(printable("\u{1b}]0;title\u{7}"), "\\u{1b}]0;title\\u{7}");
        assert_eq!(
            printable("x\u{9b}2Jy\u{0}\u{7f}"),
            "x\\u{9b}2Jy\\u{0}\\u{7f}"
        );
        // Text turned around.
        assert_eq!(printable("a\u{202e}b\u{2066}c"), "a\\u{202e}b\\u{2066}c");
        // Lines stay lines, however their ends are written.
        assert_eq!(printable("one\r\ntwo\u{1b}\n"), "one\ntwo\\u{1b}\n");
        for c in printable("\u{1b}[31m\r\u{8}\u{202e}").chars() {
            assert!(!c.is_control() && c != '\u{202e}', "{c:?}");
        }
    }
}
