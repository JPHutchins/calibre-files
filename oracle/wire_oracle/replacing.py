# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""What the shipped binary does about the books that KOReader already has."""

import asyncio
import hashlib
import os
import pty
import tempfile
from contextlib import asynccontextmanager, suppress
from enum import StrEnum
from pathlib import Path
from typing import Annotated, Final, Literal, NamedTuple
lazy from collections.abc import AsyncIterator

import msgspec
from cyclopts import App, Parameter

from wire_oracle.books import PLAIN, RICH, BookSpec, epub, write
from wire_oracle.fixture import Variant
from wire_oracle.koreader import KoreaderConfig, KoreaderRun, prepare, run_prepared
from wire_oracle.messages.metadata import Model
from wire_oracle.observe import Check
from wire_oracle.sessions import free_port
from wire_oracle.shipped import EXIT_TIMEOUT_S, TIMEOUT_S, binary, environment, quiet

#: With the name of `RICH` on the reader, and other contents.
OLDER: Final = RICH._replace(slug="older", series_index=1.0)
OTHER: Final = BookSpec(
	"other",
	"Another Oracle Book",
	("Bea Author",),
	None,
	None,
	"urn:uuid:6f0c1b9e-6a51-4c8e-9a51-000000000004",
)
PROMPT: Final = " [y/N] "
#: Written to the terminal after the program has ended, as a terminal has no end of file.
END: Final = b"\0"
SAME: Final = "already on the reader with the same contents."
#: One more than calibre-files reads.
TOO_MANY: Final = 100_001
#: Longer than calibre-files waits for a reply.
DELAY_S: Final = 12
#: Longer than for other runs, as KOReader reads a list of `TOO_MANY` books.
READER_TIMEOUT_S: Final = 240.0


class ListFault(StrEnum):
	TOO_LONG = "too long"
	BROKEN = "broken"
	LATE = "late"


class Asked(NamedTuple):
	question: str
	answer: Literal["y", "n"]


class Case(NamedTuple):
	chosen: tuple[BookSpec, ...]
	#: Sent to the reader before, by calibre-files too; or what is wrong with a list that holds `PLAIN`.
	reader_has: tuple[BookSpec, ...] | ListFault
	#: In any order.
	reader_ends_with: tuple[BookSpec, ...]
	told: tuple[str, ...]
	exit_code: int
	flags: tuple[str, ...] = ("--yes",)
	asked: Asked | None = None


def replace_them(answer: Literal["y", "n"]) -> Asked:
	return Asked(
		"The reader has a different version of 1 book(s): rich.epub. Replace them?",
		answer,
	)


def send_anyway(fault: ListFault, answer: Literal["y", "n"]) -> Asked:
	return Asked(
		f"The reader's list of books was {fault.value}, so calibre-files can't tell which ones it would "
		"replace. Send anyway?",
		answer,
	)


CASES: Final = frozendict(
	{
		"left_out_unasked": Case(
			(PLAIN, RICH, OTHER),
			(PLAIN, OLDER),
			(PLAIN, OLDER, OTHER),
			(
				SAME,
				"Skipped 2/3, rich.epub: the reader has a different version. --replace sends it anyway.",
				"Delivered 2 of 3 book(s).",
			),
			1,
		),
		"left_out_after_a_no": Case(
			(PLAIN, RICH, OTHER),
			(PLAIN, OLDER),
			(PLAIN, OLDER, OTHER),
			(
				SAME,
				"Skipped 2/3, rich.epub: the reader keeps its different version.",
				"Delivered 2 of 3 book(s).",
			),
			1,
			asked=replace_them("n"),
		),
		"replaced_after_a_yes": Case(
			(PLAIN, RICH, OTHER),
			(PLAIN, OLDER),
			(PLAIN, RICH, OTHER),
			(SAME, "Delivered 3 of 3 book(s)."),
			0,
			asked=replace_them("y"),
		),
		"replaced_unasked": Case(
			(PLAIN, RICH, OTHER),
			(PLAIN, OLDER),
			(PLAIN, RICH, OTHER),
			("Delivered 3 of 3 book(s).",),
			0,
			flags=("--yes", "--replace"),
		),
		"one_name": Case(
			(RICH, OLDER, OTHER),
			(),
			(RICH, OTHER),
			(
				"Skipped 2/3, older.epub: it would get the same name on the reader as 1/3.",
				"Delivered 2 of 3 book(s).",
			),
			1,
		),
		"broken_list_unasked": Case(
			(RICH,),
			ListFault.BROKEN,
			(PLAIN,),
			(
				(
					"Skipped 1/1, rich.epub: it isn't known whether the reader has a different version. "
					"--replace sends it anyway."
				),
				"Delivered 0 of 1 book(s).",
			),
			1,
		),
		"broken_list_and_a_no": Case(
			(RICH,),
			ListFault.BROKEN,
			(PLAIN,),
			(
				"Skipped 1/1, rich.epub: it isn't known whether the reader has a different version.",
				"Delivered 0 of 1 book(s).",
			),
			1,
			asked=send_anyway(ListFault.BROKEN, "n"),
		),
	}
	| {
		f"{fault.name.lower()}_list_and_a_yes": Case(
			(RICH, OTHER),
			fault,
			(PLAIN, RICH, OTHER),
			("Delivered 2 of 2 book(s).",),
			0,
			asked=send_anyway(fault, "y"),
		)
		for fault in ListFault
	}
)


