// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The process's exit status: one code per way a run can end.

use std::process::ExitCode;

use calibre_files_core::{BookOutcome, ReportReason, SessionReport, StartSendError};
use calibre_files_protocol::Fate;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    /// Every book delivered, or a command other than `send` succeeded.
    Success,
    Partial,
    /// A usage error, a bad setting, or nothing that could be sent.
    Usage,
    /// No reader connected in time, or every connection attempt failed.
    NoDevice,
    /// Declined at the confirmation, or cancelled.
    Stopped,
    Aborted,
    /// The session couldn't start, or the network failed.
    Network,
}

impl Exit {
    #[must_use]
    pub fn code(self) -> u8 {
        match self {
            Self::Success => 0,
            Self::Partial => 1,
            Self::Usage => 2,
            Self::NoDevice => 3,
            Self::Stopped => 4,
            Self::Aborted => 5,
            Self::Network => 6,
        }
    }

    /// How a `send` ended, from the core's answer to `StartSend`.
    #[must_use]
    pub fn of_send(outcome: &Result<SessionReport, StartSendError>) -> Self {
        match outcome {
            Ok(report) => Self::of_report(report),
            Err(StartSendError::NoBooks | StartSendError::TooManyBooks { .. }) => Self::Usage,
            Err(StartSendError::SessionBusy | StartSendError::NotStarted(_)) => Self::Network,
        }
    }

    #[must_use]
    pub fn of_report(report: &SessionReport) -> Self {
        match (&report.reason, Delivered::of(report)) {
            (ReportReason::Completed, Delivered::Every) => Self::Success,
            (ReportReason::Completed, Delivered::Some | Delivered::None) => Self::Partial,
            (ReportReason::Failed(_) | ReportReason::WriteTimedOut, Delivered::Every) => {
                Self::Success
            }
            (ReportReason::Failed(_) | ReportReason::WriteTimedOut, Delivered::Some) => {
                Self::Partial
            }
            (ReportReason::Failed(_) | ReportReason::WriteTimedOut, Delivered::None)
            | (ReportReason::Listener(_) | ReportReason::NotStarted(_), _) => Self::Network,
            (ReportReason::NothingToSend, _) => Self::Usage,
            (ReportReason::NoDevice | ReportReason::AttemptsExhausted, _) => Self::NoDevice,
            (ReportReason::Declined(_) | ReportReason::Cancelled, _) => Self::Stopped,
            (ReportReason::Aborted, _) => Self::Aborted,
        }
    }
}

/// How many of a session's books the reader confirmed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivered {
    Every,
    Some,
    None,
}

impl Delivered {
    #[must_use]
    pub fn of(report: &SessionReport) -> Self {
        let delivered = |book: &&calibre_files_core::BookReport| {
            book.outcome == BookOutcome::Sent(Fate::Delivered)
        };
        match (
            report.books.iter().filter(delivered).count(),
            report.books.len(),
        ) {
            (0, _) => Self::None,
            (count, all) if count == all => Self::Every,
            _ => Self::Some,
        }
    }
}

impl From<Exit> for ExitCode {
    fn from(exit: Exit) -> Self {
        Self::from(exit.code())
    }
}

#[cfg(test)]
mod tests {
    use calibre_files_core::{
        BookFile, BookOutcome, BookReport, IoKind, ReportReason, SessionId, SessionReport,
        StartFailure, StartSendError,
    };
    use calibre_files_protocol::{DeclineReason, DeviceText, Fate, Opcode, PeerText, SessionError};
    use rstest::rstest;

    use super::{Delivered, Exit};

    #[rstest]
    #[case(Exit::Success, 0)]
    #[case(Exit::Partial, 1)]
    #[case(Exit::Usage, 2)]
    #[case(Exit::NoDevice, 3)]
    #[case(Exit::Stopped, 4)]
    #[case(Exit::Aborted, 5)]
    #[case(Exit::Network, 6)]
    fn each_ending_has_its_own_code(#[case] exit: Exit, #[case] code: u8) {
        assert_eq!(exit.code(), code);
    }

    fn book(outcome: BookOutcome) -> BookReport {
        BookReport {
            book: BookFile("Book - Ann.epub".into()),
            lpath: None,
            outcome,
        }
    }

    const DELIVERED: BookOutcome = BookOutcome::Sent(Fate::Delivered);
    const PARTIAL: BookOutcome = BookOutcome::Sent(Fate::PossiblyPartial);
    const NOT_SENT: BookOutcome = BookOutcome::Sent(Fate::NotSent);

    fn report(reason: ReportReason, books: &[BookOutcome]) -> SessionReport {
        SessionReport {
            session: SessionId(1),
            reason,
            device: None,
            books: books.iter().cloned().map(book).collect(),
            attempts: 0,
        }
    }

