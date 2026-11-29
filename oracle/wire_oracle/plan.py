# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""One probe connection, as data: which steps of the minimal session the server sends, and how."""

import asyncio
from enum import Enum, StrEnum, auto
from typing import TYPE_CHECKING, Final, NamedTuple

import msgspec
from msgspec import UNSET, UnsetType

from wire_oracle.fixture import (
	Answered,
	BookCountAnswered,
	BookIdAnswered,
	BookMetadataAnswered,
	DeviceInformationAnswered,
	EmptyAnswered,
	InitializationInfoAnswered,
)
from wire_oracle.frames import frame
from wire_oracle.messages.metadata import BookMetadata, KeptMetadata, Model
from wire_oracle.messages.replies import BookIdReply, ClientNoop, Error, Ok
from wire_oracle.messages.requests import (
	BookCountArgs,
	DisplayMessage,
	DisplayMessageArgs,
	DriveInfo,
	Empty,
	FreeSpace,
	GetBookCount,
	GetDeviceInformation,
	GetInitializationInfo,
	InitializationInfoArgs,
	Noop,
	NoopArgs,
	SendBook,
	SendBookArgs,
	SetCalibreDeviceInfo,
)
from wire_oracle.server import Peer, call, read_frame, receive, send, send_raw
from wire_oracle.wire import Answer

if TYPE_CHECKING:
	from wire_oracle.books import BookSpec


class SentBook(NamedTuple):
	lpath: str
	data: bytes
	metadata: BookMetadata | UnsetType


class Tail(Enum):
	"""What rides in the same `write` as the last book's bytes."""

	NOTHING = auto()
	EJECT = auto()
	FREE_SPACE = auto()


EJECT: Final = Noop(NoopArgs(ejecting=True))
KEEPALIVE: Final = Noop(NoopArgs())
PASSWORD_ERROR: Final = 1
DEVICE_STORE_UUID: Final = "6f0c1b9e-6a51-4c8e-9a51-0000000000d5"


