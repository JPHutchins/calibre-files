// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The executor: real sockets, files and timers behind typed requests and an event stream.

mod sources;

pub use sources::{Ipv4Net, Prefix, Source, SourcePolicy, classify};
