// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use crate::failure::Failure;
use crate::xml::{self, Parsed, Scope};
use crate::{BookTrace, Element, FallbackReason, MetadataTree, Package};

const OPF_MEDIA_TYPE: &str = "application/oebps-package+xml";

/// The OPF's path inside the archive: the first `rootfile` of the OPF media type that exists.
pub(crate) fn rootfile(container: &[u8], exists: impl Fn(&str) -> bool) -> Result<String, Failure> {
    let bad = Failure::Fallback(FallbackReason::BadContainer);
    let Parsed { elements, .. } =
        xml::parse(container, Scope::Everything).map_err(|failure| match failure {
            Failure::Fallback(_) => bad,
            Failure::Bounded { .. } => failure,
        })?;
    elements
        .first()
        .filter(|root| attribute(root, "version") == Some("1.0"))
        .ok_or(bad)?;
    let rootfiles = elements
        .iter()
        .position(|element| element.depth == 1 && element.name.local.as_str() == "rootfiles")
        .ok_or(bad)?;
    elements
        .get(rootfiles.saturating_add(1)..)
        .unwrap_or_default()
        .iter()
        .take_while(|element| element.depth > 1)
        .filter(|element| element.depth == 2 && element.name.local.as_str() == "rootfile")
        .map(|rootfile| {
            attribute(rootfile, "media-type")
                .zip(attribute(rootfile, "full-path"))
                .filter(|(media_type, full_path)| !media_type.is_empty() && !full_path.is_empty())
                .ok_or(bad)
        })
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .find(|(media_type, full_path)| *media_type == OPF_MEDIA_TYPE && exists(full_path))
        .map(|(_, full_path)| full_path.to_owned())
        .ok_or(Failure::Fallback(FallbackReason::NoOpf))
}

pub(crate) fn package(opf: &[u8]) -> Result<(Package, Vec<BookTrace>), Failure> {
    let Parsed {
        elements,
        metadata,
        traces,
    } = xml::parse(opf, Scope::RootAndMetadata)?;
    let (root, rest) = split_first(elements).ok_or(Failure::Fallback(FallbackReason::BadXml))?;
    let metadata = metadata
        .and_then(|_| split_first(rest))
        .map(|(element, descendants)| MetadataTree {
            element,
            descendants: descendants.into_boxed_slice(),
        });
    Ok((Package { root, metadata }, traces))
}

fn split_first<T>(items: Vec<T>) -> Option<(T, Vec<T>)> {
    let (first, rest): (Vec<_>, Vec<_>) = items
        .into_iter()
        .enumerate()
        .partition(|(index, _)| *index == 0);
    first
        .into_iter()
        .next()
        .map(|(_, first)| (first, rest.into_iter().map(|(_, item)| item).collect()))
}

fn attribute<'element>(element: &'element Element, local: &str) -> Option<&'element str> {
    element
        .attributes
        .iter()
        .find(|attribute| {
            attribute.name.namespace.is_none() && attribute.name.local.as_str() == local
        })
        .map(|attribute| attribute.value.as_str())
}
