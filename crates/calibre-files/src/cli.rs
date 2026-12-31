// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::num::NonZeroU16;
use std::ffi::OsString;
use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

use crate::config::Seconds;
use crate::ui::Ui;

#[derive(Debug, Parser)]
#[command(
    name = "calibre-files",
    version,
    about = "Send books to KOReader over calibre's wireless protocol",
    arg_required_else_help = true,
    args_conflicts_with_subcommands = true,
    subcommand_negates_reqs = true
)]
pub struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    #[command(flatten)]
    send: Option<SendArgs>,
}

impl Cli {
    /// # Errors
    ///
    /// When there is neither a command nor a book, as clap reports it.
    pub fn chosen(self) -> Result<Command, clap::Error> {
        use clap::CommandFactory;
        use clap::error::ErrorKind;

        self.command
            .or_else(|| self.send.map(Command::Send))
            .ok_or_else(|| Self::command().error(ErrorKind::MissingSubcommand, "no books"))
    }
}

/// A send that names no books, which [`Cli`] refuses.
///
/// ```
/// # use calibre_files::cli::without_books;
/// let port = |arguments: &[&str]| without_books(arguments).map(|send| send.port.map(u16::from));
/// assert_eq!(port(&["calibre-files"]), Some(None));
/// assert_eq!(port(&["calibre-files", "send", "--port", "9191"]), Some(Some(9191)));
/// assert_eq!(port(&["calibre-files", "a.epub"]), None);
/// assert_eq!(port(&["calibre-files", "--port", "0"]), None);
/// assert_eq!(port(&["calibre-files", "--help"]), None);
/// assert_eq!(port(&["calibre-files", "password"]), None);
/// ```
pub fn without_books(
    arguments: impl IntoIterator<Item: Into<OsString> + Clone>,
) -> Option<SendArgs> {
    use clap::{CommandFactory, FromArgMatches};

    let unneeded = |command: clap::Command| command.mut_arg("files", |files| files.required(false));
    let matches = unneeded(Cli::command())
        .arg_required_else_help(false)
        .mut_subcommand("send", unneeded)
        .try_get_matches_from(arguments)
        .ok()?;
    match matches.subcommand() {
        None => SendArgs::from_arg_matches(&matches),
        Some(("send", send)) => SendArgs::from_arg_matches(send),
        Some(_) => return None,
    }
    .ok()
    .filter(|send| send.files.is_empty())
}

/// Not cleaned as names are: here an unfinished escape sequence could swallow the rest of the
/// message.
#[must_use]
pub fn shown_error(refused: &clap::Error) -> String {
    use crate::text::is_unsafe;

    refused
        .to_string()
        .chars()
        .map(|character| {
            if character == '\n' || !is_unsafe(character) {
                character.to_string()
            } else {
                character.escape_default().to_string()
            }
        })
        .collect()
}

#[derive(Debug, Subcommand)]
pub enum Command {
    #[command(about = "Wait for KOReader's \"Connect to calibre\", then send it these books")]
    Send(SendArgs),
    /// The calibre wireless password, kept in the OS credential store.
    Password {
        #[command(subcommand)]
        action: PasswordAction,
    },
    /// This user's config.toml.
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },
    /// As the window that a right-click opens.
    #[command(name = "--right-clicked", long_flag = "right-clicked", hide = true)]
    RightClicked,
}

pub const RIGHT_CLICKED: &str = "--right-clicked";

