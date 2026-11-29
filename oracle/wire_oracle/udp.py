# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""KOReader's UDP discovery: its `hello` broadcast, and a server's announcement in reply."""

import asyncio
from contextlib import asynccontextmanager
from typing import TYPE_CHECKING, Final, NamedTuple

if TYPE_CHECKING:
	from collections.abc import AsyncIterator

BROADCAST_PORTS: Final = (54982, 48123, 39001, 44044, 59678)
KOREADER_PORT: Final = 8134


class Datagrams(asyncio.DatagramProtocol):
	def __init__(self) -> None:
		self.queue: asyncio.Queue[tuple[bytes, tuple[str, int]]] = asyncio.Queue()

	def datagram_received(self, data: bytes, addr: tuple[str, int]) -> None:
		self.queue.put_nowait((data, addr))


class Hello(NamedTuple):
	data: bytes
	source_port: int


async def endpoint(host: str, port: int) -> tuple[asyncio.DatagramTransport, Datagrams]:
	return await asyncio.get_running_loop().create_datagram_endpoint(Datagrams, local_addr=(host, port))


@asynccontextmanager
async def broadcast_listener() -> AsyncIterator[Datagrams]:
	"""The first port KOReader broadcasts `hello` to."""
	transport, listener = await endpoint("0.0.0.0", BROADCAST_PORTS[0])
	try:
		yield listener
	finally:
		transport.close()


def announce(name: str, content_server_port: str, wireless_port: int) -> bytes:
	"""The reply KOReader's `find_calibre_server` parses; it keeps only the last port.

	>>> announce("calibre-files", "0", 9090)
	b'calibre wireless device client (on calibre-files);0,9090'
	"""
	return f"calibre wireless device client (on {name});{content_server_port},{wireless_port}".encode()


def bare(name: str, content_server_port: str, wireless_port: int) -> bytes:
	"""The announcement without calibre's fixed client string, which KOReader's pattern requires.

	>>> bare("calibre-files", "0", 9090)
	b'calibre-files;0,9090'
	"""
	return f"{name};{content_server_port},{wireless_port}".encode()


async def answer_hello(listener: Datagrams, reply: bytes) -> Hello:
	"""Answer KOReader's first `hello` from loopback: KOReader connects to the reply's source address."""
	hello, source = await listener.queue.get()
	transport, _ = await endpoint("127.0.0.1", 0)
	try:
		transport.sendto(reply, ("127.0.0.1", source[1]))
	finally:
		transport.close()
	return Hello(hello, source[1])
