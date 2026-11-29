# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""Decoding a connection into typed events: each reply is decoded as the type its request implies."""

import hashlib
from enum import Enum, auto
from typing import NamedTuple

import msgspec

from wire_oracle.fixture import (
	Answered,
	AnyEvent,
	BookCountAnswered,
	BookIdAnswered,
	BookMetadataAnswered,
	Chunk,
	ClientNoopSent,
	DeviceInformationAnswered,
	Direction,
	EmptyAnswered,
	FreeSpaceAnswered,
	InitializationInfoAnswered,
	Raw,
	Requested,
	StaleReplySent,
)
from wire_oracle.frames import Split, split
from wire_oracle.messages.metadata import KeptMetadata
from wire_oracle.messages.replies import (
	BookCountReply,
	BookIdReply,
	ClientNoop,
	DeviceInformationReply,
	Error,
	FreeSpaceReply,
	InitializationInfoReply,
	Ok,
	UnowedFrame,
)
from wire_oracle.messages.requests import (
	DisplayMessage,
	Empty,
	FreeSpace,
	GetBookCount,
	GetDeviceInformation,
	GetInitializationInfo,
	Noop,
	NoopArgs,
	Request,
	SendBook,
	SendBooklists,
	SetCalibreDeviceInfo,
	SetLibraryInfo,
)


class Answer(Enum):
	INITIALIZATION_INFO = auto()
	DEVICE_INFORMATION = auto()
	EMPTY = auto()
	FREE_SPACE = auto()
	BOOK_COUNT = auto()
	BOOK_ID = auto()
	BOOK_METADATA = auto()


def answer_to(request: Request) -> Answer | None:
	"""The reply KOReader owes `request`, or None for the requests it never answers."""
	match request:
		case GetInitializationInfo():
			return Answer.INITIALIZATION_INFO
		case GetDeviceInformation():
			return Answer.DEVICE_INFORMATION
		case SetCalibreDeviceInfo() | SetLibraryInfo() | SendBook():
			return Answer.EMPTY
		case FreeSpace():
			return Answer.FREE_SPACE
		case GetBookCount():
			return Answer.BOOK_COUNT
		case Noop(args=NoopArgs(pri_key=int())):
			return Answer.BOOK_METADATA
		case Noop(args=NoopArgs(count=int())) | SendBooklists() | DisplayMessage():
			return None
		case Noop():
			return Answer.EMPTY


def decode_answer(answer: Answer, t_ms: float, found: Split) -> Answered:
	match answer:
		case Answer.INITIALIZATION_INFO:
			return InitializationInfoAnswered(
				t_ms=t_ms,
				length=found.length,
				message=msgspec.json.decode(found.body, type=Ok[InitializationInfoReply] | Error),
			)
		case Answer.DEVICE_INFORMATION:
			return DeviceInformationAnswered(
				t_ms=t_ms,
				length=found.length,
				message=msgspec.json.decode(found.body, type=Ok[DeviceInformationReply] | Error),
			)
		case Answer.EMPTY:
			return EmptyAnswered(
				t_ms=t_ms,
				length=found.length,
				message=msgspec.json.decode(found.body, type=Ok[Empty] | Error),
			)
		case Answer.FREE_SPACE:
			return FreeSpaceAnswered(
				t_ms=t_ms,
				length=found.length,
				message=msgspec.json.decode(found.body, type=Ok[FreeSpaceReply] | Error),
			)
		case Answer.BOOK_COUNT:
			return BookCountAnswered(
				t_ms=t_ms,
				length=found.length,
				message=msgspec.json.decode(found.body, type=Ok[BookCountReply] | Error),
			)
		case Answer.BOOK_ID:
			return BookIdAnswered(
				t_ms=t_ms,
				length=found.length,
				message=msgspec.json.decode(found.body, type=Ok[BookIdReply] | Error),
			)
		case Answer.BOOK_METADATA:
			return BookMetadataAnswered(
				t_ms=t_ms,
				length=found.length,
				message=msgspec.json.decode(found.body, type=Ok[KeptMetadata] | Error),
			)


def decode_request(t_ms: float, found: Split) -> Requested:
	return Requested(t_ms=t_ms, length=found.length, message=msgspec.json.decode(found.body, type=Request))


class RawExpected(NamedTuple):
	length: int
	armed: bool
	received: bytes


class Wire(NamedTuple):
	"""Decoder state for one connection.

	Book bytes follow a `SEND_BOOK` at once, or after the client's `OK`; an `ERROR` cancels them.
	"""

	to_client: bytes = b""
	to_server: bytes = b""
	raw: RawExpected | None = None
	owed: tuple[Answer, ...] = ()

	def buffer(self, direction: Direction) -> bytes:
		return self.to_client if direction is Direction.SERVER_TO_CLIENT else self.to_server

	def with_buffer(self, direction: Direction, data: bytes) -> Wire:
		return (
			self._replace(to_client=data)
			if direction is Direction.SERVER_TO_CLIENT
			else self._replace(to_server=data)
		)


