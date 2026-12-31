// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! A program of its own so that no console opens for each of the files that are right-clicked.

#![cfg_attr(windows, windows_subsystem = "windows")]

use std::io::{self, Write};
use std::path::PathBuf;

use calibre_files::exit::Exit;
use calibre_files::hand_over::{Meeting, Waits, hand_over, open_a_window};
use clap::Parser;

#[derive(Debug, Parser)]
#[command(
    name = "calibre-files-send-to",
    version,
    about = "Send right-clicked books to KOReader, all of them in one calibre-files window"
)]
struct Cli {
    #[arg(required = true, value_name = "FILE")]
    files: Vec<PathBuf>,
}

fn main() -> std::process::ExitCode {
    let Cli { files } = Cli::parse();
    match Meeting::of_this_user()
        .and_then(|meeting| hand_over(&meeting, &files, &Waits::default(), &open_a_window))
    {
        Ok(()) => Exit::Success,
        Err(error) => {
            drop(writeln!(
                io::stderr().lock(),
                "calibre-files-send-to: the books can't be handed to a calibre-files window: {error}"
            ));
            Exit::Usage
        }
    }
    .into()
}
