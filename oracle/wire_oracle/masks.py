# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""Masking the fields that vary run to run, or would leak the recording machine, on the typed models."""

import getpass
import re
import socket
import tempfile
from pathlib import Path
from typing import Final

import msgspec
from msgspec import UNSET, UnsetType
from msgspec.structs import replace

from wire_oracle.fixture import (
	AnyEvent,
	DeviceInformationAnswered,
	FreeSpaceAnswered,
	InitializationInfoAnswered,
	Requested,
	Session,
)
from wire_oracle.messages.metadata import BookMetadata
from wire_oracle.messages.replies import Ok
from wire_oracle.messages.requests import (
	GetInitializationInfo,
	Request,
	SendBook,
	SetCalibreDeviceInfo,
	SetLibraryInfo,
)

MASKED: Final = "<masked>"


def masked[T: str | UnsetType | None](value: str | T) -> str | T:
	"""Mask a set, non-empty string; leave absent, null and empty values as they were.

	>>> masked("a-uuid"), masked(""), masked(None)
	('<masked>', '', None)
	"""
	return MASKED if isinstance(value, str) and value else value


def mask_session(session: Session) -> Session:
	return replace(session, events=tuple(map(mask_event, session.events)))


def mask_event(event: AnyEvent) -> AnyEvent:
	"""Mask an event's fields; a frame that masking changed takes its masked payload's length.

	>>> from wire_oracle.messages.replies import FreeSpaceReply
	>>> from wire_oracle.messages.requests import Empty, GetDeviceInformation
	>>> mask_event(FreeSpaceAnswered(t_ms=0.0, length=40, message=Ok(FreeSpaceReply(31206707200)))).length
	30
	>>> mask_event(Requested(t_ms=0.0, length=99, message=GetDeviceInformation(Empty()))).length
	99
	"""
	masked_event = mask_fields(event)
	match masked_event:
		case (
			Requested() | InitializationInfoAnswered() | DeviceInformationAnswered() | FreeSpaceAnswered()
		) if masked_event != event:
			return replace(masked_event, length=len(msgspec.json.encode(masked_event.message)))
		case _:
			return masked_event


def mask_fields(event: AnyEvent) -> AnyEvent:
	match event:
		case Requested(message=message):
			return replace(event, message=mask_request(message))
		case InitializationInfoAnswered(message=Ok(args=args) as ok):
			return replace(
				event, message=replace(ok, args=replace(args, password_hash=masked(args.password_hash)))
			)
		case DeviceInformationAnswered(message=Ok(args=args) as ok):
			return replace(
				event,
				message=replace(
					ok,
					args=replace(
						args,
						device_info=replace(
							args.device_info, device_store_uuid=masked(args.device_info.device_store_uuid)
						),
					),
				),
			)
		case FreeSpaceAnswered(message=Ok(args=args) as ok):
			return replace(event, message=replace(ok, args=replace(args, free_space_on_device=0)))
		case _:
			return event


def mask_request(request: Request) -> Request:
	match request:
		case GetInitializationInfo(args=args):
			return replace(
				request,
				args=replace(
					args,
					password_challenge=masked(args.password_challenge),
					current_library_uuid=masked(args.current_library_uuid),
				),
			)
		case SetCalibreDeviceInfo(args=args):
			return replace(
				request,
				args=replace(
					args,
					device_store_uuid=masked(args.device_store_uuid),
					last_library_uuid=masked(args.last_library_uuid),
					date_last_connected=masked(args.date_last_connected),
				),
			)
		case SetLibraryInfo(args=args):
			return replace(request, args=replace(args, library_uuid=MASKED))
		case SendBook(args=args) if isinstance(args.metadata, BookMetadata):
			return replace(request, args=replace(args, metadata=mask_metadata(args.metadata)))
		case _:
			return request


def mask_metadata(metadata: BookMetadata) -> BookMetadata:
	return replace(
		metadata,
		uuid=masked(metadata.uuid),
		last_modified=masked(metadata.last_modified),
		timestamp=masked(metadata.timestamp),
		cover=masked(metadata.cover),
		pages=UNSET if metadata.pages is UNSET else 0,
	)


MACHINE_PATTERNS: Final = ("/tmp/", "/home/", "nix-shell", "/nix/store/")


def private_strings() -> tuple[str, ...]:
	"""This machine's home, temp dir, host and user, plus patterns that name any machine's paths."""
	return MACHINE_PATTERNS + tuple(
		value
		for value in (str(Path.home()), tempfile.gettempdir() + "/", socket.gethostname(), getpass.getuser())
		if value
	)


def leaks(text: str, private: tuple[str, ...]) -> tuple[str, ...]:
	"""The private strings in `text`; an end that is a word character must sit on a word boundary.

	>>> leaks('{"s": "adanbase64", "p": "/home/ada/x"}', ("ada",))
	('ada',)
	>>> leaks('{"s": "adanbase64"}', ("ada",))
	()
	>>> leaks('"/tmp/zz/x"', ("/tmp/",))
	('/tmp/',)
	"""
	return tuple(
		value
		for value in private
		if re.search(
			("(?<!\\w)" if re.match(r"\w", value[0]) else "")
			+ re.escape(value)
			+ ("(?!\\w)" if re.match(r"\w", value[-1]) else ""),
			text,
		)
	)
