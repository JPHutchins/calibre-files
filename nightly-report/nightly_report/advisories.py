# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""`cargo deny --format json check advisories`: the JSON lines it writes to stderr, decoded strictly."""

from enum import StrEnum

import msgspec
from msgspec import field

from nightly_report.model import Model


class Severity(StrEnum):
	ERROR = "error"
	WARNING = "warning"
	NOTE = "note"
	HELP = "help"


class Advisory(Model, frozen=True):
	id: str
	package: str
	title: str
	description: str
	date: str
	aliases: tuple[str, ...]
	categories: tuple[str, ...]
	keywords: tuple[str, ...]
	collection: str
	cvss: str | None
	informational: str | None
	license: str
	references: tuple[str, ...]
	related: tuple[str, ...]
	source: str | None
	url: str | None
	withdrawn: str | None
	expect_deleted: bool = field(name="expect-deleted")


class DependencyKind(StrEnum):
	DEV = "dev"
	BUILD = "build"


class Krate(Model, frozen=True):
	name: str
	version: str
	kind: DependencyKind | None = None


class Graph(Model, frozen=True):
	krate: Krate = field(name="Krate")
	parents: tuple[Graph, ...] = ()
	repeat: bool = False


class Label(Model, frozen=True):
	line: int
	column: int
	message: str
	span: str


class DiagnosticFields(Model, frozen=True):
	severity: Severity
	code: str
	message: str
	graphs: tuple[Graph, ...]
	labels: tuple[Label, ...] = ()
	notes: tuple[str, ...] = ()
	advisory: Advisory | None = None


class Counts(Model, frozen=True):
	errors: int
	warnings: int
	notes: int
	helps: int


class SummaryFields(Model, frozen=True):
	advisories: Counts


class LogFields(Model, frozen=True):
	level: str
	message: str
	timestamp: str


class Line(Model, frozen=True, tag_field="type"):
	pass


class Diagnostic(Line, frozen=True, tag="diagnostic"):
	fields: DiagnosticFields


class Summary(Line, frozen=True, tag="summary"):
	fields: SummaryFields


class Log(Line, frozen=True, tag="log"):
	fields: LogFields


type Lines = tuple[Diagnostic | Summary | Log, ...]

LINE = msgspec.json.Decoder(Diagnostic | Summary | Log)


def decoded(stderr: bytes) -> Lines:
	r"""Every line, strictly: a field or line type this cargo-deny doesn't write fails loudly.

	>>> decoded(b'{"fields":{"advisories":{"errors":0,"helps":0,"notes":0,"warnings":0}},"type":"summary"}\n')
	(Summary(fields=SummaryFields(advisories=Counts(errors=0, warnings=0, notes=0, helps=0))),)
	>>> decoded(b'{"fields":{"advisories":{"errors":0,"helps":0,"notes":0,"warnings":0,"x":1}},"type":"summary"}')
	Traceback (most recent call last):
	msgspec.ValidationError: Object contains unknown field `x` - at `$.fields.advisories`
	"""
	return tuple(LINE.decode(line) for line in stderr.splitlines() if line.strip())


def diagnostics(lines: Lines) -> tuple[DiagnosticFields, ...]:
	return tuple(line.fields for line in lines if isinstance(line, Diagnostic))


class Advised(Model, frozen=True, tag="advisories", tag_field="job"):
	"""One `cargo deny check advisories` run: it fails on an error-level advisory, warnings alone pass."""

	argv: tuple[str, ...]
	returncode: int
	lines: tuple[Diagnostic | Summary | Log, ...]

	@property
	def passed(self) -> bool:
		return self.returncode == 0
