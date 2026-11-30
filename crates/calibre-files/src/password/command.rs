// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! `calibre-files password set|clear|status`.

use core::fmt;
use std::io;

use calibre_files_protocol::Password;

use super::{Cleared, CredentialStore, Secret, StoreError};

/// Reads a line the user types without showing it.
pub trait HiddenPrompt {
    /// # Errors
    ///
    /// When there's no terminal to ask on, or reading fails.
    fn ask(&self, prompt: &str) -> io::Result<String>;
}

/// The controlling terminal, with echo off.
pub struct Terminal;

impl HiddenPrompt for Terminal {
    fn ask(&self, prompt: &str) -> io::Result<String> {
        rpassword::prompt_password(prompt)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Done {
    Saved,
    Removed,
    NothingToRemove,
    Stored,
    NotStored,
}

#[derive(Debug)]
pub enum CommandError {
    Store(StoreError),
    Prompt(io::ErrorKind),
    NotAPassword,
    Mismatch,
}

/// Ask twice, so a typo can't become the stored password; with no store at all, ask nothing.
///
/// # Errors
///
/// When the prompt fails, the two entries differ or aren't a usable password, or the store fails.
pub fn set(store: &impl CredentialStore, prompt: &impl HiddenPrompt) -> Result<Done, CommandError> {
    if let Err(StoreError::Unavailable) = store.get() {
        return Err(CommandError::Store(StoreError::Unavailable));
    }
    let first = ask(prompt, "Password for KOReader's wireless connection: ")?;
    let again = ask(prompt, "The same password again: ")?;
    let secret = (first == again)
        .then_some(first)
        .ok_or(CommandError::Mismatch)
        .and_then(|typed| Secret::new(&typed).ok_or(CommandError::NotAPassword))?;
    store
        .set(&secret)
        .map(|()| Done::Saved)
        .map_err(CommandError::Store)
}

/// # Errors
///
/// When the store fails.
pub fn clear(store: &impl CredentialStore) -> Result<Done, CommandError> {
    store
        .clear()
        .map(|cleared| match cleared {
            Cleared::Removed => Done::Removed,
            Cleared::NothingStored => Done::NothingToRemove,
        })
        .map_err(CommandError::Store)
}

/// # Errors
///
/// When the store fails, or holds something unusable.
pub fn status(store: &impl CredentialStore) -> Result<Done, CommandError> {
    store
        .get()
        .map(|stored| stored.map_or(Done::NotStored, |_| Done::Stored))
        .map_err(CommandError::Store)
}

/// A password read for this session only, never stored.
///
/// # Errors
///
/// When the prompt fails or what was typed isn't a usable password.
pub fn for_this_session(prompt: &impl HiddenPrompt) -> Result<Secret, CommandError> {
    Secret::new(&ask(
        prompt,
        "Password for KOReader's wireless connection (not saved): ",
    )?)
    .ok_or(CommandError::NotAPassword)
}

fn ask(prompt: &impl HiddenPrompt, question: &str) -> Result<String, CommandError> {
    prompt
        .ask(question)
        .map_err(|error| CommandError::Prompt(error.kind()))
}

impl fmt::Display for Done {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Saved => "Password saved in the credential store.",
            Self::Removed => "Password removed from the credential store.",
            Self::NothingToRemove => "No password was stored.",
            Self::Stored => "A password is stored; send uses it instead of asking to confirm.",
            Self::NotStored => "No password is stored.",
        })
    }
}

impl fmt::Display for CommandError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(error) => error.fmt(formatter),
            Self::Prompt(kind) => write!(formatter, "couldn't read a password: {kind}"),
            Self::NotAPassword => write!(
                formatter,
                "not a usable password: it must be 1 to {max} bytes with no control characters",
                max = Password::MAX_BYTES
            ),
            Self::Mismatch => formatter.write_str("the two passwords differ; nothing was saved"),
        }
    }
}

#[cfg(test)]
mod tests {
    use core::cell::RefCell;
    use std::io;

    use rstest::rstest;

    use super::{CommandError, Done, HiddenPrompt, clear, for_this_session, set, status};
    use crate::password::memory::MemoryStore;
    use crate::password::{CredentialStore, StoreError};

    /// Answers each question with the next line, in order.
    struct Typed(RefCell<Vec<&'static str>>);

    impl Typed {
        fn lines(lines: &[&'static str]) -> Self {
            Self(RefCell::new(lines.iter().rev().copied().collect()))
        }
    }

    impl HiddenPrompt for Typed {
        fn ask(&self, _: &str) -> io::Result<String> {
            self.0
                .borrow_mut()
                .pop()
                .map(str::to_owned)
                .ok_or_else(|| io::Error::from(io::ErrorKind::UnexpectedEof))
        }
    }

    fn holding(stored: Option<&str>) -> MemoryStore {
        MemoryStore::Holding(RefCell::new(stored.map(Into::into)))
    }

    #[test]
    fn set_stores_what_was_typed_twice() {
        let store = holding(None);
        assert_eq!(
            set(&store, &Typed::lines(&["hunter2", "hunter2"])).unwrap(),
            Done::Saved
        );
        assert!(store.get().unwrap().is_some());
        assert_eq!(status(&store).unwrap(), Done::Stored);
    }

    #[rstest]
    #[case::differs(&["hunter2", "hunter3"])]
    #[case::empty(&["", ""])]
    #[case::control_character(&["a\u{7}b", "a\u{7}b"])]
    #[case::no_second_line(&["hunter2"])]
    fn set_stores_nothing_unless_both_entries_are_one_usable_password(
        #[case] lines: &[&'static str],
    ) {
        let store = holding(None);
        assert!(set(&store, &Typed::lines(lines)).is_err());
        assert_eq!(status(&store).unwrap(), Done::NotStored);
    }

    #[rstest]
    #[case::held(Some("hunter2"), Done::Removed)]
    #[case::empty(None, Done::NothingToRemove)]
    fn clear_says_whether_there_was_one(#[case] stored: Option<&str>, #[case] done: Done) {
        let store = holding(stored);
        assert_eq!(clear(&store).unwrap(), done);
        assert_eq!(status(&store).unwrap(), Done::NotStored);
    }

    #[test]
    fn no_store_is_an_error_pointing_at_send_password() {
        let error = status(&MemoryStore::Absent).unwrap_err();
        assert!(matches!(
            error,
            CommandError::Store(StoreError::Unavailable)
        ));
        assert_eq!(
            error.to_string(),
            "no credential store on this system; use send --password"
        );
        assert!(clear(&MemoryStore::Absent).is_err());
        assert!(matches!(
            set(&MemoryStore::Absent, &Typed::lines(&[])),
            Err(CommandError::Store(StoreError::Unavailable))
        ));
    }

    #[test]
    fn a_session_password_is_asked_once() {
        let typed = Typed::lines(&["hunter2", "never asked for"]);
        assert!(for_this_session(&typed).is_ok());
        assert_eq!(typed.0.borrow().as_slice(), ["never asked for"]);
        assert!(matches!(
            for_this_session(&Typed::lines(&[])),
            Err(CommandError::Prompt(io::ErrorKind::UnexpectedEof))
        ));
    }
}
