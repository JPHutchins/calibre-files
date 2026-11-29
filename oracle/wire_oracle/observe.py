# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""The probe harness: a scripted server behind the recording proxy, against headless KOReader."""

import asyncio
from typing import TYPE_CHECKING, Final, NamedTuple

import msgspec

from wire_oracle.fixture import FIXTURES, Session, Variant, first_difference
from wire_oracle.koreader import KoreaderConfig, KoreaderRun, koreader_version, run_koreader
from wire_oracle.masks import mask_session
from wire_oracle.messages.metadata import Model
from wire_oracle.plan import Outcome
from wire_oracle.proxy import recording_proxy
from wire_oracle.server import scripted_server
from wire_oracle.udp import Hello, answer_hello, broadcast_listener

if TYPE_CHECKING:
	from collections.abc import Awaitable, Callable, Sequence
	from pathlib import Path

	from wire_oracle.server import Script


class Check(Model, frozen=True):
	"""One assertion: what reading the source predicts, against what the run showed."""

	name: str
	expected: bool
	observed: bool

	@property
	def passed(self) -> bool:
		return self.expected == self.observed


class ProbeResult(Model, frozen=True):
	probe: str
	variant: Variant
	checks: tuple[Check, ...]
	outcomes: tuple[Outcome, ...]
	sessions: tuple[Session, ...]
	unscripted_connections: int

	@property
	def passed(self) -> bool:
		return all(check.passed for check in self.checks)


class Observed(NamedTuple):
	run: KoreaderRun
	outcomes: tuple[Outcome, ...]
	sessions: tuple[Session, ...]
	unscripted_connections: int
	hello: Hello | None = None


type Announcer = Callable[[int], bytes]


type Probe = Callable[[str, Variant, Path], Awaitable[ProbeResult]]

ORACLE_SERVER: Final = "oracle"


async def observe(
	name: str,
	config: KoreaderConfig,
	workdir: Path,
	scripts: Sequence[Script[Outcome]],
	announcer: Announcer | None = None,
) -> Observed:
	async with scripted_server(scripts) as (server_port, outcomes), recording_proxy(server_port) as proxy:
		run, hello = (
			(await run_koreader(config._replace(port=proxy.port), workdir), None)
			if announcer is None
			else await discovered(config, workdir, announcer(proxy.port))
		)
	return Observed(
		run,
		tuple(outcomes),
		tuple(
			mask_session(
				Session(
					name=name,
					server=ORACLE_SERVER,
					koreader_version=koreader_version(config.variant),
					koreader_variant=config.variant,
					events=tuple(events),
				)
			)
			for events in proxy.connections[: len(scripts)]
		),
		len(proxy.connections) - len(scripts),
		hello,
	)


async def discovered(config: KoreaderConfig, workdir: Path, reply: bytes) -> tuple[KoreaderRun, Hello | None]:
	"""KOReader run without an address, so it broadcasts `hello`; None when it never did."""
	async with broadcast_listener() as listener:
		answering = asyncio.create_task(answer_hello(listener, reply))
		try:
			run = await run_koreader(config._replace(discover=True), workdir)
		finally:
			answering.cancel()
		return run, answering.result() if answering.done() else None


def result(
	name: str, variant: Variant, observed: Observed, checks: tuple[Check, ...], quits: bool = True
) -> ProbeResult:
	return ProbeResult(
		probe=name,
		variant=variant,
		checks=(
			*checks,
			Check(name="koreader_quit_by_patch", expected=quits, observed=observed.run.exit_code == 0),
		),
		outcomes=observed.outcomes,
		sessions=observed.sessions,
		unscripted_connections=observed.unscripted_connections,
	)


def probe_path(name: str, variant: Variant) -> Path:
	return FIXTURES / "probes" / variant.value / f"{name}.json"


def load_probe(path: Path) -> ProbeResult:
	return msgspec.json.decode(path.read_bytes(), type=ProbeResult)


def dump_probe(result: ProbeResult) -> bytes:
	return msgspec.json.format(msgspec.json.encode(result), indent=1) + b"\n"


def difference(fresh: ProbeResult, committed: ProbeResult) -> str | None:
	"""The first way a fresh run departs from the committed fixture, or None when it reproduces."""
	if fresh.checks != committed.checks:
		return f"the checks\nfresh:     {fresh.checks}\ncommitted: {committed.checks}"
	if fresh.outcomes != committed.outcomes:
		return f"the outcomes\nfresh:     {fresh.outcomes}\ncommitted: {committed.outcomes}"
	if len(fresh.sessions) != len(committed.sessions):
		return f"the number of sessions: {len(fresh.sessions)} != {len(committed.sessions)}"
	return next(
		(
			f"session {index}, {found}"
			for index, (left, right) in enumerate(zip(fresh.sessions, committed.sessions, strict=True))
			if (found := first_difference(left, right)) is not None
		),
		None,
	)
