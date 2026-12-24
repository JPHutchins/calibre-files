// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::net::SocketAddr;
use std::io;
use std::net::TcpStream;

use async_io::Async;
use calibre_files_protocol::Millis;

use crate::api::IoKind;
use crate::hooks::Hooks;
use crate::trace::CoreTrace;

use super::{Fixed, Loop, Next};

/// How long accepting pauses after a failure that wasn't one peer giving up.
const ACCEPT_BACKOFF: Millis = Millis(100);
/// Such failures, counted while no reader is in session, before the listener counts as failed.
const MAX_ACCEPT_FAILURES: u8 = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Accept {
    Reader,
    Dropped,
    Failed(io::ErrorKind),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    Go {
        counted: u8,
        paused_until: Option<Millis>,
    },
    ListenerFailed(IoKind),
}

/// One peer giving up is not the listener failing, and a persistent failure must not spin the
/// loop.
pub(super) fn verdict(
    accept: Accept,
    counted: u8,
    in_session: bool,
    now: Millis,
) -> (Verdict, Option<CoreTrace>) {
    let paused_until = Some(Millis(now.0.saturating_add(ACCEPT_BACKOFF.0)));
    match accept {
        Accept::Reader => (
            Verdict::Go {
                counted: 0,
                paused_until: None,
            },
            None,
        ),
        Accept::Dropped => (
            Verdict::Go {
                counted,
                paused_until: None,
            },
            None,
        ),
        Accept::Failed(
            kind @ (io::ErrorKind::ConnectionAborted
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::Interrupted
            | io::ErrorKind::NetworkDown
            | io::ErrorKind::NetworkUnreachable
            | io::ErrorKind::HostUnreachable),
        ) => (
            Verdict::Go {
                counted,
                paused_until: None,
            },
            Some(CoreTrace::AcceptTolerated { kind: kind.into() }),
        ),
        Accept::Failed(kind) if in_session => (
            Verdict::Go {
                counted,
                paused_until,
            },
            Some(CoreTrace::AcceptBackedOff {
                kind: kind.into(),
                counted,
            }),
        ),
        Accept::Failed(kind) => match counted.saturating_add(1) {
            failures if failures >= MAX_ACCEPT_FAILURES => (
                Verdict::ListenerFailed(kind.into()),
                Some(CoreTrace::ListenerFailed {
                    kind: kind.into(),
                    counted: failures,
                }),
            ),
            failures => (
                Verdict::Go {
                    counted: failures,
                    paused_until,
                },
                Some(CoreTrace::AcceptBackedOff {
                    kind: kind.into(),
                    counted: failures,
                }),
            ),
        },
    }
}

fn judged<H: Hooks>(fixed: &Fixed<'_, H>, state: Loop, accept: Accept) -> Next {
    use crate::api::ReportReason;

    let (verdict, trace) = verdict(
        accept,
        state.accept_failures,
        state.connection.is_some(),
        fixed.now(),
    );
    if let Some(trace) = trace {
        fixed.core.trace_core(trace);
    }
    match verdict {
        Verdict::Go {
            counted,
            paused_until,
        } => Next::Continue(Loop {
            accept_failures: counted,
            accepts_from: paused_until,
            ..state
        }),
        Verdict::ListenerFailed(kind) => Next::Done(state.end(ReportReason::Listener(kind))),
    }
}

pub(super) fn refused<H: Hooks>(fixed: &Fixed<'_, H>, state: Loop, error: &io::Error) -> Next {
    judged(fixed, state, Accept::Failed(error.kind()))
}

