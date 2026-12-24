# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""KOReader connects while the books are chosen."""

import asyncio
import tempfile
from pathlib import Path
from typing import Annotated, Final, NamedTuple

from cyclopts import App, Parameter

from wire_oracle.books import PLAIN, RICH, BookSpec, epub, write
from wire_oracle.fixture import Variant
from wire_oracle.koreader import KoreaderConfig, KoreaderRun, prepare, run_prepared
from wire_oracle.observe import Check
from wire_oracle.ours_server import (
	Fate,
	Options,
	Reason,
	Scenario,
	Sources,
	StartSend,
	Verdict,
	Version,
	serving,
)
from wire_oracle.replacing import OLDER, OTHER, digests
from wire_oracle.sessions import free_port

#: Long enough for two keepalives.
CHOOSES_AFTER_MS: Final = 12_000
#: Longer than KOReader is given.
ENDS_WITHIN_S: Final = 150


class Case(NamedTuple):
	connects: int
	leaves_after_s: int


CASES: Final = frozendict({"stays": Case(1, 0), "leaves_and_returns": Case(2, 5)})


async def send(
	books: tuple[BookSpec, ...],
	chooses_after: int | None,
	reader: KoreaderRun,
	config: KoreaderConfig,
	workdir: Path,
) -> tuple[Verdict, KoreaderRun]:
	folder = workdir / ("before" if chooses_after is None else "books")
	folder.mkdir()
	scenario = Scenario(
		send=StartSend(
			books=tuple(str(write(book, folder)) for book in books),
			options=Options(
				port=config.port,
				connect_timeout=60_000,
				admission="Open",
				sources=Sources(local=True),
				discovery="Off",
				replace="Always",
			),
		),
		chooses_after=chooses_after,
	)
	async with asyncio.timeout(ENDS_WITHIN_S), serving(scenario, workdir) as server:
		ran = await run_prepared(reader, config, workdir / "koreader")
		return await server.verdict, ran


async def execute(case: Case, variant: Variant, workdir: Path) -> tuple[Check, ...]:
	config = KoreaderConfig(variant, free_port())
	reader = prepare(config, workdir / "koreader")
	before, _ = await send((PLAIN, OLDER), None, reader, config, workdir)
	verdict, koreader = await send(
		(PLAIN, RICH, OTHER),
		CHOOSES_AFTER_MS,
		reader,
		config._replace(connects=case.connects, leaves_after_s=case.leaves_after_s),
		workdir,
	)
	assert verdict.chosen is not None
	return (
		Check(name="reader_filled", expected=True, observed=before.reason is Reason.COMPLETED),
		Check(name="completed", expected=True, observed=verdict.reason is Reason.COMPLETED),
		Check(
			name=f"left_{case.connects - 1}_times",
			expected=True,
			observed=verdict.chosen.readers_gone == case.connects - 1,
		),
		Check(
			name="marked_same_and_different",
			expected=True,
			observed=verdict.chosen.marks == (Version.SAME, Version.DIFFERENT),
		),
		Check(
			name="every_book_delivered",
			expected=True,
			observed=tuple(book.fate for book in verdict.books) == (Fate.DELIVERED,) * 3,
		),
		Check(
			name="the_reader_ends_with_the_chosen_books",
			expected=True,
			observed=digests(tuple(path.read_bytes() for path in koreader.inbox.rglob("*.epub")))
			== digests(tuple(map(epub, (PLAIN, RICH, OTHER)))),
		),
		Check(name="koreader_quit_by_patch", expected=True, observed=koreader.exit_code == 0),
	)


app: Final = App()


@app.command
def check(name: Annotated[str, Parameter(choices=tuple(CASES))], variant: Variant = Variant.STABLE) -> int:
	with tempfile.TemporaryDirectory(prefix="oracle-choosing-") as workdir:
		checks = asyncio.run(execute(CASES[name], variant, Path(workdir)))
	print(name, variant.value, *checks, sep="\n")
	return 0 if all(check.passed for check in checks) else 1


if __name__ == "__main__":
	app()
