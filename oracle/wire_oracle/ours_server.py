# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
import asyncio
import os
from contextlib import asynccontextmanager, suppress
from enum import StrEnum
from pathlib import Path
from typing import Final, Literal, NamedTuple
lazy from collections.abc import AsyncIterator

import msgspec
from msgspec import UNSET, UnsetType, field

from wire_oracle.messages.metadata import Model

LISTENING: Final = b"listening "
VERDICT: Final = b"verdict "
START_TIMEOUT_S: Final = 60.0


class Net(Model, frozen=True):
	address: str
	prefix: int


class Sources(Model, frozen=True):
	local: bool
	also: tuple[Net, ...] = ()


class ConfirmArgs(Model, frozen=True):
	timeout: int


class Admission(Model, frozen=True):
	"""The core's externally tagged `Admission`: exactly one field set."""

	confirm: ConfirmArgs | UnsetType = field(name="Confirm", default=UNSET)
	password: str | UnsetType = field(name="Password", default=UNSET)


class Options(Model, frozen=True):
	port: int
	connect_timeout: int
	admission: Literal["Open"] | Admission
	sources: Sources
	discovery: Literal["Answer", "Off"]
	replace: Literal["Always"]
	after: Literal["End", "GoOn"] = "End"


class StartSend(Model, frozen=True):
	books: tuple[str, ...]
	options: Options


class Answer(Model, frozen=True):
	action: Literal["Accept", "Decline", "Cancel"]
	after: int = 0
	extend_by: int | None = None


class Stop(Model, frozen=True):
	read: int
	cancels: int


class Scenario(Model, frozen=True):
	send: StartSend
	answer: Answer | None = None
	stop: Stop | None = None
	chooses_after: int | None = None
	then: tuple[str, ...] = ()


class AnsweringArgs(Model, frozen=True):
	port: int


class Answering(Model, frozen=True):
	answering: AnsweringArgs = field(name="Answering")


class Listening(Model, frozen=True):
	port: int
	discovery: Literal["Unavailable", "Off"] | Answering


class Reason(StrEnum):
	COMPLETED = "Completed"
	NO_DEVICE = "NoDevice"
	ATTEMPTS_EXHAUSTED = "AttemptsExhausted"
	DECLINED_BY_USER = "DeclinedByUser"
	DECLINED_BY_TIMEOUT = "DeclinedByTimeout"
	CANCELLED = "Cancelled"
	ABORTED = "Aborted"
	FAILED = "Failed"
	WRITE_TIMED_OUT = "WriteTimedOut"
	LISTENER = "Listener"
	NOTHING_TO_SEND = "NothingToSend"
	NOT_STARTED = "NotStarted"


class Fate(StrEnum):
	DELIVERED = "Delivered"
	REFUSED = "Refused"
	SKIPPED_UNACCEPTED_EXTENSION = "SkippedUnacceptedExtension"
	LEFT_OUT = "LeftOut"
	POSSIBLY_PARTIAL = "PossiblyPartial"
	NOT_SENT = "NotSent"
	UNREADABLE = "Unreadable"
	NO_EXTENSION = "NoExtension"
	TOO_LARGE = "TooLarge"
	UNNAMEABLE = "Unnameable"
	SAME_NAME_AS = "SameNameAs"


class BookVerdict(Model, frozen=True):
	lpath: str | None
	fate: Fate


class Version(StrEnum):
	SAME = "Same"
	DIFFERENT = "Different"


class ChosenVerdict(Model, frozen=True):
	readers_gone: int
	marks: tuple[Version, ...]


class SendVerdict(Model, frozen=True):
	reason: Reason
	books: tuple[BookVerdict, ...]


class Verdict(Model, frozen=True):
	reason: Reason
	attempts: int
	device: bool
	books: tuple[BookVerdict, ...]
	chosen: ChosenVerdict | None = None
	sends: tuple[SendVerdict, ...] = ()


class Running(NamedTuple):
	listening: Listening
	verdict: asyncio.Task[Verdict]
	process: asyncio.subprocess.Process


def binary() -> Path:
	"""From the shell that carries calibre-files' test-support package."""
	return Path(os.environ["ORACLE_CALIBRE_FILES"]) / "bin" / "oracle-server"


@asynccontextmanager
async def serving(scenario: Scenario, workdir: Path) -> AsyncIterator[Running]:
	(workdir / "scenario.json").write_bytes(msgspec.json.encode(scenario))
	with (workdir / "oracle-server.log").open("wb") as log:
		process = await asyncio.create_subprocess_exec(
			str(binary()), str(workdir / "scenario.json"), stdout=asyncio.subprocess.PIPE, stderr=log
		)
	assert process.stdout is not None
	try:
		listening = msgspec.json.decode(
			(await asyncio.wait_for(line(process.stdout, LISTENING), START_TIMEOUT_S)).removeprefix(
				LISTENING
			),
			type=Listening,
		)
		yield Running(listening, asyncio.create_task(verdict(process, process.stdout)), process)
	except BaseException:
		with suppress(ProcessLookupError):
			process.kill()
		raise


async def verdict(process: asyncio.subprocess.Process, stdout: asyncio.StreamReader) -> Verdict:
	found = msgspec.json.decode((await line(stdout, VERDICT)).removeprefix(VERDICT), type=Verdict)
	if await process.wait() != 0:
		raise RuntimeError(f"oracle-server exited {process.returncode}")
	return found


async def line(stream: asyncio.StreamReader, prefix: bytes) -> bytes:
	read = await stream.readline()
	if not read:
		raise RuntimeError(f"oracle-server ended before a {prefix!r} line")
	return read.rstrip(b"\n") if read.startswith(prefix) else await line(stream, prefix)
