# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
import shlex
from pathlib import Path
lazy from collections.abc import Iterable

from camas import Claude, Config, Parallel, Pipe, Sequential, Task, by_suffix

from wire_oracle.choosing import CASES as CHOOSING
from wire_oracle.fixture import Variant
from wire_oracle.ours import RECORDED, held_runs
from wire_oracle.ours import runs as scripted_runs
from wire_oracle.probe_catalog import DISCOVERY_PROBES, HELD_PROBES, SCRIPTED_PROBES
from wire_oracle.replacing import CASES as REPLACING
from wire_oracle.sessions import SESSIONS

VARIANTS = tuple(variant.value for variant in Variant)
ORACLE = "nix develop ..#oracle -c uv run python -m wire_oracle"
CHOOSE = "nix develop ..#oracle-calibre-files -c uv run python -m wire_oracle.choosing"
OURS = "nix develop ..#oracle-calibre-files -c uv run python -m wire_oracle.ours"
SHIPPED = "nix develop ..#oracle-calibre-files -c uv run python -m wire_oracle.shipped"
GO_ON = "nix develop ..#oracle-calibre-files -c uv run python -m wire_oracle.going_on"
RIGHT_CLICK = "nix develop ..#oracle-calibre-files -c uv run python -m wire_oracle.right_clicks"
REPLACE = "nix develop ..#oracle-calibre-files -c uv run python -m wire_oracle.replacing"
TARGET = Path(__file__).parent.parent / "target"
PYTHON = by_suffix((".py",))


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


def ours(names: Iterable[str]) -> tuple[Task, ...]:
	return tuple(Task(f"{OURS} check {name} --variant {variant}") for name in names for variant in VARIANTS)


fix = Task("uv run ruff check --fix --exit-zero {paths}", paths=PYTHON, mutates=True) + Task(
	"uv run ruff format {paths}", paths=PYTHON, mutates=True
)
check = (
	Task("uv run ruff format --check {paths}", paths=PYTHON)
	| Task("uv run ruff check {paths}", paths=PYTHON)
	| Task("uv run mypy")
	| Task("uv run pytest -q")
)
all = fix + check

calibre_chain = Sequential(
	*runs("check"),
	Task("nix develop ..#oracle -c uv run pytest -q -m live"),
	*probes("check", DISCOVERY_PROBES),
	*(Task(f"{SHIPPED} check --variant {variant}") for variant in VARIANTS),
)
probe_chain = Sequential(*probes("check", SCRIPTED_PROBES))
hold_chain = Parallel(*probes("check", HELD_PROBES))
loopback_reference = Pipe(
	"nix shell ..#test-support -c loopback-gate",
	Task(f"tee {shlex.quote(str(TARGET / 'expected-loopback.txt'))}", mutates=True),
	help="the loopback gate's output on this machine, the reference the Windows gate must match",
)
loopback_shipped_reference = Pipe(
	"nix shell ..#test-support ..#default -c loopback-gate --server shipped calibre-files",
	Task(f"tee {shlex.quote(str(TARGET / 'expected-loopback-shipped.txt'))}", mutates=True),
	help="the loopback gate's output for the shipped binary on this machine, the reference the Windows gate must match",
)
replace_chain = Sequential(
	*(Task(f"{REPLACE} check {name} --variant {variant}") for name in REPLACING for variant in VARIANTS)
)
choose_chain = Sequential(
	*(Task(f"{CHOOSE} check {name} --variant {variant}") for name in CHOOSING for variant in VARIANTS)
)
go_on_chain = Sequential(*(Task(f"{GO_ON} --variant {variant}") for variant in VARIANTS))
right_click_chain = Sequential(*(Task(f"{RIGHT_CLICK} --variant {variant}") for variant in VARIANTS))
ours_chain = Sequential(
	*ours((*RECORDED, *scripted_runs())),
	replace_chain,
	choose_chain,
	go_on_chain,
	right_click_chain,
	loopback_reference,
	loopback_shipped_reference,
)
ours_hold = Parallel(*ours(held_runs()))
gate = check + ((calibre_chain + probe_chain + ours_chain) | hold_chain | ours_hold)

record = Sequential(
	*runs("record", mutates=True),
	*probes("record", DISCOVERY_PROBES, mutates=True),
	*probes("record", SCRIPTED_PROBES, mutates=True),
) + Parallel(*probes("record", HELD_PROBES, mutates=True))

_ = Config(default_task=all, github_task=gate, agent=Claude(fix=fix, check=check))
