// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use async_channel::Receiver;
use calibre_files_protocol::{EndReason, Fate};

use crate::Core;
use crate::api::{
    BookFile, BookOutcome, BookReport, ReportReason, SessionId, SessionReport, StartFailure,
    StartSendError, Stopped,
};
use crate::control::Control;
use crate::drive::{self, Ended};
use crate::hooks::Hooks;
use crate::picked::Picked;
use crate::reading::{Extension, refuse_extensions};

pub(crate) fn closed<H: Hooks>(
    core: &Core<H>,
    control: &Receiver<Control>,
    report: SessionReport,
    ended: &Ended,
) -> SessionReport {
    drive::resolve(&ended.cancels, &stopped(&report.reason));
    control.close();
    core::iter::from_fn(|| control.try_recv().ok())
        .for_each(|late| core.trace_core(late.refuse(&stopped(&report.reason))));
    core.ended(report)
}

/// A session that couldn't start ends like any other, before the error goes back.
pub(crate) fn not_started<H: Hooks>(
    core: &Core<H>,
    id: SessionId,
    picked: Option<Picked>,
    control: &Receiver<Control>,
    extensions: Vec<Extension>,
    failure: StartFailure,
) -> StartSendError {
    refuse_extensions(core, extensions);
    let ended = Ended::stopped_before_listening(picked, ReportReason::NotStarted(failure.clone()));
    closed(core, control, report(id, &ended, &[]), &ended);
    StartSendError::NotStarted(failure)
}

/// Books past the end of those prepared were never read, or not to their end.
pub(crate) fn report(id: SessionId, ended: &Ended, plan_to_user: &[usize]) -> SessionReport {
    use calibre_files_protocol::BookIndex;

    use crate::api::ConnectedDevice;
    use crate::prepare::Prepared;

    let (files, prepared): (&[BookFile], &[Prepared]) = ended
        .picked
        .as_ref()
        .map_or((&[], &[]), |picked| (&picked.files, &picked.prepared));
    SessionReport {
        session: id,
        reason: ended.reason.clone(),
        books: files
            .iter()
            .zip(
                prepared
                    .iter()
                    .map(|book| Some(&book.book))
                    .chain(core::iter::repeat(None)),
            )
            .enumerate()
            .map(|(index, (file, read))| BookReport {
                book: file.clone(),
                lpath: read
                    .and_then(|book| book.as_ref().ok())
                    .map(|ready| ready.lpath.clone()),
                outcome: match read {
                    None => BookOutcome::Sent(Fate::NotSent),
                    Some(Err(outcome)) => outcome.clone(),
                    Some(Ok(_)) => BookOutcome::Sent(
                        plan_to_user
                            .iter()
                            .position(|user| *user == index)
                            .and_then(|planned| {
                                ended.outcomes.iter().find(|outcome| {
                                    outcome.book
                                        == BookIndex(u32::try_from(planned).unwrap_or(u32::MAX))
                                })
                            })
                            .map_or(Fate::NotSent, |outcome| outcome.fate.clone()),
                    ),
                },
            })
            .collect(),
        device: ended
            .device
            .as_ref()
            .map(|(from, identity)| ConnectedDevice {
                from: *from,
                identity: identity.clone(),
            }),
        attempts: ended.attempts,
    }
}

pub(crate) fn reason(end: &EndReason) -> ReportReason {
    match end {
        EndReason::Completed => ReportReason::Completed,
        EndReason::Declined(reason) => ReportReason::Declined(*reason),
        EndReason::Cancelled => ReportReason::Cancelled,
        EndReason::Aborted => ReportReason::Aborted,
        EndReason::Failed(error) => ReportReason::Failed(error.clone()),
        EndReason::HandshakeFailed(_) => ReportReason::AttemptsExhausted,
    }
}

fn stopped(reason: &ReportReason) -> Stopped {
    match reason {
        ReportReason::Cancelled => Stopped::Cancelled,
        ReportReason::Aborted => Stopped::Aborted,
        other => Stopped::Ended(other.clone()),
    }
}
