// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_protocol::BookOutcome;

use crate::api::ReportReason;
use crate::hooks::Hooks;

use super::{Fixed, Loop};

/// The session is then as one that listens before its books are chosen.
pub(crate) fn ended<H: Hooks>(
    fixed: &Fixed<'_, H>,
    state: Loop,
    reason: ReportReason,
    outcomes: Box<[BookOutcome]>,
) -> Loop {
    use super::Ended;
    use crate::event::EventKind;
    use crate::report::report;

    let ready = fixed.ready.take();
    fixed.emit(EventKind::SendEnded {
        report: report(
            fixed.id,
            &Ended {
                picked: state.picked,
                reason,
                outcomes,
                device: state.device.clone(),
                attempts: state.attempts,
                cancels: Box::new([]),
            },
            ready.as_ref().map_or(&[][..], |ready| &ready.plan_to_user),
        ),
    });
    Loop {
        picked: None,
        marking: None,
        attempts: 0,
        connect_deadline: None,
        ..state
    }
}
