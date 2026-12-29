// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

#![allow(clippy::unwrap_used)]

use calibre_files_book::{Attribute, BookMetadata, Element, MetadataTree, Name, Package, Text};
use calibre_files_naming::{Extension, NamingTrace, name, name_by_metadata};
use calibre_files_protocol::Lpath;
use proptest::prelude::*;
use uuid::Uuid;

const OPF: &str = "http://www.idpf.org/2007/opf";
const DC: &str = "http://purl.org/dc/elements/1.1/";

fn text(raw: &str) -> Text {
    Text::sanitized(raw).0
}

fn element(
    depth: u16,
    namespace: &str,
    prefix: &str,
    local: &str,
    attributes: Vec<Attribute>,
    content: &str,
) -> Element {
    Element {
        depth,
        name: Name {
            namespace: Some(text(namespace)),
            qualified: text(&format!("{prefix}{local}")),
            local: text(local),
        },
        attributes: attributes.into_boxed_slice(),
        text: text(content),
    }
}

fn metadata(
    version: &str,
    title: &str,
    authors: &[String],
    language: &str,
    file_name: &str,
) -> BookMetadata {
    let version_attribute = Attribute {
        name: Name {
            namespace: None,
            qualified: text("version"),
            local: text("version"),
        },
        value: text(version),
    };
    BookMetadata {
        uuid: Uuid::nil(),
        file_name: text(file_name),
        package: Some(Package {
            root: element(0, OPF, "", "package", vec![version_attribute], ""),
            metadata: Some(MetadataTree {
                element: element(1, OPF, "", "metadata", Vec::new(), ""),
                descendants: [element(1, DC, "dc:", "title", Vec::new(), title)]
                    .into_iter()
                    .chain(
                        authors
                            .iter()
                            .map(|author| element(1, DC, "dc:", "creator", Vec::new(), author)),
                    )
                    .chain([element(1, DC, "dc:", "language", Vec::new(), language)])
                    .collect(),
            }),
        }),
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]

    #[test]
    fn any_metadata_names_a_valid_lpath(
        version in prop::sample::select(vec!["2.0", "3.0"]),
        title in any::<String>(),
        authors in prop::collection::vec(any::<String>(), 0..6),
        language in prop::sample::select(vec!["", "en", "de", "fr", "xx", "und"]),
        file_name in any::<String>(),
        extension in "[a-zA-Z0-9]{1,8}",
    ) {
        let extension = Extension::from_file_name(&format!("book.{extension}")).unwrap();
        let metadata = metadata(version, &title, &authors, language, &file_name);
        let named = name(&metadata, &extension).unwrap();
        prop_assert!(named.lpath.as_str().len() <= Lpath::MAX_BYTES);
        prop_assert!(named.lpath.as_str().ends_with(extension.as_str()));
        let fell_back = named.traces.iter().any(|trace| matches!(trace, NamingTrace::UuidFallback { .. }));
        prop_assert!(!fell_back);
        prop_assert_eq!(name_by_metadata(&metadata.file_name, metadata.package.as_ref(), &extension), Ok(named));
    }
}
