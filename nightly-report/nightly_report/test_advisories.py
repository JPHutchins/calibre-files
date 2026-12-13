# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
from pathlib import Path
from typing import Final

import msgspec
import pytest

from nightly_report.advisories import (
	Advised,
	DependencyKind,
	Diagnostic,
	Log,
	Severity,
	Summary,
	decoded,
	diagnostics,
)
from nightly_report.issue import RUN, Clean, Failing, Reported, verdict

FIXTURES: Final = Path(__file__).parent / "fixtures"


def captured(name: str) -> bytes:
	return (FIXTURES / name).read_bytes()


def test_a_clean_run_is_one_summary_with_no_errors() -> None:
	match decoded(captured("deny_clean.jsonl")):
		case (Summary(fields=fields),):
			assert fields.advisories.errors == 0
		case other:
			pytest.fail(f"expected one summary, got {other}")


def test_a_vulnerable_dependency_decodes_to_its_advisory() -> None:
	lines = decoded(captured("deny_vulnerability.jsonl"))
	assert [type(line) for line in lines] == [Log, Diagnostic, Summary]
	match diagnostics(lines):
		case (diagnostic,):
			assert diagnostic.severity is Severity.ERROR
			assert diagnostic.code == "vulnerability"
			assert diagnostic.advisory is not None
			assert (diagnostic.advisory.id, diagnostic.advisory.package) == ("RUSTSEC-2021-0003", "smallvec")
			assert diagnostic.graphs[0].krate.version == "1.6.0"
		case other:
			pytest.fail(f"expected one diagnostic, got {other}")


def test_a_dependency_edge_carries_its_kind() -> None:
	match diagnostics(decoded(captured("deny_dev_edge.jsonl"))):
		case (diagnostic,):
			assert diagnostic.code == "yanked"
			assert diagnostic.graphs[0].parents[0].parents[0].krate.kind is DependencyKind.DEV
		case other:
			pytest.fail(f"expected one diagnostic, got {other}")


INDEX_CACHE_LOAD_FAILURE_BUILT_FROM_CARGO_DENY_SOURCE: Final = (
	b'{"fields":{"code":"index-cache-load-failure","graphs":[],"message":"failed to load index cache",'
	b'"notes":["unable to find cargo home directory: no HOME"],"severity":"error"},"type":"diagnostic"}'
)


def test_a_diagnostic_without_labels_decodes_as_cargo_deny_writes_it() -> None:
	match diagnostics(decoded(INDEX_CACHE_LOAD_FAILURE_BUILT_FROM_CARGO_DENY_SOURCE)):
		case (diagnostic,):
			assert (diagnostic.code, diagnostic.labels, diagnostic.notes) == (
				"index-cache-load-failure",
				(),
				("unable to find cargo home directory: no HOME",),
			)
		case other:
			pytest.fail(f"expected one diagnostic, got {other}")


def test_a_failing_advisories_job_names_the_advisory_in_the_issue() -> None:
	advised = Advised(
		argv=("cargo", "deny"), returncode=1, lines=decoded(captured("deny_vulnerability.jsonl"))
	)
	match verdict((Reported("advisories_root", advised),), RUN):
		case Failing(body=body):
			assert "[RUSTSEC-2021-0003](https://github.com/servo/rust-smallvec/issues/252) `smallvec`" in body
		case Clean():
			pytest.fail("a vulnerable dependency reads as clean")


def test_a_result_round_trips_through_its_file() -> None:
	advised = Advised(argv=("cargo", "deny"), returncode=0, lines=decoded(captured("deny_clean.jsonl")))
	assert msgspec.json.decode(msgspec.json.encode(advised), type=Advised) == advised


@pytest.mark.parametrize(
	"line",
	[
		b'{"fields":{"advisories":{"errors":0,"helps":0,"notes":0,"warnings":0}},"type":"unknown"}',
		b'{"fields":{"level":"WARN","message":"m","timestamp":"t","extra":1},"type":"log"}',
	],
)
def test_output_this_cargo_deny_never_writes_fails_loudly(line: bytes) -> None:
	with pytest.raises(msgspec.ValidationError):
		decoded(line)
