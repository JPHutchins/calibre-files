// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Each book file becomes the protocol's outgoing book, or the outcome that says why it can't.

use std::fs::{File, Metadata};
use std::io::BufReader;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use calibre_files_book::{ExtractError, extract};
use calibre_files_naming::{Extension, Library, name};
use calibre_files_protocol::{
    Authors, BookLength, BookUuid, OutgoingBook, Series, SeriesIndex, Timestamp, WireMetadata,
    WireText,
};

use crate::api::{BookFile, BookOutcome, IoKind};
use crate::helper::Helper;
use crate::trace::{CoreTrace, MetadataField, Trace};

/// A book file, read and named, or the outcome that keeps it from being sent.
pub(crate) struct Prepared {
    pub(crate) file: BookFile,
    pub(crate) book: Result<OutgoingBook, BookOutcome>,
    pub(crate) traces: Box<[Trace]>,
}

/// Read, hash and name `file` on the session's helper, awaited, so the executor never blocks.
pub(crate) async fn prepare(helper: &Helper, file: BookFile) -> Prepared {
    let fallback = file.clone();
    helper
        .run(move || prepare_now(file))
        .await
        .unwrap_or_else(|| Prepared {
            file: fallback,
            book: Err(BookOutcome::Unreadable(IoKind::BrokenPipe)),
            traces: Box::new([]),
        })
}

fn prepare_now(file: BookFile) -> Prepared {
    let (book, traces) = match read(Path::new(&*file.0)) {
        Ok((book, traces)) => (Ok(book), traces),
        Err(outcome) => (Err(outcome), Vec::new()),
    };
    Prepared {
        file,
        book,
        traces: traces.into_boxed_slice(),
    }
}

fn read(path: &Path) -> Result<(OutgoingBook, Vec<Trace>), BookOutcome> {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    let extension = Extension::from_file_name(file_name).ok_or(BookOutcome::NoExtension)?;
    let unreadable = |error: std::io::Error| BookOutcome::Unreadable(IoKind::from(error.kind()));
    let opened = File::open(path).map_err(unreadable)?;
    let metadata = opened.metadata().map_err(unreadable)?;
    let length = BookLength::new(metadata.len()).ok_or(BookOutcome::TooLarge)?;
    let extracted = extract(BufReader::new(opened), file_name).map_err(|error| match error {
        ExtractError::Unreadable(kind) => BookOutcome::Unreadable(kind.into()),
    })?;
    let named = name(&extracted.metadata, &extension).map_err(|_| BookOutcome::Unnameable)?;
    let (wire, cuts) = modified(&metadata)
        .and_then(|last_modified| {
            wire_metadata(
                BookUuid::from_bytes(extracted.metadata.uuid.into_bytes()),
                &named.library,
                last_modified,
            )
        })
        .ok_or(BookOutcome::Unnameable)?;
    Ok((
        OutgoingBook {
            lpath: named.lpath,
            length,
            metadata: wire,
        },
        extracted
            .traces
            .iter()
            .copied()
            .map(Trace::Book)
            .chain(named.traces.iter().copied().map(Trace::Naming))
            .chain(cuts.into_iter().map(Trace::Core))
            .collect(),
    ))
}

/// The file's modification time, or the epoch when the OS can't say.
fn modified(metadata: &Metadata) -> Option<Timestamp> {
    metadata
        .modified()
        .ok()
        .and_then(unix_seconds)
        .and_then(Timestamp::from_unix_seconds)
        .or_else(|| Timestamp::from_unix_seconds(0))
}

fn unix_seconds(time: SystemTime) -> Option<i64> {
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_secs()).ok(),
        Err(before) => i64::try_from(before.duration().as_secs())
            .ok()
            .map(i64::saturating_neg),
    }
}

/// calibre's library record as the wire carries it: text that won't fit is cut, with a trace,
/// and a series index outside the wire's bounds becomes calibre's default of 1, with a trace.
pub(crate) fn wire_metadata(
    uuid: BookUuid,
    library: &Library,
    last_modified: Timestamp,
) -> Option<(WireMetadata, Vec<CoreTrace>)> {
    let (title, title_cut) = fitted(&library.title, MetadataField::Title)?;
    let (author_sort, author_sort_cut) = fitted(&library.author_sort, MetadataField::AuthorSort)?;
    let (authors, author_cuts): (Vec<_>, Vec<_>) = library
        .authors
        .iter()
        .take(Authors::MAX)
        .map(|author| fitted(author, MetadataField::Author))
        .collect::<Option<Vec<_>>>()?
        .into_iter()
        .unzip();
    let authors_dropped =
        (library.authors.len() > Authors::MAX).then_some(CoreTrace::AuthorsDropped {
            kept: Authors::MAX,
            given: library.authors.len(),
        });
    let (series, series_traces) = match &library.series {
        None => (None, Vec::new()),
        Some(series) => {
            let (name, cut) = fitted(&series.name, MetadataField::Series)?;
            let bounded = SeriesIndex::new(series.index);
            (
                Some(Series {
                    name,
                    index: bounded.or_else(|| SeriesIndex::new(DEFAULT_SERIES_INDEX))?,
                }),
                cut.into_iter()
                    .chain(
                        bounded
                            .is_none()
                            .then_some(CoreTrace::SeriesIndexOutOfBounds),
                    )
                    .collect(),
            )
        }
    };
    Some((
        WireMetadata {
            uuid,
            title,
            authors: Authors::new(authors.into_boxed_slice())?,
            author_sort,
            last_modified,
            series,
        },
        [title_cut, author_sort_cut, authors_dropped]
            .into_iter()
            .flatten()
            .chain(author_cuts.into_iter().flatten())
            .chain(series_traces)
            .collect(),
    ))
}

