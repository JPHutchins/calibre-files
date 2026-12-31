// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::panic)]

mod again;
mod asks;
#[path = "../common/mod.rs"]
mod common;
mod handed;
mod lost;
mod marks;
mod panics;
mod picks;
mod pty;
mod right_click;
mod sends;
mod stays;
