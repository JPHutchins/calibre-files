# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""Recorded sessions: the typed golden-fixture format, for replay by tests of a calibre-protocol server."""

from enum import StrEnum
from itertools import takewhile, zip_longest
from pathlib import Path
from typing import Final

import msgspec

from wire_oracle.messages.metadata import Model
from wire_oracle.messages.replies import (
	BookCountAnswer,
	BookIdAnswer,
	BookMetadataAnswer,
	ClientNoop,
	DeviceInformationAnswer,
	EmptyAnswer,
	FreeSpaceAnswer,
	InitializationInfoAnswer,
	Ok,
)
from wire_oracle.messages.requests import Empty, Request


class Direction(StrEnum):
	SERVER_TO_CLIENT = "server_to_client"
	CLIENT_TO_SERVER = "client_to_server"


class Variant(StrEnum):
	STABLE = "stable"
	MASTER_PLUGIN = "master_plugin"


class Event(Model, frozen=True, tag_field="kind"):
	t_ms: float


class Chunk(Event, frozen=True, tag="chunk"):
	"""One `recv` as the proxy saw it, so TCP read boundaries survive."""

	direction: Direction
	size: int


class Raw(Event, frozen=True, tag="raw"):
	"""Book bytes, server to client: only their length and digest are kept."""

	length: int
	sha256: str


class Close(Event, frozen=True, tag="close"):
	direction: Direction


class Requested(Event, frozen=True, tag="request"):
	"""A server frame; `length` is its declared length prefix."""

	length: int
	message: Request


class InitializationInfoAnswered(Event, frozen=True, tag="initialization_info_answer"):
	length: int
	message: InitializationInfoAnswer


class DeviceInformationAnswered(Event, frozen=True, tag="device_information_answer"):
	length: int
	message: DeviceInformationAnswer


class EmptyAnswered(Event, frozen=True, tag="empty_answer"):
	length: int
	message: EmptyAnswer


class FreeSpaceAnswered(Event, frozen=True, tag="free_space_answer"):
	length: int
	message: FreeSpaceAnswer


class BookCountAnswered(Event, frozen=True, tag="book_count_answer"):
	length: int
	message: BookCountAnswer


class BookIdAnswered(Event, frozen=True, tag="book_id_answer"):
	length: int
	message: BookIdAnswer


class BookMetadataAnswered(Event, frozen=True, tag="book_metadata_answer"):
	length: int
	message: BookMetadataAnswer


class ClientNoopSent(Event, frozen=True, tag="client_noop"):
	length: int
	message: ClientNoop


class StaleReplySent(Event, frozen=True, tag="stale_reply"):
	"""The reply KOReader owed a connection the server closed, sent as the first frame of its reconnection."""

	length: int
	message: Ok[Empty]


type Answered = (
	InitializationInfoAnswered
	| DeviceInformationAnswered
	| EmptyAnswered
	| FreeSpaceAnswered
	| BookCountAnswered
	| BookIdAnswered
	| BookMetadataAnswered
	| ClientNoopSent
	| StaleReplySent
)
type AnyEvent = Chunk | Raw | Close | Requested | Answered


class Session(Model, frozen=True):
	name: str
	server: str
	koreader_version: str
	koreader_variant: Variant
	events: tuple[AnyEvent, ...]


FIXTURES: Final = Path(__file__).parent.parent / "fixtures"


def fixture_path(name: str, variant: Variant) -> Path:
	return FIXTURES / "sessions" / variant.value / f"{name}.json"


def load(path: Path) -> Session:
	return msgspec.json.decode(path.read_bytes(), type=Session)


def dump(session: Session) -> bytes:
	return msgspec.json.format(msgspec.json.encode(session), indent=1) + b"\n"


def normal_form(session: Session) -> tuple[AnyEvent, ...]:
	"""What must reproduce across runs: the masked events up to the first close, minus timing, chunking and digests.

	KOReader's parting NOOP is left out too: whether it beats the server's close to the proxy is a race.

	>>> s = Session(name="x", server="oracle", koreader_version="v", koreader_variant=Variant.STABLE, events=(
	... 	Chunk(t_ms=1.0, direction=Direction.SERVER_TO_CLIENT, size=9),
	... 	Raw(t_ms=2.0, length=3, sha256="ab"),
	... 	Close(t_ms=3.0, direction=Direction.CLIENT_TO_SERVER)))
	>>> normal_form(s)
	(Raw(t_ms=0.0, length=3, sha256=''),)
	"""
	return tuple(
		untimed(event)
		for event in takewhile(lambda event: not isinstance(event, Close), session.events)
		if not isinstance(event, Chunk | ClientNoopSent)
	)


def untimed(event: AnyEvent) -> AnyEvent:
	match event:
		case Raw():
			return msgspec.structs.replace(event, t_ms=0.0, sha256="")
		case _:
			return msgspec.structs.replace(event, t_ms=0.0)


def first_difference(fresh: Session, committed: Session) -> str | None:
	"""Where two sessions' normal forms part, as JSON, so a DIFFERS can be read without re-running.

	>>> s = Session(name="x", server="oracle", koreader_version="v", koreader_variant=Variant.STABLE, events=())
	>>> first_difference(s, s) is None
	True
	>>> print(first_difference(s, msgspec.structs.replace(s, events=(Raw(t_ms=1.0, length=3, sha256="ab"),))))
	event 0
	fresh:     null
	committed: {"kind":"raw","t_ms":0.0,"length":3,"sha256":""}
	"""
	return next(
		(
			f"event {index}\nfresh:     {msgspec.json.encode(left).decode()}\ncommitted: {msgspec.json.encode(right).decode()}"
			for index, (left, right) in enumerate(zip_longest(normal_form(fresh), normal_form(committed)))
			if left != right
		),
		None,
	)
