// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The per-user settings file. Keys only ever get added: a key this binary doesn't know is warned
//! about and skipped, so an older calibre-files reads a newer one's file. Known values are strict,
//! and only a breaking reorganization raises the document's `version`, which an older binary
//! refuses rather than guesses at.

mod v1;

use std::path::{Path, PathBuf};
use std::{fmt, fs, io};

use serde::Deserialize;

pub use v1::{ConfigV1, NotVersion1, Seconds, SecondsError, V1};

pub const LATEST: u32 = V1::NUMBER;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loaded {
    pub config: ConfigV1,
    pub unknown: Box<[UnknownKey]>,
}

/// By its dotted path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownKey(pub Box<str>);

#[derive(Debug)]
pub struct ConfigError {
    pub path: PathBuf,
    pub problem: Problem,
}

#[derive(Debug)]
pub enum Problem {
    Unreadable(io::ErrorKind),
    Invalid(toml::de::Error),
    MissingVersion,
    Newer { found: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoSettingsFolder;

/// The file may not exist.
///
/// # Errors
///
/// When the OS doesn't say where the user's home is.
pub fn path() -> Result<PathBuf, NoSettingsFolder> {
    etcetera::choose_base_strategy()
        .map(|base| {
            settings_folder(&base)
                .join("calibre-files")
                .join("config.toml")
        })
        .map_err(|_| NoSettingsFolder)
}

#[cfg(target_os = "macos")]
fn settings_folder(base: &impl etcetera::BaseStrategy) -> PathBuf {
    base.data_dir()
}

#[cfg(not(target_os = "macos"))]
fn settings_folder(base: &impl etcetera::BaseStrategy) -> PathBuf {
    base.config_dir()
}

/// # Errors
///
/// When the file can't be read, isn't valid, or is from a newer calibre-files.
pub fn load(path: &Path) -> Result<Loaded, ConfigError> {
    match fs::read_to_string(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Loaded {
            config: ConfigV1::default(),
            unknown: Box::default(),
        }),
        Err(error) => Err(Problem::Unreadable(error.kind())),
        Ok(text) => parse(&text),
    }
    .map_err(|problem| ConfigError {
        path: path.to_path_buf(),
        problem,
    })
}

/// Every other key is left for the version's own type.
#[derive(Deserialize)]
struct VersionOnly {
    version: Option<u32>,
}

/// # Errors
///
/// When `text` isn't valid TOML, has no `version`, is from a newer calibre-files, or holds a bad
/// value for a known key.
pub fn parse(text: &str) -> Result<Loaded, Problem> {
    match toml::from_str::<VersionOnly>(text)
        .map_err(Problem::Invalid)?
        .version
    {
        None => Err(Problem::MissingVersion),
        Some(found) if found > LATEST => Err(Problem::Newer { found }),
        Some(_) => version_1(text),
    }
}

fn version_1(text: &str) -> Result<Loaded, Problem> {
    let mut unknown = Vec::new();
    let config = toml::Deserializer::parse(text)
        .and_then(|document| {
            serde_ignored::deserialize(document, |key| {
                unknown.push(UnknownKey(key.to_string().into()));
            })
        })
        .map_err(Problem::Invalid)?;
    Ok(Loaded {
        config,
        unknown: unknown.into(),
    })
}

impl fmt::Display for UnknownKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "unknown config key '{key}' (a typo, or written by a newer calibre-files?)",
            key = self.0
        )
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        use calibre_files_frontend::shown_path;

        let path = shown_path(&self.path);
        match &self.problem {
            Problem::Unreadable(kind) => write!(formatter, "{path}: can't be read ({kind})"),
            Problem::Invalid(error) => write!(formatter, "{path}: {error}"),
            Problem::MissingVersion => write!(
                formatter,
                "{path}: no `version`; add `version = {LATEST}` as the first line"
            ),
            Problem::Newer { found } => write!(
                formatter,
                "{path} is config version {found}, from a newer calibre-files; this one reads version {LATEST}"
            ),
        }
    }
}

impl fmt::Display for NoSettingsFolder {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("the OS doesn't say where this user's settings folder is")
    }
}

#[cfg(test)]
mod tests {
    use core::num::NonZeroU16;
    use std::path::Path;

    use rstest::rstest;

    use super::{ConfigError, ConfigV1, Loaded, Problem, Seconds, UnknownKey, load, parse};

    fn unknown(keys: &[&str]) -> Box<[UnknownKey]> {
        keys.iter().map(|key| UnknownKey((*key).into())).collect()
    }

    #[test]
    fn a_missing_file_is_every_default() {
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(
            load(&folder.path().join("config.toml")).unwrap(),
            Loaded {
                config: ConfigV1::default(),
                unknown: Box::default(),
            }
        );
    }

