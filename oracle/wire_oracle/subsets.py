# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""Book metadata with one of KOReader's kept fields left out."""

from enum import StrEnum

from msgspec import UNSET
from msgspec.structs import replace

lazy from wire_oracle.messages.metadata import BookMetadata


class KeptField(StrEnum):
	"""The fields KOReader's `metadata.calibre` keeps (its `used_metadata`)."""

	UUID = "uuid"
	LPATH = "lpath"
	LAST_MODIFIED = "last_modified"
	SIZE = "size"
	TITLE = "title"
	AUTHORS = "authors"
	AUTHOR_SORT = "author_sort"
	TAGS = "tags"
	SERIES = "series"
	SERIES_INDEX = "series_index"


def without(metadata: BookMetadata, field: KeptField) -> BookMetadata:
	"""A dropped field is absent from the wire, not null.

	>>> import msgspec
	>>> msgspec.json.encode(without(BookMetadata(title="t", size=1), KeptField.TITLE))
	b'{"size":1}'
	"""
	match field:
		case KeptField.UUID:
			return replace(metadata, uuid=UNSET)
		case KeptField.LPATH:
			return replace(metadata, lpath=UNSET)
		case KeptField.LAST_MODIFIED:
			return replace(metadata, last_modified=UNSET)
		case KeptField.SIZE:
			return replace(metadata, size=UNSET)
		case KeptField.TITLE:
			return replace(metadata, title=UNSET)
		case KeptField.AUTHORS:
			return replace(metadata, authors=UNSET)
		case KeptField.AUTHOR_SORT:
			return replace(metadata, author_sort=UNSET)
		case KeptField.TAGS:
			return replace(metadata, tags=UNSET)
		case KeptField.SERIES:
			return replace(metadata, series=UNSET)
		case KeptField.SERIES_INDEX:
			return replace(metadata, series_index=UNSET)
