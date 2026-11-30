// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Version 1 of `config.toml`.

use core::fmt;
use core::num::NonZeroU16;
use core::str::FromStr;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ConfigV1 {
    pub version: V1,
    pub confirm: bool,
    pub discovery: bool,
    pub port: NonZeroU16,
    pub connect_timeout_secs: Seconds,
    pub confirmation_timeout_secs: Seconds,
}

impl Default for ConfigV1 {
    fn default() -> Self {
        Self {
            version: V1,
            confirm: true,
            discovery: true,
            port: NonZeroU16::new(9090).unwrap_or(NonZeroU16::MAX),
            connect_timeout_secs: Seconds(120),
            confirmation_timeout_secs: Seconds(120),
        }
    }
}

/// The literal `version = 1`, and nothing else.
///
/// ```
/// # use calibre_files::config::V1;
/// assert_eq!(V1::try_from(1), Ok(V1));
/// assert!(V1::try_from(2).is_err());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u32", into = "u32")]
pub struct V1;

impl V1 {
    pub const NUMBER: u32 = 1;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotVersion1(pub u32);

impl TryFrom<u32> for V1 {
    type Error = NotVersion1;

    fn try_from(version: u32) -> Result<Self, Self::Error> {
        if version == Self::NUMBER {
            Ok(Self)
        } else {
            Err(NotVersion1(version))
        }
    }
}

impl From<V1> for u32 {
    fn from(_: V1) -> Self {
        V1::NUMBER
    }
}

impl fmt::Display for NotVersion1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "version {found} isn't a config version; this calibre-files reads version {known}",
            found = self.0,
            known = V1::NUMBER
        )
    }
}

/// A timeout in whole seconds, from one second to one day.
///
/// ```
/// # use calibre_files::config::Seconds;
/// assert!(Seconds::try_from(0).is_err());
/// assert_eq!(Seconds::try_from(Seconds::MAX).map(Seconds::millis), Ok(86_400_000));
/// assert!(Seconds::try_from(Seconds::MAX + 1).is_err());
/// assert_eq!("90".parse::<Seconds>().map(Seconds::millis), Ok(90_000));
/// assert!("1.5".parse::<Seconds>().is_err());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "u64", into = "u64")]
pub struct Seconds(u32);

impl Seconds {
    pub const MAX: u64 = 86_400;

    #[must_use]
    pub fn millis(self) -> u64 {
        u64::from(self.0).saturating_mul(1000)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SecondsError {
    NotWholeSeconds,
    OutOfRange(u64),
}

impl TryFrom<u64> for Seconds {
    type Error = SecondsError;

    fn try_from(seconds: u64) -> Result<Self, Self::Error> {
        (1..=Self::MAX)
            .contains(&seconds)
            .then(|| u32::try_from(seconds).ok())
            .flatten()
            .map(Self)
            .ok_or(SecondsError::OutOfRange(seconds))
    }
}

impl FromStr for Seconds {
    type Err = SecondsError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.parse::<u64>()
            .map_err(|_| SecondsError::NotWholeSeconds)
            .and_then(Self::try_from)
    }
}

impl From<Seconds> for u64 {
    fn from(seconds: Seconds) -> Self {
        u64::from(seconds.0)
    }
}

impl fmt::Display for SecondsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotWholeSeconds => write!(
                formatter,
                "a timeout is a whole number of seconds, 1 to {max}",
                max = Seconds::MAX
            ),
            Self::OutOfRange(seconds) => write!(
                formatter,
                "{seconds} seconds is out of range: a timeout is 1 to {max} seconds",
                max = Seconds::MAX
            ),
        }
    }
}

impl core::error::Error for SecondsError {}
