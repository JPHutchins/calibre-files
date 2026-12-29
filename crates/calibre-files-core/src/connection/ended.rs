// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_protocol::SessionEnd;

use super::{Connection, Heard};
use crate::drive::{Fixed, Loop, Next};
use crate::hooks::Hooks;

pub(super) fn ended<H: Hooks>(
    fixed: &Fixed<'_, H>,
    state: Loop,
    connection: &Connection,
    end: SessionEnd,
) -> Next {
    use calibre_files_protocol::EndReason;

    use crate::api::ReportReason;
    use crate::drive::{Ended, MAX_ATTEMPTS};
    use crate::event::{AttemptFailure, Departure, EventKind};
    use crate::report;
    use crate::trace::CoreTrace;

    use super::Health;

    fixed.core.trace_core(CoreTrace::ConnectionClosed);
    match end.reason {
        EndReason::HandshakeFailed(reason) => {
            fixed.emit(EventKind::AttemptEnded {
                from: connection.from,
                reason: if connection.heard == Heard::OnlyItsNoop {
                    AttemptFailure::ReaderLeft
                } else {
                    AttemptFailure::Handshake(reason)
                },
            });
            let state = Loop {
                connection: None,
                attempts: state.attempts.saturating_add(u8::from(!connection.stale)),
                ..state
            };
            if fixed.nothing_to_send(&state) {
                Next::Done(state.end(ReportReason::NothingToSend))
            } else if !state.cancels.is_empty() {
                Next::Done(state.end(ReportReason::Cancelled))
            } else if state.attempts >= MAX_ATTEMPTS {
                fixed.core.trace_core(CoreTrace::AttemptsExhausted {
                    attempts: state.attempts,
                });
                Next::Done(state.end(ReportReason::AttemptsExhausted))
            } else if state.connect_deadline.is_some_and(|at| fixed.now() >= at) {
                fixed.core.trace_core(CoreTrace::ConnectDeadlinePassed);
                Next::Done(state.end(ReportReason::NoDevice))
            } else {
                Next::Continue(state)
            }
        }
        _ if fixed.nothing_to_send(&state) => Next::Done(state.end(ReportReason::NothingToSend)),
        reason if end.outcomes.is_empty() && state.cancels.is_empty() => {
            fixed.emit(EventKind::ReaderGone {
                from: connection.from,
                why: match reason {
                    EndReason::Failed(error) => Departure::Left(error),
                    EndReason::Completed
                    | EndReason::HandshakeFailed(_)
                    | EndReason::Declined(_)
                    | EndReason::Cancelled
                    | EndReason::Aborted => Departure::TurnedAway,
                },
            });
            Next::Continue(Loop {
                connection: None,
                device: None,
                marking: None,
                connect_deadline: state.connect_deadline.map(|_| fixed.connect_deadline()),
                ..state
            })
        }
        reason => Next::Done(Ended {
            outcomes: end.outcomes,
            ..state.end(match (&reason, connection.health) {
                (EndReason::Failed(_), Health::TimedOut) => ReportReason::WriteTimedOut,
                _ => report::reason(&reason),
            })
        }),
    }
}

/// The send goes on to no other reader once one that identified itself was offered the books. Until
/// then, what became of them is left to the report.
pub(super) fn settles_the_books(connection: &Connection) -> bool {
    connection.identified
}
