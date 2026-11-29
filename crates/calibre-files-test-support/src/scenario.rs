// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The core driven with fixed answers, as the oracle and the Windows gate run it: a scenario in,
//! a flat verdict out, with no wall-clock or path in it so two runs compare byte for byte.

use std::io::Write;
use std::rc::Rc;

use async_io::Timer;
use calibre_files_core::{
    BookOutcome, ConfirmDevice, Core, DiscoveryStatus, Event, EventKind, ExtendTimeout,
    Milliseconds, Observer, ReportReason, SessionReport, StartSend, StartSendError,
};
use calibre_files_protocol::{DeclineReason, Fate, Lpath};
use futures_lite::future;
use serde::{Deserialize, Serialize};

use crate::hook::Chunked;

/// Reads small enough that a stop lands inside a test book.
pub const SMALL_READS: usize = 256;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    pub send: StartSend,
    pub answer: Option<Answer>,
    pub stop: Option<Stop>,
}

/// How the scripted user answers the confirmation, once asked.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub action: Action,
    /// Push the confirmation deadline out by this much first.
    pub extend_by: Option<Milliseconds>,
    /// Then wait this long before answering.
    pub after: Milliseconds,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub enum Action {
    Accept,
    Decline,
    Cancel,
}

/// `cancels` cancels, issued as the `read`th small read of book bytes completes.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stop {
    pub read: usize,
    pub cancels: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Verdict {
    pub reason: Reason,
    pub attempts: u8,
    pub device: bool,
    pub books: Box<[BookVerdict]>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BookVerdict {
    pub lpath: Option<Lpath>,
    pub fate: FateName,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Reason {
    Completed,
    NoDevice,
    AttemptsExhausted,
    DeclinedByUser,
    DeclinedByTimeout,
    Cancelled,
    Aborted,
    Failed,
    WriteTimedOut,
    Listener,
    NothingToSend,
    NotStarted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FateName {
    Delivered,
    Refused,
    SkippedUnacceptedExtension,
    PossiblyPartial,
    NotSent,
    Unreadable,
    NoExtension,
    TooLarge,
    Unnameable,
}

impl From<&SessionReport> for Verdict {
    fn from(report: &SessionReport) -> Self {
        Self {
            reason: match &report.reason {
                ReportReason::Completed => Reason::Completed,
                ReportReason::NoDevice => Reason::NoDevice,
                ReportReason::AttemptsExhausted => Reason::AttemptsExhausted,
                ReportReason::Declined(DeclineReason::User) => Reason::DeclinedByUser,
                ReportReason::Declined(DeclineReason::Timeout) => Reason::DeclinedByTimeout,
                ReportReason::Cancelled => Reason::Cancelled,
                ReportReason::Aborted => Reason::Aborted,
                ReportReason::Failed(_) => Reason::Failed,
                ReportReason::WriteTimedOut => Reason::WriteTimedOut,
                ReportReason::Listener(_) => Reason::Listener,
                ReportReason::NotStarted(_) => Reason::NotStarted,
                ReportReason::NothingToSend => Reason::NothingToSend,
            },
            attempts: report.attempts,
            device: report.device.is_some(),
            books: report
                .books
                .iter()
                .map(|book| BookVerdict {
                    lpath: book.lpath.clone(),
                    fate: match &book.outcome {
                        BookOutcome::Sent(Fate::Delivered) => FateName::Delivered,
                        BookOutcome::Sent(Fate::Refused { .. }) => FateName::Refused,
                        BookOutcome::Sent(Fate::SkippedUnacceptedExtension) => {
                            FateName::SkippedUnacceptedExtension
                        }
                        BookOutcome::Sent(Fate::PossiblyPartial) => FateName::PossiblyPartial,
                        BookOutcome::Sent(Fate::NotSent) => FateName::NotSent,
                        BookOutcome::Unreadable(_) => FateName::Unreadable,
                        BookOutcome::NoExtension => FateName::NoExtension,
                        BookOutcome::TooLarge => FateName::TooLarge,
                        BookOutcome::Unnameable => FateName::Unnameable,
                    },
                })
                .collect(),
        }
    }
}

/// Run `scenario` to its report, announcing `listening <json>` on stdout as soon as the core
/// listens, so a harness knows when to start the reader.
///
/// # Errors
///
/// When the session couldn't start.
pub async fn run(scenario: Scenario) -> Result<Verdict, StartSendError> {
    use futures_lite::FutureExt;

    let chunked = Chunked::new(if scenario.stop.is_some() {
        SMALL_READS
    } else {
        usize::MAX
    });
    let hooks = chunked.hooks();
    let core = Rc::new(Core::with_hooks(chunked));
    if let Some(stop) = scenario.stop {
        let weak = Rc::downgrade(&core);
        hooks.arm(
            stop.read,
            Box::new(move || {
                if let Some(core) = weak.upgrade() {
                    (0..stop.cancels).for_each(|_| {
                        drop(core.request(calibre_files_core::Cancel {
                            session: calibre_files_core::SessionId(1),
                        }));
                    });
                }
            }),
        );
    }
    let observer = core.observe();
    core.request(scenario.send)
        .or(async {
            user(&core, &observer, scenario.answer).await;
            future::pending().await
        })
        .await
        .map(|report| Verdict::from(&report))
}

/// The scripted user: says where the core listens, and answers the confirmation as told.
async fn user<H: calibre_files_core::Hooks>(
    core: &Core<H>,
    observer: &Observer<Event>,
    answer: Option<Answer>,
) {
    match observer.next().await.map(|event| event.kind) {
        None | Some(EventKind::SessionEnded { .. }) => {}
        Some(EventKind::Listening {
            port, discovery, ..
        }) => {
            announce(&format!(
                "listening {json}",
                json = serde_json::to_string(&Listening { port, discovery }).unwrap_or_default()
            ));
            Box::pin(user(core, observer, answer)).await;
        }
        Some(EventKind::ConfirmationRequested { .. }) => {
            if let Some(answer) = answer {
                if let Some(by) = answer.extend_by
                    && let Err(error) = core
                        .request(ExtendTimeout {
                            session: calibre_files_core::SessionId(1),
                            by,
                        })
                        .await
                {
                    tracing::warn!(?error, "scripted user: extending was refused");
                }
                Timer::after(core::time::Duration::from_millis(answer.after.0)).await;
                match answer.action {
                    Action::Accept | Action::Decline => {
                        if let Err(error) = core
                            .request(ConfirmDevice {
                                session: calibre_files_core::SessionId(1),
                                accept: answer.action == Action::Accept,
                            })
                            .await
                        {
                            tracing::warn!(?error, "scripted user: answering was refused");
                        }
                    }
                    Action::Cancel => drop(core.request(calibre_files_core::Cancel {
                        session: calibre_files_core::SessionId(1),
                    })),
                }
            }
            Box::pin(user(core, observer, None)).await;
        }
        Some(_) => Box::pin(user(core, observer, answer)).await,
    }
}

/// Where the core listens, as the harness reads it.
#[derive(Serialize)]
struct Listening {
    port: u16,
    discovery: DiscoveryStatus,
}

/// One line on stdout, flushed at once: the harness waits on it.
pub fn announce(line: &str) {
    let mut stdout = std::io::stdout().lock();
    drop(writeln!(stdout, "{line}").and_then(|()| stdout.flush()));
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_session_that_cannot_start_ends_the_run_with_its_error() {
        use core::net::Ipv4Addr;
        use core::time::Duration;
        use std::net::TcpListener;

        use calibre_files_core::{
            Admission, Discovery, SendOptions, SourcePolicy, StartFailure, StartSend,
            StartSendError,
        };
        use futures_lite::FutureExt;

        use super::{Scenario, run};

        let held = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
        let port = held.local_addr().unwrap().port();
        let dir = tempfile::tempdir().unwrap();
        let book = dir.path().join("Book - Ann.txt");
        std::fs::write(&book, b"text").unwrap();
        let scenario = Scenario {
            send: StartSend {
                books: Box::new([calibre_files_core::BookFile(book.to_str().unwrap().into())]),
                options: SendOptions {
                    port,
                    connect_timeout: crate::CONNECT_TIMEOUT,
                    admission: Admission::Open,
                    sources: SourcePolicy::default(),
                    discovery: Discovery::Off,
                },
            },
            answer: None,
            stop: None,
        };
        let outcome = async_io::block_on(run(scenario).or(async {
            async_io::Timer::after(Duration::from_millis(crate::CONNECT_TIMEOUT.0)).await;
            panic!(
                "the run is still waiting {timeout:?} after its session failed to start",
                timeout = crate::CONNECT_TIMEOUT
            );
        }));
        assert_eq!(
            outcome,
            Err(StartSendError::NotStarted(StartFailure::PortInUse { port }))
        );
    }
}
