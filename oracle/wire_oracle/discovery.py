# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""KOReader's UDP discovery of real calibre, relayed so both datagrams are recorded.

The relay takes calibre's first broadcast port, so calibre binds its next one. KOReader's `hello` reaches the relay,
which forwards it to calibre, records calibre's announcement, and answers KOReader with the recording proxy's port.
"""

import asyncio
import re
import tempfile
from pathlib import Path
from typing import Final, NamedTuple

import msgspec
from cyclopts import App

from wire_oracle.books import PLAIN
from wire_oracle.fixture import FIXTURES, Session, Variant, first_difference
from wire_oracle.koreader import KoreaderConfig, koreader_version, run_koreader
from wire_oracle.masks import MASKED, mask_session
from wire_oracle.messages.metadata import Model
from wire_oracle.observe import Check
from wire_oracle.proxy import recording_proxy
from wire_oracle.sessions import SessionSpec, running_drive

BROADCAST_PORTS: Final = (54982, 48123, 39001, 44044, 59678)
KOREADER_PORT: Final = 8134
ANNOUNCEMENT: Final = re.compile(
	r"calibre wireless device client \(on (?P<host>.*)\);(?P<content>\d*),(?P<wireless>\d+)"
)
CALIBRE_BROADCAST_PORT: Final = re.compile(rb"broadcast socket listening on port (\d+)")
REPLY_TIMEOUT_S: Final = 2.5


class Announcement(Model, frozen=True):
	"""calibre's reply to `hello`: `calibre wireless device client (on <host>);<content port>,<wireless port>`."""

	host: str
	content_server_port: str
	wireless_port: int


class Discovery(Model, frozen=True):
	koreader_hello: str
	koreader_source_port: int
	calibre_broadcast_port: int
	announcement: Announcement
	session: Session


class Datagrams(asyncio.DatagramProtocol):
	def __init__(self) -> None:
		self.queue: asyncio.Queue[tuple[bytes, tuple[str, int]]] = asyncio.Queue()

	def datagram_received(self, data: bytes, addr: tuple[str, int]) -> None:
		self.queue.put_nowait((data, addr))


def announcement(text: str) -> Announcement:
	"""Parse it the way KOReader's `find_calibre_server` does.

	Raises:
		ValueError: `text` is not an announcement.

	>>> announcement("calibre wireless device client (on box);8080,9090")
	Announcement(host='box', content_server_port='8080', wireless_port=9090)
	"""
	match ANNOUNCEMENT.fullmatch(text):
		case None:
			raise ValueError(f"not a calibre announcement: {text!r}")
		case found:
			return Announcement(
				host=found["host"], content_server_port=found["content"], wireless_port=int(found["wireless"])
			)


def relayed(original: Announcement, proxy_port: int) -> bytes:
	return f"calibre wireless device client (on {original.host});{original.content_server_port},{proxy_port}".encode()


async def endpoint(host: str, port: int) -> tuple[asyncio.DatagramTransport, Datagrams]:
	return await asyncio.get_running_loop().create_datagram_endpoint(Datagrams, local_addr=(host, port))


async def relay(
	listener: Datagrams, calibre_port: int, proxy_port: int
) -> tuple[bytes, tuple[str, int], Announcement]:
	"""Forward KOReader's first datagram to calibre; answer KOReader on loopback with the proxy's port.

	The wait for calibre stays under the 3 s KOReader spends on each broadcast port (`find_calibre_server`).
	"""
	hello, source = await listener.queue.get()
	forward, answers = await endpoint("127.0.0.1", 0)
	try:
		forward.sendto(hello, ("127.0.0.1", calibre_port))
		reply, _ = await asyncio.wait_for(answers.queue.get(), REPLY_TIMEOUT_S)
		forward.sendto(relayed(announcement(reply.decode()), proxy_port), ("127.0.0.1", source[1]))
		return hello, source, announcement(reply.decode())
	finally:
		forward.close()


