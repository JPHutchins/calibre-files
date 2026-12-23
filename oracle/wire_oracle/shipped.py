# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
import asyncio
import os
import tempfile
from contextlib import suppress
from pathlib import Path
from typing import Final, Literal

import msgspec
from cyclopts import App
from msgspec import UNSET, UnsetType, field

from wire_oracle.books import PLAIN, write
from wire_oracle.fixture import Variant
from wire_oracle.koreader import KoreaderConfig, run_koreader
from wire_oracle.messages.metadata import Model
from wire_oracle.observe import Check
from wire_oracle.ours import Run, book_checks, discovery_checks, inbox_only, verdict_checks
from wire_oracle.ours_server import Answering as ServerAnswering
from wire_oracle.ours_server import AnsweringArgs as ServerAnsweringArgs
from wire_oracle.ours_server import BookVerdict, Fate, Listening, Reason, Verdict
from wire_oracle.sessions import free_port

#: How long the shipped binary waits for KOReader to connect.
TIMEOUT_S: Final = 60
#: How long the binary may take to listen, and to end once KOReader has quit.
EXIT_TIMEOUT_S: Final = 30.0
FIREWALL_HINT: Final = b"calibre-files: Nothing has reached calibre-files yet."
RUN: Final = Run((PLAIN,), Reason.COMPLETED, (Fate.DELIVERED,), discovery=True)


class Address(Model, frozen=True):
	address: str
	interface: str
	primary: bool


class AnsweringArgs(Model, frozen=True):
	port: int


class Answering(Model, frozen=True):
	answering: AnsweringArgs = field(name="Answering")


class SessionCreatedArgs(Model, frozen=True):
	books: int


class ListeningArgs(Model, frozen=True):
	port: int
	addresses: tuple[Address, ...]
	discovery: Literal["Unavailable", "Off"] | Answering


class DiscoveredArgs(Model, frozen=True):
	from_: str = field(name="from")
	answered: bool


class Identity(Model, frozen=True):
	name: str
	app_version: str
	device_version: str


class ConnectedArgs(Model, frozen=True):
	from_: str = field(name="from")
	identity: Identity


class AttemptEndedArgs(Model, frozen=True):
	from_: str = field(name="from")
	reason: Literal["ReaderLeft"] | msgspec.Raw


class ConfirmationArgs(Model, frozen=True):
	remaining: int


type ListFault = Literal["TooLong", "Broken", "Late"]


class SendAnywayArgs(Model, frozen=True):
	fault: ListFault


class SendAnyway(Model, frozen=True):
	send_anyway: SendAnywayArgs = field(name="SendAnyway")


class ComparedArgs(Model, frozen=True):
	same: tuple[int, ...]
	different: tuple[int, ...]


class ReplacementRequestedArgs(Model, frozen=True):
	question: Literal["Replace"] | SendAnyway
	remaining: int


class ReplacementSettledArgs(Model, frozen=True):
	answer: Literal["Accepted", "Declined", "Unanswered"]


class ProgressArgs(Model, frozen=True):
	index: int
	sent: int
	length: int


class BookStartedArgs(Model, frozen=True):
	index: int
	lpath: str
	length: int


class RefusedArgs(Model, frozen=True):
	message: str


class ListUnread(Model, frozen=True):
	list_unread: ListFault = field(name="ListUnread")


class LeftOutArgs(Model, frozen=True):
	why: Literal["DifferentOnReader"] | ListUnread


class NamedFate(Model, frozen=True):
	"""Exactly one field set."""

	refused: RefusedArgs | UnsetType = field(name="Refused", default=UNSET)
	left_out: LeftOutArgs | UnsetType = field(name="LeftOut", default=UNSET)


type SentFate = Literal["Delivered", "SkippedUnacceptedExtension", "PossiblyPartial", "NotSent"] | NamedFate


class Sent(Model, frozen=True):
	sent: SentFate | UnsetType = field(name="Sent", default=UNSET)
	unreadable: str | UnsetType = field(name="Unreadable", default=UNSET)
	same_name_as: int | UnsetType = field(name="SameNameAs", default=UNSET)


type Outcome = Literal["NoExtension", "TooLarge", "Unnameable"] | Sent


class BookFinishedArgs(Model, frozen=True):
	index: int
	outcome: Outcome


class Device(Model, frozen=True):
	from_: str = field(name="from")
	identity: Identity


