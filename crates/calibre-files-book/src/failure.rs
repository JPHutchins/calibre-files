// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use crate::{BookTrace, Bound, FallbackReason};

/// Why the OPF couldn't be used, as the traces the fallback to the filename produces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    Fallback(FallbackReason),
    Bounded {
        bound: Bound,
        observed: u64,
        limit: u64,
    },
}

impl Failure {
    pub(crate) fn bounded(
        bound: Bound,
        observed: impl TryInto<u64>,
        limit: impl TryInto<u64>,
    ) -> Self {
        Self::Bounded {
            bound,
            observed: observed.try_into().unwrap_or(u64::MAX),
            limit: limit.try_into().unwrap_or(u64::MAX),
        }
    }

    pub(crate) fn traces(self) -> impl Iterator<Item = BookTrace> {
        match self {
            Self::Fallback(reason) => [None, Some(BookTrace::FilenameFallback { reason })],
            Self::Bounded {
                bound,
                observed,
                limit,
            } => [
                Some(BookTrace::BoundHit {
                    bound,
                    observed,
                    limit,
                }),
                Some(BookTrace::FilenameFallback {
                    reason: FallbackReason::Bound(bound),
                }),
            ],
        }
        .into_iter()
        .flatten()
    }
}
