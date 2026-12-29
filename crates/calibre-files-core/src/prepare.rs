// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::sync::atomic::{AtomicBool, Ordering};
use std::fs::{File, Metadata};
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use calibre_files_book::{ExtractError, extract};
use calibre_files_naming::{Extension, Library, name};
use calibre_files_protocol::{
    Authors, BookLength, BookUuid, Lpath, OutgoingBook, Series, SeriesIndex, Timestamp,
    WireMetadata, WireText,
};

use crate::Core;
use crate::api::{BookFile, BookOutcome, IoKind};
use crate::helper::{Lease, Submitted, Worker};
use crate::hooks::Hooks;
use crate::trace::{CoreTrace, MetadataField, Trace};

pub(crate) struct Prepared {
    pub(crate) file: BookFile,
    pub(crate) book: Result<OutgoingBook, BookOutcome>,
    pub(crate) traces: Box<[Trace]>,
}

/// Whoever wants the books read. Dropping it ends the read of a book before its next chunk.
#[derive(Default)]
pub(crate) struct Reader(Arc<AtomicBool>);

impl Reader {
    pub(crate) fn unwanted(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.0)
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

pub(crate) struct Preparing {
    file: BookFile,
    job: Submitted<Prepared>,
}

/// On the helper, so the executor never blocks.
pub(crate) fn prepare<H: Hooks>(
    helper: &Lease<'_, H>,
    file: BookFile,
    reader: &Reader,
) -> Preparing {
    let unwanted = reader.unwanted();
    Preparing {
        file: file.clone(),
        job: helper.submit(move || prepare_now(file, unwanted)),
    }
}

impl Preparing {
    pub(crate) async fn done<H: Hooks>(&self, core: &Core<H>) -> Prepared {
        self.job.done(core).await.unwrap_or_else(|| Prepared {
            file: self.file.clone(),
            book: Err(BookOutcome::Unreadable(IoKind::BrokenPipe)),
            traces: Box::new([]),
        })
    }
}

fn prepare_now(file: BookFile, unwanted: Arc<AtomicBool>) -> Prepared {
    let (book, traces) = match read(Path::new(&*file.0), unwanted) {
        Ok((book, traces)) => (Ok(book), traces),
        Err(outcome) => (Err(outcome), Vec::new()),
    };
    Prepared {
        file,
        book,
        traces: traces.into_boxed_slice(),
    }
}

fn read(path: &Path, unwanted: Arc<AtomicBool>) -> Result<(OutgoingBook, Vec<Trace>), BookOutcome> {
    let Opened {
        file_name,
        extension,
        length,
        last_modified,
        book,
    } = Opened::of(path, unwanted, None)?;
    let extracted = extract(book, file_name).map_err(|error| match error {
        ExtractError::Unreadable(kind) => BookOutcome::Unreadable(kind.into()),
    })?;
    let named = name(&extracted.metadata, &extension).map_err(|_| BookOutcome::Unnameable)?;
    let (wire, cuts) = wire_metadata(
        BookUuid::from_bytes(extracted.metadata.uuid.into_bytes()),
        &named.library,
        last_modified,
    )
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

/// The name that a send gives the book at `path`, and its uuid if that took all of it. `None` when
/// a send would leave it out.
pub(crate) fn name_now(
    path: &Path,
    unwanted: Arc<AtomicBool>,
    worker: &Worker,
) -> Option<(Lpath, Option<BookUuid>)> {
    use calibre_files_book::{BookMetadata, Described, book_uuid, describe};
    use calibre_files_naming::name_by_metadata;

    let Opened {
        file_name,
        extension,
        last_modified,
        mut book,
        ..
    } = Opened::of(path, unwanted, Some(worker)).ok()?;
    let Described {
        file_name, package, ..
    } = describe(&mut book, file_name);
    let (named, uuid) =
        if let Ok(named) = name_by_metadata(&file_name, package.as_ref(), &extension) {
            (named, None)
        } else {
            let uuid = book_uuid(&mut book).ok()?;
            let metadata = BookMetadata {
                uuid,
                file_name,
                package,
            };
            (
                name(&metadata, &extension).ok()?,
                Some(BookUuid::from_bytes(uuid.into_bytes())),
            )
        };
    wire_metadata(
        uuid.unwrap_or(BookUuid::from_bytes([0; 16])),
        &named.library,
        last_modified,
    )
    .map(|_| (named.lpath, uuid))
}

pub(crate) fn uuid_now(
    path: &Path,
    unwanted: Arc<AtomicBool>,
    worker: &Worker,
) -> Option<BookUuid> {
    use calibre_files_book::book_uuid;

    book_uuid(&mut Opened::of(path, unwanted, Some(worker)).ok()?.book)
        .ok()
        .map(|uuid| BookUuid::from_bytes(uuid.into_bytes()))
}

struct Opened<'path> {
    file_name: &'path str,
    extension: Extension,
    length: BookLength,
    last_modified: Timestamp,
    book: BufReader<WhileWanted<'path, File>>,
}

impl<'path> Opened<'path> {
    /// Nothing that is unwanted is opened, as that may block too.
    fn of(
        path: &'path Path,
        unwanted: Arc<AtomicBool>,
        looking: Option<&'path Worker>,
    ) -> Result<Self, BookOutcome> {
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let extension = Extension::from_file_name(file_name).ok_or(BookOutcome::NoExtension)?;
        let unreadable = |error: io::Error| BookOutcome::Unreadable(IoKind::from(error.kind()));
        if unwanted.load(Ordering::Relaxed) {
            return Err(unreadable(io::ErrorKind::Other.into()));
        }
        let inner = File::open(path).map_err(unreadable)?;
        let metadata = inner.metadata().map_err(unreadable)?;
        Ok(Self {
            file_name,
            extension,
            length: BookLength::new(metadata.len()).ok_or(BookOutcome::TooLarge)?,
            last_modified: modified(&metadata).ok_or(BookOutcome::Unnameable)?,
            book: BufReader::new(WhileWanted {
                inner,
                unwanted,
                looking,
            }),
        })
    }
}

struct WhileWanted<'worker, R> {
    inner: R,
    unwanted: Arc<AtomicBool>,
    looking: Option<&'worker Worker>,
}