#[derive(Debug, Args)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is one of clap's on/off flags"
)]
pub struct SendArgs {
    /// Book files, sent in this order; no patterns. With none, or with one folder, the TUI lets you
    /// choose them.
    #[arg(required = true, value_name = "FILE")]
    pub files: Vec<PathBuf>,
    /// Send without asking to confirm the reader.
    #[arg(long, short = 'y')]
    pub yes: bool,
    /// Replace the reader's different versions of the books without asking, throughout this run.
    #[arg(long)]
    pub replace: bool,
    /// Ask for the wireless password now, for this run only.
    #[arg(long)]
    pub password: bool,
    /// Don't answer discovery: only a reader set to this computer's address connects.
    #[arg(long)]
    pub no_discovery: bool,
    #[arg(long, value_name = "PORT")]
    pub port: Option<NonZeroU16>,
    /// How long to wait for a reader to connect.
    #[arg(long, value_name = "SECONDS")]
    pub timeout: Option<Seconds>,
    /// How long to wait for the answer to each question.
    #[arg(long, value_name = "SECONDS")]
    pub confirmation_timeout: Option<Seconds>,
    /// A live screen or printed lines [default: the TUI at a terminal, the console elsewhere].
    ///
    /// After a send that wasn't stopped, the TUI stays open, and Enter leads to the list of books,
    /// to send more. Its exit code is then that of the worst send.
    #[arg(long, value_enum)]
    pub ui: Option<Ui>,
    /// Also print each book's progress; for the console.
    #[arg(long, conflicts_with = "quiet")]
    pub progress: bool,
    /// Print only errors and the summary; for the console.
    #[arg(long)]
    pub quiet: bool,
    #[arg(long, value_enum, default_value_t)]
    pub format: Format,
    /// Start each line on stdout with the time it was printed; for the console.
    #[arg(long)]
    pub timestamps: bool,
    #[arg(
        long,
        value_name = "FILTER",
        help = "Diagnostic log filter, in RUST_LOG's syntax; overrides RUST_LOG"
    )]
    pub log: Option<String>,
    /// Append the diagnostic log to this file instead of stderr; the TUI needs it to log at all.
    #[arg(long, value_name = "PATH")]
    pub log_file: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum)]
pub enum Format {
    #[default]
    Human,
    Json,
}

#[derive(Debug, Subcommand)]
pub enum PasswordAction {
    /// Ask for the password and store it.
    Set,
    /// Remove the stored password.
    Clear,
    /// Say whether a password is stored.
    Status,
}

#[derive(Debug, Subcommand)]
pub enum ConfigAction {
    /// Print where config.toml is.
    Path,
    /// Print the settings in force.
    Show {
        #[arg(long, value_enum, default_value_t)]
        format: Format,
    },
}

#[cfg(test)]
mod tests {
    use clap::{CommandFactory, Parser, error::ErrorKind};
    use rstest::rstest;

    use super::{Cli, Command, Format};

    #[test]
    fn the_definition_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn send_takes_its_flags() {
        let Command::Send(send) = Cli::try_parse_from([
            "calibre-files",
            "send",
            "--yes",
            "--replace",
            "--no-discovery",
            "--port",
            "9191",
            "--timeout",
            "30",
            "--confirmation-timeout",
            "45",
            "--format",
            "json",
            "a.epub",
            "b.epub",
        ])
        .unwrap()
        .chosen()
        .unwrap() else {
            panic!("not a send")
        };
        assert!(send.yes && send.replace && send.no_discovery && !send.password);
        assert_eq!(send.port.map(u16::from), Some(9191));
        assert_eq!(send.timeout.map(u64::from), Some(30));
        assert_eq!(send.confirmation_timeout.map(u64::from), Some(45));
        assert_eq!(send.format, Format::Json);
        assert_eq!(send.files.len(), 2);
    }

    #[rstest]
    #[case::no_files(&["send"], ErrorKind::MissingRequiredArgument)]
    #[case::progress_and_quiet(&["send", "--progress", "--quiet", "a.epub"], ErrorKind::ArgumentConflict)]
    #[case::port_zero(&["send", "--port", "0", "a.epub"], ErrorKind::ValueValidation)]
    #[case::timeout_zero(&["send", "--timeout", "0", "a.epub"], ErrorKind::ValueValidation)]
    #[case::timeout_fraction(&["send", "--timeout", "1.5", "a.epub"], ErrorKind::ValueValidation)]
    #[case::unknown_ui(&["send", "--ui", "gui", "a.epub"], ErrorKind::InvalidValue)]
    #[case::unknown_format(&["send", "--format", "xml", "a.epub"], ErrorKind::InvalidValue)]
    #[case::unknown_password_action(&["password", "show"], ErrorKind::InvalidSubcommand)]
    fn a_usage_error_is_refused(#[case] args: &[&str], #[case] kind: ErrorKind) {
        let error =
            Cli::try_parse_from(core::iter::once("calibre-files").chain(args.iter().copied()))
                .unwrap_err();
        assert_eq!(error.kind(), kind);
        assert_eq!(error.exit_code(), 2);
    }

