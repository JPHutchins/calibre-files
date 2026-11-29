# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""A recording TCP proxy between KOReader and a calibre-protocol server."""

import asyncio
import time
from contextlib import asynccontextmanager, suppress
from typing import TYPE_CHECKING, NamedTuple

from wire_oracle.fixture import AnyEvent, Close, Direction
from wire_oracle.wire import Wire, feed

if TYPE_CHECKING:
	from collections.abc import AsyncIterator


class Proxy(NamedTuple):
	port: int
	connections: list[tuple[AnyEvent, ...]]


type Received = tuple[Direction, bytes | None, float]


@asynccontextmanager
async def recording_proxy(upstream_port: int) -> AsyncIterator[Proxy]:
	"""Listen on an ephemeral localhost port; record each accepted connection to `upstream_port`.

	Raises:
		ExceptionGroup: a connection failed, e.g. a frame did not decode as its modelled type.
	"""
	connections: list[tuple[AnyEvent, ...]] = []
	tasks: list[asyncio.Task[None]] = []

	async def accepted(client_reader: asyncio.StreamReader, client_writer: asyncio.StreamWriter) -> None:
		if (task := asyncio.current_task()) is not None:
			tasks.append(task)
		index = len(connections)
		connections.append(())
		server_reader, server_writer = await asyncio.open_connection("127.0.0.1", upstream_port)
		received: asyncio.Queue[Received] = asyncio.Queue()
		start = time.monotonic()
		try:
			async with asyncio.TaskGroup() as group:
				group.create_task(
					pump(client_reader, server_writer, Direction.CLIENT_TO_SERVER, received, start)
				)
				group.create_task(
					pump(server_reader, client_writer, Direction.SERVER_TO_CLIENT, received, start)
				)
				connections[index] = await fold(received, Wire(), (), len(Direction))
		except Exception as failure:
			failure.add_note(f"connection {index}, {time.monotonic() - start:.3f} s after it was accepted")
			raise
		finally:
			client_writer.close()
			server_writer.close()

	server = await asyncio.start_server(accepted, "127.0.0.1", 0)
	try:
		yield Proxy(server.sockets[0].getsockname()[1], connections)
	finally:
		server.close()
		failures = [
			outcome
			for outcome in await asyncio.gather(*tasks, return_exceptions=True)
			if isinstance(outcome, Exception)
		]
		if failures:
			raise ExceptionGroup("recording proxy failed", failures)


async def fold(
	received: asyncio.Queue[Received], wire: Wire, events: tuple[AnyEvent, ...], open_directions: int
) -> tuple[AnyEvent, ...]:
	"""Decode chunks in arrival order until both directions have closed."""
	if open_directions == 0:
		return events
	match await received.get():
		case (direction, None, t_ms):
			return await fold(
				received, wire, (*events, Close(direction=direction, t_ms=t_ms)), open_directions - 1
			)
		case (direction, bytes() as data, t_ms):
			advanced, decoded = feed(wire, direction, data, t_ms)
			return await fold(received, advanced, events + decoded, open_directions)


async def pump(
	reader: asyncio.StreamReader,
	writer: asyncio.StreamWriter,
	direction: Direction,
	received: asyncio.Queue[Received],
	start: float,
) -> None:
	while data := await read(reader):
		received.put_nowait((direction, data, (time.monotonic() - start) * 1000))
		writer.write(data)
		with suppress(ConnectionError):
			await writer.drain()
	received.put_nowait((direction, None, (time.monotonic() - start) * 1000))
	if writer.can_write_eof() and not writer.is_closing():
		with suppress(OSError):
			writer.write_eof()


async def read(reader: asyncio.StreamReader) -> bytes:
	try:
		return await reader.read(65536)
	except ConnectionError:
		return b""
