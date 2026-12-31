# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
import os
import shlex
import sys
from pathlib import Path

from camas import Claude, Config, Pipe, Project, Task
from nightly_report import layout

if "CALIBRE_FILES_DEV_SHELL" not in os.environ and not any(
	arg.startswith("--github-matrix") for arg in sys.argv
):
	sys.exit("calibre-files: run camas inside the dev shell, e.g. `nix develop -c camas <task>`")

TARGET_DIR = Path(__file__).parent / "target"
FUZZ_MANIFEST = Path(__file__).parent / "fuzz" / "Cargo.toml"


def cargo(cmd: str, cell: str) -> Task:
	return Task(cmd, env={"CARGO_TARGET_DIR": f"{TARGET_DIR / cell}"})


fmt = Task("cargo fmt --all", mutates=True)
fmt_check = Task("cargo fmt --all --check")
clippy = cargo("cargo clippy --workspace --all-targets --locked -- -D warnings", "clippy")
test = cargo("cargo test --workspace --locked", "test")
deny = Task("cargo deny check") + Task(f"cargo deny --manifest-path {shlex.quote(str(FUZZ_MANIFEST))} check")
reuse = Task("reuse lint")
nix_fmt = Task("treefmt", mutates=True)
nix_fmt_check = Task("treefmt --ci")
tasks_fix = Task("uv run ruff check --fix --exit-zero tasks.py tools", mutates=True) + Task(
	"uv run ruff format tasks.py tools", mutates=True
)
tasks_check = (
	Task("uv run ruff format --check tasks.py tools")
	| Task("uv run ruff check tasks.py tools")
	| Task("uv run mypy")
	| Task("uv run pytest -q -p no:cacheprovider tools", env={"PYTHONDONTWRITEBYTECODE": "1"})
)
build_windows = (
	Task(f"nix build .#windows --out-link {shlex.quote(str(TARGET_DIR / 'windows'))}", mutates=True)
	+ Pipe(
		"nix run .#default -- --version",
		Task(f"tee {shlex.quote(str(TARGET_DIR / 'expected.txt'))}", mutates=True),
	)
	+ Pipe(
		"nix shell .#default -c calibre-files-send-to --version",
		Task(f"tee {shlex.quote(str(TARGET_DIR / 'expected-send-to.txt'))}", mutates=True),
	)
	+ Task(
		f"nix build .#test-support-windows --out-link {shlex.quote(str(TARGET_DIR / 'loopback-windows'))}",
		mutates=True,
	)
)
windows_dev = (
	Task("uv run python -m tools.windows_dev --check")
	+ Task(f"nix build .#windows --out-link {shlex.quote(str(TARGET_DIR / 'windows'))}", mutates=True)
	+ Task(
		"uv run python -m tools.windows_dev",
		mutates=True,
		help="copy both programs to the Windows folder in CALIBRE_FILES_WINDOWS_DIR (run inside WSL)",
	)
)
flake = Task("nix flake check")
PARITY = Path(__file__).parent / "crates" / "calibre-files-naming" / "parity"
parity_fixtures = Task(
	f"nix shell .#calibre -c calibre-debug -e {shlex.quote(str(PARITY / 'generate.py'))} {shlex.quote(str(PARITY / 'fixtures'))}",
	env={"CALIBRE_CONFIG_DIRECTORY": f"{TARGET_DIR / 'parity-calibre-config'}", "LANG": "C.UTF-8"},
	mutates=True,
	help="regenerate the naming parity fixtures with the pinned calibre",
)
ADVISORIES = "uv run python -m nightly_report advisories --out {out} -- cargo deny {manifest}--format json check advisories"
advisories_root = Task(ADVISORIES.format(out=layout.job("advisories_root"), manifest=""), mutates=True)
advisories_fuzz = Task(
	ADVISORIES.format(
		out=layout.job("advisories_fuzz"),
		manifest=f"--manifest-path {shlex.quote(str(FUZZ_MANIFEST))} ",
	),
	mutates=True,
)
advisories = advisories_root | advisories_fuzz
nightly_jobs = advisories
fuzz = Project("fuzz")
oracle = Project("oracle")
nightly_report = Project("nightly-report")
workspace_fix = fmt | nix_fmt | tasks_fix
workspace_check = fmt_check | nix_fmt_check | clippy | test | deny | reuse | tasks_check
fix = workspace_fix | fuzz | oracle | nightly_report
check = workspace_check | fuzz | oracle | nightly_report
ci = workspace_check | build_windows | flake | fuzz | oracle | nightly_report
all = (workspace_fix + workspace_check) | fuzz | oracle | nightly_report

_ = Config(default_task=all, github_task=ci, agent=Claude(fix=fix, check=check))
