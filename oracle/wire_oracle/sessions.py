# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""Golden sessions: real calibre, through the recording proxy, to headless KOReader."""

import asyncio
import os
import socket
import tempfile
from contextlib import asynccontextmanager, suppress
from pathlib import Path
from typing import Annotated, Final, NamedTuple
lazy from collections.abc import AsyncIterator

import msgspec
from cyclopts import App, Parameter
from msgspec import UNSET, UnsetType

from wire_oracle.books import PLAIN, RICH, BookSpec, write
from wire_oracle.fixture import Session, Variant, dump, first_difference, fixture_path, load
from wire_oracle.koreader import KoreaderConfig, KoreaderRun, koreader_version, run_koreader
from wire_oracle.masks import mask_session
from wire_oracle.messages.metadata import Model
from wire_oracle.observe import Check
from wire_oracle.ours_server import Admission, Fate, Options, Scenario, Sources, StartSend, Verdict
from wire_oracle.ours_server import serving as serving_ours
from wire_oracle.proxy import recording_proxy

DRIVE: Final = Path(__file__).parent.parent / "calibre" / "drive.py"
LISTENING: Final = b"drive: listening"
LIBRARY: Final = "oracle-library"
CALIBRE_SERVER: Final = "calibre"
CALIBRE_FILES_SERVER: Final = "calibre-files"
CONNECT_TIMEOUT_MS: Final = 60_000


class SessionSpec(NamedTuple):
	name: str
	books: tuple[BookSpec, ...]
	password: str | UnsetType = UNSET


SESSIONS: Final = frozendict(
	(spec.name, spec)
	for spec in (
		SessionSpec("one_book", (PLAIN,)),
		SessionSpec("two_books", (PLAIN, RICH)),
		SessionSpec("password", (PLAIN,), "oracle-password"),
	)
)


class DriveArguments(Model, frozen=True):
	library: str
	port: int
	password: str | None
	result: str


class Location(Model, frozen=True, array_like=True):
	lpath: str
	size: int


class DriveResult(Model, frozen=True):
	locations: tuple[Location, ...]


class Calibre(NamedTuple):
	"""calibre's own wireless driver, run headless by `drive.py`."""


class CalibreFiles(NamedTuple):
	"""calibre-files' own server: its core, driven with fixed answers by a test binary."""


type ServerUnderTest = Calibre | CalibreFiles


class Recorded(NamedTuple):
	session: Session
	run: KoreaderRun
	drive: DriveResult


def calibre_env(workdir: Path) -> frozendict[str, str]:
	"""Calibre's environment, with every per-user directory in `workdir` so nothing of the user's is read."""
	return frozendict(
		os.environ,
		CALIBRE_CONFIG_DIRECTORY=str(workdir / "calibre-config"),
		HOME=str(workdir / "calibre-home"),
		XDG_CONFIG_HOME=str(workdir / "calibre-home" / ".config"),
		XDG_CACHE_HOME=str(workdir / "calibre-home" / ".cache"),
		XDG_DATA_HOME=str(workdir / "calibre-home" / ".local" / "share"),
		QT_QPA_PLATFORM="offscreen",
	)


def free_port() -> int:
	with socket.socket() as probe:
		probe.bind(("127.0.0.1", 0))
		port: int = probe.getsockname()[1]
		return port


async def check_call(*argv: str, env: frozendict[str, str]) -> None:
	"""Run a calibre tool to completion.

	Raises:
		RuntimeError: it failed; the message carries its output.
	"""
	process = await asyncio.create_subprocess_exec(
		*argv, env=env, stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.STDOUT
	)
	output, _ = await process.communicate()
	if process.returncode != 0:
		raise RuntimeError(f"{argv[0]} exited {process.returncode}: {output.decode(errors='replace')}")


