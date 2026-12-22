// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use std::fs;
use std::path::Path;

use calibre_files_frontend::{Entry, Place, day};

use super::read;

fn place(path: &Path) -> Place {
    Place::Folder(path.to_str().unwrap().into())
}

fn names(folder: &Path) -> Vec<String> {
    use std::collections::BTreeSet;

    let name = |path: &str| {
        Path::new(path)
            .strip_prefix(folder)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned()
    };
    read(&place(folder))
        .unwrap()
        .entries
        .iter()
        .map(|entry| match entry {
            Entry::Folder(path) => name(path) + "/",
            Entry::Book { file, .. } => name(&file.0),
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

#[test]
fn only_folders_and_the_files_koreader_takes_are_listed() {
    let folder = tempfile::tempdir().unwrap();
    for name in [
        "Dune.epub",
        "Emma.PDF",
        "cover.jpg",
        "epub",
        "half.epub.part",
    ] {
        fs::write(folder.path().join(name), "x").unwrap();
    }
    fs::create_dir(folder.path().join("Novels")).unwrap();
    fs::create_dir(folder.path().join("Unpacked.epub")).unwrap();
    assert_eq!(
        names(folder.path()),
        ["Dune.epub", "Emma.PDF", "Novels/", "Unpacked.epub/"]
    );
}

#[test]
fn a_book_has_its_exact_path_its_size_and_todays_date() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("Du\u{301}ne - Ann.epub");
    fs::write(&path, "twelve bytes").unwrap();
    let listing = read(&place(folder.path())).unwrap();
    let [
        Entry::Book {
            file,
            bytes,
            modified,
        },
    ] = &*listing.entries
    else {
        panic!("{listing:?}")
    };
    assert_eq!((&*file.0, *bytes), (path.to_str().unwrap(), 12));
    let said = day(modified.unwrap().date.unwrap(), listing.days.unwrap());
    assert!(["today", "yesterday"].contains(&&*said), "{said}");
}

#[test]
fn a_folder_that_isnt_there_is_an_error() {
    let folder = tempfile::tempdir().unwrap();
    assert_eq!(
        read(&place(&folder.path().join("gone")))
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::NotFound
    );
}

#[test]
fn an_error_partway_through_a_folder_makes_all_of_it_unreadable() {
    use std::io;

    use jiff::tz::TimeZone;

    use super::entries;

    let folder = tempfile::tempdir().unwrap();
    fs::write(folder.path().join("Dune.epub"), "x").unwrap();
    let found = || fs::read_dir(folder.path()).unwrap();
    assert_eq!(entries(found(), &TimeZone::UTC).unwrap().0.len(), 1);
    let partway = found().chain([Err(io::ErrorKind::TimedOut.into())]);
    assert_eq!(
        entries(partway, &TimeZone::UTC).unwrap_err().kind(),
        io::ErrorKind::TimedOut
    );
}

#[cfg(unix)]
#[test]
fn a_dot_a_broken_link_and_a_device_arent_listed() {
    use std::os::unix::fs::symlink;

    let folder = tempfile::tempdir().unwrap();
    let at = |name: &str| folder.path().join(name);
    fs::create_dir(at(".hidden")).unwrap();
    fs::write(at(".hidden.epub"), "x").unwrap();
    symlink(at("nowhere"), at("broken.epub")).unwrap();
    symlink("/dev/null", at("null.epub")).unwrap();
    assert_eq!(names(folder.path()), Vec::<String>::new());
    assert_eq!(read(&place(folder.path())).unwrap().left_out, 0);
}

/// macOS refuses such names.
#[cfg(target_os = "linux")]
#[test]
fn books_and_folders_whose_names_arent_utf8_are_counted_as_left_out() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let folder = tempfile::tempdir().unwrap();
    for file in [&b"caf\xe9.epub"[..], b"caf\xe9.jpg", b".caf\xe9.epub"] {
        fs::write(folder.path().join(OsStr::from_bytes(file)), "x").unwrap();
    }
    fs::create_dir(folder.path().join(OsStr::from_bytes(b"caf\xe9"))).unwrap();
    assert_eq!(names(folder.path()), Vec::<String>::new());
    assert_eq!(read(&place(folder.path())).unwrap().left_out, 2);
}

#[cfg(unix)]
#[test]
fn a_link_is_listed_as_what_it_leads_to() {
    use std::fs::File;
    use std::os::unix::fs::symlink;

    let folder = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let book = elsewhere.path().join("Dune.epub");
    File::create(&book).unwrap().set_len(3000).unwrap();
    symlink(&book, folder.path().join("linked.epub")).unwrap();
    symlink(elsewhere.path(), folder.path().join("linked")).unwrap();
    assert_eq!(names(folder.path()), ["linked.epub", "linked/"]);
    let listing = read(&place(folder.path())).unwrap();
    assert!(
        listing
            .entries
            .iter()
            .any(|entry| matches!(entry, Entry::Book { bytes: 3000, .. })),
        "{listing:?}"
    );
}
