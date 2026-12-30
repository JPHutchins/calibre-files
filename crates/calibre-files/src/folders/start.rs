// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use std::path::{Path, PathBuf};

use calibre_files_core::BookFile;
use calibre_files_frontend::{Named, Place};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Start {
    NamedByTheSystem,
    InTheHomeFolder,
    WhereItRuns,
    TheRoot,
}

/// As typed where a listing couldn't have it.
#[must_use]
pub fn named(books: &[PathBuf]) -> Named {
    let listed: Vec<Option<(Box<str>, BookFile)>> = books.iter().map(|book| listed(book)).collect();
    Named {
        folder: listed
            .iter()
            .flatten()
            .next()
            .map_or_else(start, |(folder, _)| Place::Folder(folder.clone())),
        files: listed
            .into_iter()
            .zip(books)
            .map(|(listed, typed)| {
                listed.map_or_else(
                    || BookFile(typed.to_string_lossy().into()),
                    |(_, book)| book,
                )
            })
            .collect(),
    }
}

fn listed(book: &Path) -> Option<(Box<str>, BookFile)> {
    use std::path::absolute;

    let whole = if cfg!(windows) {
        spelled(book).or_else(|_| absolute(book))
    } else {
        absolute(book)
    }
    .ok()?;
    let Place::Folder(folder) = given(whole.parent()?)? else {
        return None;
    };
    let file = Path::new(&*folder).join(whole.file_name()?);
    Some((folder, BookFile(file.to_str()?.into())))
}

#[must_use]
pub fn start() -> Place {
    let (chosen, folder) = first(
        named_by_the_system()
            .map(|folder| (Start::NamedByTheSystem, folder))
            .into_iter()
            .chain(
                etcetera::home_dir()
                    .ok()
                    .map(|home| (Start::InTheHomeFolder, home.join("Downloads"))),
            ),
        std::env::current_dir().ok().as_deref(),
    );
    tracing::debug!(?chosen, "the picker's first folder");
    folder
}

/// Absolute wherever that can be found out, so that it can be gone up from.
#[must_use]
pub fn given(folder: &Path) -> Option<Place> {
    use std::path::absolute;

    place(
        &spelled(folder)
            .or_else(|_| absolute(folder))
            .unwrap_or_else(|_| folder.to_path_buf()),
    )
}

fn first(
    downloads: impl Iterator<Item = (Start, PathBuf)>,
    run_in: Option<&Path>,
) -> (Start, Place) {
    use std::path::MAIN_SEPARATOR_STR;

    downloads
        .filter(|(_, folder)| folder.is_absolute() && folder.is_dir())
        .find_map(|(start, folder)| Some((start, place(&folder)?)))
        .or_else(|| Some((Start::WhereItRuns, run_in?.ancestors().find_map(place)?)))
        .unwrap_or_else(|| (Start::TheRoot, Place::Folder(MAIN_SEPARATOR_STR.into())))
}

/// Without the separator that a listing wouldn't end it with.
fn place(folder: &Path) -> Option<Place> {
    folder
        .components()
        .collect::<PathBuf>()
        .to_str()
        .map(|folder| Place::Folder(folder.into()))
}

/// On Unix `..` can only be gone up from once the links before it are followed.
#[cfg(unix)]
fn spelled(folder: &Path) -> std::io::Result<PathBuf> {
    std::fs::canonicalize(folder)
}

