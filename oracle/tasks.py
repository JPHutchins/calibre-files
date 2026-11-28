# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""The wire oracle's checks, golden sessions and probes."""

from camas import Claude, Config, Task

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


config = Config(default_task=all, github_task=check, agent=Claude(fix=fix, check=check))