def broadcast_port(banner: tuple[bytes, ...]) -> int:
	"""The broadcast port calibre's driver logged while starting.

	Raises:
		RuntimeError: the driver logged none.
	"""
	match next((found for line in banner if (found := CALIBRE_BROADCAST_PORT.search(line))), None):
		case None:
			raise RuntimeError("drive.py did not log its broadcast port")
		case found:
			return int(found[1])


async def record(variant: Variant, workdir: Path) -> tuple[Discovery, tuple[Check, ...]]:
	listener_transport, listener = await endpoint("0.0.0.0", BROADCAST_PORTS[0])
	try:
		async with running_drive(SessionSpec("discovery", (PLAIN,)), workdir) as drive:
			calibre_broadcast_port = broadcast_port(drive.banner)
			async with recording_proxy(drive.port) as proxy:
				relaying = asyncio.create_task(relay(listener, calibre_broadcast_port, proxy.port))
				try:
					run = await run_koreader(KoreaderConfig(variant, 0, discover=True), workdir / "koreader")
					hello, source, announced = await relaying
				finally:
					relaying.cancel()
			if not proxy.connections:
				raise RuntimeError("KOReader never connected through the proxy")
			await drive.finished
	finally:
		listener_transport.close()
	return (
		Discovery(
			koreader_hello=hello.decode(),
			koreader_source_port=source[1],
			calibre_broadcast_port=calibre_broadcast_port,
			announcement=msgspec.structs.replace(announced, host=MASKED, wireless_port=0),
			session=mask_session(
				Session(
					name="discovery",
					server="calibre",
					koreader_version=koreader_version(variant),
					koreader_variant=variant,
					events=tuple(proxy.connections[0]),
				)
			),
		),
		(
			Check(name="koreader_said_hello", expected=True, observed=hello == b"hello"),
			Check(name="from_koreader_port", expected=True, observed=source[1] == KOREADER_PORT),
			Check(name="koreader_logged_discovered", expected=True, observed=run.logged("(discovered)")),
			Check(name="book_in_inbox", expected=True, observed=any(run.inbox.glob("*.epub"))),
			Check(name="koreader_quit_by_patch", expected=True, observed=run.exit_code == 0),
		),
	)


class Judged(NamedTuple):
	discovery: Discovery
	checks: tuple[Check, ...]


async def execute(variant: Variant) -> Judged:
	with tempfile.TemporaryDirectory(prefix="oracle-discovery-") as workdir:
		return Judged(*await record(variant, Path(workdir)))


def discovery_path(variant: Variant) -> Path:
	return FIXTURES / "discovery" / f"{variant.value}.json"


def load_discovery(path: Path) -> Discovery:
	return msgspec.json.decode(path.read_bytes(), type=Discovery)


def difference(fresh: Discovery, committed: Discovery) -> str | None:
	return (
		first_difference(fresh.session, committed.session)
		if msgspec.structs.replace(fresh, session=committed.session) == committed
		else f"the datagrams\nfresh:     {msgspec.json.encode(msgspec.structs.replace(fresh, session=committed.session)).decode()[:400]}"
	)


app: Final = App()


@app.command(name="record")
def record_command(variant: Variant = Variant.STABLE) -> int:
	judged = asyncio.run(execute(variant))
	discovery_path(variant).parent.mkdir(parents=True, exist_ok=True)
	discovery_path(variant).write_bytes(
		msgspec.json.format(msgspec.json.encode(judged.discovery), indent=1) + b"\n"
	)
	print("discovery", variant.value, *judged.checks, sep="\n")
	return 0 if all(check.passed for check in judged.checks) else 1


@app.command(name="check")
def check_command(variant: Variant = Variant.STABLE) -> int:
	judged = asyncio.run(execute(variant))
	committed = load_discovery(discovery_path(variant))
	differs = difference(judged.discovery, committed)
	print(
		"discovery",
		variant.value,
		*judged.checks,
		"reproduces" if differs is None else f"DIFFERS at {differs}",
		sep="\n",
	)
	return 0 if differs is None and all(check.passed for check in judged.checks) else 1


if __name__ == "__main__":
	app()
