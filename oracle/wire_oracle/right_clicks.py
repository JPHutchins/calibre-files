# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""An open window sends what is right-clicked, twice over KOReader's one connection."""

import asyncio
import os
import pty
import tempfile
import termios
from contextlib import asynccontextmanager, suppress
from functools import partial
from pathlib import Path
from typing import Final
lazy from collections.abc import AsyncIterator

from cyclopts import App

from wire_oracle.books import PLAIN, RICH, BookSpec, epub
from wire_oracle.fixture import Variant
from wire_oracle.going_on import written
from wire_oracle.koreader import KoreaderConfig, prepare, run_prepared
from wire_oracle.observe import Check
from wire_oracle.replacing import OTHER, digests
from wire_oracle.sessions import free_port
from wire_oracle.shipped import EXIT_TIMEOUT_S, TIMEOUT_S, binary, environment

FIRST: Final = (PLAIN, RICH)
SECOND: Final = (OTHER,)
#: Of the line that says what the keys do beside a result, a part that is drawn in one piece.
RESULT: Final = b"choose"


async def right_clicked(books: tuple[BookSpec, ...], folder: Path, settings: frozendict[str, str]) -> bool:
	"""One program for each, as a file manager starts them."""
	programs = [
		await asyncio.create_subprocess_exec(
			str(binary().with_name("calibre-files-send-to")), book, env=settings
		)
		for book in written(books, folder)
	]
	async with asyncio.timeout(EXIT_TIMEOUT_S):
		return [await program.wait() for program in programs] == [0] * len(books)


@asynccontextmanager
async def window(
	port: int, settings: frozendict[str, str]
) -> AsyncIterator[tuple[asyncio.subprocess.Process, asyncio.StreamReader, int]]:
	ours, theirs = pty.openpty()
	termios.tcsetwinsize(ours, (24, 80))
	shown = asyncio.StreamReader()
	transport, _ = await asyncio.get_running_loop().connect_read_pipe(
		lambda: asyncio.StreamReaderProtocol(shown), os.fdopen(os.dup(ours), "rb", buffering=0)
	)
	process = await asyncio.create_subprocess_exec(
		str(binary()),
		"--yes",
		"--no-discovery",
		"--port",
		str(port),
		preexec_fn=partial(os.login_tty, os.dup(theirs)),
		pass_fds=(theirs,),
		env=settings,
	)
	try:
		yield process, shown, ours
	finally:
		if process.returncode is None:
			with suppress(ProcessLookupError):
				process.kill()
			await process.wait()
		transport.close()
		os.close(theirs)
		os.close(ours)


async def execute(variant: Variant, workdir: Path) -> tuple[Check, ...]:
	config = KoreaderConfig(variant, free_port())
	reader = prepare(config, workdir / "koreader")
	settings = frozendict(
		environment(workdir),
		HOME=str(workdir),
		TERM="xterm-256color",
		XDG_RUNTIME_DIR=str(workdir / "runtime"),
	)
	async with (
		window(config.port, settings) as (process, shown, keys),
		asyncio.TaskGroup() as running,
	):
		await asyncio.wait_for(shown.readuntil(b"Choose"), EXIT_TIMEOUT_S)
		koreader_run = running.create_task(run_prepared(reader, config, workdir / "koreader"))
		first = await right_clicked(FIRST, workdir / "first", settings)
		first_shown = await asyncio.wait_for(shown.readuntil(RESULT), TIMEOUT_S)
		second = await right_clicked(SECOND, workdir / "second", settings)
		second_shown = await asyncio.wait_for(shown.readuntil(RESULT), TIMEOUT_S)
		os.write(keys, b"q")
		exit_code = await asyncio.wait_for(process.wait(), EXIT_TIMEOUT_S)
		koreader = await koreader_run
	return (
		Check(name="every_program_handed_its_book_over", expected=True, observed=first and second),
		Check(
			name="the_bell_rang_once_for_each_time",
			expected=True,
			observed=(first_shown.count(b"\a"), second_shown.count(b"\a")) == (1, 1),
		),
		Check(
			name="the_reader_has_every_book",
			expected=True,
			observed=digests(tuple(path.read_bytes() for path in koreader.inbox.rglob("*.epub")))
			== digests(tuple(map(epub, FIRST + SECOND))),
		),
		Check(name="koreader_quit_by_patch", expected=True, observed=koreader.exit_code == 0),
		Check(name="exit_0", expected=True, observed=exit_code == 0),
	)


app: Final = App()


@app.default
def check(variant: Variant = Variant.STABLE) -> int:
	with tempfile.TemporaryDirectory(prefix="oracle-right-clicks-") as workdir:
		checks = asyncio.run(execute(variant, Path(workdir)))
	print("right_clicks", variant.value, *checks, sep="\n")
	return 0 if all(check.passed for check in checks) else 1


if __name__ == "__main__":
	app()
