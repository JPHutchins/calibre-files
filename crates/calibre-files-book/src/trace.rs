// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use serde::{Deserialize, Serialize};

/// What extraction observed, for the executor to forward to `tracing`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BookTrace {
    BoundHit {
        bound: Bound,
        observed: u64,
        limit: u64,
    },
    FilenameFallback {
        reason: FallbackReason,
    },
}

impl BookTrace {
    pub(crate) fn text_cut(observed: usize) -> Self {
        Self::BoundHit {
            bound: Bound::TextChars,
            observed: u64::try_from(observed).unwrap_or(u64::MAX),
            limit: u64::try_from(crate::Text::MAX_CHARS).unwrap_or(u64::MAX),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Bound {
    ArchiveEntries,
    CentralDirectoryBytes,
    ContainerBytes,
    OpfBytes,
    CompressionRatio,
    MetadataElements,
    Attributes,
    TotalAttributes,
    Depth,
    TextChars,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FallbackReason {
    NotEpub,
    NotZip,
    CorruptEntry,
    NoContainer,
    BadContainer,
    NoOpf,
    BadXml,
    Dtd,
    UnsupportedCompression,
    Bound(Bound),
}
