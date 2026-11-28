# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""The records calibre nests inside messages: a book's metadata and its library's field metadata."""

from msgspec import UNSET, Struct, UnsetType, field


class Model(Struct, frozen=True, forbid_unknown_fields=True):
	pass


class Unobserved(Model, frozen=True):
	"""The value type of a map seen only empty so far: anything inside it fails to decode."""


type AuthorSortMap = frozendict[str, str]
type Identifiers = frozendict[str, str]
type UserCategories = frozendict[str, Unobserved]
type UserMetadata = frozendict[str, Unobserved]
type LinkMaps = frozendict[str, Unobserved]
type IdLinkRules = frozendict[str, Unobserved]


class Thumbnail(Model, frozen=True, array_like=True):
	width: int
	height: int
	jpeg_base64: str


class BookMetadata(Model, frozen=True):
	"""calibre's `JsonCodec` encoding of a book; every field optional, since probes send subsets."""

	uuid: str | UnsetType = UNSET
	lpath: str | UnsetType = UNSET
	last_modified: str | UnsetType = UNSET
	size: int | UnsetType = UNSET
	title: str | UnsetType = UNSET
	authors: tuple[str, ...] | UnsetType = UNSET
	author_sort: str | UnsetType = UNSET
	tags: tuple[str, ...] | UnsetType = UNSET
	series: str | UnsetType | None = UNSET
	series_index: float | UnsetType | None = UNSET
	thumbnail: Thumbnail | UnsetType | None = UNSET
	author_sort_map: AuthorSortMap | UnsetType = UNSET
	user_categories: UserCategories | UnsetType = UNSET
	identifiers: Identifiers | UnsetType = UNSET
	db_id: int | UnsetType | None = UNSET
	user_metadata: UserMetadata | UnsetType = UNSET
	rating: float | UnsetType | None = UNSET
	languages: tuple[str, ...] | UnsetType = UNSET
	pubdate: str | UnsetType = UNSET
	mime: str | UnsetType | None = UNSET
	timestamp: str | UnsetType = UNSET
	rights: str | UnsetType | None = UNSET
	cover: str | UnsetType | None = UNSET
	application_id: int | UnsetType | None = UNSET
	link_maps: LinkMaps | UnsetType = UNSET
	pages: int | UnsetType = UNSET
	publication_type: str | UnsetType | None = UNSET
	publisher: str | UnsetType | None = UNSET
	title_sort: str | UnsetType = UNSET
	book_producer: str | UnsetType | None = UNSET
	comments: str | UnsetType | None = UNSET
	series_sort: str | UnsetType = field(default=UNSET, name="_series_sort_")


class KeptMetadata(Model, frozen=True):
	"""A book as KOReader's `slim` keeps it: an entry of `.metadata.calibre`, and its reply to a `priKey` NOOP."""

	uuid: str | UnsetType | None = UNSET
	lpath: str | UnsetType | None = UNSET
	last_modified: str | UnsetType | None = UNSET
	size: int | UnsetType | None = UNSET
	title: str | UnsetType | None = UNSET
	authors: tuple[str, ...] | UnsetType | None = UNSET
	author_sort: str | UnsetType | None = UNSET
	tags: tuple[str, ...] | UnsetType | None = UNSET
	series: str | UnsetType | None = UNSET
	series_index: float | UnsetType | None = UNSET


class IsMultiple(Model, frozen=True):
	cache_to_list: str | UnsetType = UNSET
	ui_to_list: str | UnsetType | None = UNSET
	list_to_ui: str | UnsetType | None = UNSET


class Display(Model, frozen=True):
	date_format: str | UnsetType = UNSET


class FieldMetadata(Model, frozen=True):
	table: str | None
	column: str | None
	datatype: str | None
	is_multiple: IsMultiple
	kind: str
	name: str | None
	search_terms: tuple[str, ...]
	is_custom: bool
	is_category: bool
	is_csp: bool
	label: str
	display: Display
	is_editable: bool
	rec_index: int | UnsetType = UNSET
	link_column: str | UnsetType = UNSET
	category_sort: str | UnsetType = UNSET


class OtherInfo(Model, frozen=True):
	id_link_rules: IdLinkRules


type FieldMetadataMap = frozendict[str, FieldMetadata]