async def library(spec: SessionSpec, workdir: Path) -> Path:
	(workdir / "books").mkdir()
	await check_call(
		"calibredb",
		"--with-library",
		str(workdir / LIBRARY),
		"add",
		*(str(write(book, workdir / "books")) for book in spec.books),
		env=calibre_env(workdir),
	)
	return workdir / LIBRARY


class Drive(NamedTuple):
	port: int
	banner: tuple[bytes, ...]
	finished: asyncio.Task[DriveResult]
	process: asyncio.subprocess.Process


@asynccontextmanager
async def running_drive(spec: SessionSpec, workdir: Path) -> AsyncIterator[Drive]:
	"""Start calibre's driver; if the body fails, kill it rather than leave it polling for a client."""
	drive = await start_drive(spec, workdir)
	try:
		yield drive
	except BaseException:
		with suppress(ProcessLookupError):
			drive.process.kill()
		drive.finished.cancel()
		raise


async def start_drive(spec: SessionSpec, workdir: Path) -> Drive:
	"""Start calibre's driver on a fresh library and port, and return once it listens.

	`banner` is its output up to then; `finished` resolves to its result once a session ends.
	"""
	port = free_port()
	(workdir / "drive.json").write_bytes(
		msgspec.json.encode(
			DriveArguments(
				library=str(await library(spec, workdir)),
				port=port,
				password=spec.password or None,
				result=str(workdir / "drive-result.json"),
			)
		)
	)
	process = await asyncio.create_subprocess_exec(
		"calibre-debug",
		"-e",
		str(DRIVE),
		"--",
		str(workdir / "drive.json"),
		env=calibre_env(workdir),
		stdout=asyncio.subprocess.PIPE,
		stderr=asyncio.subprocess.STDOUT,
	)
	assert process.stdout is not None
	return Drive(
		port,
		await lines_until(process.stdout, LISTENING, ()),
		asyncio.create_task(drive_result(process, process.stdout, workdir)),
		process,
	)


async def drive_result(
	process: asyncio.subprocess.Process, stdout: asyncio.StreamReader, workdir: Path
) -> DriveResult:
	"""Wait for `drive.py` to finish its session.

	Raises:
		RuntimeError: `drive.py` failed; its log is kept in `workdir`.
	"""
	await copy(stdout, workdir / "drive.log")
	if await process.wait() != 0:
		raise RuntimeError(f"drive.py exited {process.returncode}; see {workdir / 'drive.log'}")
	return msgspec.json.decode((workdir / "drive-result.json").read_bytes(), type=DriveResult)


@asynccontextmanager
async def serving(server: ServerUnderTest, spec: SessionSpec, workdir: Path) -> AsyncIterator[Drive]:
	"""The server under test, listening for one session."""
	match server:
		case Calibre():
			async with running_drive(spec, workdir) as drive:
				yield drive
		case CalibreFiles():
			(workdir / "books").mkdir()
			paths = tuple(write(book, workdir / "books") for book in spec.books)
			async with serving_ours(ours_scenario(spec, paths), workdir) as running:
				yield Drive(
					running.listening.port,
					(),
					asyncio.create_task(delivered(running.verdict, paths)),
					running.process,
				)


def ours_scenario(spec: SessionSpec, paths: tuple[Path, ...]) -> Scenario:
	"""The session as calibre-files sends it: no confirmation, the password if there is one."""
	return Scenario(
		send=StartSend(
			books=tuple(str(path) for path in paths),
			options=Options(
				port=0,
				connect_timeout=CONNECT_TIMEOUT_MS,
				admission="Open"
				if isinstance(spec.password, UnsetType)
				else Admission(password=spec.password),
				sources=Sources(local=True),
				discovery="Off",
			),
		)
	)


async def delivered(verdict: asyncio.Task[Verdict], paths: tuple[Path, ...]) -> DriveResult:
	"""Where calibre-files put each book it delivered, as calibre's driver reports it."""
	return DriveResult(
		locations=tuple(
			Location(lpath=book.lpath, size=path.stat().st_size)
			for book, path in zip((await verdict).books, paths, strict=True)
			if book.fate is Fate.DELIVERED and book.lpath is not None
		)
	)


