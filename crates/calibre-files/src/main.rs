// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use std::io::{self, Write};
use std::process::ExitCode;

use calibre_files::cli::{Cli, Command, ConfigAction, Format, PasswordAction};
use calibre_files::config::{self, ConfigV1};
use calibre_files::exit::Exit;
use calibre_files::password::OsStore;
use calibre_files::password::command::{self, CommandError, Done, Terminal};
use clap::Parser;

fn main() -> ExitCode {
    match Cli::parse().command {
        None => {
            say(&format!(
                "{name} {version}",
                name = env!("CARGO_PKG_NAME"),
                version = env!("CARGO_PKG_VERSION")
            ));
            Exit::Success
        }
        Some(Command::Send(_)) => {
            complain("send isn't available in this build yet");
            Exit::Usage
        }
        Some(Command::Password { action }) => password(&action),
        Some(Command::Config { action }) => settings(&action),
    }
    .into()
}

fn password(action: &PasswordAction) -> Exit {
    finished(match action {
        PasswordAction::Set => command::set(&OsStore, &Terminal),
        PasswordAction::Clear => command::clear(&OsStore),
        PasswordAction::Status => command::status(&OsStore),
    })
}

fn finished(result: Result<Done, CommandError>) -> Exit {
    match result {
        Ok(done) => {
            say(&done.to_string());
            Exit::Success
        }
        Err(error) => {
            complain(&error.to_string());
            Exit::Usage
        }
    }
}

fn settings(action: &ConfigAction) -> Exit {
    match (config::path(), action) {
        (Err(error), _) => {
            complain(&error.to_string());
            Exit::Usage
        }
        (Ok(path), ConfigAction::Path) => {
            say(&path.display().to_string());
            Exit::Success
        }
        (Ok(path), ConfigAction::Show { format }) => match config::load(&path) {
            Err(error) => {
                complain(&error.to_string());
                Exit::Usage
            }
            Ok(loaded) => {
                loaded.unknown.iter().for_each(|key| {
                    complain(&format!("{path}: {key}", path = path.display()));
                });
                show(&loaded.config, *format)
            }
        },
    }
}

fn show(settings: &ConfigV1, format: Format) -> Exit {
    match format {
        Format::Human => toml::to_string(settings).map_err(|error| error.to_string()),
        Format::Json => serde_json::to_string(settings).map_err(|error| error.to_string()),
    }
    .map_or_else(
        |error| {
            complain(&error);
            Exit::Usage
        },
        |text| {
            say(text.trim_end());
            Exit::Success
        },
    )
}

/// A line on stdout; a reader that went away isn't an error worth reporting.
fn say(line: &str) {
    drop(writeln!(io::stdout().lock(), "{line}"));
}

fn complain(line: &str) {
    drop(writeln!(io::stderr().lock(), "calibre-files: {line}"));
}