class Entry(Model, frozen=True):
	"""Of KOReader's own list."""

	uuid: str | msgspec.Raw
	lpath: str
	last_modified: str = "2026-01-01T00:00:00+00:00"
	size: int = 1
	title: str = PLAIN.title
	authors: tuple[str, ...] = PLAIN.authors
	author_sort: str = "Author, Ada"
	tags: tuple[str, ...] = ()


def faulty(fault: ListFault, lpath: str) -> tuple[Entry, ...]:
	listed = Entry("00000000-0000-0000-0000-000000000001", lpath)
	match fault:
		case ListFault.TOO_LONG:
			return (listed,) * TOO_MANY
		case ListFault.BROKEN:
			return (Entry(msgspec.Raw(b'"\xff"'), lpath),)
		case ListFault.LATE:
			return (listed,)


class Sending(NamedTuple):
	books: tuple[Path, ...]
	flags: tuple[str, ...]
	#: `None` where nobody can be asked: stdin is no terminal then.
	answer: str | None = None


class Sent(NamedTuple):
	exit_code: int | None
	stdout: str
	stderr: str


async def told(shown: asyncio.StreamReader, terminal: int, answer: str | None) -> str:
	"""All of stderr. The first question on it gets the answer."""
	first = await shown.readuntil(END if answer is None else (PROMPT.encode(), END))
	if first.endswith(END):
		return first.removesuffix(END).decode()
	os.write(terminal, f"{answer}\n".encode())
	return (first + await shown.readuntil(END)).removesuffix(END).decode()


async def mark_the_end(process: asyncio.subprocess.Process, stderr: int) -> None:
	await process.wait()
	os.write(stderr, END)


@asynccontextmanager
async def shown_on(screen: int) -> AsyncIterator[asyncio.StreamReader]:
	shown = asyncio.StreamReader()
	transport, _ = await asyncio.get_running_loop().connect_read_pipe(
		lambda: asyncio.StreamReaderProtocol(shown), os.fdopen(screen, "rb", buffering=0)
	)
	try:
		yield shown
	finally:
		transport.close()


async def listens(stdout: asyncio.StreamReader, telling: asyncio.Task[str]) -> str:
	line = (await stdout.readline()).decode()
	if not line:
		raise RuntimeError(f"calibre-files ended before it listened: {await telling}")
	return line if line.startswith("Listening") else line + await listens(stdout, telling)


async def send(
	sending: Sending, reader: KoreaderRun, config: KoreaderConfig, workdir: Path
) -> tuple[Sent, KoreaderRun]:
	"""Its stderr is always a terminal, so only `sending.answer` decides whether it can ask."""
	terminal, stdin = pty.openpty()
	screen, stderr = pty.openpty()
	process = await asyncio.create_subprocess_exec(
		str(binary()),
		"send",
		*sending.flags,
		"--no-discovery",
		"--timeout",
		str(TIMEOUT_S),
		"--port",
		str(config.port),
		*map(str, sending.books),
		stdin=asyncio.subprocess.DEVNULL if sending.answer is None else stdin,
		stdout=asyncio.subprocess.PIPE,
		stderr=stderr,
		env=environment(workdir),
	)
	assert process.stdout is not None
	async with shown_on(screen) as shown:
		telling = asyncio.create_task(told(shown, terminal, sending.answer))
		ending = asyncio.create_task(mark_the_end(process, stderr))
		try:
			first = await asyncio.wait_for(listens(process.stdout, telling), EXIT_TIMEOUT_S)
			ran = await run_prepared(reader, config, workdir / "koreader")
			rest, _ = await asyncio.wait_for(process.communicate(), EXIT_TIMEOUT_S)
			said = await asyncio.wait_for(telling, EXIT_TIMEOUT_S)
		finally:
			if process.returncode is None:
				with suppress(ProcessLookupError):
					process.kill()
			await ending
			telling.cancel()
			os.close(terminal)
			os.close(stdin)
			os.close(stderr)
	return Sent(process.returncode, first + rest.decode(), said), ran


