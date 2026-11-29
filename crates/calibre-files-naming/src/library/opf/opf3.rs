// SPDX-License-Identifier: GPL-3.0-only
// SPDX-FileCopyrightText: 2016 Kovid Goyal <kovid at kovidgoyal.net>
// SPDX-FileCopyrightText: 2008 Ashish Kulkarni <kulkarni.ashish@gmail.com>
// SPDX-FileCopyrightText: 2006 Søren Roug, European Environment Agency
// SPDX-FileCopyrightText: 2026 JP Hutchins
//
// Ported from calibre's src/calibre/ebooks/metadata/opf3.py (read_metadata's title, title sort,
// authors, languages and series, with read_prefixes, read_refines, read_series and the role
// checks).

use calibre_files_book::{Element, MetadataTree};

use super::{DC, DEFAULT_SERIES_INDEX, MARC, OPF, Read, attribute, present};
use crate::LibrarySeries;
use crate::language::canonicalize_lang;
use crate::python::{collapse_whitespace, float, strip, uniq_by};
use crate::sorting::authors_to_string;
use crate::tables;

fn children<'tree>(
    metadata: &'tree MetadataTree,
    namespace: &'tree str,
    local: &'tree str,
) -> impl Iterator<Item = &'tree Element> {
    metadata.descendants.iter().filter(move |element| {
        element.depth == 1
            && element
                .name
                .namespace
                .as_ref()
                .map(calibre_files_book::Text::as_str)
                == Some(namespace)
            && element.name.local.as_str() == local
    })
}

struct Refine<'tree> {
    property: &'tree str,
    scheme: Option<(Option<&'tree str>, &'tree str)>,
    value: &'tree str,
}

fn refines<'tree>(
    metadata: &'tree MetadataTree,
    prefixes: &'tree [(String, String)],
    id: Option<&str>,
) -> Vec<Refine<'tree>> {
    id.filter(|id| !id.is_empty()).map_or_else(Vec::new, |id| {
        children(metadata, OPF, "meta")
            .filter(|meta| {
                attribute(meta, None, "refines").and_then(|target| target.strip_prefix('#'))
                    == Some(id)
            })
            .filter_map(|meta| {
                Some(Refine {
                    property: present(attribute(meta, None, "property"))?,
                    scheme: present(attribute(meta, None, "scheme")).map(|scheme| {
                        match scheme
                            .split_once(':')
                            .filter(|(prefix, rest)| !prefix.is_empty() && !rest.is_empty())
                        {
                            Some((prefix, rest)) => {
                                match prefixes.iter().find(|(name, _)| name == prefix) {
                                    Some((_, uri)) => (Some(uri.as_str()), rest),
                                    None => (None, scheme),
                                }
                            }
                            None => (None, scheme),
                        }
                    }),
                    value: present(Some(strip(meta.text.as_str())))?,
                })
            })
            .collect()
    })
}

/// The last refinement of `property`, as `properties_for_id` keeps it.
fn last_property<'tree>(refinements: &[Refine<'tree>], property: &str) -> Option<&'tree str> {
    refinements
        .iter()
        .rfind(|refine| refine.property == property)
        .map(|refine| refine.value)
}

fn first_property<'tree>(refinements: &[Refine<'tree>], property: &str) -> Option<&'tree str> {
    refinements
        .iter()
        .find(|refine| refine.property == property)
        .map(|refine| refine.value)
}

const RESERVED_PREFIXES: [(&str, &str); 8] = [
    ("dcterms", "http://purl.org/dc/terms/"),
    ("epubsc", "http://idpf.org/epub/vocab/sc/#"),
    ("marc", MARC),
    ("media", "http://www.idpf.org/epub/vocab/overlays/#"),
    (
        "onix",
        "http://www.editeur.org/ONIX/book/codelists/current.html#",
    ),
    ("rendition", "http://www.idpf.org/vocab/rendition/#"),
    ("schema", "http://schema.org/"),
    ("xsd", "http://www.w3.org/2001/XMLSchema#"),
];

