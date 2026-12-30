// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Everything that can be refused is refused before anything listens.

pub mod confirm;
mod early;
mod perform;
pub mod run;

use core::fmt;
use std::path::PathBuf;

use calibre_files_core::{
    Admission, AfterSend, BookFile, Discovery, Milliseconds, Replace, SendOptions, SourcePolicy,
};
use calibre_files_frontend::{Named, Place};
use calibre_files_protocol::Password;

use crate::cli::{Format, SendArgs};
use crate::config::ConfigV1;
use crate::console::{Settings, Verbosity};
use crate::password::command::{self, CommandError, HiddenPrompt};
use crate::password::{CredentialStore, StoreError};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub books: Box<[BookFile]>,
    pub options: SendOptions,
    pub settings: Settings,
}

/// Where the list of books begins.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Start {
    Folder(Place),
    /// After a send of these.
    Books(Named),
}

#[derive(Debug)]
pub enum Refusal {
    NotUtf8(PathBuf),
    Store(StoreError),
    Password(CommandError),
    ConfirmationRequired,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Asking {
    pub stdin_is_a_terminal: bool,
    pub about_books: bool,
}

/// # Errors
///
/// A path that isn't UTF-8, a credential store that failed, a password that couldn't be read,
/// or a confirmation that nobody could answer.
pub fn plan(
    args: &SendArgs,
    config: &ConfigV1,
    store: &impl CredentialStore,
    prompt: &impl HiddenPrompt,
    asking: Asking,
) -> Result<Plan, Refusal> {
    let books = args
        .files
        .iter()
        .map(|path| {
            path.to_str()
                .map(|utf8| BookFile(utf8.into()))
                .ok_or_else(|| Refusal::NotUtf8(path.clone()))
        })
        .collect::<Result<Box<[BookFile]>, Refusal>>()?;
    let password = password(args.password, store, prompt)?;
    let admission = admission(password, args, config);
    let asks = args.format != Format::Json;
    if matches!(admission, Admission::Confirm { .. }) && !(asks && asking.stdin_is_a_terminal) {
        return Err(Refusal::ConfirmationRequired);
    }
    Ok(Plan {
        books,
        options: SendOptions {
            port: args.port.unwrap_or(config.port).get(),
            connect_timeout: Milliseconds(
                args.timeout.unwrap_or(config.connect_timeout_secs).millis(),
            ),
            admission,
            sources: SourcePolicy::default(),
            discovery: if config.discovery && !args.no_discovery {
                Discovery::Answer
            } else {
                Discovery::Off
            },
            replace: replace(args, config, asks && asking.about_books),
            after: AfterSend::End,
        },
        settings: Settings {
            format: args.format,
            verbosity: match (args.quiet, args.progress) {
                (true, _) => Verbosity::Quiet,
                (false, true) => Verbosity::Progress,
                (false, false) => Verbosity::Milestones,
            },
            timestamps: args.timestamps,
        },
    })
}

/// # Errors
///
/// When the folder's whole path isn't UTF-8.
pub fn start(files: &[PathBuf]) -> Result<Start, Refusal> {
    use crate::folders;

    match files {
        [] => Ok(Start::Folder(folders::start())),
        [folder] if folder.is_dir() => folders::given(folder).map(Start::Folder).ok_or_else(|| {
            Refusal::NotUtf8(std::path::absolute(folder).unwrap_or_else(|_| folder.clone()))
        }),
        books => Ok(Start::Books(folders::named(books))),
    }
}

/// A store that exists but fails is an error, never a silent send without the password.
fn password(
    ask: bool,
    store: &impl CredentialStore,
    prompt: &impl HiddenPrompt,
) -> Result<Option<Password>, Refusal> {
    if ask {
        command::for_this_session(prompt)
            .map(|secret| Some(secret.password()))
            .map_err(Refusal::Password)
    } else {
        match store.get() {
            Ok(stored) => Ok(stored),
            Err(StoreError::Unavailable) => {
                tracing::debug!("no credential store; sending without a password");
                Ok(None)
            }
            Err(failed) => Err(Refusal::Store(failed)),
        }
    }
}

fn admission(password: Option<Password>, args: &SendArgs, config: &ConfigV1) -> Admission {
    match password {
        Some(password) => Admission::Password(password),
        None if args.yes || !config.confirm => Admission::Open,
        None => Admission::Confirm {
            timeout: time_to_answer(args, config),
        },
    }
}

fn replace(args: &SendArgs, config: &ConfigV1, can_ask: bool) -> Replace {
    if args.replace || config.replace {
        Replace::Always
    } else if can_ask {
        Replace::Ask {
            timeout: time_to_answer(args, config),
        }
    } else {
        Replace::Never
    }
}

fn time_to_answer(args: &SendArgs, config: &ConfigV1) -> Milliseconds {
    Milliseconds(
        args.confirmation_timeout
            .unwrap_or(config.confirmation_timeout_secs)
            .millis(),
    )
}

impl fmt::Display for Refusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        use calibre_files_frontend::shown_path;

