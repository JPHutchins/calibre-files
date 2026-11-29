# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""Where the nightly jobs write, shared by the camas tasks that write it and the report that reads it."""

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
	"""The target's rolling corpus, which the workflow restores and saves through the Actions cache.

	>>> corpus("lpath").relative_to(ROOT).as_posix()
	'target/nightly/corpus/lpath'
	"""
	return NIGHTLY / "corpus" / target


def fuzzed(target: str) -> Path:
	"""The target's run: its log, its corpus snapshots, the input `minimize` wrote, and `findings/`."""
	return NIGHTLY / "fuzz" / target


def findings(target: str) -> Path:
	"""The directory libFuzzer writes the inputs it reports to, under `-artifact_prefix`."""
	return fuzzed(target) / FINDINGS


def job(name: str) -> Path:
	"""A job that isn't a fuzz run, such as an advisories check, writes its result here."""
	return NIGHTLY / "jobs" / name


def fuzz_job(target: str) -> str:
	"""The fuzz job's name, under which it uploads and reports.

	>>> fuzz_job("lpath")
	'fuzz_nightly-lpath'
	"""
	return f"{FUZZ_JOB}-{target}"
