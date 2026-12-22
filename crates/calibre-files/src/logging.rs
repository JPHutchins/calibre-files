// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Never on stdout, which carries only the console's lines. The TUI has the whole terminal, so
//! beside it the log is appended to a file or dropped.

use core::fmt;
use std::io;
use std::path::{Path, PathBuf};

use tracing_subscriber::EnvFilter;

use crate::ui::Ui;

/// So a bad filter can be blamed on the right source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FilterSource {
    Flag(Box<str>),
    Environment(Box<str>),
    Default,
}

impl FilterSource {
    pub const DEFAULT: &str = "warn";

    /// ```
    /// # use calibre_files::logging::FilterSource;
    /// assert_eq!(FilterSource::choose(Some("debug"), Some("trace")), FilterSource::Flag("debug".into()));
    /// assert_eq!(FilterSource::choose(None, Some("trace")), FilterSource::Environment("trace".into()));
    /// assert_eq!(FilterSource::choose(None, None), FilterSource::Default);
    /// ```
    #[must_use]
    pub fn choose(flag: Option<&str>, environment: Option<&str>) -> Self {
        flag.map(|filter| Self::Flag(filter.into()))
            .or_else(|| environment.map(|filter| Self::Environment(filter.into())))
            .unwrap_or(Self::Default)
    }

    fn text(&self) -> &str {
        match self {
            Self::Flag(filter) | Self::Environment(filter) => filter,
            Self::Default => Self::DEFAULT,
        }
    }

    /// # Errors
    ///
    /// When the filter isn't in `tracing`'s filter syntax.
    pub fn filter(&self) -> Result<EnvFilter, LoggingError> {
        EnvFilter::builder()
            .parse(self.text())
            .map_err(|_| LoggingError::Filter(self.clone()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Destination<'a> {
    Stderr,
    File(&'a Path),
    Nowhere,
}

impl<'a> Destination<'a> {
    /// ```
    /// # use std::path::Path;
    /// # use calibre_files::logging::Destination;
    /// # use calibre_files::ui::Ui;
    /// let file = Path::new("calibre-files.log");
    /// assert_eq!(Destination::choose(Ui::Tui, Some(file)), Destination::File(file));
    /// assert_eq!(Destination::choose(Ui::Tui, None), Destination::Nowhere);
    /// assert_eq!(Destination::choose(Ui::Console, None), Destination::Stderr);
    /// ```
    #[must_use]
    pub fn choose(ui: Ui, file: Option<&'a Path>) -> Self {
        match (file, ui) {
            (Some(path), _) => Self::File(path),
            (None, Ui::Console) => Self::Stderr,
            (None, Ui::Tui) => Self::Nowhere,
        }
    }
}

#[derive(Debug)]
pub enum LoggingError {
    Filter(FilterSource),
    File { path: PathBuf, kind: io::ErrorKind },
}

/// # Errors
///
/// When the filter is invalid or the log file can't be opened for appending.
pub fn install(source: &FilterSource, destination: Destination<'_>) -> Result<(), LoggingError> {
    use std::fs::OpenOptions;
    use std::sync::Mutex;

    use tracing_subscriber::fmt::writer::BoxMakeWriter;

    let filter = source.filter()?;
    let writer = match destination {
        Destination::Nowhere => return Ok(()),
        Destination::Stderr => BoxMakeWriter::new(io::stderr),
        Destination::File(path) => OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map(|opened| BoxMakeWriter::new(Mutex::new(opened)))
            .map_err(|error| LoggingError::File {
                path: path.to_path_buf(),
                kind: error.kind(),
            })?,
    };
    drop(
        tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_writer(writer)
            .try_init(),
    );
    Ok(())
}

impl fmt::Display for LoggingError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        use calibre_files_frontend::shown_path;

        match self {
            Self::Filter(FilterSource::Flag(filter)) => {
                write!(formatter, "--log {filter:?} isn't a log filter")
            }
            Self::Filter(FilterSource::Environment(filter)) => {
                write!(formatter, "RUST_LOG={filter:?} isn't a log filter")
            }
            Self::Filter(FilterSource::Default) => {
                write!(
                    formatter,
                    "the default log filter {default:?} is invalid",
                    default = FilterSource::DEFAULT
                )
            }
            Self::File { path, kind } => write!(
                formatter,
                "--log-file {path}: can't be opened for appending ({kind})",
                path = shown_path(path)
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::{FilterSource, LoggingError};

    #[rstest]
    #[case::the_default(FilterSource::Default)]
    #[case::a_level(FilterSource::Flag("debug".into()))]
    #[case::a_target(FilterSource::Environment("calibre_files::protocol=trace,warn".into()))]
    fn a_valid_filter_parses(#[case] source: FilterSource) {
        assert!(source.filter().is_ok());
    }

    #[rstest]
    #[case::flag(FilterSource::Flag("[".into()), "--log \"[\" isn't a log filter")]
    #[case::environment(FilterSource::Environment("[".into()), "RUST_LOG=\"[\" isn't a log filter")]
    fn a_bad_filter_names_where_it_came_from(#[case] source: FilterSource, #[case] message: &str) {
        match source.filter() {
            Err(error @ LoggingError::Filter(_)) => assert_eq!(error.to_string(), message),
            other => panic!("expected a filter error, got {other:?}"),
        }
    }

    #[test]
    fn a_log_file_that_cant_be_opened_is_named_without_its_controls() {
        let error = LoggingError::File {
            path: "lo\u{1b}]0;gs/x\u{9b}31m.log".into(),
            kind: std::io::ErrorKind::NotFound,
        };
        assert_eq!(
            error.to_string(),
            "--log-file lo/x.log: can't be opened for appending (entity not found)"
        );
    }
}
