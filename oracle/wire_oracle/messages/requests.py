# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""Server to client: one model per opcode, each encoding as `[opcode, {args}]`."""

from msgspec import UNSET, UnsetType, field

from wire_oracle.frames import Opcode
from wire_oracle.messages.metadata import BookMetadata, FieldMetadataMap, Model, OtherInfo, Unobserved


class Empty(Model, frozen=True):
	pass


class InitializationInfoArgs(Model, frozen=True):
	"""KOReader reads only `calibre_version` and `passwordChallenge`; the rest is calibre's."""

	calibre_version: tuple[int, int, int]
	password_challenge: str | UnsetType = field(default=UNSET, name="passwordChallenge")
	server_protocol_version: int | UnsetType = field(default=UNSET, name="serverProtocolVersion")
	valid_extensions: tuple[str, ...] | UnsetType = field(default=UNSET, name="validExtensions")
	current_library_name: str | UnsetType | None = field(default=UNSET, name="currentLibraryName")
	current_library_uuid: str | UnsetType = field(default=UNSET, name="currentLibraryUUID")
	pubdate_format: str | UnsetType = field(default=UNSET, name="pubdateFormat")
	timestamp_format: str | UnsetType = field(default=UNSET, name="timestampFormat")
	last_modified_format: str | UnsetType = field(default=UNSET, name="lastModifiedFormat")
	can_support_update_books: bool | UnsetType = field(default=UNSET, name="canSupportUpdateBooks")
	can_support_lpath_changes: bool | UnsetType = field(default=UNSET, name="canSupportLpathChanges")


class DriveInfo(Model, frozen=True):
	device_name: str | None
	device_store_uuid: str | None
	location_code: str
	prefix: str
	calibre_version: str
	last_library_uuid: str | UnsetType = UNSET
	date_last_connected: str | UnsetType = UNSET


class LibraryInfoArgs(Model, frozen=True):
	library_name: str | None = field(name="libraryName")
	library_uuid: str = field(name="libraryUuid")
	field_metadata: FieldMetadataMap = field(name="fieldMetadata")
	other_info: OtherInfo = field(name="otherInfo")


class BookCountArgs(Model, frozen=True):
	can_stream: bool = field(name="canStream")
	can_scan: bool = field(name="canScan")
	will_use_cached_metadata: bool = field(name="willUseCachedMetadata")
	supports_sync: bool = field(name="supportsSync")
	can_support_book_format_sync: bool = field(name="canSupportBookFormatSync")


class NoopArgs(Model, frozen=True):
	ejecting: bool | UnsetType = UNSET
	count: int | UnsetType = UNSET
	pri_key: int | UnsetType = field(default=UNSET, name="priKey")


class SendBookArgs(Model, frozen=True):
	lpath: str
	length: int
	this_book: int = field(name="thisBook")
	total_books: int = field(name="totalBooks")
	will_stream_books: bool = field(name="willStreamBooks")
	will_stream_binary: bool = field(name="willStreamBinary")
	wants_send_ok_to_sendbook: bool = field(name="wantsSendOkToSendbook")
	can_support_lpath_changes: bool = field(name="canSupportLpathChanges")
	metadata: BookMetadata | UnsetType = UNSET


type Collections = frozendict[str, Unobserved]


class BooklistsArgs(Model, frozen=True):
	count: int
	collections: Collections
	will_stream_metadata: bool = field(name="willStreamMetadata")
	supports_sync: bool = field(name="supportsSync")


class DisplayMessageArgs(Model, frozen=True):
	message_kind: int = field(name="messageKind")
	message: str


class GetInitializationInfo(Model, frozen=True, array_like=True, tag=int(Opcode.GET_INITIALIZATION_INFO)):
	args: InitializationInfoArgs


class GetDeviceInformation(Model, frozen=True, array_like=True, tag=int(Opcode.GET_DEVICE_INFORMATION)):
	args: Empty


class SetCalibreDeviceInfo(Model, frozen=True, array_like=True, tag=int(Opcode.SET_CALIBRE_DEVICE_INFO)):
	args: DriveInfo


class FreeSpace(Model, frozen=True, array_like=True, tag=int(Opcode.FREE_SPACE)):
	args: Empty


class SetLibraryInfo(Model, frozen=True, array_like=True, tag=int(Opcode.SET_LIBRARY_INFO)):
	args: LibraryInfoArgs


class GetBookCount(Model, frozen=True, array_like=True, tag=int(Opcode.GET_BOOK_COUNT)):
	args: BookCountArgs


class Noop(Model, frozen=True, array_like=True, tag=int(Opcode.NOOP)):
	args: NoopArgs


class SendBook(Model, frozen=True, array_like=True, tag=int(Opcode.SEND_BOOK)):
	args: SendBookArgs


class SendBooklists(Model, frozen=True, array_like=True, tag=int(Opcode.SEND_BOOKLISTS)):
	args: BooklistsArgs


class DisplayMessage(Model, frozen=True, array_like=True, tag=int(Opcode.DISPLAY_MESSAGE)):
	args: DisplayMessageArgs


type Request = (
	GetInitializationInfo
	| GetDeviceInformation
	| SetCalibreDeviceInfo
	| FreeSpace
	| SetLibraryInfo
	| GetBookCount
	| Noop
	| SendBook
	| SendBooklists
	| DisplayMessage
)
