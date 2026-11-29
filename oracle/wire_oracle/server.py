# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""A minimal calibre-protocol server, scripted one connection at a time, for probing KOReader."""

import asyncio
import hashlib
from contextlib import asynccontextmanager
from typing import TYPE_CHECKING, Final, NamedTuple

from wire_oracle.frames import Split, frame
from wire_oracle.wire import answer_to, decode_answer

if TYPE_CHECKING:
	from collections.abc import AsyncIterator, Awaitable, Callable, Sequence

	from wire_oracle.fixture import Answered
	from wire_oracle.messages.requests import Request
	from wire_oracle.wire import Answer

REPLY_TIMEOUT_S: Final = 10.0


class Peer(NamedTuple):
	reader: asyncio.StreamReader
	writer: asyncio.StreamWriter


async def send(peer: Peer, request: Request) -> None:
	peer.writer.write(frame(request))
	await peer.writer.drain()


async def send_raw(peer: Peer, data: bytes) -> None:
	peer.writer.write(data)
	await peer.writer.drain()


async def receive(peer: Peer, answer: Answer, timeout_s: float = REPLY_TIMEOUT_S) -> Answered | None:
	"""KOReader's next frame decoded as `answer`, or None once it closes or stays silent past `timeout_s`."""
	try:
		return await asyncio.wait_for(next_frame(peer.reader, answer), timeout_s)
	except TimeoutError, ConnectionError, asyncio.IncompleteReadError:
		return None


async def next_frame(reader: asyncio.StreamReader, answer: Answer) -> Answered:
	return decode_answer(answer, 0.0, await read_frame(reader))


async def read_frame(reader: asyncio.StreamReader) -> Split:
	"""Read `<length>[` then the rest of the array; the reader buffers whatever follows."""
	prefix = await reader.readuntil(b"[")
	length = int(prefix[:-1])
	return Split(length, b"[" + await reader.readexactly(length - 1), b"")


async def call(peer: Peer, request: Request) -> Answered | None:
	"""Send `request`; await the reply it implies, if KOReader owes one."""
	await send(peer, request)
	match answer_to(request):
		case None:
			return None
		case answer:
			return await receive(peer, answer)


def password_hash(password: str, challenge: str) -> str:
	"""SHA-1 of password then challenge, in lowercase hex.

	>>> password_hash("secret", "12345")
	'40ec7247ab11ff90928ea4b3d3763b8310db1213'
	"""
	return hashlib.sha1((password + challenge).encode()).hexdigest()


type Script[T] = Callable[[Peer], Awaitable[T]]


@asynccontextmanager
async def scripted_server[T](scripts: Sequence[Script[T]]) -> AsyncIterator[tuple[int, list[T]]]:
	"""Serve `scripts[i]` to the i-th connection; each script's outcome is appended to the list.

	Connections beyond the scripts are closed at once: KOReader may reconnect unprompted.
	"""
	outcomes: list[T] = []
	tasks: list[asyncio.Task[None]] = []

	async def accepted(reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
		if (task := asyncio.current_task()) is not None:
			tasks.append(task)
		try:
			if len(tasks) <= len(scripts):
				outcomes.append(await scripts[len(tasks) - 1](Peer(reader, writer)))
		finally:
			writer.close()

	server = await asyncio.start_server(accepted, "127.0.0.1", 0)
	try:
		yield server.sockets[0].getsockname()[1], outcomes
	finally:
		server.close()
		await asyncio.gather(*tasks)