pub(super) async fn accepted<H: Hooks>(
    fixed: &Fixed<'_, H>,
    state: Loop,
    link: Async<TcpStream>,
    address: SocketAddr,
) -> Next {
    use core::net::{IpAddr, Ipv4Addr};

    use calibre_files_protocol::Session;

    use crate::api::ReportReason;
    use crate::connection::{self, Connection};
    use crate::trace::DropReason;

    let from = match address.ip() {
        IpAddr::V4(from) => from,
        IpAddr::V6(_) => Ipv4Addr::UNSPECIFIED,
    };
    let refusal = if !fixed.sources.allows(from) {
        Some(DropReason::FilteredSource)
    } else if state.connection.is_some() {
        Some(DropReason::Busy)
    } else {
        None
    };
    match (
        refusal,
        judged(
            fixed,
            state,
            refusal.map_or(Accept::Reader, |_| Accept::Dropped),
        ),
    ) {
        (_, done @ Next::Done(_)) => done,
        (Some(reason), next) => {
            fixed.core.trace_core(CoreTrace::Dropped { from, reason });
            next
        }
        (None, Next::Continue(state)) => {
            fixed.core.trace_core(CoreTrace::Accepted { from });
            let Some(plan) = fixed.plan() else {
                fixed.core.trace_core(CoreTrace::Io {
                    kind: IoKind::Other,
                });
                return Next::Done(state.end(ReportReason::Listener(IoKind::Other)));
            };
            let (session, outputs) = Session::start(plan, fixed.now());
            connection::apply(
                fixed,
                state,
                Connection::new(fixed.core, link, from, session),
                &outputs,
            )
            .await
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::ErrorKind;

    use calibre_files_protocol::Millis;
    use rstest::rstest;

    use super::{Accept, MAX_ACCEPT_FAILURES, Verdict, verdict};
    use crate::api::IoKind;
    use crate::trace::CoreTrace;

    const NOW: Millis = Millis(1_000);
    const PAUSED: Option<Millis> = Some(Millis(1_100));

    #[rstest]
    #[case::aborted(ErrorKind::ConnectionAborted)]
    #[case::reset(ErrorKind::ConnectionReset)]
    #[case::interrupted(ErrorKind::Interrupted)]
    #[case::network_down(ErrorKind::NetworkDown)]
    #[case::network_unreachable(ErrorKind::NetworkUnreachable)]
    #[case::host_unreachable(ErrorKind::HostUnreachable)]
    fn one_peer_giving_up_is_tolerated_uncounted_and_unpaused(
        #[case] kind: ErrorKind,
        #[values(false, true)] in_session: bool,
    ) {
        assert_eq!(
            verdict(Accept::Failed(kind), 49, in_session, NOW),
            (
                Verdict::Go {
                    counted: 49,
                    paused_until: None
                },
                Some(CoreTrace::AcceptTolerated { kind: kind.into() })
            )
        );
    }

    #[rstest]
    #[case::the_49th_backs_off(
        48,
        (
            Verdict::Go { counted: 49, paused_until: PAUSED },
            Some(CoreTrace::AcceptBackedOff { kind: IoKind::PermissionDenied, counted: 49 }),
        ),
    )]
    #[case::the_50th_fails(
        49,
        (
            Verdict::ListenerFailed(IoKind::PermissionDenied),
            Some(CoreTrace::ListenerFailed { kind: IoKind::PermissionDenied, counted: 50 }),
        ),
    )]
    fn other_failures_back_off_and_count_while_no_reader_is_in_session(
        #[case] counted: u8,
        #[case] expected: (Verdict, Option<CoreTrace>),
    ) {
        assert_eq!(MAX_ACCEPT_FAILURES, 50);
        assert_eq!(
            verdict(
                Accept::Failed(ErrorKind::PermissionDenied),
                counted,
                false,
                NOW
            ),
            expected
        );
    }

    #[test]
    fn a_failure_while_a_reader_is_in_session_backs_off_uncounted() {
        assert_eq!(
            verdict(Accept::Failed(ErrorKind::PermissionDenied), 49, true, NOW),
            (
                Verdict::Go {
                    counted: 49,
                    paused_until: PAUSED
                },
                Some(CoreTrace::AcceptBackedOff {
                    kind: IoKind::PermissionDenied,
                    counted: 49
                })
            )
        );
    }

    #[rstest]
    #[case::a_reader_starts_the_count_over(Accept::Reader, 0)]
    #[case::a_dropped_peer_leaves_it(Accept::Dropped, 49)]
    fn only_a_reader_the_session_takes_resets_the_count(
        #[case] accept: Accept,
        #[case] counted: u8,
    ) {
        assert_eq!(
            verdict(accept, 49, false, NOW),
            (
                Verdict::Go {
                    counted,
                    paused_until: None
                },
                None
            )
        );
    }
}
