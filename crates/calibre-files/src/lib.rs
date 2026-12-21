// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The `calibre-files` command line: its settings, its console, its TUI and its exit status, over the
//! core's requests and events.

pub mod cli;
pub mod config;
pub mod console;
pub mod exit;
pub mod logging;
pub mod password;
pub mod send;
pub mod tui;
pub mod ui;