    #[rstest]
    #[case::a_file_taken_for_a_flag(
        &["calibre-files", "send", "--\u{1b}]0;Ann\u{202e}.txt"],
        "error: unexpected argument '--\\u{1b}]0;Ann\\u{202e}.txt' found\n\n  \
         tip: to pass '--\\u{1b}]0;Ann\\u{202e}.txt' as a value, use \
         '-- --\\u{1b}]0;Ann\\u{202e}.txt'\n\n\
         Usage: calibre-files send [OPTIONS] <FILE>...\n\n\
         For more information, try '--help'.\n"
    )]
    #[case::a_value(
        &["calibre-files", "send", "--port", "\u{9b}31m9\n0\r", "a.txt"],
        "error: invalid value '\\u{9b}31m9\n0\\r' for '--port <PORT>': invalid digit found in string\n\n\
         For more information, try '--help'.\n"
    )]
    #[case::the_programs_own_name(
        &["cal\u{1b}]0;ibre-files", "password", "set", "x"],
        "error: unexpected argument 'x' found\n\n\
         Usage: cal\\u{1b}]0;ibre-files password set\n\n\
         For more information, try '--help'.\n"
    )]
    fn a_usage_error_keeps_its_lines_and_escapes_its_controls(
        #[case] args: &[&str],
        #[case] shown: &str,
    ) {
        use super::shown_error;

        let error = Cli::try_parse_from(args).unwrap_err();
        assert_eq!(shown_error(&error), shown);
    }

    #[test]
    fn a_right_clicks_window_is_asked_for_by_a_flag_that_help_leaves_out() {
        use super::RIGHT_CLICKED;

        let chosen = Cli::try_parse_from(["calibre-files", RIGHT_CLICKED]).unwrap();
        assert!(matches!(chosen.chosen(), Ok(Command::RightClicked)));
        let help = Cli::command().render_long_help().to_string();
        assert!(!help.contains("right"), "{help}");
        assert_eq!(
            files(&["right-clicked"]),
            Ok(vec!["right-clicked".to_owned()])
        );
    }

    #[test]
    fn a_bare_invocation_prints_usage_and_is_a_usage_error() {
        let error = Cli::try_parse_from(["calibre-files"]).unwrap_err();
        assert_eq!(
            error.kind(),
            ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
        );
        assert_eq!(error.exit_code(), 2);
        assert!(
            error
                .to_string()
                .contains("Usage: calibre-files [OPTIONS] <FILE>...")
        );
    }

    fn files(args: &[&str]) -> Result<Vec<String>, ErrorKind> {
        match Cli::try_parse_from(core::iter::once("calibre-files").chain(args.iter().copied()))
            .and_then(Cli::chosen)
        {
            Ok(Command::Send(send)) => Ok(send
                .files
                .iter()
                .map(|file| file.to_str().unwrap().to_owned())
                .collect()),
            Ok(other) => panic!("not a send: {other:?}"),
            Err(error) => Err(error.kind()),
        }
    }

    #[rstest]
    #[case::bare(&["a.epub"], &["a.epub"])]
    #[case::flags_first(&["--yes", "a.epub", "b.epub"], &["a.epub", "b.epub"])]
    #[case::flags_last(&["a.epub", "--yes"], &["a.epub"])]
    #[case::the_command(&["send", "a.epub"], &["a.epub"])]
    #[case::a_file_named_send_by_path(&["./send"], &["./send"])]
    #[case::a_file_named_send_escaped(&["--", "send"], &["send"])]
    #[case::a_file_named_send_sent(&["send", "send"], &["send"])]
    #[case::a_file_named_send_after_a_book(&["a.epub", "send"], &["a.epub", "send"])]
    #[case::a_mistyped_command_is_a_missing_file(&["pasword", "set"], &["pasword", "set"])]
    fn books_without_a_command_are_sent(#[case] args: &[&str], #[case] sent: &[&str]) {
        assert_eq!(
            files(args),
            Ok(sent.iter().map(|&file| file.to_owned()).collect())
        );
    }

    #[rstest]
    #[case::the_command_alone(&["send"], ErrorKind::MissingRequiredArgument)]
    #[case::flags_alone(&["--yes"], ErrorKind::MissingRequiredArgument)]
    #[case::an_escape_alone(&["--"], ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand)]
    #[case::bare_conflict(&["--progress", "--quiet", "a.epub"], ErrorKind::ArgumentConflict)]
    fn no_books_is_a_usage_error(#[case] args: &[&str], #[case] kind: ErrorKind) {
        assert_eq!(files(args), Err(kind));
    }

    #[test]
    fn version_names_the_program_and_its_version_only() {
        let error = Cli::try_parse_from(["calibre-files", "--version"]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::DisplayVersion);
        assert_eq!(
            error.to_string(),
            format!(
                "calibre-files {version}\n",
                version = env!("CARGO_PKG_VERSION")
            )
        );
    }
}
