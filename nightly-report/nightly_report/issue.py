# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""The rolling nightly issue: a verdict over every job the run discovered, and the body of a failing one."""

from typing import Final, NamedTuple
lazy from pathlib import Path

import msgspec

from nightly_report import layout
from nightly_report.advisories import Advised, diagnostics
from nightly_report.fuzz import Corpus, Fuzzed, Kind

BODY_LIMIT: Final = 60000
POLICY: Final = (
	"Fix each finding in the slice that owns the code, with a **named regression test built from the "
	"minimized input** (the job artifact's `minimized`, else the raw input), never a stored seed or corpus "
	"entry. The next clean run on the default branch closes this issue."
)
RESULT: Final = msgspec.json.Decoder(Fuzzed | Advised)

type Result = Fuzzed | Advised


class Run(NamedTuple):
	repository_url: str
	run_id: str
	sha: str
	ref: str

	@property
	def url(self) -> str:
		return f"{self.repository_url}/actions/runs/{self.run_id}"


class Reported(NamedTuple):
	job: str
	result: Result


class Missing(NamedTuple):
	job: str


class Unreadable(NamedTuple):
	job: str
	reason: str


type Job = Reported | Missing | Unreadable


class Clean(NamedTuple):
	pass


class Failing(NamedTuple):
	jobs: tuple[Job, ...]
	run: Run

	@property
	def title(self) -> str:
		"""
		>>> Failing((Missing("advisories_root"),), RUN).title
		'Nightly run failed on main: advisories_root (0123456)'
		"""
		return (
			f"Nightly run failed on {self.run.ref}: "
			f"{', '.join(job.job for job in self.jobs if not passed(job)) or 'no jobs ran'} ({self.run.sha[:7]})"
		)

	@property
	def body(self) -> str:
		return body(self.jobs, self.run)[:BODY_LIMIT]


type Verdict = Clean | Failing


def jobs(names: tuple[str, ...], reports: Path) -> tuple[Job, ...]:
	return tuple(job(name, reports / name / layout.RESULT) for name in names)


def job(name: str, path: Path) -> Job:
	"""
	>>> import tempfile
	>>> from nightly_report.fuzz import FUZZED
	>>> with tempfile.TemporaryDirectory() as tmp:
	...     _ = (Path(tmp) / "good").write_bytes(msgspec.json.encode(FUZZED))
	...     _ = (Path(tmp) / "cut").write_text('{"job":"fuzz"')
	...     [type(job("x", Path(tmp) / name)).__name__ for name in ("good", "cut", "absent")]
	['Reported', 'Unreadable', 'Missing']
	"""
	if not path.is_file():
		return Missing(name)
	try:
		return Reported(name, RESULT.decode(path.read_bytes()))
	except msgspec.DecodeError as error:
		return Unreadable(name, str(error)[:200])


def verdict(jobs: tuple[Job, ...], run: Run) -> Verdict:
	"""
	>>> from nightly_report.fuzz import FUZZED, CRASHED
	>>> verdict((Reported("fuzz_nightly-lpath", FUZZED),), RUN)
	Clean()
	>>> verdict((), RUN).title
	'Nightly run failed on main: no jobs ran (0123456)'
	>>> verdict((Reported("fuzz_nightly-lpath", CRASHED),), RUN).title
	'Nightly run failed on main: fuzz_nightly-lpath (0123456)'
	"""
	return Clean() if jobs and all(map(passed, jobs)) else Failing(jobs, run)


def passed(job: Job) -> bool:
	match job:
		case Reported(result=result):
			return result.passed
		case Missing() | Unreadable():
			return False


