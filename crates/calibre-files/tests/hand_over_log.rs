// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Alone in its process, as the log is the whole process's.

#![allow(clippy::unwrap_used)]

use core::time::Duration;
use std::path::Path;

use calibre_files::hand_over::{Meeting, Waits, hand_over, opened};

const IMPATIENT: Waits = Waits {
    look: Duration::from_millis(5),
    window_looks: Duration::from_millis(5),
    quiet: Duration::from_millis(100),
    collection: Duration::from_secs(20),
    open_window: Duration::from_millis(300),
    new_window: Duration::from_millis(300),
    answer: Duration::from_millis(300),
    click_kept: Duration::from_mins(1),
    offer_kept: Duration::from_secs(40),
};

fn clicked(folder: &Path, meeting: &Meeting, names: &[&str]) {
    use std::path::PathBuf;

    let files: Vec<PathBuf> = names.iter().map(|name| folder.join(name)).collect();
    hand_over(meeting, &files, &IMPATIENT, &|| {
        drop(opened(meeting.clone(), IMPATIENT));
        Ok(())
    })
    .unwrap();
}

#[test]
fn the_log_says_what_became_of_the_books_and_names_none() {
    use std::fs;

    use calibre_files::hand_over::{Door, Opened};
    use calibre_files::logging::{Destination, FilterSource, install};

    let folder = tempfile::tempdir().unwrap();
    let log = folder.path().join("log");
    install(&FilterSource::Flag("info".into()), Destination::File(&log)).unwrap();
    let meeting = Meeting::in_folder(folder.path().join("right-click")).unwrap();
    clicked(
        folder.path(),
        &meeting,
        &["Dune.epub", "Emma.epub", "setup.exe"],
    );
    assert!(matches!(
        opened(meeting.clone(), IMPATIENT),
        Opened::ForNothing
    ));
    let _never_looks = Door::open(meeting.clone(), IMPATIENT);
    clicked(folder.path(), &meeting, &["Dune.epub"]);
    fs::remove_dir_all(folder.path().join("right-click")).unwrap();
    hand_over(
        &meeting,
        &[folder.path().join("Dune.epub")],
        &IMPATIENT,
        &|| Ok(()),
    )
    .unwrap_err();
    let log = fs::read_to_string(log).unwrap();
    for said in [
        "files=3 books=2 others=1",
        "open=false",
        "opened for right-clicked books books=2",
        "untaken=None",
        "opened for a message why=NotABook books=1",
        "no offer to take",
        "open=true",
        "untaken=Some(Silent)",
        "files can't be handed over",
    ] {
        assert!(log.contains(said), "no {said:?} in {log}");
    }
    for name in ["Dune", "Emma", "setup", folder.path().to_str().unwrap()] {
        assert!(!log.contains(name), "{name:?} in {log}");
    }
}
