# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""KOReader stays connected after a send and takes another."""

import asyncio
import tempfile
from pathlib import Path
from typing import Final

from cyclopts import App

from wire_oracle.books import PLAIN, RICH, BookSpec, epub, write
from wire_oracle.fixture import Variant
from wire_oracle.koreader import KoreaderConfig, prepare, run_prepared
from wire_oracle.observe import Check
from wire_oracle.ours_server import (
	Fate,
	Options,
	Reason,
	Scenario,
	Sources,
	StartSend,
	Version,
	serving,
)
from wire_oracle.replacing import OLDER, OTHER, digests
from wire_oracle.sessions import free_port

FIRST: Final = (PLAIN, OLDER)
SECOND: Final = (PLAIN, RICH, OTHER)
#: Longer than KOReader is given.
ENDS_WITHIN_S: Final = 150


def written(books: tuple[BookSpec, ...], folder: Path) -> tuple[str, ...]:
	folder.mkdir()
	return tuple(str(write(book, folder)) for book in books)


async def execute(variant: Variant, workdir: Path) -> tuple[Check, ...]:
	config = KoreaderConfig(variant, free_port())
	reader = prepare(config, workdir / "koreader")
	scenario = Scenario(
		send=StartSend(
			books=written(FIRST, workdir / "first"),
			options=Options(
				port=config.port,
				connect_timeout=60_000,
				admission="Open",
				sources=Sources(local=True),
				discovery="Off",
				replace="Always",
				after="GoOn",
			),
		),
		then=written(SECOND, workdir / "second"),
	)
	async with asyncio.timeout(ENDS_WITHIN_S), serving(scenario, workdir) as server:
		koreader = await run_prepared(reader, config, workdir / "koreader")
		verdict = await server.verdict
	assert verdict.chosen is not None
	return (
		Check(
			name="both_sends_completed",
			expected=True,
			observed=tuple(send.reason for send in verdict.sends) == (Reason.COMPLETED,) * 2,
		),
		Check(
			name="every_book_delivered",
			expected=True,
			observed=tuple(tuple(book.fate for book in send.books) for send in verdict.sends)
			== ((Fate.DELIVERED,) * len(FIRST), (Fate.DELIVERED,) * len(SECOND)),
		),
		Check(
			name="over_one_connection",
			expected=True,
			observed=verdict.chosen.readers_gone == 0 and verdict.attempts == 0,
		),
		Check(
			name="marked_same_and_different",
			expected=True,
			observed=verdict.chosen.marks == (Version.SAME, Version.DIFFERENT),
		),
		Check(name="stopped_by_the_user", expected=True, observed=verdict.reason is Reason.CANCELLED),
		Check(
			name="the_reader_ends_with_the_second_books",
			expected=True,
			observed=digests(tuple(path.read_bytes() for path in koreader.inbox.rglob("*.epub")))
			== digests(tuple(map(epub, SECOND))),
		),
		Check(
			name="the_reader_lists_each_name_once", expected=True, observed=len(koreader.books) == len(SECOND)
		),
		Check(name="koreader_quit_by_patch", expected=True, observed=koreader.exit_code == 0),
	)


app: Final = App()


@app.default
def check(variant: Variant = Variant.STABLE) -> int:
	with tempfile.TemporaryDirectory(prefix="oracle-going-on-") as workdir:
		checks = asyncio.run(execute(variant, Path(workdir)))
	print("two_sends", variant.value, *checks, sep="\n")
	return 0 if all(check.passed for check in checks) else 1


if __name__ == "__main__":
	app()