/// calibre's index for a series that names none, or names one the wire can't carry.
const DEFAULT_SERIES_INDEX: f64 = 1.0;

/// `text` as wire text: when it doesn't fit, control characters dropped and cut to the cap.
fn fitted(text: &str, field: MetadataField) -> Option<(WireText, Option<CoreTrace>)> {
    match WireText::new(text) {
        Ok(fits) => Some((fits, None)),
        Err(_) => WireText::new(
            &text
                .chars()
                .filter(|character| !character.is_control())
                .take(WireText::MAX_CHARS)
                .collect::<String>(),
        )
        .ok()
        .map(|cut| {
            (
                cut,
                Some(CoreTrace::MetadataCut {
                    field,
                    chars: text.chars().count(),
                }),
            )
        }),
    }
}

#[cfg(test)]
mod tests {
    use calibre_files_naming::{Library, LibrarySeries};
    use calibre_files_protocol::{BookUuid, SeriesIndex, Timestamp, WireText};
    use rstest::rstest;

    use super::wire_metadata;
    use crate::trace::{CoreTrace, MetadataField};

    fn library(title: &str, authors: usize, series: Option<f64>) -> Library {
        Library {
            title: title.into(),
            title_sort: title.into(),
            authors: (0..authors)
                .map(|author| format!("Author {author}"))
                .collect(),
            author_sort: "Author, A".into(),
            languages: Vec::new(),
            series: series.map(|index| LibrarySeries {
                name: "A Series".into(),
                index,
            }),
        }
    }

    fn converted(library: &Library) -> (calibre_files_protocol::WireMetadata, Vec<CoreTrace>) {
        wire_metadata(
            BookUuid::from_bytes([0; 16]),
            library,
            Timestamp::from_unix_seconds(0).unwrap(),
        )
        .unwrap()
    }

    #[rstest]
    #[case(2.5, 2.5, false)]
    #[case(0.0, 0.0, false)]
    #[case(SeriesIndex::MAX, SeriesIndex::MAX, false)]
    #[case(-0.5, 1.0, true)]
    #[case(SeriesIndex::MAX + 1.0, 1.0, true)]
    #[case(f64::INFINITY, 1.0, true)]
    #[case(f64::NEG_INFINITY, 1.0, true)]
    #[case(f64::NAN, 1.0, true)]
    fn a_series_index_outside_the_wire_bounds_becomes_one(
        #[case] given: f64,
        #[case] sent: f64,
        #[case] traced: bool,
    ) {
        let (metadata, traces) = converted(&library("Title", 1, Some(given)));
        assert_eq!(
            metadata.series.map(|series| series.index),
            SeriesIndex::new(sent)
        );
        assert_eq!(traces.contains(&CoreTrace::SeriesIndexOutOfBounds), traced);
    }

    #[test]
    fn no_series_sends_none() {
        assert_eq!(converted(&library("Title", 1, None)).0.series, None);
    }

    #[test]
    fn text_past_the_cap_is_cut_with_a_trace() {
        let (metadata, traces) = converted(&library(&"t".repeat(1_500), 1, None));
        assert_eq!(
            metadata.title,
            WireText::new(&"t".repeat(WireText::MAX_CHARS)).unwrap()
        );
        assert_eq!(
            traces,
            [CoreTrace::MetadataCut {
                field: MetadataField::Title,
                chars: 1_500
            }]
        );
    }

    #[test]
    fn control_characters_are_dropped_with_a_trace() {
        let (metadata, traces) = converted(&library("Bell\u{7}Book", 1, None));
        assert_eq!(metadata.title, WireText::new("BellBook").unwrap());
        assert_eq!(
            traces,
            [CoreTrace::MetadataCut {
                field: MetadataField::Title,
                chars: 9
            }]
        );
    }

    #[test]
    fn authors_past_the_cap_are_dropped_with_a_trace() {
        let (metadata, traces) = converted(&library("Title", 70, None));
        let sent: Vec<String> =
            serde_json::from_str(&serde_json::to_string(&metadata.authors).unwrap()).unwrap();
        assert_eq!(sent.len(), 64);
        assert_eq!(
            traces,
            [CoreTrace::AuthorsDropped {
                kept: 64,
                given: 70
            }]
        );
    }
}