    fn eject_unanswered() -> ReportReason {
        ReportReason::Failed(SessionError::ReplyTimeout {
            awaiting: Opcode::Noop,
        })
    }

    #[rstest]
    #[case::completed(ReportReason::Completed, &[DELIVERED, DELIVERED], Exit::Success)]
    #[case::completed_with_a_refusal(
        ReportReason::Completed,
        &[DELIVERED, BookOutcome::Sent(Fate::Refused { message: DeviceText::from(&PeerText::from("full")) })],
        Exit::Partial
    )]
    #[case::completed_with_none_delivered(
        ReportReason::Completed,
        &[BookOutcome::Sent(Fate::SkippedUnacceptedExtension), BookOutcome::NoExtension],
        Exit::Partial
    )]
    #[case::completed_with_an_unreadable_book(
        ReportReason::Completed,
        &[DELIVERED, BookOutcome::Unreadable(IoKind::PermissionDenied)],
        Exit::Partial
    )]
    #[case::eject_unanswered_after_every_book(eject_unanswered(), &[DELIVERED, DELIVERED], Exit::Success)]
    #[case::failed_after_some_books(eject_unanswered(), &[DELIVERED, NOT_SENT], Exit::Partial)]
    #[case::failed_before_any_book(ReportReason::Failed(SessionError::StreamFailed), &[NOT_SENT], Exit::Network)]
    #[case::write_timed_out_after_every_book(ReportReason::WriteTimedOut, &[DELIVERED], Exit::Success)]
    #[case::write_timed_out_after_some_books(ReportReason::WriteTimedOut, &[DELIVERED, PARTIAL], Exit::Partial)]
    #[case::write_timed_out_in_the_first_book(ReportReason::WriteTimedOut, &[PARTIAL, NOT_SENT], Exit::Network)]
    #[case::listener(ReportReason::Listener(IoKind::Other), &[NOT_SENT], Exit::Network)]
    #[case::not_started(ReportReason::NotStarted(StartFailure::PortInUse { port: 9090 }), &[NOT_SENT], Exit::Network)]
    #[case::nothing_to_send(ReportReason::NothingToSend, &[BookOutcome::TooLarge, BookOutcome::Unnameable], Exit::Usage)]
    #[case::no_device(ReportReason::NoDevice, &[NOT_SENT], Exit::NoDevice)]
    #[case::attempts_exhausted(ReportReason::AttemptsExhausted, &[NOT_SENT], Exit::NoDevice)]
    #[case::declined(ReportReason::Declined(DeclineReason::User), &[NOT_SENT], Exit::Stopped)]
    #[case::confirmation_timed_out(ReportReason::Declined(DeclineReason::Timeout), &[NOT_SENT], Exit::Stopped)]
    #[case::cancelled_after_a_delivery(ReportReason::Cancelled, &[DELIVERED, NOT_SENT], Exit::Stopped)]
    #[case::aborted(ReportReason::Aborted, &[DELIVERED, PARTIAL], Exit::Aborted)]
    fn each_report_maps_to_its_exit(
        #[case] reason: ReportReason,
        #[case] books: &[BookOutcome],
        #[case] exit: Exit,
    ) {
        assert_eq!(Exit::of_send(&Ok(report(reason, books))), exit);
    }

    #[rstest]
    #[case::session_busy(StartSendError::SessionBusy, Exit::Network)]
    #[case::no_books(StartSendError::NoBooks, Exit::Usage)]
    #[case::too_many_books(StartSendError::TooManyBooks { most: 10_000 }, Exit::Usage)]
    #[case::port_in_use(StartSendError::NotStarted(StartFailure::PortInUse { port: 9090 }), Exit::Network)]
    #[case::bind(StartSendError::NotStarted(StartFailure::Bind { port: 9090, kind: IoKind::PermissionDenied }), Exit::Network)]
    #[case::entropy(StartSendError::NotStarted(StartFailure::Entropy), Exit::Network)]
    #[case::helper(StartSendError::NotStarted(StartFailure::Helper { kind: IoKind::Other }), Exit::Network)]
    fn each_refusal_to_start_maps_to_its_exit(#[case] error: StartSendError, #[case] exit: Exit) {
        assert_eq!(Exit::of_send(&Err(error)), exit);
    }

    #[rstest]
    #[case(&[DELIVERED, DELIVERED], Delivered::Every)]
    #[case(&[DELIVERED, PARTIAL], Delivered::Some)]
    #[case(&[PARTIAL, NOT_SENT], Delivered::None)]
    #[case(&[], Delivered::None)]
    fn delivered_counts_the_confirmed_books(
        #[case] books: &[BookOutcome],
        #[case] delivered: Delivered,
    ) {
        assert_eq!(
            Delivered::of(&report(ReportReason::Completed, books)),
            delivered
        );
    }
}
