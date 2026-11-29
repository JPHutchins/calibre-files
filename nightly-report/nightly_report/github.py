# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""The rolling issue on GitHub, through `gh api` and REST: a failing run updates the open one or opens
it, and leaves a comment naming the run; a clean run on the default branch closes every open one.
"""

import subprocess
from typing import Final, NamedTuple
lazy from pathlib import Path

import msgspec


class PullRequest(msgspec.Struct, frozen=True):
	pass


class Issue(msgspec.Struct, frozen=True):
	"""An issue as GitHub's REST API lists it, which lists pull requests too: typed for the fields used,
	ignoring the rest of an object that changes outside our pins.
	"""

	number: int
	html_url: str
	pull_request: PullRequest | None = None


class Repository(msgspec.Struct, frozen=True):
	default_branch: str


ISSUE: Final = msgspec.json.Decoder(Issue)


class Update(NamedTuple):
	number: int


class Open(NamedTuple):
	pass


type Target = Update | Open


def failing(repository: str, label: str, title: str, body: Path, run_url: str) -> Issue:
	return commented(repository, posted(repository, label, title, body), f"Failing run: {run_url}")


def posted(repository: str, label: str, title: str, body: Path) -> Issue:
	match target(listed(repository, label)):
		case Update(number=number):
			return ISSUE.decode(
				gh(
					"-X",
					"PATCH",
					f"repos/{repository}/issues/{number}",
					"-f",
					f"title={title}",
					"-F",
					f"body=@{body}",
				)
			)
		case Open():
			return ISSUE.decode(
				gh(
					f"repos/{repository}/issues",
					"-f",
					f"title={title}",
					"-F",
					f"body=@{body}",
					"-f",
					f"labels[]={label}",
				)
			)


def commented(repository: str, issue: Issue, text: str) -> Issue:
	gh(f"repos/{repository}/issues/{issue.number}/comments", "-F", "body=@-", stdin=text.encode())
	return issue


def clean(repository: str, label: str, ref: str, run_url: str) -> tuple[Issue, ...]:
	return (
		tuple(
			commented(repository, closed(repository, issue), f"Closed by the clean run {run_url}.")
			for issue in issues(listed(repository, label))
		)
		if closes(ref, msgspec.json.decode(gh(f"repos/{repository}"), type=Repository))
		else ()
	)


def closes(ref: str, repository: Repository) -> bool:
	"""Only a clean run on the default branch closes the issue; a clean branch run leaves it open.

	>>> closes("refs/heads/main", Repository("main")), closes("refs/heads/topic", Repository("main"))
	(True, False)
	>>> closes("refs/pull/1/merge", Repository("main")), closes("main", Repository("main"))
	(False, False)
	"""
	return ref == f"refs/heads/{repository.default_branch}"


def closed(repository: str, issue: Issue) -> Issue:
	return ISSUE.decode(
		gh(
			"-X",
			"PATCH",
			f"repos/{repository}/issues/{issue.number}",
			"-f",
			"state=closed",
			"-f",
			"state_reason=completed",
		)
	)


def target(listed: tuple[Issue, ...]) -> Target:
	"""
	>>> pr = Issue(3, "u", PullRequest())
	>>> target((pr, Issue(5, "u"), Issue(7, "u")))
	Update(number=5)
	>>> target((pr,))
	Open()
	"""
	return next((Update(issue.number) for issue in issues(listed)), Open())


def issues(listed: tuple[Issue, ...]) -> tuple[Issue, ...]:
	"""
	>>> [issue.number for issue in issues((Issue(3, "u", PullRequest()), Issue(5, "u")))]
	[5]
	"""
	return tuple(issue for issue in listed if issue.pull_request is None)


def listed(repository: str, label: str) -> tuple[Issue, ...]:
	return lines(
		gh(
			"-X",
			"GET",
			f"repos/{repository}/issues",
			"--paginate",
			"--jq",
			".[]",
			"-f",
			"per_page=100",
			"-f",
			f"labels={label}",
			"-f",
			"state=open",
		)
	)


def lines(output: bytes) -> tuple[Issue, ...]:
	r"""Every page's issues, one JSON object per line.

	>>> [issue.number for issue in lines(b'{"number":5,"html_url":"u"}\n{"number":7,"html_url":"u"}\n')]
	[5, 7]
	>>> lines(b"")
	()
	"""
	return tuple(ISSUE.decode(line) for line in output.splitlines())


def gh(*arguments: str, stdin: bytes = b"") -> bytes:
	return subprocess.run(("gh", "api", *arguments), input=stdin, stdout=subprocess.PIPE, check=True).stdout