class BookReport(Model, frozen=True):
	book: str
	lpath: str | None
	outcome: Outcome


class Ended(Model, frozen=True):
	"""The errors it carries are the core's own, which the core's tests check."""

	declined: str | UnsetType = field(name="Declined", default=UNSET)
	failed: msgspec.Raw | UnsetType = field(name="Failed", default=UNSET)
	listener: str | UnsetType = field(name="Listener", default=UNSET)
	not_started: msgspec.Raw | UnsetType = field(name="NotStarted", default=UNSET)


type ReportReason = (
	Literal[
		"Completed", "NoDevice", "AttemptsExhausted", "Cancelled", "Aborted", "WriteTimedOut", "NothingToSend"
	]
	| Ended
)


class Report(Model, frozen=True):
	session: int
	reason: ReportReason
	device: Device | None
	books: tuple[BookReport, ...]
	attempts: int


class SessionEndedArgs(Model, frozen=True):
	report: Report


class Kind(Model, frozen=True):
	"""The core's externally tagged `EventKind`: exactly one field set."""

	created: SessionCreatedArgs | UnsetType = field(name="SessionCreated", default=UNSET)
	listening: ListeningArgs | UnsetType = field(name="Listening", default=UNSET)
	confirmation_requested: ConfirmationArgs | UnsetType = field(name="ConfirmationRequested", default=UNSET)
	compared: ComparedArgs | UnsetType = field(name="BooksCompared", default=UNSET)
	replacement_requested: ReplacementRequestedArgs | UnsetType = field(
		name="ReplacementRequested", default=UNSET
	)
	replacement_settled: ReplacementSettledArgs | UnsetType = field(name="ReplacementSettled", default=UNSET)
	progress: ProgressArgs | UnsetType = field(name="Progress", default=UNSET)
	discovered: DiscoveredArgs | UnsetType = field(name="DeviceDiscovered", default=UNSET)
	connected: ConnectedArgs | UnsetType = field(name="DeviceConnected", default=UNSET)
	attempt_ended: AttemptEndedArgs | UnsetType = field(name="AttemptEnded", default=UNSET)
	book_started: BookStartedArgs | UnsetType = field(name="BookStarted", default=UNSET)
	book_finished: BookFinishedArgs | UnsetType = field(name="BookFinished", default=UNSET)
	session_ended: SessionEndedArgs | UnsetType = field(name="SessionEnded", default=UNSET)


class Event(Model, frozen=True):
	session: int
	kind: Kind


class Summary(Model, frozen=True):
	exit: int
	report: Report | UnsetType = UNSET
	error: msgspec.Raw | UnsetType = UNSET
	invalid: msgspec.Raw | UnsetType = UNSET
	stopped: msgspec.Raw | UnsetType = UNSET


class Line(Model, frozen=True):
	event: Event | UnsetType = UNSET
	summary: Summary | UnsetType = UNSET


def quiet(stderr: bytes) -> bool:
	"""A KOReader slow to start rightly earns the firewall hint."""
	return all(line.startswith(FIREWALL_HINT) for line in stderr.splitlines())


def binary() -> Path:
	"""From the shell that carries calibre-files' own package."""
	return Path(os.environ["ORACLE_CALIBRE_FILES_CLI"]) / "bin" / "calibre-files"


def environment(workdir: Path) -> frozendict[str, str]:
	"""The session bus address names a socket that doesn't exist, so no stored password can make the run
	password-based.
	"""
	return frozendict(
		(
			*((name, value) for name, value in os.environ.items() if name not in {"RUST_LOG", "CI"}),
			("XDG_CONFIG_HOME", str(workdir / "settings")),
			("DBUS_SESSION_BUS_ADDRESS", f"unix:path={workdir / 'no-bus'}"),
		)
	)


async def next_line(stdout: asyncio.StreamReader) -> Line:
	read = await stdout.readline()
	if not read:
		raise RuntimeError("calibre-files ended before it listened")
	return msgspec.json.decode(read, type=Line)


def is_created(line: Line) -> bool:
	return not isinstance(line.event, UnsetType) and not isinstance(line.event.kind.created, UnsetType)


def listening_of(line: Line) -> Listening:
	if isinstance(line.event, UnsetType) or isinstance(line.event.kind.listening, UnsetType):
		raise RuntimeError(f"the second line isn't Listening: {line}")
	shown = line.event.kind.listening
	return Listening(
		port=shown.port,
		discovery=shown.discovery
		if isinstance(shown.discovery, str)
		else ServerAnswering(answering=ServerAnsweringArgs(port=shown.discovery.answering.port)),
	)


