# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""Client to server: KOReader's replies, typed by the request each one answers."""

from msgspec import UNSET, UnsetType, field

from wire_oracle.frames import Opcode
from wire_oracle.messages.metadata import KeptMetadata, Model
from wire_oracle.messages.requests import Empty

type ExtensionPathLengths = frozendict[str, int]


class InitializationInfoReply(Model, frozen=True):
	app_name: str = field(name="appName")
	accepted_extensions: tuple[str, ...] = field(name="acceptedExtensions")
	cache_uses_lpaths: bool = field(name="cacheUsesLpaths")
	can_accept_library_info: bool = field(name="canAcceptLibraryInfo")
	can_delete_multiple_books: bool = field(name="canDeleteMultipleBooks")
	can_receive_book_binary: bool = field(name="canReceiveBookBinary")
	can_send_ok_to_sendbook: bool = field(name="canSendOkToSendbook")
	can_stream_books: bool = field(name="canStreamBooks")
	can_stream_metadata: bool = field(name="canStreamMetadata")
	can_use_cached_metadata: bool = field(name="canUseCachedMetadata")
	cc_version_number: str = field(name="ccVersionNumber")
	cover_height: int = field(name="coverHeight")
	device_kind: str = field(name="deviceKind")
	device_name: str = field(name="deviceName")
	extension_path_lengths: ExtensionPathLengths = field(name="extensionPathLengths")
	password_hash: str = field(name="passwordHash")
	max_book_content_packet_len: int = field(name="maxBookContentPacketLen")
	use_uuid_file_names: bool = field(name="useUuidFileNames")
	version_ok: bool = field(name="versionOK")


class DeviceInfo(Model, frozen=True):
	device_name: str
	device_store_uuid: str | UnsetType | None = UNSET


class DeviceInformationReply(Model, frozen=True):
	device_info: DeviceInfo
	device_version: str
	version: str


class FreeSpaceReply(Model, frozen=True):
	free_space_on_device: int


class BookCountReply(Model, frozen=True):
	count: int
	will_stream: bool = field(name="willStream")
	will_scan: bool = field(name="willScan")


class BookIdReply(Model, frozen=True):
	"""One of the frames KOReader sends after its GET_BOOK_COUNT reply, one per book in the inbox."""

	pri_key: int = field(name="priKey")
	uuid: str | None
	lpath: str | None
	last_modified: str | None


class ErrorArgs(Model, frozen=True):
	message: str


class Ok[T](Model, frozen=True, array_like=True, tag=int(Opcode.OK)):
	args: T


class Error(Model, frozen=True, array_like=True, tag=int(Opcode.ERROR)):
	args: ErrorArgs


class ClientNoop(Model, frozen=True, array_like=True, tag=int(Opcode.NOOP)):
	"""KOReader's own parting NOOP, sent unprompted when it disconnects."""

	args: Empty


type UnowedFrame = ClientNoop | Ok[Empty]

type InitializationInfoAnswer = Ok[InitializationInfoReply] | Error
type DeviceInformationAnswer = Ok[DeviceInformationReply] | Error
type EmptyAnswer = Ok[Empty] | Error
type FreeSpaceAnswer = Ok[FreeSpaceReply] | Error
type BookCountAnswer = Ok[BookCountReply] | Error
type BookIdAnswer = Ok[BookIdReply] | Error
type BookMetadataAnswer = Ok[KeptMetadata] | Error
