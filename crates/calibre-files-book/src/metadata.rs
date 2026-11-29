// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::Text;

/// What a book file says about itself, before any calibre interpretation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookMetadata {
    /// `UUIDv5` of the file's SHA-256, so the same bytes always get the same uuid.
    pub uuid: Uuid,
    pub file_name: Text,
    /// `None` when the file isn't an EPUB, or its OPF couldn't be read within the bounds.
    pub package: Option<Package>,
}

/// The OPF's root element and the subtree of its first element named like `metadata`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Package {
    pub root: Element,
    pub metadata: Option<MetadataTree>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetadataTree {
    /// The metadata element itself; its `depth` counts from the root, which is 0.
    pub element: Element,
    /// Every element below it in document order, `depth` counted from the metadata element.
    pub descendants: Box<[Element]>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Element {
    pub depth: u16,
    pub name: Name,
    pub attributes: Box<[Attribute]>,
    /// The element's own text and CDATA, with references resolved, excluding its children's.
    pub text: Text,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Name {
    /// The resolved namespace URI, if the name's prefix (or the default namespace) is bound.
    pub namespace: Option<Text>,
    /// The name as written, prefix included.
    pub qualified: Text,
    pub local: Text,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attribute {
    pub name: Name,
    pub value: Text,
}