impl<R: Read> Read for WhileWanted<'_, R> {
    /// Not `Interrupted`, which would only be tried again.
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if let Some(worker) = self.looking {
            worker.lets_others_go_first();
        }
        if self.unwanted.load(Ordering::Relaxed) {
            Err(io::ErrorKind::Other.into())
        } else {
            self.inner.read(buffer)
        }
    }
}

impl<R: Seek> Seek for WhileWanted<'_, R> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.inner.seek(position)
    }
}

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

/// calibre's own default.
const DEFAULT_SERIES_INDEX: f64 = 1.0;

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
    use core::sync::atomic::{AtomicBool, Ordering};
    use std::io::{self, Read, Seek, SeekFrom};
    use std::sync::Arc;

    use calibre_files_naming::{Library, LibrarySeries};
    use calibre_files_protocol::{BookUuid, SeriesIndex, Timestamp, WireText};
    use rstest::rstest;

    use super::{WhileWanted, wire_metadata};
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

    const WANTED_READS: usize = 3;

    /// Ends far past the reads that are wanted, so that a test of it ends too.
    struct Long {
        reads: usize,
        unwanted: Arc<AtomicBool>,
    }

    impl Read for Long {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.reads = self.reads.saturating_add(1);
            self.unwanted
                .store(self.reads >= WANTED_READS, Ordering::Relaxed);
            Ok(if self.reads > 1_000 { 0 } else { buffer.len() })
        }
    }

    impl Seek for Long {
        fn seek(&mut self, _: SeekFrom) -> io::Result<u64> {
            Ok(0)
        }
    }

    #[test]
    fn a_book_nobody_wants_any_more_is_read_no_further() {
        use std::io::BufReader;

        use calibre_files_book::{ExtractError, extract};

        let unwanted = Arc::<AtomicBool>::default();
        let mut book = BufReader::new(WhileWanted {
            inner: Long {
                reads: 0,
                unwanted: Arc::clone(&unwanted),
            },
            unwanted,
            looking: None,
        });
        assert_eq!(
            extract(&mut book, "Long - Ann.txt"),
            Err(ExtractError::Unreadable(io::ErrorKind::Other))
        );
        assert_eq!(book.get_ref().inner.reads, WANTED_READS);
    }

    #[test]
    fn a_book_nobody_wants_any_more_is_not_opened() {
        use crate::api::{BookOutcome, IoKind};

        let read = super::read("Not There - Ann.txt".as_ref(), Arc::new(true.into()));
        assert_eq!(read.err(), Some(BookOutcome::Unreadable(IoKind::Other)));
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
