// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_protocol::SessionEnd;

use super::{Connection, Heard};
use crate::drive::{Fixed, Loop, Next};
use crate::event::EventKind;
use crate::hooks::Hooks;
use crate::trace::CoreTrace;

pub(super) fn ended<H: Hooks>(
    fixed: &Fixed<'_, H>,
    state: Loop,
    connection: &Connection,
    end: SessionEnd,
) -> Next {
    use calibre_files_protocol::EndReason;

    use crate::api::ReportReason;
    use crate::drive::{Ended, MAX_ATTEMPTS};
    use crate::event::AttemptFailure;
    use crate::report;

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
            if !state.cancels.is_empty() {
                Next::Done(state.end(ReportReason::Cancelled))
            } else if state.attempts >= MAX_ATTEMPTS {
                fixed.core.trace_core(CoreTrace::AttemptsExhausted {
                    attempts: state.attempts,
                });
                Next::Done(state.end(ReportReason::AttemptsExhausted))
            } else if fixed.now() >= state.connect_deadline {
                fixed.core.trace_core(CoreTrace::ConnectDeadlinePassed);
                Next::Done(state.end(ReportReason::NoDevice))
            } else {
                Next::Continue(state)
            }
        }
        reason => Next::Done(Ended {
            reason: match (&reason, connection.health) {
                (EndReason::Failed(_), Health::TimedOut) => ReportReason::WriteTimedOut,
                _ => report::reason(&reason),
            },
            outcomes: end.outcomes,
            device: state.device,
            attempts: state.attempts,
            cancels: state.cancels,
        }),
    }
}

/// Only after a reader that didn't identify itself may the send go on to another, so what became of
/// the books is then left to the report.
pub(super) fn settles_the_books(connection: &Connection) -> bool {
    connection.identified
}
