# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""The wire oracle's checks, golden sessions and probes."""

lazy from collections.abc import Iterable

from camas import Claude, Config, Parallel, Sequential, Task

from wire_oracle.fixture import Variant
from wire_oracle.probe_catalog import DISCOVERY_PROBES, HELD_PROBES, SCRIPTED_PROBES
from wire_oracle.sessions import SESSIONS

VARIANTS = tuple(variant.value for variant in Variant)
ORACLE = "nix develop ..#oracle -c uv run python -m wire_oracle"


def oracle(command: str, mutates: bool = False) -> Task:
	return Task(f"{ORACLE}.{command}", mutates=mutates)


def runs(verb: str, mutates: bool = False) -> tuple[Task, ...]:
	return (
		*(
			oracle(f"sessions {verb} {session} --variant {variant}", mutates)
			for session in SESSIONS
			for variant in VARIANTS
		),
		*(oracle(f"discovery {verb} --variant {variant}", mutates) for variant in VARIANTS),
	)


def probes(verb: str, names: Iterable[str], mutates: bool = False) -> tuple[Task, ...]:
	return tuple(
		oracle(f"probes {verb} {probe} --variant {variant}", mutates)
		for probe in names
		for variant in VARIANTS
	)


fix = Task("uv run ruff check --fix --exit-zero {paths}", paths=".", mutates=True) + Task(
	"uv run ruff format {paths}", paths=".", mutates=True
)
check = (
	Task("uv run ruff format --check {paths}", paths=".")
	| Task("uv run ruff check {paths}", paths=".")
	| Task("uv run mypy")
	| Task("uv run pytest -q")
)
all = fix + check

calibre_chain = Sequential(
	*runs("check"),
	Task("nix develop ..#oracle -c uv run pytest -q -m live"),
	*probes("check", DISCOVERY_PROBES),
)
probe_chain = Sequential(*probes("check", SCRIPTED_PROBES))
hold_chain = Parallel(*probes("check", HELD_PROBES))
gate = check + ((calibre_chain + probe_chain) | hold_chain)

record = Sequential(
	*runs("record", mutates=True),
	*probes("record", DISCOVERY_PROBES, mutates=True),
	*probes("record", SCRIPTED_PROBES, mutates=True),
) + Parallel(*probes("record", HELD_PROBES, mutates=True))

_ = Config(default_task=all, github_task=gate, agent=Claude(fix=fix, check=check))