/// `read_prefixes`: the reserved prefixes, overridden by `name: uri` pairs in the package's
/// `prefix` attribute, the last pair of a name winning.
fn prefixes(root: &Element) -> Vec<(String, String)> {
    let words: Vec<&str> = attribute(root, None, "prefix")
        .unwrap_or_default()
        .split(crate::python::is_space)
        .filter(|word| !word.is_empty())
        .collect();
    let declared = core::iter::successors(Some(0_usize), |index| {
        let declares = words.get(*index).is_some_and(|word| {
            word.ends_with(':') && words.get(index.saturating_add(1)).is_some()
        });
        Some(index.saturating_add(if declares { 2 } else { 1 })).filter(|next| *next < words.len())
    })
    .filter_map(|index| {
        words
            .get(index)
            .and_then(|word| word.strip_suffix(':'))
            .filter(|name| !name.is_empty())
            .zip(words.get(index.saturating_add(1)))
            .map(|(name, uri)| (name.to_owned(), (*uri).to_owned()))
    })
    .collect::<Vec<_>>();
    declared
        .into_iter()
        .rev()
        .chain(
            RESERVED_PREFIXES
                .iter()
                .map(|(name, uri)| ((*name).to_owned(), (*uri).to_owned())),
        )
        .collect()
}

struct Author {
    name: String,
    sort: Option<String>,
    seq: i64,
    roled: bool,
    editor: bool,
    unroled: bool,
}

pub(super) fn read(root: &Element, metadata: &MetadataTree) -> Read {
    let prefixes = prefixes(root);
    let (title, title_sort) = titles(metadata, &prefixes);
    let (authors, sorts) = authors(metadata, &prefixes);
    Read {
        title: title
            .map(|title| collapse_whitespace(&title))
            .filter(|title| !title.is_empty()),
        title_sort: title_sort
            .map(|title_sort| collapse_whitespace(&title_sort))
            .filter(|title_sort| !title_sort.is_empty()),
        authors,
        author_sort: Some(authors_to_string(&sorts)).filter(|sort| !sort.is_empty()),
        languages: uniq_by(
            &children(metadata, DC, "language")
                .filter_map(|language| canonicalize_lang(strip(language.text.as_str())))
                .filter(|language| &**language != "und")
                .map(String::from)
                .collect::<Vec<_>>(),
            |earlier, later| earlier == later,
        ),
        series: collection(metadata, &prefixes).or_else(|| legacy_series(metadata)),
    }
}

/// `read_series`' first choice: the first named `belongs-to-collection` refined as a series,
/// its index the `group-position`.
fn collection(metadata: &MetadataTree, prefixes: &[(String, String)]) -> Option<LibrarySeries> {
    children(metadata, OPF, "meta")
        .filter(|meta| attribute(meta, None, "property") == Some("belongs-to-collection"))
        .filter(|meta| !strip(meta.text.as_str()).is_empty())
        .find_map(|meta| {
            let refinements = refines(metadata, prefixes, attribute(meta, None, "id"));
            (last_property(&refinements, "collection-type") == Some("series")).then(|| {
                LibrarySeries {
                    name: collapse_whitespace(meta.text.as_str()),
                    index: last_property(&refinements, "group-position")
                        .and_then(float)
                        .unwrap_or(DEFAULT_SERIES_INDEX),
                }
            })
        })
}

/// `read_series`' fallback: calibre's own `calibre:series` and `calibre:series_index` metas.
fn legacy_series(metadata: &MetadataTree) -> Option<LibrarySeries> {
    let contents = |name: &'static str| {
        children(metadata, OPF, "meta")
            .filter(move |meta| attribute(meta, None, "name") == Some(name))
            .filter_map(|meta| attribute(meta, None, "content"))
    };
    contents("calibre:series")
        .map(collapse_whitespace)
        .find(|series| !series.is_empty())
        .map(|name| LibrarySeries {
            name,
            index: contents("calibre:series_index")
                .find_map(float)
                .unwrap_or(DEFAULT_SERIES_INDEX),
        })
}