def feed(wire: Wire, direction: Direction, data: bytes, t_ms: float) -> tuple[Wire, tuple[AnyEvent, ...]]:
	r"""Fold one received chunk into the decoder.

	>>> from wire_oracle.frames import frame
	>>> from wire_oracle.messages.requests import SendBookArgs
	>>> s2c, c2s = Direction.SERVER_TO_CLIENT, Direction.CLIENT_TO_SERVER
	>>> send = SendBook(SendBookArgs("a.epub", 3, 0, 1, True, True, True, True))
	>>> w, ev = feed(Wire(), s2c, frame(send), 0.0)
	>>> [type(e).__name__ for e in ev], w.raw, w.owed
	(['Chunk', 'Requested'], RawExpected(length=3, armed=False, received=b''), (<Answer.EMPTY: 3>,))
	>>> w, ev = feed(w, c2s, b"7[0, {}]", 1.0)
	>>> w, ev = feed(w, s2c, b"ab", 2.0)
	>>> w, ev = feed(w, s2c, b'c24[12, {"ejecting": true}]', 3.0)
	>>> [type(e).__name__ for e in ev], w.raw, w.owed
	(['Chunk', 'Raw', 'Requested'], None, (<Answer.EMPTY: 3>,))
	"""
	return drain(
		wire.with_buffer(direction, wire.buffer(direction) + data),
		t_ms,
		(Chunk(t_ms=t_ms, direction=direction, size=len(data)),),
	)


def drain(wire: Wire, t_ms: float, events: tuple[AnyEvent, ...]) -> tuple[Wire, tuple[AnyEvent, ...]]:
	match step(wire, t_ms):
		case None:
			return wire, events
		case (advanced, None):
			return drain(advanced, t_ms, events)
		case (advanced, event):
			return drain(advanced, t_ms, (*events, event))


def step(wire: Wire, t_ms: float) -> tuple[Wire, AnyEvent | None] | None:
	if wire.raw is not None and wire.raw.armed:
		return take_raw(wire, wire.raw, t_ms) if wire.to_client else take_answer(wire, t_ms)
	return take_request(wire, t_ms) or take_answer(wire, t_ms)


def take_raw(wire: Wire, raw: RawExpected, t_ms: float) -> tuple[Wire, AnyEvent | None]:
	received = raw.received + wire.to_client[: raw.length - len(raw.received)]
	rest = wire.to_client[len(received) - len(raw.received) :]
	return (
		(
			wire._replace(to_client=rest, raw=None),
			Raw(t_ms=t_ms, length=raw.length, sha256=hashlib.sha256(received).hexdigest()),
		)
		if len(received) == raw.length
		else (wire._replace(to_client=rest, raw=raw._replace(received=received)), None)
	)


def take_request(wire: Wire, t_ms: float) -> tuple[Wire, AnyEvent] | None:
	match split(wire.to_client):
		case None:
			return None
		case found:
			return after_request(wire._replace(to_client=found.rest), decode_request(t_ms, found))


def after_request(wire: Wire, event: Requested) -> tuple[Wire, AnyEvent]:
	return (
		wire._replace(
			owed=wire.owed + tuple(answer for answer in (answer_to(event.message),) if answer is not None),
			raw=expected_raw(event.message, wire.raw),
		),
		event,
	)


def expected_raw(request: Request, current: RawExpected | None) -> RawExpected | None:
	match request:
		case SendBook(args=args):
			return RawExpected(args.length, not args.wants_send_ok_to_sendbook, b"")
		case _:
			return current


def take_answer(wire: Wire, t_ms: float) -> tuple[Wire, AnyEvent] | None:
	match split(wire.to_server):
		case None:
			return None
		case found:
			return answer_or_noop(wire._replace(to_server=found.rest), t_ms, found)


def answer_or_noop(wire: Wire, t_ms: float, found: Split) -> tuple[Wire, AnyEvent]:
	"""A frame KOReader sends while it owes nothing is its parting NOOP, or a stale reply opening a reconnection."""
	if not wire.owed:
		match msgspec.json.decode(found.body, type=UnowedFrame):
			case ClientNoop() as noop:
				return wire, ClientNoopSent(t_ms=t_ms, length=found.length, message=noop)
			case stale:
				return wire, StaleReplySent(t_ms=t_ms, length=found.length, message=stale)
	return answered(wire._replace(owed=wire.owed[1:]), decode_answer(wire.owed[0], t_ms, found))


def answered(wire: Wire, event: Answered) -> tuple[Wire, AnyEvent]:
	return wire._replace(raw=after_answer(wire.raw, event), owed=follow_ups(event) + wire.owed), event


def follow_ups(event: Answered) -> tuple[Answer, ...]:
	"""A GET_BOOK_COUNT reply of `count` is followed by `count` frames, one per book in the inbox."""
	match event:
		case BookCountAnswered(message=Ok(args=args)):
			return (Answer.BOOK_ID,) * args.count
		case _:
			return ()


def after_answer(raw: RawExpected | None, event: Answered) -> RawExpected | None:
	match raw, event:
		case RawExpected(armed=False), EmptyAnswered(message=Ok()):
			return raw._replace(armed=True)
		case RawExpected(armed=False), EmptyAnswered(message=Error()):
			return None
		case _:
			return raw
