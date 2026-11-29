# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""The wire oracle's checks, golden sessions and probes."""

from camas import Claude, Config, Sequential, Task

from wire_oracle.fixture import Variant
from wire_oracle.probe_set import PROBES
from wire_oracle.sessions import SESSIONS

VARIANTS = tuple(variant.value for variant in Variant)

fix = Task("uv run ruff check --fix --exit-zero {paths}", paths=".", mutates=True) + Task(
	"uv run ruff format {paths}", paths=".", mutates=True
)
check = (
	Task("uv run ruff format --check {paths}", paths=".")
	| Task("uv run ruff check {paths}", paths=".")
	| Task("uv run mypy")
	| Task("uv run pytest -q")
)
reuse = Task("bash -c 'cd .. && reuse lint-file $(git ls-files oracle)'")
all = fix + check

sessions = Sequential(
	*(
		Task(f"uv run python -m wire_oracle.sessions check {session} --variant {variant}")
		for session in SESSIONS
		for variant in VARIANTS
	),
	*(Task(f"uv run python -m wire_oracle.discovery check --variant {variant}") for variant in VARIANTS),
)
probes = Sequential(
	*(
		Task(f"uv run python -m wire_oracle.probes check {probe} --variant {variant}")
		for probe in PROBES
		for variant in VARIANTS
	)
)
record_sessions = Sequential(
	*(
		Task(f"uv run python -m wire_oracle.sessions record {session} --variant {variant}", mutates=True)
		for session in SESSIONS
		for variant in VARIANTS
	),
	*(
		Task(f"uv run python -m wire_oracle.discovery record --variant {variant}", mutates=True)
		for variant in VARIANTS
	),
)
record_probes = Sequential(
	*(
		Task(f"uv run python -m wire_oracle.probes record {probe} --variant {variant}", mutates=True)
		for probe in PROBES
		for variant in VARIANTS
	)
)
record = record_sessions + record_probes
gate = check + reuse + sessions + probes

config = Config(default_task=all, github_task=check, agent=Claude(fix=fix, check=check))