/// With the case that a listing would give it. Links and mapped drives aren't followed.
#[cfg(not(unix))]
fn spelled(folder: &Path) -> std::io::Result<PathBuf> {
    let typed: PathBuf = std::path::absolute(folder)?.components().collect();
    let listed = std::fs::canonicalize(&typed)?;
    Ok(listed
        .to_str()
        .and_then(|listed| listed.strip_prefix(r"\\?\"))
        .map(|listed| {
            listed
                .strip_prefix(r"UNC\")
                .map_or_else(|| listed.to_owned(), |share| format!(r"\\{share}"))
        })
        .filter(|listed| Some(listed.to_lowercase()) == typed.to_str().map(str::to_lowercase))
        .map_or(typed, PathBuf::from))
}

#[cfg(windows)]
fn named_by_the_system() -> Option<PathBuf> {
    use known_folders::{KnownFolder, get_known_folder_path};

    get_known_folder_path(KnownFolder::Downloads)
}

#[cfg(target_os = "macos")]
fn named_by_the_system() -> Option<PathBuf> {
    None
}

#[cfg(all(unix, not(target_os = "macos")))]
fn named_by_the_system() -> Option<PathBuf> {
    use etcetera::BaseStrategy;

    let base = etcetera::choose_base_strategy().ok()?;
    std::fs::read_to_string(base.config_dir().join("user-dirs.dirs"))
        .ok()
        .and_then(|user_dirs| downloads_in(&user_dirs, base.home_dir()))
}

/// The file is for a shell to read. What the desktops write into it is also TOML, unless a name has
/// a `$` or a backquote in it.
#[cfg(all(unix, not(target_os = "macos")))]
fn downloads_in(user_dirs: &str, home: &Path) -> Option<PathBuf> {
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct UserDirs {
        #[serde(rename = "XDG_DOWNLOAD_DIR")]
        download: Option<String>,
    }

    let named = toml::from_str::<UserDirs>(user_dirs)
        .inspect_err(|_| tracing::debug!("user-dirs.dirs can't be read as TOML"))
        .ok()?
        .download?;
    Some(
        named
            .strip_prefix("$HOME/")
            .map_or_else(|| PathBuf::from(&named), |under| home.join(under)),
    )
    .filter(|folder| folder != home)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use calibre_files_frontend::Place;

    use super::{Start, first, given};

    fn place(folder: &Path) -> Place {
        Place::Folder(folder.to_str().unwrap().into())
    }

    #[test]
    fn the_first_downloads_folder_that_is_there_wins_over_the_one_it_runs_in() {
        let folder = tempfile::tempdir().unwrap();
        let gone = folder.path().join("gone");
        let file = folder.path().join("a file");
        std::fs::write(&file, "x").unwrap();
        let there = folder.path().join("there");
        std::fs::create_dir(&there).unwrap();
        let run_in = Some(folder.path());
        let start = |downloads: &[&Path]| {
            let folders = downloads.iter().map(|folder| folder.to_path_buf());
            first(
                [Start::NamedByTheSystem, Start::InTheHomeFolder]
                    .into_iter()
                    .zip(folders),
                run_in,
            )
        };
        let by_the_system = (Start::NamedByTheSystem, place(&there));
        let in_the_home_folder = (Start::InTheHomeFolder, place(&there));
        let where_it_runs = (Start::WhereItRuns, place(folder.path()));
        assert_eq!(start(&[&gone, &there]), in_the_home_folder);
        assert_eq!(start(&[&file, &there]), in_the_home_folder);
        assert_eq!(start(&[&there, folder.path()]), by_the_system);
        assert_eq!(start(&[&gone]), where_it_runs);
        assert_eq!(start(&[Path::new(".")]), where_it_runs);
        assert_eq!(start(&[]), where_it_runs);
        assert_eq!(start(&[&there.join("")]), by_the_system);
    }

    #[cfg(unix)]
    #[test]
    fn running_in_a_folder_that_isnt_utf8_starts_in_the_one_above_it() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let run_in = Path::new("/books").join(OsStr::from_bytes(b"caf\xe9"));
        assert_eq!(
            first(core::iter::empty(), Some(&run_in)),
            (Start::WhereItRuns, place(Path::new("/books")))
        );
        assert_eq!(
            first(core::iter::empty(), None),
            (Start::TheRoot, place(Path::new("/")))
        );
        assert_eq!(given(&run_in), None);
    }

    #[test]
    fn a_folder_given_with_dots_can_be_gone_up_from() {
        let folder = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        let real = folder.path().canonicalize().unwrap();
        #[cfg(not(unix))]
        let real = folder.path().to_path_buf();
        std::fs::create_dir(real.join("Novels")).unwrap();
        let given = given(&real.join("Novels").join("..").join("Novels"));
        #[cfg(unix)]
        assert_eq!(given, Some(place(&real.join("Novels"))));
        assert!(!format!("{given:?}").contains(".."), "{given:?}");
        assert_ne!(super::given(Path::new(".")), Some(place(Path::new("."))));
    }

    #[test]
    fn named_books_are_as_the_folder_of_the_first_one_lists_them() {
        use calibre_files_frontend::Entry;

        let folder = tempfile::tempdir().unwrap();
        std::fs::create_dir(folder.path().join("Novels")).unwrap();
        std::fs::write(folder.path().join("Dune.txt"), "x").unwrap();
        let dotted = folder.path().join("Novels").join("..");
        let named = super::named(&[dotted.join("Dune.txt"), dotted.join("Novels/Emma.txt")]);
        let listing = crate::folders::read(&named.folder).unwrap();
        assert!(listing.entries.iter().any(|entry| matches!(
            entry,
            Entry::Book { file, .. } if *file == named.files[0]
        )));
        assert!(named.files[1].0.ends_with("Emma.txt"));
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[rstest::rstest]
    #[case::under_home("XDG_DOWNLOAD_DIR=\"$HOME/My Books\"", Some("/home/ann/My Books"))]
    #[case::absolute("XDG_DOWNLOAD_DIR=\"/data/in\"", Some("/data/in"))]
    #[case::among_others(
        "# written by a desktop\nXDG_DESKTOP_DIR=\"$HOME/Desk\"\nXDG_DOWNLOAD_DIR=\"$HOME/In\"\n",
        Some("/home/ann/In")
    )]
    #[case::a_quote("XDG_DOWNLOAD_DIR=\"$HOME/a\\\"b\"", Some("/home/ann/a\"b"))]
    #[case::the_home_folder_itself_means_none("XDG_DOWNLOAD_DIR=\"$HOME/\"", None)]
    #[case::not_named("XDG_DESKTOP_DIR=\"$HOME/Desk\"", None)]
    #[case::not_toml("XDG_DOWNLOAD_DIR=\"$HOME/a\\$b\"", None)]
    fn user_dirs_names_the_downloads_folder(
        #[case] user_dirs: &str,
        #[case] downloads: Option<&str>,
    ) {
        use super::downloads_in;

        assert_eq!(
            downloads_in(user_dirs, Path::new("/home/ann")).as_deref(),
            downloads.map(Path::new)
        );
    }
}