        match self {
            Self::NotUtf8(path) => write!(
                formatter,
                "{path}: the name isn't valid UTF-8, which the reader needs",
                path = shown_path(path)
            ),
            Self::Store(error) => write!(formatter, "{error}"),
            Self::Password(error) => write!(formatter, "{error}"),
            Self::ConfirmationRequired => {
                formatter.write_str("confirmation required: pass --yes or set a password")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use core::cell::RefCell;
    use std::io;

    use calibre_files_core::{Admission, Discovery, Milliseconds, Replace};
    use clap::Parser;
    use rstest::rstest;

    use super::{Asking, Plan, Refusal, plan};
    use crate::cli::{Cli, Command, SendArgs};
    use crate::config::{ConfigV1, Seconds};
    use crate::console::Verbosity;
    use crate::password::command::HiddenPrompt;
    use crate::password::memory::MemoryStore;
    use crate::password::{Failure, StoreError};

    const TERMINAL: Asking = Asking {
        stdin_is_a_terminal: true,
        about_books: true,
    };
    const PIPE: Asking = Asking {
        stdin_is_a_terminal: false,
        about_books: false,
    };
    const ONLY_THE_CONFIRMATION: Asking = Asking {
        stdin_is_a_terminal: true,
        about_books: false,
    };

    struct Typed(Option<&'static str>);

    impl HiddenPrompt for Typed {
        fn ask(&self, _: &str) -> io::Result<String> {
            self.0
                .map(str::to_owned)
                .ok_or_else(|| io::Error::from(io::ErrorKind::UnexpectedEof))
        }
    }

    fn args(flags: &[&str]) -> SendArgs {
        let Command::Send(args) = Cli::try_parse_from(
            ["calibre-files", "send"]
                .into_iter()
                .chain(flags.iter().copied())
                .chain(["Hobbit - Tolkien.epub"]),
        )
        .unwrap()
        .chosen()
        .unwrap() else {
            panic!("not a send")
        };
        args
    }

    fn stored(password: &str) -> MemoryStore {
        MemoryStore::Holding(RefCell::new(Some(password.into())))
    }

    fn planned(
        flags: &[&str],
        config: &ConfigV1,
        store: &MemoryStore,
        asking: Asking,
    ) -> Result<Plan, Refusal> {
        plan(&args(flags), config, store, &Typed(Some("typed")), asking)
    }

    fn admission(flags: &[&str], store: &MemoryStore, asking: Asking) -> Admission {
        planned(flags, &ConfigV1::default(), store, asking)
            .unwrap()
            .options
            .admission
    }

    #[test]
    fn a_stored_password_admits_by_password_even_with_yes() {
        assert!(matches!(
            admission(&["--yes"], &stored("secret"), PIPE),
            Admission::Password(_)
        ));
    }

    #[test]
    fn password_asks_now_and_never_consults_the_store() {
        assert!(matches!(
            admission(
                &["--password"],
                &MemoryStore::Failing(Failure::Locked),
                PIPE
            ),
            Admission::Password(_)
        ));
    }

    /// A second question would find nothing typed.
    struct Once(core::cell::Cell<Option<&'static str>>);

    impl HiddenPrompt for Once {
        fn ask(&self, _: &str) -> io::Result<String> {
            self.0
                .take()
                .map(str::to_owned)
                .ok_or_else(|| io::Error::from(io::ErrorKind::UnexpectedEof))
        }
    }

    #[test]
    fn a_session_password_is_asked_once_and_never_stored() {
        let store = MemoryStore::Holding(RefCell::new(None));
        let prompt = Once(core::cell::Cell::new(Some("typed")));
        let planned = plan(
            &args(&["--password"]),
            &ConfigV1::default(),
            &store,
            &prompt,
            PIPE,
        );
        assert!(matches!(
            planned.unwrap().options.admission,
            Admission::Password(_)
        ));
        assert_eq!(prompt.0.get(), None, "asked");
        assert!(
            matches!(&store, MemoryStore::Holding(held) if held.borrow().is_none()),
            "stored"
        );
    }

    const IN_30_SECONDS: Replace = Replace::Ask {
        timeout: Milliseconds(30_000),
    };

    #[rstest]
    #[case::confirmed(&[], TERMINAL, IN_30_SECONDS)]
    #[case::yes_answers_only_the_confirmation(&["--yes"], TERMINAL, IN_30_SECONDS)]
    #[case::a_password_answers_only_the_confirmation(&["--password"], TERMINAL, IN_30_SECONDS)]
    #[case::the_flag_goes_before_the_config(
        &["--yes", "--confirmation-timeout", "45"],
        TERMINAL,
        Replace::Ask { timeout: Milliseconds(45_000) }
    )]
    #[case::stdin_not_a_terminal(&["--yes"], PIPE, Replace::Never)]
    #[case::only_the_confirmation(&[], ONLY_THE_CONFIRMATION, Replace::Never)]
    #[case::json(&["--yes", "--format", "json"], TERMINAL, Replace::Never)]
    #[case::asked_for(&["--replace"], TERMINAL, Replace::Always)]
    #[case::asked_for_in_a_script(&["--yes", "--replace"], PIPE, Replace::Always)]
    fn different_versions_are_asked_about_where_somebody_can_answer(
        #[case] flags: &[&str],
        #[case] asking: Asking,
        #[case] replace: Replace,
    ) {
        let config = ConfigV1 {
            confirmation_timeout_secs: Seconds::try_from(30_u64).unwrap(),
            ..ConfigV1::default()
        };
        let planned = planned(flags, &config, &MemoryStore::Absent, asking);
        assert_eq!(planned.unwrap().options.replace, replace);
    }

    #[rstest]
    #[case::at_a_terminal(TERMINAL)]
    #[case::in_a_script(PIPE)]
    fn replace_true_in_the_config_replaces_without_asking(#[case] asking: Asking) {
        let config = ConfigV1 {
            replace: true,
            ..ConfigV1::default()
        };
        let planned = planned(&["--yes"], &config, &MemoryStore::Absent, asking);
        assert_eq!(planned.unwrap().options.replace, Replace::Always);
    }

    #[test]
    fn no_store_with_yes_admits_anyone() {
        assert_eq!(
            admission(&["--yes"], &MemoryStore::Absent, PIPE),
            Admission::Open
        );
    }

    #[test]
    fn a_failing_store_is_an_error_not_a_send_without_the_password() {
        assert!(matches!(
            planned(
                &["--yes"],
                &ConfigV1::default(),
                &MemoryStore::Failing(Failure::Locked),
                TERMINAL
            ),
            Err(Refusal::Store(StoreError::Failed(Failure::Locked)))
        ));
    }

    #[test]
    fn a_prompt_that_fails_is_an_error() {
        assert!(matches!(
            plan(
                &args(&["--password"]),
                &ConfigV1::default(),
                &MemoryStore::Absent,
                &Typed(None),
                TERMINAL
            ),
            Err(Refusal::Password(_))
        ));
    }

    #[test]
    fn at_a_terminal_the_user_confirms_within_the_confirmation_timeout() {
        assert_eq!(
            admission(
                &["--confirmation-timeout", "30"],
                &MemoryStore::Absent,
                TERMINAL
            ),
            Admission::Confirm {
                timeout: Milliseconds(30_000)
            }
        );
    }

    #[rstest]
    #[case::stdin_not_a_terminal(&[], PIPE)]
    #[case::json(&["--format", "json"], TERMINAL)]
    fn a_confirmation_nobody_can_answer_is_refused_before_listening(
        #[case] flags: &[&str],
        #[case] asking: Asking,
    ) {
        let refusal = planned(flags, &ConfigV1::default(), &MemoryStore::Absent, asking);
        assert!(matches!(refusal, Err(Refusal::ConfirmationRequired)));
        assert_eq!(
            refusal.unwrap_err().to_string(),
            "confirmation required: pass --yes or set a password"
        );
    }

    #[test]
    fn confirm_false_in_the_config_admits_anyone() {
        let config = ConfigV1 {
            confirm: false,
            ..ConfigV1::default()
        };
        assert_eq!(
            planned(&[], &config, &MemoryStore::Absent, PIPE)
                .unwrap()
                .options
                .admission,
            Admission::Open
        );
    }

    #[test]
    fn flags_override_the_config() {
        let config = ConfigV1 {
            port: 9191.try_into().unwrap(),
            connect_timeout_secs: Seconds::try_from(60_u64).unwrap(),
            ..ConfigV1::default()
        };
        let defaults = planned(&["--yes"], &config, &MemoryStore::Absent, PIPE).unwrap();
        assert_eq!(
            (
                defaults.options.port,
                defaults.options.connect_timeout,
                defaults.options.discovery
            ),
            (9191, Milliseconds(60_000), Discovery::Answer)
        );
        let flagged = planned(
            &[
                "--yes",
                "--port",
                "9292",
                "--timeout",
                "5",
                "--no-discovery",
                "--quiet",
            ],
            &config,
            &MemoryStore::Absent,
            PIPE,
        )
        .unwrap();
        assert_eq!(
            (
                flagged.options.port,
                flagged.options.connect_timeout,
                flagged.options.discovery
            ),
            (9292, Milliseconds(5_000), Discovery::Off)
        );
        assert_eq!(flagged.settings.verbosity, Verbosity::Quiet);
    }

    #[test]
    fn discovery_off_in_the_config_turns_it_off() {
        let config = ConfigV1 {
            discovery: false,
            ..ConfigV1::default()
        };
        assert_eq!(
            planned(&["--yes"], &config, &MemoryStore::Absent, PIPE)
                .unwrap()
                .options
                .discovery,
            Discovery::Off
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_path_that_isnt_utf8_is_refused_and_named_without_its_controls() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let mut args = args(&["--yes"]);
        args.files = vec![OsStr::from_bytes(b"boo\x1b]0;ks/caf\xe9\x1b[31m.epub").into()];
        let refusal = plan(
            &args,
            &ConfigV1::default(),
            &MemoryStore::Absent,
            &Typed(None),
            PIPE,
        )
        .unwrap_err();
        assert!(matches!(refusal, Refusal::NotUtf8(_)));
        assert_eq!(
            refusal.to_string(),
            "boo/caf\u{fffd}.epub: the name isn't valid UTF-8, which the reader needs"
        );
    }
}
