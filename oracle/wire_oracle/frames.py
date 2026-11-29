# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""calibre's smart-device framing: a decimal byte length, then a JSON array `[opcode, {args}]`."""

from enum import IntEnum
from typing import NamedTuple

import msgspec


class Opcode(IntEnum):
	OK = 0
	SET_CALIBRE_DEVICE_INFO = 1
	SET_CALIBRE_DEVICE_NAME = 2
	GET_DEVICE_INFORMATION = 3
	TOTAL_SPACE = 4
	FREE_SPACE = 5
	GET_BOOK_COUNT = 6
	SEND_BOOKLISTS = 7
	SEND_BOOK = 8
	GET_INITIALIZATION_INFO = 9
	BOOK_DONE = 11
	NOOP = 12
	DELETE_BOOK = 13
	GET_BOOK_FILE_SEGMENT = 14
	GET_BOOK_METADATA = 15
	SEND_BOOK_METADATA = 16
	DISPLAY_MESSAGE = 17
	CALIBRE_BUSY = 18
	SET_LIBRARY_INFO = 19
	ERROR = 20
	GET_COLLECTIONS = 21
	UPDATE_COLLECTIONS = 22


class Split(NamedTuple):
	length: int
	body: bytes
	rest: bytes


def frame(message: msgspec.Struct) -> bytes:
	"""Length-prefix one message.

	>>> class Noop(msgspec.Struct, array_like=True, tag=12):
	... 	args: tuple[()]
	>>> frame(Noop(()))
	b'7[12,[]]'
	"""
	return prefixed(msgspec.json.encode(message))


def prefixed(body: bytes) -> bytes:
	return str(len(body)).encode() + body


def split(buffer: bytes) -> Split | None:
	"""The first complete frame in `buffer`, or None while it is still incomplete.

	>>> split(b'24[12, {"ejecting": true}]9[0, {}]')
	Split(length=24, body=b'[12, {"ejecting": true}]', rest=b'9[0, {}]')
	>>> split(b'24[12, {"ejec') is None
	True
	>>> split(b"") is None
	True
	"""
	start = buffer.find(b"[")
	if start <= 0:
		return None
	length = int(buffer[:start])
	end = start + length
	return Split(length, buffer[start:end], buffer[end:]) if len(buffer) >= end else None
