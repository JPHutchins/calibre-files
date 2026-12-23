// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use std::io::{self, Write};
use std::process::ExitCode;

use calibre_files::cli::{Cli, Command, ConfigAction, Format, PasswordAction, SendArgs};
use calibre_files::config::{self, ConfigV1};
use calibre_files::console::sink::Std;
use calibre_files::exit::Exit;
use calibre_files::logging::{self, Destination, FilterSource};
use calibre_files::password::OsStore;
use calibre_files::password::command::{self, CommandError, Done, Terminal};
use calibre_files::send::{self, Asking};
use calibre_files::tui::{self, screen::Palette};
use calibre_files::ui::{self, Surroundings, Terminals, Ui, Unusable};
use calibre_files_frontend::shown_path;
use clap::Parser;

fn main() -> ExitCode {
    match Cli::try_parse().and_then(Cli::chosen) {
        Ok(Command::Send(args)) => send(&args),
        Ok(Command::Password { action }) => password(&action),
        Ok(Command::Config { action }) => settings(&action),
        Err(refused) if refused.use_stderr() => choose_or_refuse(&refused),
        Err(asked_for) => asked_for.exit(),
    }
    .into()
}

fn choose_or_refuse(refused: &clap::Error) -> Exit {
    use calibre_files::cli::{shown_error, without_books};

    without_books(std::env::args_os())
        .filter(|args| choose_ui(args) == Ok(Ui::Tui))
        .map_or_else(
            || {
                drop(io::stderr().write_all(shown_error(refused).as_bytes()));
                Exit::Usage
            },
            |args| send(&args),
        )
}

fn send(args: &SendArgs) -> Exit {
    use std::io::IsTerminal;

    let ui = match choose_ui(args) {
        Ok(ui) => ui,
        Err(unusable) => {
            complain(&unusable.to_string());
            return Exit::Usage;
        }
    };
    let filter = FilterSource::choose(
        args.log.as_deref(),
        std::env::var("RUST_LOG").ok().as_deref(),
    );
    if let Err(error) = logging::install(&filter, Destination::choose(ui, args.log_file.as_deref()))
    {
        complain(&error.to_string());
        return Exit::Usage;
    }
    tracing::debug!(?ui, "chose the frontend");
    let Some(config) = settings_for_send() else {
        return Exit::Usage;
    };
    match send::plan(
        args,
        &config,
        &OsStore,
        &Terminal,
        Asking {
            stdin_is_a_terminal: io::stdin().is_terminal(),
            about_books: ui::can_ask_about_books(ui, environment("CI").as_deref()),
        },
    ) {
        Err(refusal) => {
            complain(&refusal.to_string());
            Exit::Usage
        }
        Ok(plan) => match ui {
            Ui::Console => send::run::run(plan, &send::confirm::Stdin, &Std),
            Ui::Tui => match send::start(&args.files) {
                Err(refusal) => {
                    complain(&refusal.to_string());
                    Exit::Usage
                }
                Ok(start) => tui::run(
                    plan,
                    start,
                    Palette::choose(std::env::var_os("NO_COLOR").as_deref()),
                    &Std,
                ),
            },
        },
    }
}

fn choose_ui(args: &SendArgs) -> Result<Ui, Unusable> {
    ui::choose(
        args.ui,
        args.format,
        &Surroundings {
            terminals: Terminals::of_this_process(),
            term: environment("TERM").as_deref(),
            ci: environment("CI").as_deref(),
        },
    )
}

fn environment(name: &str) -> Option<String> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(|value| value.to_string_lossy().into_owned())
}

fn settings_for_send() -> Option<ConfigV1> {
    match config::path() {
        Err(error) => {
            complain(&format!("{error}; using the default settings"));
            Some(ConfigV1::default())
        }
        Ok(path) => match config::load(&path) {
            Err(error) => {
                complain(&error.to_string());
                None
            }
            Ok(loaded) => {
                loaded.unknown.iter().for_each(|key| {
                    complain(&format!("{path}: {key}", path = shown_path(&path)));
                });
                Some(loaded.config)
            }
        },
    }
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
                    complain(&format!("{path}: {key}", path = shown_path(&path)));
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

/// A reader that went away isn't an error worth reporting.
fn say(line: &str) {
    drop(writeln!(io::stdout().lock(), "{line}"));
}

fn complain(line: &str) {
    drop(writeln!(io::stderr().lock(), "calibre-files: {line}"));
}
