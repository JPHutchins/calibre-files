# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""The nightly workflow's typed steps: run and record each job, then report the run on the rolling issue."""

from pathlib import Path
from typing import Annotated

import msgspec
from cyclopts import App, Parameter, validators

from nightly_report import github, issue, run
from nightly_report.fuzz import Axes, Matrix, Stage
from nightly_report.model import Model

app = App()


class Tasks(Model, frozen=True):
	"""camas's `--github-matrix=tasks`."""

	task: tuple[str, ...]


@app.command
def capture(
	log: Annotated[Path, Parameter(help="where the child's stdout and stderr go, as they arrive")],
	record: Annotated[Path, Parameter(help="where its argv and exit code go")],
	*argv: str,
) -> int:
	"""Run a command with no shell, writing its output to a log as well as the console."""
	return run.captured(argv, log, record)


@app.command
def advisories(
	out: Annotated[Path, Parameter(help="the job's result directory")],
	*argv: str,
) -> int:
	"""Run `cargo deny --format json check advisories` and record its decoded diagnostics."""
	return run.advised(argv, out)


@app.command
def prepare(target: str) -> int:
	"""Clear a target's last run and snapshot the corpus it starts from."""
	print(run.prepared(target))
	return 0


@app.command
def corpus(target: str, stage: Stage) -> int:
	"""Snapshot a target's corpus: its file count and bytes."""
	print(run.snapshotted(target, stage))
	return 0


@app.command
def crash(target: str) -> int:
	"""`input=<path>` for the input `fuzz.minimize` takes, as a GITHUB_OUTPUT line; nothing without one."""
	print("".join(f"input={path}" for path in filter(None, (run.crash(target),))))
	return 0


@app.command(name="fuzz-matrix")
def fuzz_matrix(
	axes: Annotated[str, Parameter(help="camas fuzz.nightly --github-matrix=axes, as JSON")],
) -> int:
	"""The fuzz jobs' include matrix: each target with its job name."""
	print(msgspec.json.encode(Matrix.of(msgspec.json.decode(axes, type=Axes))).decode())
	return 0


@app.command(name="stage-fuzz")
def stage_fuzz(
	target: str,
	seconds: Annotated[int, Parameter(validator=validators.Number(gt=0))],
	out: Annotated[Path, Parameter(help="the directory the workflow uploads")],
) -> int:
	"""A fuzz job's typed result, with its raw log and inputs, ready to upload."""
	print(run.staged_fuzz(target, seconds, out))
	return 0


@app.command(name="stage-job")
def stage_job(name: str, out: Annotated[Path, Parameter(help="the directory the workflow uploads")]) -> int:
	"""Another job's result, ready to upload."""
	print(run.staged_job(name, out))
	return 0


@app.command(name="issue")
def rolling(
	jobs: Annotated[str, Parameter(help="camas nightly_jobs --github-matrix=tasks, as JSON")],
	fuzz: Annotated[str, Parameter(help="the fuzz jobs' include matrix, as JSON")],
	reports: Annotated[Path, Parameter(help="the downloaded artifacts, one directory per job")],
	run_info: Annotated[issue.Run, Parameter(name="*")],
	body: Annotated[Path, Parameter(help="where a failing verdict writes the issue body")],
) -> int:
	"""The run's verdict as GITHUB_OUTPUT lines, writing the issue body when it failed."""
	match issue.verdict(
		issue.jobs(
			(
				*msgspec.json.decode(jobs, type=Tasks).task,
				*(cell.job for cell in msgspec.json.decode(fuzz, type=Matrix).include),
			),
			reports,
		),
		run_info,
	):
		case issue.Clean():
			print("verdict=clean")
		case issue.Failing() as failing:
			body.write_text(failing.body)
			print(f"verdict=failing\ntitle={failing.title}")
	return 0


@app.command
def post(repository: str, label: str, title: str, body: Path, run_url: str) -> int:
	"""Update the open rolling issue, or open it, and comment the failing run on it."""
	print(github.failing(repository, label, title, body, run_url).html_url)
	return 0


@app.command
def close(
	repository: str,
	label: str,
	ref: Annotated[str, Parameter(help="the run's full ref, e.g. refs/heads/main")],
	run_url: str,
) -> int:
	"""Close every open rolling issue after a clean run on the default branch."""
	print(*(closed.html_url for closed in github.clean(repository, label, ref, run_url)))
	return 0


if __name__ == "__main__":
	app()