/// The main title, with any subtitle after `: `, and its sort.
fn titles(
    metadata: &MetadataTree,
    prefixes: &[(String, String)],
) -> (Option<String>, Option<String>) {
    let titles: Vec<(&Element, Vec<Refine<'_>>)> = children(metadata, DC, "title")
        .filter(|title| !strip(title.text.as_str()).is_empty())
        .map(|title| {
            (
                title,
                refines(metadata, prefixes, attribute(title, None, "id")),
            )
        })
        .collect();
    let main = titles
        .iter()
        .find(|(_, refinements)| last_property(refinements, "title-type") == Some("main"))
        .or_else(|| titles.first());
    let subtitle = titles.iter().find(|(_, refinements)| {
        last_property(refinements, "title-type")
            .is_some_and(|kind| kind.contains("subtitle") || kind.contains("sub-title"))
    });
    let title = main.map(|(main, _)| match subtitle {
        Some((subtitle, _)) if !core::ptr::eq(*subtitle, *main) => {
            format!(
                "{main}: {subtitle}",
                main = strip(main.text.as_str()),
                subtitle = strip(subtitle.text.as_str())
            )
        }
        _ => strip(main.text.as_str()).to_owned(),
    });
    let title_sort = main
        .and_then(|(_, refinements)| last_property(refinements, "file-as"))
        .or_else(|| {
            children(metadata, OPF, "meta")
                .filter(|meta| attribute(meta, None, "name") == Some("calibre:title_sort"))
                .find_map(|meta| present(attribute(meta, None, "content")))
        });
    (title, title_sort.map(str::to_owned))
}

/// The credited authors in display order, and the sorts of those that have one.
fn authors(metadata: &MetadataTree, prefixes: &[(String, String)]) -> (Vec<String>, Vec<String>) {
    let is_role = |refinements: &[Refine<'_>], wanted: &str| {
        refinements
            .iter()
            .filter(|refine| refine.property == "role")
            .any(|refine| {
                refine.value.to_lowercase() == wanted
                    && refine.scheme.is_none_or(|(namespace, scheme)| {
                        namespace.is_none() || (namespace == Some(MARC) && scheme == "relators")
                    })
            })
    };
    let authors: Vec<Author> = children(metadata, DC, "creator")
        .filter(|creator| !strip(creator.text.as_str()).is_empty())
        .map(|creator| {
            let refinements = refines(metadata, prefixes, attribute(creator, None, "id"));
            let has_role = refinements.iter().any(|refine| refine.property == "role");
            let opf_role = present(attribute(creator, Some(OPF), "role"));
            Author {
                name: collapse_whitespace(strip(creator.text.as_str())),
                sort: first_property(&refinements, "file-as")
                    .or_else(|| present(attribute(creator, Some(OPF), "file-as")))
                    .map(collapse_whitespace),
                seq: first_property(&refinements, "display-seq")
                    .and_then(|seq| strip(seq).parse().ok())
                    .unwrap_or(0),
                roled: if has_role {
                    is_role(&refinements, "aut")
                } else {
                    opf_role.is_some_and(|role| role.to_lowercase() == "aut")
                },
                editor: has_role && is_role(&refinements, "edt"),
                unroled: !has_role && opf_role.is_none(),
            }
        })
        .collect();
    let chosen: Vec<&Author> = [
        authors
            .iter()
            .filter(|author| author.roled)
            .collect::<Vec<_>>(),
        authors.iter().filter(|author| author.unroled).collect(),
    ]
    .into_iter()
    .find(|group| !group.is_empty())
    .unwrap_or_else(|| editors(&authors));
    let unique: Vec<&Author> = tables::sorted(
        uniq_by(&chosen, |earlier, later| {
            earlier.name == later.name && earlier.sort == later.sort && earlier.seq == later.seq
        })
        .into_iter()
        .map(|author| (author.seq, author)),
    )
    .iter()
    .map(|(_, author)| *author)
    .collect();
    (
        unique.iter().map(|author| author.name.clone()).collect(),
        unique
            .iter()
            .filter_map(|author| author.sort.clone())
            .collect(),
    )
}

/// The editors, deduplicated by name with the last one kept, when no author is credited.
fn editors(authors: &[Author]) -> Vec<&Author> {
    let editors: Vec<&Author> = authors.iter().filter(|author| author.editor).collect();
    uniq_by(&editors, |earlier, later| earlier.name == later.name)
        .into_iter()
        .map(|first| {
            editors
                .iter()
                .rev()
                .find(|editor| editor.name == first.name)
                .copied()
                .unwrap_or(first)
        })
        .collect()
}