class Hold(NamedTuple):
	"""The link held open after the handshake, as by a server waiting on its user; idle, or with keepalive NOOPs."""

	seconds: float
	keepalive_every_s: float | None = None

	@property
	def keepalives(self) -> int:
		"""
		>>> Hold(330.0, 5.0).keepalives, Hold(330.0).keepalives
		(66, 0)
		"""
		return 0 if self.keepalive_every_s is None else int(self.seconds // self.keepalive_every_s)


class Held(StrEnum):
	CONNECTED = "connected"
	PARTING_NOOP = "parting_noop"
	CLOSED = "closed"


class HoldOutcome(NamedTuple):
	held: Held
	keepalives_answered: int


class Plan(NamedTuple):
	books: tuple[SentBook, ...]
	calibre_version: tuple[int, int, int] = (9, 17, 0)
	password_challenge: str | UnsetType = UNSET
	device_information_delay_s: float = 0.0
	set_device_info: bool = True
	wants_ok: bool = True
	bytes_with_send_book: bool = False
	coalesce_books: bool = False
	tail: Tail = Tail.NOTHING
	pause_s: float = 0.5
	eject: bool = True
	reject_password: bool = False
	query_books: bool = False
	hold: Hold | None = None


class ReplyKind(StrEnum):
	OK = "OK"
	ERROR = "ERROR"
	SILENT = "SILENT"


class Reply(Model, frozen=True):
	"""How KOReader answered one request; `message` only for `ERROR`."""

	kind: ReplyKind
	message: str | UnsetType = UNSET


class Outcome(Model, frozen=True):
	init: Reply
	password_hash: str | UnsetType = UNSET
	device_information: Reply | UnsetType = UNSET
	closed_by_koreader: bool | UnsetType = UNSET
	held: Held | UnsetType = UNSET
	keepalives_answered: int | UnsetType = UNSET
	stale_reply: Reply | UnsetType = UNSET
	set_calibre_device_info: Reply | UnsetType = UNSET
	send_book: tuple[Reply, ...] = ()
	free_space: Reply | UnsetType = UNSET
	listed: tuple[str, ...] = ()
	listed_titles: tuple[str, ...] = ()
	eject: Reply | UnsetType = UNSET


class Library(NamedTuple):
	"""What KOReader reports holding: each book's lpath from GET_BOOK_COUNT, and its title from a `priKey` NOOP."""

	lpaths: tuple[str, ...]
	titles: tuple[str, ...]


class Ending(NamedTuple):
	free_space: Reply | UnsetType
	eject: Reply | UnsetType


SILENT: Final = Reply(kind=ReplyKind.SILENT)


def reply(answered: Answered | None) -> Reply:
	match answered:
		case None:
			return SILENT
		case _ if isinstance(answered.message, Error):
			return Reply(kind=ReplyKind.ERROR, message=answered.message.args.message)
		case _:
			return Reply(kind=ReplyKind.OK)


def metadata(book: BookSpec, lpath: str, size: int) -> BookMetadata:
	"""The fields KOReader's `metadata.calibre` keeps, filled the way calibre fills them."""
	return BookMetadata(
		uuid=book.identifier.removeprefix("urn:uuid:"),
		lpath=lpath,
		last_modified="2026-01-01T00:00:00+00:00",
		size=size,
		title=book.title,
		authors=book.authors,
		author_sort=" & ".join(map(author_sort, book.authors)),
		tags=(),
		series=book.series,
		series_index=book.series_index,
	)


def author_sort(author: str) -> str:
	"""Calibre's default sort: last word first.

	>>> author_sort("Zoë Ångström"), author_sort("李小龍")
	('Ångström, Zoë', '李小龍')
	"""
	return ", ".join(reversed(author.rsplit(" ", 1)))


async def run_plan(plan: Plan, peer: Peer) -> Outcome:
	init = await call(
		peer,
		GetInitializationInfo(
			InitializationInfoArgs(
				calibre_version=plan.calibre_version, password_challenge=plan.password_challenge
			)
		),
	)
	if init is None:
		return Outcome(init=SILENT)
	if plan.reject_password:
		await send(
			peer, DisplayMessage(DisplayMessageArgs(message_kind=PASSWORD_ERROR, message="Invalid password"))
		)
		return Outcome(init=reply(init), password_hash=password_hash_of(init))
	await asyncio.sleep(plan.device_information_delay_s)
	information = await call(peer, GetDeviceInformation(Empty()))
	if not isinstance(information, DeviceInformationAnswered):
		return Outcome(init=reply(init), device_information=SILENT, closed_by_koreader=peer.reader.at_eof())
	held = await hold(peer, plan.hold) if plan.hold is not None else None
	if held is not None and held.held is not Held.CONNECTED:
		return Outcome(
			init=reply(init),
			password_hash=password_hash_of(init),
			device_information=reply(information),
			held=held.held,
			keepalives_answered=held.keepalives_answered,
		)
	device_info = (
		reply(await call(peer, SetCalibreDeviceInfo(drive_info(information))))
		if plan.set_device_info
		else UNSET
	)
	books = await send_books(plan, peer, 0, b"")
	library = await query_library(peer) if plan.query_books else Library((), ())
	ending = await finish(plan, peer)
	return Outcome(
		init=reply(init),
		password_hash=password_hash_of(init),
		device_information=reply(information),
		held=UNSET if held is None else held.held,
		keepalives_answered=UNSET if held is None else held.keepalives_answered,
		set_calibre_device_info=device_info,
		send_book=books,
		free_space=ending.free_space,
		listed=library.lpaths,
		listed_titles=library.titles,
		eject=ending.eject,
	)


async def hold(peer: Peer, how: Hold) -> HoldOutcome:
	match how.keepalive_every_s:
		case None:
			return HoldOutcome(await idle(peer, how.seconds), 0)
		case every:
			return await keep_alive(peer, every, how.keepalives, 0)


async def idle(peer: Peer, seconds: float) -> Held:
	"""Send nothing for `seconds`: KOReader owes nothing, so any frame from it is its parting NOOP."""
	try:
		await asyncio.wait_for(parting_noop(peer), seconds)
	except TimeoutError:
		return Held.CONNECTED
	except ConnectionError, asyncio.IncompleteReadError:
		return Held.CLOSED
	return Held.PARTING_NOOP


async def parting_noop(peer: Peer) -> ClientNoop:
	return msgspec.json.decode((await read_frame(peer.reader)).body, type=ClientNoop)


async def keep_alive(peer: Peer, every_s: float, remaining: int, answered: int) -> HoldOutcome:
	"""A keepalive NOOP every `every_s`, as calibre sends while it polls a connected device."""
	if remaining == 0:
		return HoldOutcome(Held.CONNECTED, answered)
	await asyncio.sleep(every_s)
	match await call(peer, KEEPALIVE):
		case EmptyAnswered(message=Ok()):
			return await keep_alive(peer, every_s, remaining - 1, answered + 1)
		case _:
			return HoldOutcome(Held.CLOSED, answered)


async def close_with_reply_owed(peer: Peer) -> Outcome:
	"""The handshake, then a keepalive NOOP, then close before KOReader's reply can be read."""
	init = await call(peer, GetInitializationInfo(InitializationInfoArgs(calibre_version=(9, 17, 0))))
	information = await call(peer, GetDeviceInformation(Empty()))
	await send(peer, KEEPALIVE)
	return Outcome(init=reply(init), device_information=reply(information))


async def stale_reply_then_eject(peer: Peer) -> Outcome:
	"""Read the first frame of a reconnection as the reply the closed connection left owed, then eject."""
	stale = await receive(peer, Answer.EMPTY)
	return Outcome(init=SILENT, stale_reply=reply(stale), eject=reply(await call(peer, EJECT)))


async def query_library(peer: Peer) -> Library:
	"""GET_BOOK_COUNT and the frames that follow it, then a `priKey` NOOP per book, as calibre asks on connect."""
	match await call(
		peer,
		GetBookCount(
			BookCountArgs(
				can_stream=True,
				can_scan=True,
				will_use_cached_metadata=True,
				supports_sync=False,
				can_support_book_format_sync=True,
			)
		),
	):
		case BookCountAnswered(message=Ok(args=counted)):
			ids = tuple([await receive(peer, Answer.BOOK_ID) for _ in range(counted.count)])
			await send(peer, Noop(NoopArgs(count=counted.count)))
			return Library(
				tuple(lpath_of(answered) for answered in ids),
				tuple(
					[
						title_of(await call(peer, Noop(NoopArgs(pri_key=pri_key_of(answered)))))
						for answered in ids
					]
				),
			)
		case _:
			return Library((), ())


def lpath_of(answered: Answered | None) -> str:
	match answered:
		case BookIdAnswered(message=Ok(args=BookIdReply(lpath=str() as lpath))):
			return lpath
		case _:
			return ""


def pri_key_of(answered: Answered | None) -> int:
	match answered:
		case BookIdAnswered(message=Ok(args=args)):
			return args.pri_key
		case _:
			return 0


def title_of(answered: Answered | None) -> str:
	match answered:
		case BookMetadataAnswered(message=Ok(args=KeptMetadata(title=str() as title))):
			return title
		case _:
			return ""


async def finish(plan: Plan, peer: Peer) -> Ending:
	"""Collect what rode on the last book, then eject: at once after a reply, or after a pause."""
	match plan.tail:
		case Tail.EJECT:
			return Ending(UNSET, reply(await receive(peer, Answer.EMPTY)))
		case Tail.FREE_SPACE:
			return Ending(reply(await receive(peer, Answer.FREE_SPACE)), reply(await call(peer, EJECT)))
		case Tail.NOTHING if plan.eject:
			await asyncio.sleep(plan.pause_s)
			return Ending(UNSET, reply(await call(peer, EJECT)))
		case Tail.NOTHING:
			return Ending(UNSET, UNSET)


def tail_bytes(tail: Tail) -> bytes:
	match tail:
		case Tail.NOTHING:
			return b""
		case Tail.EJECT:
			return frame(EJECT)
		case Tail.FREE_SPACE:
			return frame(FreeSpace(Empty()))


def password_hash_of(init: Answered) -> str | UnsetType:
	match init:
		case InitializationInfoAnswered(message=Ok(args=args)):
			return args.password_hash
		case _:
			return UNSET


def drive_info(information: DeviceInformationAnswered) -> DriveInfo:
	match information.message:
		case Ok(args=args):
			return DriveInfo(
				device_name=args.device_info.device_name,
				device_store_uuid=(
					uuid if isinstance(uuid := args.device_info.device_store_uuid, str) else DEVICE_STORE_UUID
				),
				location_code="main",
				prefix="",
				calibre_version="9.17.0",
			)
		case Error():
			return DriveInfo(None, DEVICE_STORE_UUID, "main", "", "9.17.0")


def send_book_request(plan: Plan, index: int, book: SentBook) -> SendBook:
	return SendBook(
		SendBookArgs(
			lpath=book.lpath,
			length=len(book.data),
			this_book=index,
			total_books=len(plan.books),
			will_stream_books=True,
			will_stream_binary=True,
			wants_send_ok_to_sendbook=plan.wants_ok,
			can_support_lpath_changes=True,
			metadata=book.metadata,
		)
	)


async def send_books(plan: Plan, peer: Peer, index: int, carried: bytes) -> tuple[Reply, ...]:
	"""Send book `index` onward; `carried` is the previous book's bytes, when they ride on this SEND_BOOK."""
	if index == len(plan.books):
		return ()
	book = plan.books[index]
	last = index == len(plan.books) - 1
	tail = tail_bytes(plan.tail) if last else b""
	header = frame(send_book_request(plan, index, book))
	if not plan.wants_ok:
		await send_unconfirmed(plan, peer, carried + header, book.data + tail)
		return (reply(await receive(peer, Answer.EMPTY, 2.0)), *await send_books(plan, peer, index + 1, b""))
	await send_raw(peer, carried + header)
	answered = await receive(peer, Answer.EMPTY)
	accepted = answered is not None and isinstance(answered.message, Ok)
	rides = plan.coalesce_books and not last
	if accepted and not rides:
		await send_raw(peer, book.data + tail)
	return (
		reply(answered),
		*await send_books(plan, peer, index + 1, book.data if accepted and rides else b""),
	)


async def send_unconfirmed(plan: Plan, peer: Peer, header: bytes, data: bytes) -> None:
	"""`wantsSendOkToSendbook: false`: the bytes in the SEND_BOOK `write`, or after a pause."""
	if plan.bytes_with_send_book:
		await send_raw(peer, header + data)
		return
	await send_raw(peer, header)
	await asyncio.sleep(plan.pause_s)
	await send_raw(peer, data)
