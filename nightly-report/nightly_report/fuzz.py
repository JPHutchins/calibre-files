# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""A target's nightly fuzz run, read from the filesystem: its corpus as it grew, and what libFuzzer wrote."""

from enum import StrEnum
from pathlib import Path
from typing import Final

import msgspec
from msgspec.structs import replace

from nightly_report import layout
from nightly_report.model import Model

HEAD_BYTES: Final = 64


class Kind(StrEnum):
	"""What an input did, from the prefix libFuzzer gives its file name."""

	CRASH = "crash"
	TIMEOUT = "timeout"
	OUT_OF_MEMORY = "oom"
	LEAK = "leak"
	SLOW_UNIT = "slow-unit"
	OTHER = "other"


class Stage(StrEnum):
	RESTORED = "restored"
	FUZZED = "fuzzed"
	MINIMIZED = "minimized"


class Corpus(Model, frozen=True):
	stage: Stage
	files: int
	bytes: int


class Finding(Model, frozen=True):
	name: str
	kind: Kind
	size: int
	head: str


class Captured(Model, frozen=True):
	argv: tuple[str, ...]
	returncode: int


class Axes(Model, frozen=True):
	"""camas's `--github-matrix=axes` for `fuzz.nightly`."""

	TARGET: tuple[str, ...]
	SECONDS: tuple[str, ...]


class Cell(Model, frozen=True):
	TARGET: str
	SECONDS: str
	job: str
	corpus: str


class Matrix(Model, frozen=True):
	include: tuple[Cell, ...]

	@classmethod
	def of(cls, axes: Axes) -> Matrix:
		"""
		>>> Matrix.of(Axes(TARGET=("lpath", "epub"), SECONDS=("900",))).include[1]
		Cell(TARGET='epub', SECONDS='900', job='fuzz_nightly-epub', corpus='target/nightly/corpus/epub')
		"""
		return cls(
			include=tuple(
				Cell(
					TARGET=target,
					SECONDS=seconds,
					job=layout.fuzz_job(target),
					corpus=layout.corpus(target).relative_to(layout.ROOT).as_posix(),
				)
				for target in axes.TARGET
				for seconds in axes.SECONDS
			)
		)


def kind(name: str) -> Kind:
	"""
	>>> [kind(name) for name in ("crash-9264", "timeout-0ab8", "oom-0ab8", "leak-0ab8", "slow-unit-0ab8", "x")]
	[<Kind.CRASH: 'crash'>, <Kind.TIMEOUT: 'timeout'>, <Kind.OUT_OF_MEMORY: 'oom'>, <Kind.LEAK: 'leak'>, <Kind.SLOW_UNIT: 'slow-unit'>, <Kind.OTHER: 'other'>]
	"""
	return next((known for known in Kind if name.startswith(f"{known}-")), Kind.OTHER)


def finding(path: Path) -> Finding:
	"""
	>>> import tempfile
	>>> with tempfile.TemporaryDirectory() as tmp:
	...     _ = (Path(tmp) / "crash-0a").write_bytes(bytes(HEAD_BYTES + 1))
	...     found = finding(Path(tmp) / "crash-0a")
	>>> found.kind, found.size, len(found.head) == 2 * HEAD_BYTES
	(<Kind.CRASH: 'crash'>, 65, True)
	"""
	contents = path.read_bytes()
	return Finding(name=path.name, kind=kind(path.name), size=len(contents), head=contents[:HEAD_BYTES].hex())


def found(directory: Path) -> tuple[Path, ...]:
	return tuple(sorted(directory.iterdir())) if directory.is_dir() else ()


def snapshot(directory: Path, stage: Stage) -> Corpus:
	"""
	>>> import tempfile
	>>> with tempfile.TemporaryDirectory() as tmp:
	...     _ = (Path(tmp) / "a").write_bytes(b"abc")
	...     _ = (Path(tmp) / "b").write_bytes(b"de")
	...     snapshot(Path(tmp), Stage.FUZZED), snapshot(Path(tmp) / "absent", Stage.RESTORED)
	(Corpus(stage=<Stage.FUZZED: 'fuzzed'>, files=2, bytes=5), Corpus(stage=<Stage.RESTORED: 'restored'>, files=0, bytes=0))
	"""
	sizes = tuple(path.stat().st_size for path in found(directory) if path.is_file())
	return Corpus(stage=stage, files=len(sizes), bytes=sum(sizes))


def snapshot_path(directory: Path, stage: Stage) -> Path:
	return directory / f"corpus-{stage}.json"


def read[T](path: Path, model: type[T]) -> T | None:
	return msgspec.json.decode(path.read_bytes(), type=model) if path.is_file() else None


class Fuzzed(Model, frozen=True, tag="fuzz", tag_field="job"):
	"""One target's run: `returncode` is None when `capture` never ran.

	It passes only when every step of `fuzz.nightly` did: the fuzzer exited 0 with no input written, and
	the corpus was minimized and snapshotted after it.
	"""

	target: str
	seconds: int
	returncode: int | None
	corpus: tuple[Corpus, ...]
	findings: tuple[Finding, ...]
	minimized: Finding | None

	@property
	def passed(self) -> bool:
		"""
		>>> FUZZED.passed, replace(FUZZED, returncode=None).passed, CRASHED.passed
		(True, False, False)
		>>> replace(FUZZED, corpus=FUZZED.corpus[:2]).passed
		False
		"""
		return (
			self.returncode == 0
			and not self.findings
			and any(corpus.stage is Stage.MINIMIZED for corpus in self.corpus)
		)


def fuzzed(target: str, seconds: int, directory: Path) -> Fuzzed:
	"""The run `directory` records: what `layout.fuzzed` holds after `fuzz.nightly` and `fuzz.minimize`."""
	return Fuzzed(
		target=target,
		seconds=seconds,
		returncode=returncode(read(directory / layout.CAPTURED, Captured)),
		corpus=tuple(filter(None, (read(snapshot_path(directory, stage), Corpus) for stage in Stage))),
		findings=tuple(map(finding, found(directory / layout.FINDINGS))),
		minimized=next(map(finding, filter(Path.is_file, (directory / layout.MINIMIZED,))), None),
	)


def returncode(captured: Captured | None) -> int | None:
	return None if captured is None else captured.returncode


FUZZED: Final = Fuzzed(
	target="lpath",
	seconds=900,
	returncode=0,
	corpus=(
		Corpus(stage=Stage.RESTORED, files=10, bytes=400),
		Corpus(stage=Stage.FUZZED, files=40, bytes=1600),
		Corpus(stage=Stage.MINIMIZED, files=30, bytes=1200),
	),
	findings=(),
	minimized=None,
)
CRASHED: Final = replace(
	FUZZED,
	returncode=1,
	findings=(Finding(name="crash-9264", kind=Kind.CRASH, size=2, head="2141"),),
	minimized=Finding(name=layout.MINIMIZED, kind=Kind.OTHER, size=1, head="21"),
)