def body(jobs: tuple[Job, ...], run: Run) -> str:
	"""
	>>> from nightly_report.fuzz import FUZZED, CRASHED
	>>> print(body((Reported("fuzz_nightly-lpath", CRASHED), Reported("fuzz_nightly-epub", FUZZED), Missing("advisories_root")), RUN))
	Nightly run [42](https://github.com/o/r/actions/runs/42) on `main` at [`0123456`](https://github.com/o/r/commit/0123456789abcdef) failed.
	<BLANKLINE>
	Fix each finding in the slice that owns the code, with a **named regression test built from the minimized input** (the job artifact's `minimized`, else the raw input), never a stored seed or corpus entry. The next clean run on the default branch closes this issue.
	<BLANKLINE>
	| job | result | details |
	|---|---|---|
	| fuzz_nightly-lpath | ❌ failed | 900 s; corpus restored 10 files, 400 B → fuzzed 40 files, 1600 B → minimized 30 files, 1200 B; 1 finding |
	| fuzz_nightly-epub | ✅ passed | 900 s; corpus restored 10 files, 400 B → fuzzed 40 files, 1600 B → minimized 30 files, 1200 B |
	| advisories_root | ⚠️ no result | the job's log, in the run |
	<BLANKLINE>
	Artifacts, with each fuzz job's raw `fuzz.log`: [the run's artifacts](https://github.com/o/r/actions/runs/42#artifacts)
	<BLANKLINE>
	### fuzz_nightly-lpath
	<BLANKLINE>
	| input | kind | bytes | first bytes, hex |
	|---|---|---|---|
	| `crash-9264` | crash | 2 | `2141` |
	| `minimized` | minimized | 1 | `21` |
	<BLANKLINE>
	Reproduce with the input from the artifact: `nix develop -c camas fuzz.reproduce --TARGET=lpath --INPUT=<absolute path to crash-9264>`
	<BLANKLINE>
	"""
	return (
		f"Nightly run [{run.run_id}]({run.url}) on `{run.ref}` at [`{run.sha[:7]}`]"
		f"({run.repository_url}/commit/{run.sha}) failed.\n\n{POLICY}\n\n"
		"| job | result | details |\n|---|---|---|\n"
		+ "".join(map(row, jobs))
		+ f"\nArtifacts, with each fuzz job's raw `fuzz.log`: [the run's artifacts]({run.url}#artifacts)\n"
		+ "".join(
			details(job.job, job.result)
			for job in jobs
			if isinstance(job, Reported) and not job.result.passed
		)
	)


def row(job: Job) -> str:
	match job:
		case Reported(job=name, result=result):
			return f"| {name} | {'✅ passed' if result.passed else '❌ failed'} | {summary(result)} |\n"
		case Missing(job=name):
			return f"| {name} | ⚠️ no result | the job's log, in the run |\n"
		case Unreadable(job=name, reason=reason):
			return f"| {name} | ⚠️ unreadable result: {cell(reason)} | the job's log, in the run |\n"


def summary(result: Result) -> str:
	"""
	>>> from nightly_report.fuzz import FUZZED
	>>> from msgspec.structs import replace
	>>> summary(replace(FUZZED, returncode=None, corpus=()))
	'900 s; the fuzzer never ran'
	"""
	match result:
		case Fuzzed(seconds=seconds, returncode=None):
			return f"{seconds} s; the fuzzer never ran"
		case Fuzzed(seconds=seconds, corpus=corpus, findings=found):
			return f"{seconds} s; corpus {' → '.join(map(grown, corpus))}" + (
				f"; {len(found)} finding{'s' if len(found) > 1 else ''}" if found else ""
			)
		case Advised(argv=argv, returncode=returncode, lines=lines):
			return f"`{cell(' '.join(argv))}` exited {returncode}; {len(diagnostics(lines))} diagnostics"


def grown(corpus: Corpus) -> str:
	return f"{corpus.stage} {corpus.files} files, {corpus.bytes} B"


def details(name: str, result: Result) -> str:
	match result:
		case Fuzzed(target=target, findings=found, minimized=minimized):
			return (
				f"\n### {name}\n\n| input | kind | bytes | first bytes, hex |\n|---|---|---|---|\n"
				+ "".join(f"| `{f.name}` | {f.kind} | {f.size} | `{f.head}` |\n" for f in found)
				+ (
					f"| `{minimized.name}` | minimized | {minimized.size} | `{minimized.head}` |\n"
					if minimized
					else ""
				)
				+ "".join(
					f"\nReproduce with the input from the artifact: `nix develop -c camas fuzz.reproduce "
					f"--TARGET={target} --INPUT=<absolute path to {f.name}>`\n"
					for f in found[:1]
					if f.kind is not Kind.OTHER
				)
			)
		case Advised(lines=lines):
			return f"\n### {name}\n\n" + "".join(
				f"- **{d.severity}** `{d.code}`: "
				+ (
					f"[{d.advisory.id}]({d.advisory.url or 'https://rustsec.org/advisories/' + d.advisory.id}) "
					f"`{d.advisory.package}`: {d.advisory.title}\n"
					if d.advisory
					else f"{d.message}\n"
				)
				for d in diagnostics(lines)
			)


def cell(text: str) -> str:
	return text.replace("|", "\\|").replace("\n", " ")


RUN: Final = Run("https://github.com/o/r", "42", "0123456789abcdef", "main")
