// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use quick_xml::NsReader;
use quick_xml::XmlVersion;
use quick_xml::events::attributes::Attribute as XmlAttribute;
use quick_xml::events::{BytesRef, BytesStart, Event};
use quick_xml::name::ResolveResult;

use crate::failure::Failure;
use crate::{Attribute, BookTrace, Bound, Element, FallbackReason, Name, Text};

pub(crate) const MAX_ELEMENTS: usize = 4096;
pub(crate) const MAX_ATTRIBUTES: usize = 32;
pub(crate) const MAX_TOTAL_ATTRIBUTES: usize = 4096;
pub(crate) const MAX_DEPTH: usize = 64;

/// Which elements a parse keeps; the rest are only checked for well-formedness.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scope {
    Everything,
    /// The root, then the subtree of the first descendant whose name contains `metadata`.
    RootAndMetadata,
}

pub(crate) struct Parsed {
    pub(crate) elements: Vec<Element>,
    /// Index in `elements` of the metadata element, under [`Scope::RootAndMetadata`].
    pub(crate) metadata: Option<usize>,
    pub(crate) traces: Vec<BookTrace>,
}

struct Open {
    kept: Option<usize>,
    is_metadata: bool,
}

#[derive(Default)]
struct Walk {
    elements: Vec<(Element, String)>,
    traces: Vec<BookTrace>,
    open: Vec<Open>,
    kept_attributes: usize,
    metadata: Option<usize>,
    metadata_open: bool,
}

/// Parses well-formed UTF-8 XML without a DTD; only the five predefined entities and character
/// references resolve.
pub(crate) fn parse(bytes: &[u8], scope: Scope) -> Result<Parsed, Failure> {
    let document = core::str::from_utf8(bytes)
        .map_err(|_| Failure::Fallback(FallbackReason::BadXml))?
        .trim_start_matches('\u{feff}');
    let mut reader = NsReader::from_str(
        document
            .get(document.find('<').unwrap_or(0)..)
            .unwrap_or_default(),
    );
    core::iter::from_fn(|| step(&mut reader).transpose())
        .try_fold(Walk::default(), |walk, step| walk.apply(step?, scope))
        .map(Walk::finish)
}

/// One parse event, owned, with the element's namespaces and attributes already resolved.
enum Step {
    Open(Element, Vec<BookTrace>),
    Empty(Element, Vec<BookTrace>),
    Close,
    Text(String),
    Ignored,
}

/// The next event, or `None` at the end of the document.
fn step(reader: &mut NsReader<&[u8]>) -> Result<Option<Step>, Failure> {
    let (namespace, event) = reader
        .read_resolved_event()
        .map(|(namespace, event)| (namespace_of(&namespace), event))
        .map_err(|_| Failure::Fallback(FallbackReason::BadXml))?;
    Ok(Some(match event {
        Event::DocType(_) => return Err(Failure::Fallback(FallbackReason::Dtd)),
        Event::Eof => return Ok(None),
        Event::Start(start) => {
            let (element, traces) = element(reader, namespace.as_deref(), &start)?;
            Step::Open(element, traces)
        }
        Event::Empty(start) => {
            let (element, traces) = element(reader, namespace.as_deref(), &start)?;
            Step::Empty(element, traces)
        }
        Event::End(_) => Step::Close,
        Event::Text(text) => Step::Text(text.xml_content(XmlVersion::Implicit1_0).into_owned()),
        Event::CData(cdata) => Step::Text(cdata.xml_content(XmlVersion::Implicit1_0).into_owned()),
        Event::GeneralRef(reference) => Step::Text(resolve(&reference)?.to_string()),
        Event::Comment(_) | Event::Decl(_) | Event::PI(_) => Step::Ignored,
    }))
}

fn namespace_of(namespace: &ResolveResult<'_>) -> Option<String> {
    match namespace {
        ResolveResult::Bound(uri) => Some(uri.as_ref().to_owned()),
        ResolveResult::Unbound | ResolveResult::Unknown(_) => None,
    }
}

fn resolve(reference: &BytesRef<'_>) -> Result<char, Failure> {
    let bad = Failure::Fallback(FallbackReason::BadXml);
    match reference.as_ref() {
        _ if reference.is_char_ref() => reference.resolve_char_ref().ok().flatten().ok_or(bad),
        "lt" => Ok('<'),
        "gt" => Ok('>'),
        "amp" => Ok('&'),
        "apos" => Ok('\''),
        "quot" => Ok('"'),
        _ => Err(bad),
    }
}

fn element(
    reader: &NsReader<&[u8]>,
    namespace: Option<&str>,
    start: &BytesStart<'_>,
) -> Result<(Element, Vec<BookTrace>), Failure> {
    let attributes = start
        .attributes()
        .filter(|attribute| {
            attribute.as_ref().map_or(true, |attribute| {
                attribute.key.as_namespace_binding().is_none()
            })
        })
        .take(MAX_ATTRIBUTES.saturating_add(1))
        .map(|attribute| {
            attribute
                .map_err(|_| Failure::Fallback(FallbackReason::BadXml))
                .and_then(|attribute| self::attribute(reader, &attribute))
        })
        .collect::<Result<Vec<_>, _>>()?;
    (attributes.len() <= MAX_ATTRIBUTES)
        .then_some(())
        .ok_or_else(|| Failure::bounded(Bound::Attributes, attributes.len(), MAX_ATTRIBUTES))?;
    let (attributes, traces): (Vec<_>, Vec<_>) = attributes.into_iter().unzip();
    Ok((
        Element {
            depth: 0,
            name: name(
                namespace,
                start.name().as_ref(),
                start.local_name().as_ref(),
            ),
            attributes: attributes.into_boxed_slice(),
            text: Text::default(),
        },
        traces.into_iter().flatten().collect(),
    ))
}

