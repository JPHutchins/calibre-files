// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The calibre wireless password between runs: kept only in the OS's credential store, never in
//! a file, and never printed, logged or traced. Behind a seam, so that tests, and machines with
//! no credential store, run without one.

pub mod command;
mod os;

use core::fmt;

use calibre_files_protocol::Password;

pub use os::OsStore;

pub trait CredentialStore {
    /// # Errors
    ///
    /// When there's no store, it failed, or what it holds isn't a usable password.
    fn get(&self) -> Result<Option<Password>, StoreError>;

    /// # Errors
    ///
    /// When there's no store, or it refused or failed.
    fn set(&self, secret: &Secret) -> Result<(), StoreError>;

    /// # Errors
    ///
    /// When there's no store, or it failed.
    fn clear(&self) -> Result<Cleared, StoreError>;
}

/// A password as the user typed it, already one the protocol accepts.
///
/// ```
/// # use calibre_files::password::Secret;
/// assert!(Secret::new("hunter2").is_some());
/// assert!(Secret::new("").is_none());
/// let secret = Secret::new("hunter2").unwrap();
/// assert_eq!(format!("{secret:?}"), "Secret(..)");
/// ```
#[derive(Clone, PartialEq, Eq)]
pub struct Secret {
    typed: Box<str>,
    password: Password,
}

impl Secret {
    #[must_use]
    pub fn new(typed: &str) -> Option<Self> {
        Password::new(typed).map(|password| Self {
            typed: typed.into(),
            password,
        })
    }

    #[must_use]
    pub fn password(&self) -> Password {
        self.password.clone()
    }

    pub(crate) fn expose(&self) -> &str {
        &self.typed
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Secret(..)")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cleared {
    Removed,
    NothingStored,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreError {
    /// This system has no credential store, such as Linux without a Secret Service.
    Unavailable,
    Failed(Failure),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The keyring is locked, or the user dismissed its unlock prompt.
    Locked,
    Platform,
    Unusable,
    Refused,
    /// The store exists, but doesn't support what was asked of it.
    Unsupported,
    Other,
}

impl fmt::Display for StoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Unavailable => "no credential store on this system; use send --password",
            Self::Failed(Failure::Locked) => {
                "the credential store is locked or refused access; unlock it and try again"
            }
            Self::Failed(Failure::Platform) => "the credential store failed",
            Self::Failed(Failure::Unusable) => {
                "the credential store holds something that isn't a calibre-files password; run password clear"
            }
            Self::Failed(Failure::Refused) => "the credential store refused the password",
            Self::Failed(Failure::Unsupported) => {
                "the credential store doesn't support this operation"
            }
            Self::Failed(Failure::Other) => "the credential store answered unexpectedly",
        })
    }
}

#[cfg(test)]
pub(crate) mod memory {
    use core::cell::RefCell;

    use calibre_files_protocol::Password;

    use super::{Cleared, CredentialStore, Failure, Secret, StoreError};

    /// A credential store in memory, one that fails, or none at all.
    pub(crate) enum MemoryStore {
        Holding(RefCell<Option<Box<str>>>),
        Failing(Failure),
        Absent,
    }

    impl CredentialStore for MemoryStore {
        fn get(&self) -> Result<Option<Password>, StoreError> {
            match self {
                Self::Holding(held) => Ok(held.borrow().as_deref().and_then(Password::new)),
                Self::Failing(failure) => Err(StoreError::Failed(*failure)),
                Self::Absent => Err(StoreError::Unavailable),
            }
        }

        fn set(&self, secret: &Secret) -> Result<(), StoreError> {
            match self {
                Self::Holding(held) => {
                    held.replace(Some(secret.expose().into()));
                    Ok(())
                }
                Self::Failing(failure) => Err(StoreError::Failed(*failure)),
                Self::Absent => Err(StoreError::Unavailable),
            }
        }

        fn clear(&self) -> Result<Cleared, StoreError> {
            match self {
                Self::Holding(held) => Ok(held
                    .take()
                    .map_or(Cleared::NothingStored, |_| Cleared::Removed)),
                Self::Failing(failure) => Err(StoreError::Failed(*failure)),
                Self::Absent => Err(StoreError::Unavailable),
            }
        }
    }
}