def server_name(server: ServerUnderTest) -> str:
	match server:
		case Calibre():
			return CALIBRE_SERVER
		case CalibreFiles():
			return CALIBRE_FILES_SERVER


async def record(server: ServerUnderTest, spec: SessionSpec, variant: Variant, workdir: Path) -> Recorded:
	"""Start the server, wait until it listens, then let KOReader connect through the proxy."""
	async with serving(server, spec, workdir) as drive:
		async with recording_proxy(drive.port) as proxy:
			run = await run_koreader(
				KoreaderConfig(variant, proxy.port, password=spec.password), workdir / "koreader"
			)
		result = await drive.finished
	return Recorded(
		mask_session(
			Session(
				name=spec.name,
				server=server_name(server),
				koreader_version=koreader_version(variant),
				koreader_variant=variant,
				events=tuple(proxy.connections[0]),
			)
		),
		run,
		result,
	)


async def copy(stream: asyncio.StreamReader, path: Path) -> None:
	with path.open("ab") as log:
		while chunk := await stream.read(65536):
			log.write(chunk)
			log.flush()


async def lines_until(
	stream: asyncio.StreamReader, needle: bytes, seen: tuple[bytes, ...]
) -> tuple[bytes, ...]:
	"""The stream's lines up to and including the first one containing `needle`.

	Raises:
		RuntimeError: the stream ended first.
	"""
	line = await stream.readline()
	if not line:
		raise RuntimeError("drive.py exited before it listened")
	return (*seen, line) if needle in line else await lines_until(stream, needle, (*seen, line))


def checks(recorded: Recorded) -> tuple[Check, ...]:
	"""Every book calibre placed is in the inbox and in `.metadata.calibre`, and KOReader quit cleanly."""
	return (
		*(
			Check(
				name=f"{location.lpath}_in_inbox",
				expected=True,
				observed=(recorded.run.inbox / location.lpath).exists(),
			)
			for location in recorded.drive.locations
		),
		*(
			Check(
				name=f"{location.lpath}_in_metadata_calibre",
				expected=True,
				observed=any(book.lpath == location.lpath for book in recorded.run.books),
			)
			for location in recorded.drive.locations
		),
		Check(name="koreader_quit_by_patch", expected=True, observed=recorded.run.exit_code == 0),
	)


class Judged(NamedTuple):
	session: Session
	checks: tuple[Check, ...]

	@property
	def passed(self) -> bool:
		return all(check.passed for check in self.checks)


async def execute(name: str, variant: Variant) -> Judged:
	"""Record in a temporary directory, judging the reader's files before the directory goes."""
	with tempfile.TemporaryDirectory(prefix="oracle-session-") as workdir:
		recorded = await record(Calibre(), SESSIONS[name], variant, Path(workdir))
		return Judged(recorded.session, checks(recorded))


app: Final = App()


@app.command(name="record")
def record_command(
	name: Annotated[str, Parameter(choices=tuple(SESSIONS))], variant: Variant = Variant.STABLE
) -> int:
	judged = asyncio.run(execute(name, variant))
	fixture_path(name, variant).parent.mkdir(parents=True, exist_ok=True)
	fixture_path(name, variant).write_bytes(dump(judged.session))
	print(name, variant.value, *judged.checks, sep="\n")
	return 0 if judged.passed else 1


@app.command(name="check")
def check_command(
	name: Annotated[str, Parameter(choices=tuple(SESSIONS))], variant: Variant = Variant.STABLE
) -> int:
	judged = asyncio.run(execute(name, variant))
	difference = first_difference(judged.session, load(fixture_path(name, variant)))
	print(
		name,
		variant.value,
		*judged.checks,
		"reproduces" if difference is None else f"DIFFERS at {difference}",
		sep="\n",
	)
	return 0 if difference is None and judged.passed else 1


if __name__ == "__main__":
	app()
