# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
from camas import Claude, Config, Task, by_suffix

PYTHON = by_suffix((".py",))

fix = Task("uv run ruff check --fix --exit-zero {paths}", paths=PYTHON, mutates=True) + Task(
	"uv run ruff format {paths}", paths=PYTHON, mutates=True
)
check = (
	Task("uv run ruff format --check {paths}", paths=PYTHON)
	| Task("uv run ruff check {paths}", paths=PYTHON)
	| Task("uv run mypy")
	| Task("uv run pytest -q -p no:cacheprovider", env={"PYTHONDONTWRITEBYTECODE": "1"})
)
all = fix + check

_ = Config(default_task=all, github_task=check, agent=Claude(fix=fix, check=check))
