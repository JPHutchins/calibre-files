# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""calibre-files' own server against headless KOReader: what KOReader kept, and what the core reported."""

import asyncio
import hashlib
import socket
import tempfile
from contextlib import ExitStack
from pathlib import Path
from typing import Annotated, Final, Literal, NamedTuple

from cyclopts import App, Parameter
from msgspec import UNSET, UnsetType

from wire_oracle.books import PLAIN, RICH, BookSpec, epub, write
from wire_oracle.fixture import Variant
from wire_oracle.koreader import KoreaderConfig, KoreaderRun, run_koreader
from wire_oracle.observe import Check
from wire_oracle.ours_server import (
	Admission,
	Answer,
	ConfirmArgs,
	Fate,
	Listening,
	Options,
	Reason,
	Scenario,
	Sources,
	StartSend,
	Stop,
	Verdict,
	serving,
)
from wire_oracle.sessions import CalibreFiles, SessionSpec, checks, record

PASSWORD: Final = "oracle-password"
DISCOVERY_PORTS: Final = (54982, 48123, 39001, 44044, 59678)
HOSTILE: Final = BookSpec(
	"hostile", "../../escape", ("../root",), None, None, "urn:uuid:6f0c1b9e-6a51-4c8e-9a51-000000000003"
)
CONFIRM: Final = Admission(confirm=ConfirmArgs(timeout=120_000))
HELD_S: Final = 310.0
#: After a refused password, KOReader may reconnect and part with a NOOP before it disconnects.
RECONNECT_MAY_ADD_AN_ATTEMPT: Final = (1, 2)
#: KOReader keeps waiting for the rest of a book whose link dropped; this is how long it is given.
ABORTED_READER_S: Final = 20.0


class Run(NamedTuple):
	"""One scenario: what the server is told, how KOReader is set up, and what both must show."""

	books: tuple[BookSpec, ...]
	reason: Reason
	fates: tuple[Fate, ...]
	admission: Admission | Literal["Open"] = "Open"
	answer: Answer | None = None
	stop: Stop | None = None
	discovery: bool = False
	local_sources: bool = True
	connect_timeout_ms: int = 60_000
	reader_password: str | UnsetType = UNSET
	reader_runs: bool = True
	reader_quits: bool = True
	reader_timeout_s: float = 90.0
	attempts: tuple[int, ...] = (0,)
	logged: tuple[str, ...] = ()


def runs() -> frozendict[str, Run]:
	"""Every run by name; the long holds are kept apart so they can run beside the rest."""
	return frozendict(
		(
			(
				"declined",
				Run((PLAIN,), Reason.DECLINED_BY_USER, (Fate.NOT_SENT,), CONFIRM, Answer(action="Decline")),
			),
			(
				"cancel_before_books",
				Run((PLAIN,), Reason.CANCELLED, (Fate.NOT_SENT,), CONFIRM, Answer(action="Cancel")),
			),
			(
				"cancel_mid_book",
				Run(
					(PLAIN, RICH),
					Reason.CANCELLED,
					(Fate.DELIVERED, Fate.NOT_SENT),
					stop=Stop(read=3, cancels=1),
				),
			),
			(
				"abort_mid_book",
				Run(
					(PLAIN, RICH),
					Reason.ABORTED,
					(Fate.POSSIBLY_PARTIAL, Fate.NOT_SENT),
					stop=Stop(read=3, cancels=2),
					reader_quits=False,
					reader_timeout_s=ABORTED_READER_S,
				),
			),
			(
				"password_rejected",
				Run(
					(PLAIN,),
					Reason.NO_DEVICE,
					(Fate.NOT_SENT,),
					Admission(password=PASSWORD),
					connect_timeout_ms=20_000,
					reader_password="not-the-password",
					attempts=RECONNECT_MAY_ADD_AN_ATTEMPT,
				),
			),
			("hostile_title", Run((HOSTILE,), Reason.COMPLETED, (Fate.DELIVERED,))),
			(
				"source_outside_the_policy",
				Run(
					(PLAIN,),
					Reason.NO_DEVICE,
					(Fate.NOT_SENT,),
					local_sources=False,
					connect_timeout_ms=10_000,
				),
			),
			("discovered", Run((PLAIN,), Reason.COMPLETED, (Fate.DELIVERED,), discovery=True)),
			(
				"discovery_ports_held",
				Run(
					(PLAIN,),
					Reason.NO_DEVICE,
					(Fate.NOT_SENT,),
					discovery=True,
					connect_timeout_ms=1_000,
					reader_runs=False,
				),
			),
		)
	)


def held_runs() -> frozendict[str, Run]:
	"""Runs that hold the link idle for minutes with discovery off, so they share no port."""
	return frozendict(
		(
			(
				"confirmation_held_with_keepalives",
				Run(
					(PLAIN,),
					Reason.COMPLETED,
					(Fate.DELIVERED,),
					CONFIRM,
					Answer(action="Accept", extend_by=300_000, after=int(HELD_S * 1000)),
					reader_timeout_s=HELD_S + 90.0,
				),
			),
		)
	)


#: The sessions recorded through the oracle's proxy, so its own typed models decode every frame.
RECORDED: Final = frozendict(
	(spec.name, spec)
	for spec in (
		SessionSpec("one_book", (PLAIN,)),
		SessionSpec("two_books", (PLAIN, RICH)),
		SessionSpec("password", (PLAIN,), PASSWORD),
	)
)


