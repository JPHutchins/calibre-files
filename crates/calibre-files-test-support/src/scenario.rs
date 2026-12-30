// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! A verdict has no wall-clock or path in it, so two runs compare byte for byte.

use std::io::Write;
use std::rc::Rc;

use async_io::Timer;
use calibre_files_core::{
    BookFile, BookOutcome, ConfirmDevice, Core, DiscoveryStatus, Event, EventKind, ExtendTimeout,
    Hooks, Listen, Milliseconds, Observer, ReportReason, SessionReport, StartSend, StartSendError,
    Version,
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
    /// Listens without the books, and chooses them this long after the reader has told its list
    /// and they are marked. One that leaves before is waited for again.
    pub chooses_after: Option<Milliseconds>,
    /// Chosen after the first send, once the reader has told its list and they are marked; the
    /// session is stopped after them. Only for a session that goes on.
    #[serde(default)]
    pub then: Box<[BookFile]>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub action: Action,
    /// Extended before the wait for `after`.
    pub extend_by: Option<Milliseconds>,
    pub after: Milliseconds,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub enum Action {
    Accept,
    Decline,
    Cancel,
}

/// `read` counts small reads of book bytes.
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
    /// While the books were chosen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen: Option<ChosenVerdict>,
    /// Those after which the session went on.
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    pub sends: Box<[SendVerdict]>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SendVerdict {
    pub reason: Reason,
    pub books: Box<[BookVerdict]>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChosenVerdict {
    pub readers_gone: usize,
    /// By the list of the reader that stayed.
    pub marks: Box<[Version]>,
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
    LeftOut,
    PossiblyPartial,
    NotSent,
    Unreadable,
    NoExtension,
    TooLarge,
    Unnameable,
    SameNameAs,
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
                        BookOutcome::Sent(Fate::LeftOut { .. }) => FateName::LeftOut,
                        BookOutcome::Sent(Fate::PossiblyPartial) => FateName::PossiblyPartial,
                        BookOutcome::Sent(Fate::NotSent) => FateName::NotSent,
                        BookOutcome::Unreadable(_) => FateName::Unreadable,
                        BookOutcome::NoExtension => FateName::NoExtension,
                        BookOutcome::TooLarge => FateName::TooLarge,
                        BookOutcome::Unnameable => FateName::Unnameable,
                        BookOutcome::SameNameAs(_) => FateName::SameNameAs,
                    },
                })
                .collect(),
            chosen: None,
            sends: Box::new([]),
        }
    }
}

/// Announces `listening <json>` on stdout as soon as the core listens, so a harness knows when to
/// start the reader.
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
    let [observer, choosing, seen, ended] = core::array::from_fn(|_| core.observe());
    let then = scenario.then;
    let marks = scenario.chooses_after.is_some() || !then.is_empty();
    let books = scenario.send.books.clone();
    match scenario.chooses_after {
        None => core.request(scenario.send),
        Some(_) => core.request(Listen {
            options: scenario.send.options,
        }),
    }
    .or(async {
        future::zip(user(&core, &observer, scenario.answer), async {
            if let Some(after) = scenario.chooses_after {
                choose(&core, &choosing, &books, after).await;
            }
            if !then.is_empty() {
                choose_more(&core, &choosing, &then).await;
            }
        })
        .await;
        future::pending().await
    })
    .await
    .map(|report| Verdict {
        chosen: marks.then(|| while_choosing(&seen)),
        sends: sends(&ended),
        ..Verdict::from(&report)
    })
}

async fn choose<H: Hooks>(
    core: &Core<H>,
    observer: &Observer<Event>,
    books: &[BookFile],
    after: Milliseconds,
) {
    use calibre_files_core::{MarkBooks, SendChosen, SessionId};
    use futures_lite::FutureExt;

    let session = SessionId(1);
    once(observer, |kind| *kind == EventKind::ListRead).await;
    let chosen = async {
        let marked = core
            .request(MarkBooks {
                session,
                books: books.into(),
            })
            .await;
        Timer::after(core::time::Duration::from_millis(after.0)).await;
        let chosen = core
            .request(SendChosen {
                session,
                books: books.into(),
            })
            .await;
        tracing::info!(?marked, ?chosen, "scripted user: chose");
        true
    }
    .or(async {
        once(observer, |kind| {
            matches!(kind, EventKind::ReaderGone { .. })
        })
        .await;
        false
    })
    .await;
    if !chosen {
        Box::pin(choose(core, observer, books, after)).await;
    }
}

async fn choose_more<H: Hooks>(core: &Core<H>, observer: &Observer<Event>, books: &[BookFile]) {
    use calibre_files_core::{Cancel, SessionId};

    let sent = |kind: &EventKind| matches!(kind, EventKind::SendEnded { .. });
    once(observer, sent).await;
    choose(core, observer, books, Milliseconds(0)).await;
    once(observer, sent).await;
    let stopped = core
        .request(Cancel {
            session: SessionId(1),
        })
        .await;
    tracing::info!(?stopped, "scripted user: stopped");
}

/// Never, when the session ends first.
async fn once(observer: &Observer<Event>, wanted: impl Fn(&EventKind) -> bool) {
    match observer.next().await {
        Some(event) if wanted(&event.kind) => {}
        Some(_) => Box::pin(once(observer, wanted)).await,
        None => future::pending().await,
    }
}

fn sends(ended: &Observer<Event>) -> Box<[SendVerdict]> {
    so_far(ended)
        .filter_map(|event| match event.kind {
            EventKind::SendEnded { report } => {
                let Verdict { reason, books, .. } = Verdict::from(&report);
                Some(SendVerdict { reason, books })
            }
            _ => None,
        })
        .collect()
}

fn so_far(observer: &Observer<Event>) -> impl Iterator<Item = Event> {
    core::iter::from_fn(|| future::block_on(future::poll_once(observer.next())).flatten())
}

fn while_choosing(seen: &Observer<Event>) -> ChosenVerdict {
    so_far(seen).fold(
        ChosenVerdict {
            readers_gone: 0,
            marks: Box::new([]),
        },
        |so_far, event| match event.kind {
            EventKind::ReaderGone { .. } => ChosenVerdict {
                readers_gone: so_far.readers_gone.saturating_add(1),
                marks: Box::new([]),
            },
            EventKind::BooksMarked { marks } => ChosenVerdict {
                marks: so_far
                    .marks
                    .into_iter()
                    .chain(marks.iter().map(|mark| mark.version))
                    .collect(),
                ..so_far
            },
            _ => so_far,
        },
    )
}

async fn user<H: Hooks>(core: &Core<H>, observer: &Observer<Event>, answer: Option<Answer>) {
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

#[derive(Serialize)]
struct Listening {
    port: u16,
    discovery: DiscoveryStatus,
}

/// Flushed at once: the harness waits on it.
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
            Admission, AfterSend, Discovery, Replace, SendOptions, SourcePolicy, StartFailure,
            StartSend, StartSendError,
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
                    replace: Replace::Always,
                    after: AfterSend::End,
                },
            },
            answer: None,
            stop: None,
            chooses_after: None,
            then: Box::new([]),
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