fn attribute(
    reader: &NsReader<&[u8]>,
    attribute: &XmlAttribute<'_>,
) -> Result<(Attribute, Option<BookTrace>), Failure> {
    let (namespace, local) = reader.resolver().resolve_attribute(attribute.key);
    let (value, cut) = Text::sanitized(
        &attribute
            .normalized_value(XmlVersion::Implicit1_0)
            .map_err(|_| Failure::Fallback(FallbackReason::BadXml))?,
    );
    Ok((
        Attribute {
            name: name(
                namespace_of(&namespace).as_deref(),
                attribute.key.as_ref(),
                local.as_ref(),
            ),
            value,
        },
        cut.map(BookTrace::text_cut),
    ))
}

fn name(namespace: Option<&str>, qualified: &str, local: &str) -> Name {
    Name {
        namespace: namespace.map(|uri| Text::sanitized(uri).0),
        qualified: Text::sanitized(qualified).0,
        local: Text::sanitized(local).0,
    }
}

impl Walk {
    fn apply(self, step: Step, scope: Scope) -> Result<Self, Failure> {
        match step {
            Step::Open(element, traces) => self.open_element(element, traces, scope),
            Step::Empty(element, traces) => self
                .open_element(element, traces, scope)
                .map(Self::close_element),
            Step::Close => Ok(self.close_element()),
            Step::Text(text) => Ok(self.push_text(&text)),
            Step::Ignored => Ok(self),
        }
    }

    fn open_element(
        mut self,
        element: Element,
        traces: Vec<BookTrace>,
        scope: Scope,
    ) -> Result<Self, Failure> {
        let depth = self.open.len();
        (depth < MAX_DEPTH)
            .then_some(())
            .ok_or_else(|| Failure::bounded(Bound::Depth, depth, MAX_DEPTH))?;
        let element = Element {
            depth: u16::try_from(depth).unwrap_or(u16::MAX),
            ..element
        };
        let in_root = self.open.first().is_some_and(|root| root.kept == Some(0));
        let is_metadata = scope == Scope::RootAndMetadata
            && self.metadata.is_none()
            && in_root
            && element
                .name
                .qualified
                .as_str()
                .to_ascii_lowercase()
                .contains("metadata");
        let kept = match (self.open.is_empty(), scope) {
            (true, _) => self.elements.is_empty(),
            (false, _) if !in_root => false,
            (false, Scope::Everything) => true,
            (false, Scope::RootAndMetadata) => is_metadata || self.metadata_open,
        };
        (!kept || self.elements.len() < MAX_ELEMENTS)
            .then_some(())
            .ok_or_else(|| {
                Failure::bounded(Bound::MetadataElements, self.elements.len(), MAX_ELEMENTS)
            })?;
        let kept_attributes =
            self.kept_attributes
                .saturating_add(if kept { element.attributes.len() } else { 0 });
        (kept_attributes <= MAX_TOTAL_ATTRIBUTES)
            .then_some(())
            .ok_or_else(|| {
                Failure::bounded(
                    Bound::TotalAttributes,
                    kept_attributes,
                    MAX_TOTAL_ATTRIBUTES,
                )
            })?;
        self.kept_attributes = kept_attributes;
        let index = kept.then_some(self.elements.len());
        if kept {
            self.elements.push((element, String::new()));
            self.traces.extend(traces);
        }
        if is_metadata {
            self.metadata = index;
            self.metadata_open = true;
        }
        self.open.push(Open {
            kept: index,
            is_metadata,
        });
        Ok(self)
    }

    fn close_element(mut self) -> Self {
        if self.open.pop().is_some_and(|closed| closed.is_metadata) {
            self.metadata_open = false;
        }
        self
    }

    fn push_text(mut self, text: &str) -> Self {
        if let Some((_, raw)) = self
            .open
            .last()
            .and_then(|innermost| innermost.kept)
            .and_then(|index| self.elements.get_mut(index))
        {
            raw.push_str(text);
        }
        self
    }

    fn finish(self) -> Parsed {
        let base = self
            .metadata
            .and_then(|index| self.elements.get(index))
            .map_or(0, |(metadata, _)| metadata.depth);
        let metadata = self.metadata;
        let (elements, traces): (Vec<_>, Vec<_>) = self
            .elements
            .into_iter()
            .enumerate()
            .map(|(index, (element, raw))| {
                let (text, cut) = Text::sanitized(&raw);
                (
                    Element {
                        depth: match metadata {
                            Some(start) if index > start => element.depth.saturating_sub(base),
                            _ => element.depth,
                        },
                        text,
                        ..element
                    },
                    cut.map(BookTrace::text_cut),
                )
            })
            .unzip();
        Parsed {
            elements,
            metadata,
            traces: self
                .traces
                .into_iter()
                .chain(traces.into_iter().flatten())
                .collect(),
        }
    }
}