def every_run() -> tuple[str, ...]:
	return (*RECORDED, *runs(), *held_runs())


def scenario(run: Run, paths: tuple[Path, ...]) -> Scenario:
	return Scenario(
		send=StartSend(
			books=tuple(str(path) for path in paths),
			options=Options(
				port=0,
				connect_timeout=run.connect_timeout_ms,
				admission=run.admission,
				sources=Sources(local=run.local_sources),
				discovery="Answer" if run.discovery else "Off",
			),
		),
		answer=run.answer,
		stop=run.stop,
	)


def sha256(book: BookSpec) -> str:
	return hashlib.sha256(epub(book)).hexdigest()


def kept(run: KoreaderRun, lpath: str | None) -> str | None:
	"""The SHA-256 of what KOReader stored at `lpath` in its inbox, if anything."""
	if lpath is None or not (path := run.inbox / lpath).is_file():
		return None
	return hashlib.sha256(path.read_bytes()).hexdigest()


def book_checks(run: Run, verdict: Verdict, koreader: KoreaderRun) -> tuple[Check, ...]:
	"""A delivered book is in the inbox, whole and listed; any other is not there whole."""
	return tuple(
		check
		for book, reported in zip(run.books, verdict.books, strict=True)
		for check in (
			(
				Check(
					name=f"{book.slug}_whole_in_inbox",
					expected=True,
					observed=kept(koreader, reported.lpath) == sha256(book),
				),
				Check(
					name=f"{book.slug}_in_metadata_calibre",
					expected=True,
					observed=any(entry.lpath == reported.lpath for entry in koreader.books),
				),
			)
			if reported.fate is Fate.DELIVERED
			else (
				Check(
					name=f"{book.slug}_not_whole_in_inbox",
					expected=True,
					observed=kept(koreader, reported.lpath) != sha256(book),
				),
			)
		)
	)


def verdict_checks(run: Run, verdict: Verdict) -> tuple[Check, ...]:
	return (
		Check(name=f"reason_{run.reason.value}", expected=True, observed=verdict.reason is run.reason),
		Check(
			name="attempts_" + "_or_".join(map(str, run.attempts)),
			expected=True,
			observed=verdict.attempts in run.attempts,
		),
		*(
			Check(name=f"book_{index}_{fate.value}", expected=True, observed=reported.fate is fate)
			for index, (fate, reported) in enumerate(zip(run.fates, verdict.books, strict=True))
		),
	)


def inbox_only(koreader: KoreaderRun) -> Check:
	"""Nothing landed beside the inbox: every lpath stayed inside it."""
	return Check(
		name="nothing_outside_the_inbox",
		expected=True,
		observed=all(entry.name == koreader.inbox.name for entry in koreader.sandbox.iterdir()),
	)


class Judged(NamedTuple):
	checks: tuple[Check, ...]

	@property
	def passed(self) -> bool:
		return all(check.passed for check in self.checks)


async def execute(name: str, variant: Variant) -> Judged:
	with tempfile.TemporaryDirectory(prefix="oracle-ours-") as workdir:
		if name in RECORDED:
			recorded = await record(CalibreFiles(), RECORDED[name], variant, Path(workdir))
			return Judged(checks(recorded))
		run = frozendict((*runs().items(), *held_runs().items()))[name]
		return Judged(await scripted(run, variant, Path(workdir)))


async def scripted(run: Run, variant: Variant, workdir: Path) -> tuple[Check, ...]:
	(workdir / "books").mkdir()
	paths = tuple(write(book, workdir / "books") for book in run.books)
	with ExitStack() as held:
		if not run.reader_runs:
			for port in DISCOVERY_PORTS:
				held.enter_context(bound_udp(port))
		async with serving(scenario(run, paths), workdir) as server:
			koreader = (
				await run_koreader(
					KoreaderConfig(
						variant,
						server.listening.port,
						password=run.reader_password,
						timeout_s=run.reader_timeout_s,
						discover=run.discovery,
					),
					workdir / "koreader",
				)
				if run.reader_runs
				else None
			)
			verdict = await server.verdict
	return (
		*verdict_checks(run, verdict),
		*discovery_checks(run, server.listening),
		*(
			()
			if koreader is None
			else (
				*book_checks(run, verdict, koreader),
				inbox_only(koreader),
				Check(
					name="koreader_quit_by_patch", expected=run.reader_quits, observed=koreader.exit_code == 0
				),
				*(
					Check(name=f"koreader_logged_{text}", expected=True, observed=koreader.logged(text))
					for text in run.logged
				),
			)
		),
	)


def discovery_checks(run: Run, listening: Listening) -> tuple[Check, ...]:
	if not run.discovery:
		return (Check(name="discovery_off", expected=True, observed=listening.discovery == "Off"),)
	return (
		Check(
			name="discovery_answering" if run.reader_runs else "discovery_unavailable",
			expected=True,
			observed=(listening.discovery != "Unavailable") == run.reader_runs,
		),
	)


def bound_udp(port: int) -> socket.socket:
	"""A UDP socket holding `port`, as a running calibre would."""
	held = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
	held.bind(("0.0.0.0", port))
	return held


app: Final = App()


@app.command
def check(name: Annotated[str, Parameter(choices=every_run())], variant: Variant = Variant.STABLE) -> int:
	judged = asyncio.run(execute(name, variant))
	print(name, variant.value, *judged.checks, sep="\n")
	return 0 if judged.passed else 1


if __name__ == "__main__":
	app()
