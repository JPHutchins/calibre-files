# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""Shared by the camas tasks that write here and the report that reads it."""

from pathlib import Path
from typing import Final

ROOT: Final = Path(__file__).resolve().parents[2]
NIGHTLY: Final = ROOT / "target" / "nightly"
LOG: Final = "fuzz.log"
CAPTURED: Final = "captured.json"
MINIMIZED: Final = "minimized"
RESULT: Final = "result.json"
FINDINGS: Final = "findings"
FUZZ_JOB: Final = "fuzz_nightly"


def corpus(target: str) -> Path:
	"""The workflow restores and saves it through the Actions cache.

	>>> corpus("lpath").relative_to(ROOT).as_posix()
	'target/nightly/corpus/lpath'
	"""
	return NIGHTLY / "corpus" / target


def fuzzed(target: str) -> Path:
	"""Holds the log, the corpus snapshots, the input `minimize` wrote, and `findings/`."""
	return NIGHTLY / "fuzz" / target


def findings(target: str) -> Path:
	"""Where libFuzzer writes the inputs it reports, under `-artifact_prefix`."""
	return fuzzed(target) / FINDINGS


def job(name: str) -> Path:
	"""For a job that isn't a fuzz run, such as an advisories check."""
	return NIGHTLY / "jobs" / name


def fuzz_job(target: str) -> str:
	"""
	>>> fuzz_job("lpath")
	'fuzz_nightly-lpath'
	"""
	return f"{FUZZ_JOB}-{target}"