def written(books: tuple[BookSpec, ...], folder: Path) -> tuple[Path, ...]:
	folder.mkdir()
	return tuple(write(book, folder) for book in books)


async def filled(
	has: tuple[BookSpec, ...] | ListFault, reader: KoreaderRun, config: KoreaderConfig, workdir: Path
) -> None:
	match has:
		case ListFault():
			held = write(PLAIN, reader.inbox)
			(reader.inbox / ".metadata.calibre").write_bytes(msgspec.json.encode(faulty(has, held.name)))
		case ():
			pass
		case _:
			sending = Sending(written(has, workdir / "before"), ("--yes", "--replace"))
			sent, _ = await send(sending, reader, config, workdir)
			if sent.exit_code != 0:
				raise RuntimeError(f"the reader couldn't be filled: {sent}")


def digests(books: tuple[bytes, ...]) -> tuple[str, ...]:
	return tuple(sorted(hashlib.sha256(book).hexdigest() for book in books))


def without_question(stderr: str, asked: Asked | None) -> str:
	return stderr if asked is None else stderr.replace(asked.question + PROMPT, "", 1)


def judged(case: Case, sent: Sent, koreader: KoreaderRun) -> tuple[Check, ...]:
	marked = SAME in case.told
	return (
		Check(name=f"exit_{case.exit_code}", expected=True, observed=sent.exit_code == case.exit_code),
		*(Check(name=f"told {line}", expected=True, observed=line in sent.stdout) for line in case.told),
		Check(name="says_what_the_reader_has", expected=marked, observed=SAME in sent.stdout),
		Check(
			name=f"asked_{0 if case.asked is None else 1}_times",
			expected=True,
			observed=sent.stderr.count(PROMPT) == (0 if case.asked is None else 1),
		),
		*(
			()
			if case.asked is None
			else (
				Check(
					name=f"asked {case.asked.question}",
					expected=True,
					observed=case.asked.question + PROMPT in sent.stderr,
				),
			)
		),
		Check(
			name="stderr_empty_but_for_the_firewall_hint_and_the_question",
			expected=True,
			observed=quiet(without_question(sent.stderr, case.asked).encode()),
		),
		Check(
			name="the_reader_ends_with_" + "_".join(book.slug for book in case.reader_ends_with),
			expected=True,
			observed=digests(tuple(path.read_bytes() for path in koreader.inbox.rglob("*.epub")))
			== digests(tuple(map(epub, case.reader_ends_with))),
		),
		Check(name="koreader_quit_by_patch", expected=True, observed=koreader.exit_code == 0),
	)


async def execute(case: Case, variant: Variant, workdir: Path) -> tuple[Check, ...]:
	(workdir / "settings").mkdir()
	config = KoreaderConfig(variant, free_port(), timeout_s=READER_TIMEOUT_S)
	reader = prepare(config, workdir / "koreader")
	await filled(case.reader_has, reader, config, workdir)
	return judged(
		case,
		*await send(
			Sending(
				written(case.chosen, workdir / "books"),
				case.flags,
				None if case.asked is None else case.asked.answer,
			),
			reader,
			config._replace(list_delay_s=DELAY_S if case.reader_has is ListFault.LATE else 0),
			workdir,
		),
	)


app: Final = App()


@app.command
def check(name: Annotated[str, Parameter(choices=tuple(CASES))], variant: Variant = Variant.STABLE) -> int:
	with tempfile.TemporaryDirectory(prefix="oracle-replacing-") as workdir:
		checks = asyncio.run(execute(CASES[name], variant, Path(workdir)))
	print(name, variant.value, *checks, sep="\n")
	return 0 if all(check.passed for check in checks) else 1


if __name__ == "__main__":
	app()