    #[test]
    fn the_defaults() {
        assert_eq!(
            ConfigV1::default(),
            parse("version = 1\nconfirm = true\nreplace = false\ndiscovery = true\nport = 9090\nconnect_timeout_secs = 120\nconfirmation_timeout_secs = 120\n")
                .unwrap()
                .config
        );
    }

    #[test]
    fn every_key_is_read() {
        assert_eq!(
            parse("version = 1\nconfirm = false\nreplace = true\ndiscovery = false\nport = 9191\nconnect_timeout_secs = 30\nconfirmation_timeout_secs = 45\n").unwrap(),
            Loaded {
                config: ConfigV1 {
                    confirm: false,
                    replace: true,
                    discovery: false,
                    port: NonZeroU16::new(9191).unwrap(),
                    connect_timeout_secs: Seconds::try_from(30).unwrap(),
                    confirmation_timeout_secs: Seconds::try_from(45).unwrap(),
                    ..ConfigV1::default()
                },
                unknown: Box::default(),
            }
        );
    }

    #[rstest]
    #[case::from_a_newer_binary("version = 1\nconfirm = false\nauto_eject = true\n", &["auto_eject"])]
    #[case::a_typo("version = 1\nconfrim = false\n", &["confrim"])]
    #[case::a_whole_table("version = 1\n[devices]\nkobo = \"trusted\"\n", &["devices"])]
    fn an_unknown_key_is_skipped_and_named(#[case] text: &str, #[case] keys: &[&str]) {
        let loaded = parse(text).unwrap();
        assert_eq!(loaded.unknown, unknown(keys));
        assert_eq!(loaded.config.confirm, !text.contains("confirm = false"));
    }

    #[test]
    fn an_unknown_key_warning_says_why_it_might_be_there() {
        assert_eq!(
            UnknownKey("confrim".into()).to_string(),
            "unknown config key 'confrim' (a typo, or written by a newer calibre-files?)"
        );
    }

    #[rstest]
    #[case::port_zero("version = 1\nport = 0\n", "port")]
    #[case::port_too_big("version = 1\nport = 65536\n", "port")]
    #[case::not_a_bool("version = 1\nconfirm = \"yes\"\n", "confirm")]
    #[case::no_seconds("version = 1\nconnect_timeout_secs = 0\n", "connect_timeout_secs")]
    #[case::over_a_day(
        "version = 1\nconfirmation_timeout_secs = 86401\n",
        "confirmation_timeout_secs"
    )]
    #[case::version_zero("version = 0\n", "version")]
    #[case::version_a_string("version = \"1\"\n", "version")]
    fn a_bad_value_is_an_error_naming_its_key(#[case] text: &str, #[case] key: &str) {
        match parse(text) {
            Err(Problem::Invalid(error)) => {
                assert!(error.to_string().contains(key), "{error}");
            }
            other => panic!("expected an invalid value, got {other:?}"),
        }
    }

    #[test]
    fn a_missing_version_says_what_to_add() {
        let error = ConfigError {
            path: Path::new("config.toml").to_path_buf(),
            problem: parse("confirm = false\n").unwrap_err(),
        };
        assert!(matches!(error.problem, Problem::MissingVersion));
        assert_eq!(
            error.to_string(),
            "config.toml: no `version`; add `version = 1` as the first line"
        );
    }

    #[test]
    fn a_newer_version_is_refused_naming_both() {
        let error = ConfigError {
            path: Path::new("config.toml").to_path_buf(),
            problem: parse("version = 2\n[send]\nconfirm = false\n").unwrap_err(),
        };
        assert!(matches!(error.problem, Problem::Newer { found: 2 }));
        assert_eq!(
            error.to_string(),
            "config.toml is config version 2, from a newer calibre-files; this one reads version 1"
        );
    }

    #[test]
    fn a_settings_folder_is_named_without_its_controls() {
        let error = ConfigError {
            path: Path::new("set\u{1b}]0;tings/\u{202e}config.toml").to_path_buf(),
            problem: Problem::Unreadable(std::io::ErrorKind::PermissionDenied),
        };
        assert_eq!(
            error.to_string(),
            "set/config.toml: can't be read (permission denied)"
        );
    }

    #[test]
    fn not_toml_at_all_is_invalid() {
        assert!(matches!(parse("version = = 1"), Err(Problem::Invalid(_))));
    }

    #[test]
    fn the_effective_settings_write_back_as_they_read() {
        let config = parse("version = 1\nport = 9191\n").unwrap().config;
        assert_eq!(
            parse(&toml::to_string(&config).unwrap()).unwrap().config,
            config
        );
    }
}
