# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""The commands a nightly job runs: each child is an argv with no shell, so they run on every OS."""

import os
import shutil
import subprocess
import sys
from functools import partial
from typing import BinaryIO, Final, NamedTuple
lazy from pathlib import Path

import msgspec

from nightly_report import layout
from nightly_report.advisories import Advised, decoded
from nightly_report.fuzz import Captured, Kind, Stage, found, fuzzed, kind, snapshot, snapshot_path

CHUNK: Final = 1 << 16


class Tee(NamedTuple):
	sinks: tuple[BinaryIO, ...]

	def write(self, data: bytes) -> int:
		"""
		>>> import io
		>>> sinks = (io.BytesIO(), io.BytesIO())
		>>> Tee(sinks).write(b"ab"), [sink.getvalue() for sink in sinks]
		(2, [b'ab', b'ab'])
		"""
		return min(written(sink, data) for sink in self.sinks)


def written(sink: BinaryIO, data: bytes) -> int:
	"""Write and flush, so a long run's output reaches its log and the console as it arrives."""
	count = sink.write(data)
	sink.flush()
	return count


def captured(argv: tuple[str, ...], log: Path, record: Path, echo: BinaryIO = sys.stdout.buffer) -> int:
	r"""Run `argv`, its stdout and stderr together written to `log` and `echo` as they arrive, and record
	its exit code, which this returns.

	>>> import io, tempfile
	>>> echo = io.BytesIO()
	>>> with tempfile.TemporaryDirectory() as tmp:
	...     code = captured(
	...         (sys.executable, "-c", "import sys; print('out'); sys.exit(3)"), Path(tmp) / "a" / "log", Path(tmp) / "rec", echo
	...     )
	...     code, (Path(tmp) / "a" / "log").read_bytes(), msgspec.json.decode((Path(tmp) / "rec").read_bytes(), type=Captured).returncode
	(3, b'out\n', 3)
	>>> echo.getvalue()
	b'out\n'
	"""
	log.parent.mkdir(parents=True, exist_ok=True)
	with (
		log.open("wb") as written,
		subprocess.Popen(argv, stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as process,
	):
		echoed(process, Tee((written, echo)))
	record.parent.mkdir(parents=True, exist_ok=True)
	record.write_bytes(msgspec.json.encode(Captured(argv=argv, returncode=process.returncode)))
	return process.returncode


def echoed(process: subprocess.Popen[bytes], tee: Tee) -> int:
	match process.stdout:
		case None:
			return 0
		case source:
			return sum(map(tee.write, iter(partial(os.read, source.fileno(), CHUNK), b"")))


def advised(argv: tuple[str, ...], out: Path) -> int:
	"""Run a `cargo deny --format json` check, echo its stderr, and write its decoded lines to `out`."""
	completed = subprocess.run(argv, stderr=subprocess.PIPE, check=False)
	sys.stderr.buffer.write(completed.stderr)
	out.mkdir(parents=True, exist_ok=True)
	(out / layout.RESULT).write_bytes(
		msgspec.json.encode(
			Advised(argv=argv, returncode=completed.returncode, lines=decoded(completed.stderr))
		)
	)
	return completed.returncode


def prepared(target: str) -> Path:
	shutil.rmtree(layout.fuzzed(target), ignore_errors=True)
	return snapshotted(target, Stage.RESTORED)


def snapshotted(target: str, stage: Stage) -> Path:
	path = snapshot_path(layout.fuzzed(target), stage)
	path.parent.mkdir(parents=True, exist_ok=True)
	path.write_bytes(msgspec.json.encode(snapshot(layout.corpus(target), stage)))
	return path


def crash(target: str) -> Path | None:
	"""The first crash input, the one `minimize` takes; timeouts and out-of-memory inputs stay raw."""
	return next((path for path in found(layout.findings(target)) if kind(path.name) is Kind.CRASH), None)


def staged_fuzz(target: str, seconds: int, out: Path) -> Path:
	"""The target's result, raw log, inputs and minimized input, under `out/<its job>/` for upload."""
	job = out / layout.fuzz_job(target)
	job.mkdir(parents=True, exist_ok=True)
	if layout.fuzzed(target).is_dir():
		shutil.copytree(layout.fuzzed(target), job, dirs_exist_ok=True)
	(job / layout.RESULT).write_bytes(msgspec.json.encode(fuzzed(target, seconds, layout.fuzzed(target))))
	return job


def staged_job(name: str, out: Path) -> Path:
	"""A job's result directory under `out/<job>/` for upload; absent, the report shows the job unreported."""
	if layout.job(name).is_dir():
		shutil.copytree(layout.job(name), out / name, dirs_exist_ok=True)
	return out / name
