# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
lazy from pathlib import Path

import msgspec
import pytest

from nightly_report import layout
from nightly_report.fuzz import Captured, Corpus, Kind, Stage, fuzzed, snapshot, snapshot_path
from nightly_report.issue import RUN, Clean, Failing, Reported, verdict


def recorded(directory: Path, returncode: int, inputs: tuple[tuple[str, bytes], ...]) -> Path:
	(directory / layout.FINDINGS).mkdir(parents=True)
	(directory / layout.CAPTURED).write_bytes(
		msgspec.json.encode(Captured(argv=("cargo",), returncode=returncode))
	)
	(directory / layout.LOG).write_text("#1 INITED\n")
	for stage, files in ((Stage.RESTORED, 1), (Stage.FUZZED, 3), (Stage.MINIMIZED, 2)):
		snapshot_path(directory, stage).write_bytes(
			msgspec.json.encode(Corpus(stage=stage, files=files, bytes=files))
		)
	for name, contents in inputs:
		(directory / layout.FINDINGS / name).write_bytes(contents)
	return directory


def test_a_clean_run_reports_its_corpus_at_each_stage(tmp_path: Path) -> None:
	result = fuzzed("lpath", 900, recorded(tmp_path, 0, ()))
	assert result.passed
	assert [(corpus.stage, corpus.files) for corpus in result.corpus] == [
		(Stage.RESTORED, 1),
		(Stage.FUZZED, 3),
		(Stage.MINIMIZED, 2),
	]
	assert verdict((Reported("fuzz_nightly-lpath", result),), RUN) == Clean()


@pytest.mark.parametrize(
	("name", "kind"),
	[
		("crash-92644918de310b924eb0b6aedc20e0c318e4d5a1", Kind.CRASH),
		("timeout-0ab8318acaf6e678dd02e2b5c343ed41111b393d", Kind.TIMEOUT),
		("oom-0ab8318acaf6e678dd02e2b5c343ed41111b393d", Kind.OUT_OF_MEMORY),
		("slow-unit-0ab8318acaf6e678dd02e2b5c343ed41111b393d", Kind.SLOW_UNIT),
		("leak-0ab8318acaf6e678dd02e2b5c343ed41111b393d", Kind.LEAK),
	],
)
def test_each_finding_libfuzzer_writes_fails_the_run_with_its_kind(
	tmp_path: Path, name: str, kind: Kind
) -> None:
	result = fuzzed("lpath", 900, recorded(tmp_path, 1, ((name, b"!"),)))
	assert not result.passed
	assert [(finding.name, finding.kind, finding.size) for finding in result.findings] == [(name, kind, 1)]
	match verdict((Reported("fuzz_nightly-lpath", result),), RUN):
		case Failing(body=body):
			assert f"| `{name}` | {kind} | 1 | `21` |" in body
		case Clean():
			pytest.fail("a finding reads as clean")


def test_a_minimized_crash_is_reported_beside_the_raw_input(tmp_path: Path) -> None:
	directory = recorded(tmp_path, 1, (("crash-9264", b"!abc"),))
	(directory / layout.MINIMIZED).write_bytes(b"!")
	assert fuzzed("lpath", 900, directory).minimized is not None


def test_a_fuzzer_that_never_ran_fails(tmp_path: Path) -> None:
	result = fuzzed("lpath", 900, tmp_path)
	assert (result.returncode, result.corpus, result.findings, result.passed) == (None, (), (), False)


def test_a_step_after_the_fuzzer_that_failed_fails_the_run(tmp_path: Path) -> None:
	directory = recorded(tmp_path, 0, ())
	snapshot_path(directory, Stage.MINIMIZED).unlink()
	assert not fuzzed("lpath", 900, directory).passed


def test_a_nonzero_exit_without_a_finding_fails(tmp_path: Path) -> None:
	assert not fuzzed("lpath", 900, recorded(tmp_path, 1, ())).passed


def test_a_snapshot_counts_files_and_bytes(tmp_path: Path) -> None:
	(tmp_path / "a").write_bytes(b"abc")
	assert snapshot(tmp_path, Stage.FUZZED) == Corpus(stage=Stage.FUZZED, files=1, bytes=3)