def reason_of(reason: ReportReason) -> Reason:
	match reason:
		case str():
			return Reason(reason)
		case Ended(declined="User"):
			return Reason.DECLINED_BY_USER
		case Ended(declined=str()):
			return Reason.DECLINED_BY_TIMEOUT
		case Ended(listener=str()):
			return Reason.LISTENER
		case Ended(not_started=msgspec.Raw()):
			return Reason.NOT_STARTED
		case Ended():
			return Reason.FAILED


def fate_of(outcome: Outcome) -> Fate:
	match outcome:
		case str():
			return Fate(outcome)
		case Sent(sent=NamedFate(left_out=LeftOutArgs())):
			return Fate.LEFT_OUT
		case Sent(sent=NamedFate()):
			return Fate.REFUSED
		case Sent(sent=str() as sent):
			return Fate(sent)
		case Sent(same_name_as=int()):
			return Fate.SAME_NAME_AS
		case Sent():
			return Fate.UNREADABLE


def verdict_of(report: Report) -> Verdict:
	return Verdict(
		reason=reason_of(report.reason),
		attempts=report.attempts,
		device=report.device is not None,
		books=tuple(BookVerdict(lpath=book.lpath, fate=fate_of(book.outcome)) for book in report.books),
	)


def confirmation_requested(lines: tuple[Line, ...]) -> bool:
	return any(
		not isinstance(line.event, UnsetType)
		and not isinstance(line.event.kind.confirmation_requested, UnsetType)
		for line in lines
	)


async def shipped(variant: Variant, workdir: Path) -> tuple[Check, ...]:
	(workdir / "books").mkdir()
	(workdir / "settings").mkdir()
	book = write(PLAIN, workdir / "books")
	process = await asyncio.create_subprocess_exec(
		str(binary()),
		"send",
		"--yes",
		"--format",
		"json",
		"--timeout",
		str(TIMEOUT_S),
		"--port",
		str(free_port()),
		str(book),
		stdout=asyncio.subprocess.PIPE,
		stderr=asyncio.subprocess.PIPE,
		env=environment(workdir),
	)
	assert process.stdout is not None
	try:
		created = await asyncio.wait_for(next_line(process.stdout), EXIT_TIMEOUT_S)
		listens = await asyncio.wait_for(next_line(process.stdout), EXIT_TIMEOUT_S)
		listening = listening_of(listens)
		koreader = await run_koreader(
			KoreaderConfig(variant, listening.port, discover=True), workdir / "koreader"
		)
		rest, errors = await asyncio.wait_for(process.communicate(), EXIT_TIMEOUT_S)
	finally:
		if process.returncode is None:
			with suppress(ProcessLookupError):
				process.kill()
			await process.wait()
	lines = (created, listens, *(msgspec.json.decode(line, type=Line) for line in rest.splitlines()))
	summary = lines[-1].summary
	if isinstance(summary, UnsetType) or isinstance(summary.report, UnsetType):
		raise RuntimeError(f"no report in the summary: {lines[-1]}")
	verdict = verdict_of(summary.report)
	return (
		*verdict_checks(RUN, verdict),
		Check(name="session_created_first", expected=True, observed=is_created(created)),
		*discovery_checks(RUN, listening),
		*book_checks(RUN, verdict, koreader),
		inbox_only(koreader),
		Check(name="koreader_quit_by_patch", expected=True, observed=koreader.exit_code == 0),
		Check(name="exit_0", expected=True, observed=process.returncode == 0),
		Check(name="summary_exit_0", expected=True, observed=summary.exit == 0),
		Check(name="no_confirmation_requested", expected=True, observed=not confirmation_requested(lines)),
		Check(name="stderr_empty_but_for_the_firewall_hint", expected=True, observed=quiet(errors)),
	)


app: Final = App()


@app.command
def check(variant: Variant = Variant.STABLE) -> int:
	with tempfile.TemporaryDirectory(prefix="oracle-shipped-") as workdir:
		checks = asyncio.run(shipped(variant, Path(workdir)))
	print("shipped", variant.value, *checks, sep="\n")
	return 0 if all(check.passed for check in checks) else 1


if __name__ == "__main__":
	app()
