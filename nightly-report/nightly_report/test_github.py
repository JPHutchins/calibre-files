# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
import subprocess
from typing import NamedTuple

import pytest

from nightly_report import github

LISTED = (
	b'{"number":3,"html_url":"u3","pull_request":{"url":null,"merged_at":null}}\n'
	b'{"number":5,"html_url":"u5"}\n'
	b'{"number":7,"html_url":"u7"}\n'
)


class GitHub(NamedTuple):
	"""`gh api` at the I/O boundary: records each call, and refuses a PATCH to `refused`."""

	calls: list[tuple[str, ...]]
	refused: str = ""

	def __call__(self, *arguments: str, stdin: bytes = b"") -> bytes:
		self.calls.append(arguments)
		match request(arguments):
			case ("GET", "repos/o/r"):
				return b'{"default_branch":"main"}'
			case ("GET", _):
				return LISTED
			case ("PATCH", endpoint) if endpoint == self.refused:
				raise subprocess.CalledProcessError(1, ("gh", "api", *arguments))
			case ("PATCH", endpoint):
				return b'{"number":%s,"html_url":"u"}' % endpoint.rsplit("/", 1)[-1].encode()
			case _:
				return b"{}"

	def requests(self) -> list[tuple[str, str]]:
		return [request(call) for call in self.calls]


def request(arguments: tuple[str, ...]) -> tuple[str, str]:
	match arguments:
		case ("-X", method, endpoint, *_):
			return (method, endpoint)
		case (endpoint,):
			return ("GET", endpoint)
		case (endpoint, *_):
			return ("POST", endpoint)
		case _:
			raise ValueError(arguments)


@pytest.fixture
def api(monkeypatch: pytest.MonkeyPatch) -> GitHub:
	recording = GitHub([])
	monkeypatch.setattr(github, "gh", recording)
	return recording


def test_the_listing_asks_for_every_page_and_skips_pull_requests(api: GitHub) -> None:
	assert [issue.number for issue in github.issues(github.listed("o/r", "nightly"))] == [5, 7]
	assert "--paginate" in api.calls[0]


def test_a_clean_run_on_the_default_branch_closes_each_issue_then_comments(api: GitHub) -> None:
	assert [issue.number for issue in github.clean("o/r", "nightly", "refs/heads/main", "run")] == [5, 7]
	assert api.requests() == [
		("GET", "repos/o/r"),
		("GET", "repos/o/r/issues"),
		("PATCH", "repos/o/r/issues/5"),
		("POST", "repos/o/r/issues/5/comments"),
		("PATCH", "repos/o/r/issues/7"),
		("POST", "repos/o/r/issues/7/comments"),
	]


def test_a_refused_close_leaves_no_comment(monkeypatch: pytest.MonkeyPatch) -> None:
	api = GitHub([], refused="repos/o/r/issues/5")
	monkeypatch.setattr(github, "gh", api)
	with pytest.raises(subprocess.CalledProcessError):
		github.clean("o/r", "nightly", "refs/heads/main", "run")
	assert ("POST", "repos/o/r/issues/5/comments") not in api.requests()


def test_a_clean_branch_run_touches_no_issue(api: GitHub) -> None:
	assert github.clean("o/r", "nightly", "refs/heads/topic", "run") == ()
	assert api.requests() == [("GET", "repos/o/r")]
