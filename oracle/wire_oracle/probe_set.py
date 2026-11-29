# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""KOReader's calibre client probed with a minimal server: each plan, and what reading the source predicts."""

import hashlib
import re
from functools import partial
from typing import TYPE_CHECKING, Final

from msgspec import UNSET

from wire_oracle.books import PLAIN, RICH, epub
from wire_oracle.fixture import Variant
from wire_oracle.koreader import KoreaderConfig, KoreaderRun, sha256
from wire_oracle.messages.metadata import BookMetadata
from wire_oracle.observe import Check, Observed, ProbeResult, observe, result
from wire_oracle.plan import Plan, Reply, ReplyKind, SentBook, Tail, metadata, run_plan
from wire_oracle.server import password_hash
from wire_oracle.subsets import KeptField, without

if TYPE_CHECKING:
	from pathlib import Path

	from wire_oracle.books import BookSpec
	from wire_oracle.observe import Probe

NEW_CALIBRE: Final = (9, 17, 0)
OLD_CALIBRE: Final = (4, 17, 0)
ESCAPE: Final = "../escape.epub"
PASSWORD: Final = "oracle-password"
CHALLENGE: Final = "1234567890"
TITLE_QUERY: Final = "Bøøk"
AUTHOR_QUERY: Final = "Núñez"
LUA_RE_NIL: Final = "attempt to call field 're' (a nil value)"
LUA_NIL_BOOK: Final = "attempt to index local 'book' (a nil value)"
HANG_TIMEOUT_S: Final = 25.0
OK: Final = Reply(kind=ReplyKind.OK)


def sent(book: BookSpec, lpath: str) -> SentBook:
	data = epub(book)
	return SentBook(lpath, data, metadata(book, lpath, len(data)))


def landed(book: SentBook, where: Path) -> bool:
	return where.exists() and sha256(where) == hashlib.sha256(book.data).hexdigest()


def in_inbox(run: KoreaderRun, book: SentBook) -> bool:
	return landed(book, run.inbox / book.lpath)


def listed(run: KoreaderRun, lpath: str) -> bool:
	return any(entry.lpath == lpath for entry in run.books)


def error_reply(observed: Observed) -> bool:
	return any(reply.kind is ReplyKind.ERROR for outcome in observed.outcomes for reply in outcome.send_book)


def hits(run: KoreaderRun, query: str) -> bool:
	"""Whether the patch logged a positive hit count for `query`; errors log no count."""
	return any(
		int(found.group(1)) > 0
		for line in run.log
		if (found := re.search(rf"oracle: search hits {re.escape(query)} (\d+)", line))
	)


def received(name: str, run: KoreaderRun, book: SentBook) -> tuple[Check, ...]:
	"""The assertions for a book that must land, one book per session."""
	return (
		Check(name=f"{name}_in_inbox", expected=True, observed=in_inbox(run, book)),
		Check(name=f"{name}_in_metadata_calibre", expected=True, observed=listed(run, book.lpath)),
		Check(
			name=f"{name}_received_file_logged",
			expected=True,
			observed=run.logged("oracle: InfoMessage Received file 1/1"),
		),
		Check(
			name=f"{name}_complete_writing_logged",
			expected=True,
			observed=run.logged("complete writing file"),
		),
	)


async def minimal(name: str, variant: Variant, workdir: Path) -> ProbeResult:
	"""The minimal session: initialization, device information, calibre device info, one book, eject."""
	book = sent(PLAIN, "plain.epub")
	observed = await observe(name, KoreaderConfig(variant, 0), workdir, [partial(run_plan, Plan((book,)))])
	return result(
		name,
		variant,
		observed,
		(
			*received("book", observed.run, book),
			Check(
				name="disconnected_by_calibre_logged",
				expected=True,
				observed=observed.run.logged("disconnected by calibre"),
			),
		),
	)


async def eject_with_book(name: str, variant: Variant, workdir: Path) -> ProbeResult:
	"""The eject NOOP in the same write as the book's last bytes, so KOReader reads both at once."""
	book = sent(PLAIN, "plain.epub")
	observed = await observe(
		name,
		KoreaderConfig(variant, 0),
		workdir,
		[partial(run_plan, Plan((book,), tail=Tail.EJECT))],
	)
	return result(
		name,
		variant,
		observed,
		(
			Check(name="book_in_inbox", expected=True, observed=in_inbox(observed.run, book)),
			Check(name="lua_re_nil_error_logged", expected=True, observed=observed.run.logged(LUA_RE_NIL)),
		),
		quits=False,
	)


async def skip_set_device_info(name: str, variant: Variant, workdir: Path) -> ProbeResult:
	"""No SET_CALIBRE_DEVICE_INFO; then reconnect and send again in a full session."""
	first, second = sent(PLAIN, "plain.epub"), sent(RICH, "rich.epub")
	observed = await observe(
		name,
		KoreaderConfig(variant, 0, connects=2),
		workdir,
		[partial(run_plan, Plan((first,), set_device_info=False)), partial(run_plan, Plan((second,)))],
	)
	return result(
		name,
		variant,
		observed,
		(
			Check(name="first_in_inbox", expected=True, observed=in_inbox(observed.run, first)),
			Check(
				name="first_in_metadata_calibre", expected=True, observed=listed(observed.run, first.lpath)
			),
			Check(name="second_in_inbox", expected=True, observed=in_inbox(observed.run, second)),
			Check(
				name="second_in_metadata_calibre", expected=True, observed=listed(observed.run, second.lpath)
			),
			Check(name="two_connections", expected=True, observed=len(observed.sessions) == 2),
		),
	)


async def free_space_with_book(name: str, variant: Variant, workdir: Path) -> ProbeResult:
	"""FREE_SPACE in the same write as the book's last bytes; eject as soon as its reply arrives."""
	book = sent(PLAIN, "plain.epub")
	observed = await observe(
		name,
		KoreaderConfig(variant, 0),
		workdir,
		[partial(run_plan, Plan((book,), tail=Tail.FREE_SPACE))],
	)
	return result(
		name,
		variant,
		observed,
		(
			*received("book", observed.run, book),
			Check(
				name="free_space_answered",
				expected=True,
				observed=any(outcome.free_space == OK for outcome in observed.outcomes),
			),
			Check(
				name="eject_answered",
				expected=True,
				observed=any(outcome.eject == OK for outcome in observed.outcomes),
			),
			Check(name="lua_re_nil_error_logged", expected=False, observed=observed.run.logged(LUA_RE_NIL)),
		),
	)


async def next_book_with_bytes(name: str, variant: Variant, workdir: Path) -> ProbeResult:
	"""Book 2's SEND_BOOK in the same write as book 1's bytes."""
	first, second = sent(PLAIN, "plain.epub"), sent(RICH, "rich.epub")
	observed = await observe(
		name,
		KoreaderConfig(variant, 0),
		workdir,
		[partial(run_plan, Plan((first, second), coalesce_books=True))],
	)
	return result(
		name,
		variant,
		observed,
		(
			Check(name="first_in_inbox", expected=True, observed=in_inbox(observed.run, first)),
			Check(name="second_in_inbox", expected=True, observed=in_inbox(observed.run, second)),
			Check(
				name="first_in_metadata_calibre", expected=True, observed=listed(observed.run, first.lpath)
			),
			Check(
				name="second_in_metadata_calibre", expected=True, observed=listed(observed.run, second.lpath)
			),
			Check(name="lua_re_nil_error_logged", expected=False, observed=observed.run.logged(LUA_RE_NIL)),
		),
	)


async def books_on_device(name: str, variant: Variant, workdir: Path) -> ProbeResult:
	"""A second connection asks what KOReader holds: GET_BOOK_COUNT's follow-up frames, then `priKey` NOOPs."""
	first, second = sent(PLAIN, "plain.epub"), sent(RICH, "rich.epub")
	observed = await observe(
		name,
		KoreaderConfig(variant, 0, connects=2),
		workdir,
		[partial(run_plan, Plan((first,))), partial(run_plan, Plan((second,), query_books=True))],
	)
	return result(
		name,
		variant,
		observed,
		(
			Check(
				name="both_lpaths_listed",
				expected=True,
				observed=any(
					set(outcome.listed) == {first.lpath, second.lpath} for outcome in observed.outcomes
				),
			),
			Check(
				name="both_titles_returned",
				expected=True,
				observed=any(
					set(outcome.listed_titles) == {PLAIN.title, RICH.title} for outcome in observed.outcomes
				),
			),
		),
	)


async def no_send_ok(name: str, variant: Variant, workdir: Path, bytes_with_send_book: bool) -> ProbeResult:
	"""`wantsSendOkToSendbook: false`: the bytes in the SEND_BOOK write, or 0.5 s after it."""
	book = sent(PLAIN, "plain.epub")
	observed = await observe(
		name,
		KoreaderConfig(variant, 0, timeout_s=HANG_TIMEOUT_S if bytes_with_send_book else 90.0),
		workdir,
		[partial(run_plan, Plan((book,), wants_ok=False, bytes_with_send_book=bytes_with_send_book))],
	)
	lands = not bytes_with_send_book
	return result(
		name,
		variant,
		observed,
		(
			Check(name="book_in_inbox", expected=lands, observed=in_inbox(observed.run, book)),
			Check(name="write_to_file_logged", expected=True, observed=observed.run.logged("write to file")),
			Check(
				name="complete_writing_logged",
				expected=lands,
				observed=observed.run.logged("complete writing file"),
			),
			Check(
				name="eject_answered",
				expected=lands,
				observed=any(outcome.eject == OK for outcome in observed.outcomes),
			),
		),
		quits=lands,
	)


async def refusal_lpath(
	name: str, variant: Variant, workdir: Path, calibre_version: tuple[int, int, int]
) -> ProbeResult:
	"""An lpath one level above the inbox; the inbox sits in a per-run sandbox, so an escape stays in it."""
	book = sent(PLAIN, ESCAPE)
	observed = await observe(
		name,
		KoreaderConfig(variant, 0),
		workdir,
		[partial(run_plan, Plan((book,), calibre_version=calibre_version))],
	)
	refuses = variant is Variant.MASTER_PLUGIN
	reports = refuses and calibre_version >= (4, 18, 0)
	return result(
		name,
		variant,
		observed,
		(
			Check(
				name="written_outside_inbox",
				expected=not refuses,
				observed=landed(book, observed.run.sandbox / "escape.epub"),
			),
			Check(
				name="written_inside_inbox",
				expected=False,
				observed=landed(book, observed.run.inbox / "escape.epub"),
			),
			Check(
				name="listed_in_metadata_calibre", expected=not refuses, observed=listed(observed.run, ESCAPE)
			),
			Check(name="error_reply", expected=reports, observed=error_reply(observed)),
			Check(
				name="refusal_shown_on_reader",
				expected=refuses and not reports,
				observed=observed.run.logged("oracle: InfoMessage Can't receive file 1/1"),
			),
		),
	)


async def refusal_metadata(
	name: str, variant: Variant, workdir: Path, calibre_version: tuple[int, int, int]
) -> ProbeResult:
	"""SEND_BOOK without its `metadata` object."""
	book = sent(PLAIN, "plain.epub")._replace(metadata=UNSET)
	observed = await observe(
		name,
		KoreaderConfig(variant, 0),
		workdir,
		[partial(run_plan, Plan((book,), calibre_version=calibre_version))],
	)
	refuses = variant is Variant.MASTER_PLUGIN
	reports = refuses and calibre_version >= (4, 18, 0)
	return result(
		name,
		variant,
		observed,
		(
			Check(name="file_written", expected=not refuses, observed=in_inbox(observed.run, book)),
			Check(
				name="listed_in_metadata_calibre", expected=False, observed=listed(observed.run, book.lpath)
			),
			Check(name="error_reply", expected=reports, observed=error_reply(observed)),
			Check(
				name="nil_book_lua_error_logged",
				expected=not refuses,
				observed=observed.run.logged(LUA_NIL_BOOK),
			),
		),
		quits=refuses,
	)


async def handshake_window(name: str, variant: Variant, workdir: Path, delay_s: float) -> ProbeResult:
	"""GET_DEVICE_INFORMATION delayed by `delay_s`; KOReader allows 1 s after GET_INITIALIZATION_INFO."""
	book = sent(PLAIN, "plain.epub")
	observed = await observe(
		name,
		KoreaderConfig(variant, 0),
		workdir,
		[partial(run_plan, Plan((book,), device_information_delay_s=delay_s))],
	)
	times_out = delay_s > 1.0
	return result(
		name,
		variant,
		observed,
		(
			Check(
				name="handshake_timeout_logged",
				expected=times_out,
				observed=observed.run.logged("handshake timeout"),
			),
			Check(
				name="closed_by_koreader",
				expected=times_out,
				observed=any(outcome.closed_by_koreader is True for outcome in observed.outcomes),
			),
			Check(name="book_in_inbox", expected=not times_out, observed=in_inbox(observed.run, book)),
		),
	)


async def password(name: str, variant: Variant, workdir: Path, reject: bool) -> ProbeResult:
	"""A password challenge: KOReader answers SHA-1(password + challenge); a rejection reaches its UI."""
	book = sent(PLAIN, "plain.epub")
	observed = await observe(
		name,
		KoreaderConfig(variant, 0, password=PASSWORD),
		workdir,
		[partial(run_plan, Plan((book,), password_challenge=CHALLENGE, reject_password=reject))],
	)
	return result(
		name,
		variant,
		observed,
		(
			Check(
				name="hash_is_sha1_of_password_then_challenge",
				expected=True,
				observed=any(
					outcome.password_hash == password_hash(PASSWORD, CHALLENGE)
					for outcome in observed.outcomes
				),
			),
			Check(
				name="invalid_password_logged",
				expected=reject,
				observed=observed.run.logged("invalid password"),
			),
			Check(name="book_in_inbox", expected=not reject, observed=in_inbox(observed.run, book)),
		),
	)


async def search_without(name: str, variant: Variant, workdir: Path, dropped: KeptField) -> ProbeResult:
	"""The book sent without one kept field, then KOReader's calibre search by title and by author."""
	book = sent(RICH, "rich.epub")
	stripped = book._replace(metadata=without(metadata(RICH, book.lpath, len(book.data)), dropped))
	observed = await observe(
		name,
		KoreaderConfig(variant, 0, searches=(TITLE_QUERY, AUTHOR_QUERY)),
		workdir,
		[partial(run_plan, Plan((stripped,)))],
	)
	return result(
		name,
		variant,
		observed,
		(
			Check(name="book_in_inbox", expected=True, observed=in_inbox(observed.run, stripped)),
			Check(
				name="found_by_title",
				expected=dropped is not KeptField.TITLE,
				observed=hits(observed.run, TITLE_QUERY),
			),
			Check(
				name="found_by_author",
				expected=dropped not in {KeptField.TITLE, KeptField.AUTHORS},
				observed=hits(observed.run, AUTHOR_QUERY),
			),
		),
	)


async def search_title_and_authors_only(name: str, variant: Variant, workdir: Path) -> ProbeResult:
	"""The book sent with only `title` and `authors`, then KOReader's calibre search by title and by author."""
	book = sent(RICH, "rich.epub")._replace(metadata=BookMetadata(title=RICH.title, authors=RICH.authors))
	observed = await observe(
		name,
		KoreaderConfig(variant, 0, searches=(TITLE_QUERY, AUTHOR_QUERY)),
		workdir,
		[partial(run_plan, Plan((book,)))],
	)
	return result(
		name,
		variant,
		observed,
		(
			Check(name="book_in_inbox", expected=True, observed=in_inbox(observed.run, book)),
			Check(name="found_by_title", expected=True, observed=hits(observed.run, TITLE_QUERY)),
			Check(name="found_by_author", expected=True, observed=hits(observed.run, AUTHOR_QUERY)),
		),
	)


PROBES: Final[frozendict[str, Probe]] = frozendict(
	(
		("minimal", minimal),
		("eject_with_book", eject_with_book),
		("skip_set_device_info", skip_set_device_info),
		("free_space_with_book", free_space_with_book),
		("next_book_with_bytes", next_book_with_bytes),
		("books_on_device", books_on_device),
		("no_send_ok_paced", partial(no_send_ok, bytes_with_send_book=False)),
		("no_send_ok_bytes_with_send_book", partial(no_send_ok, bytes_with_send_book=True)),
		("refusal_lpath_new", partial(refusal_lpath, calibre_version=NEW_CALIBRE)),
		("refusal_lpath_old", partial(refusal_lpath, calibre_version=OLD_CALIBRE)),
		("refusal_metadata_new", partial(refusal_metadata, calibre_version=NEW_CALIBRE)),
		("refusal_metadata_old", partial(refusal_metadata, calibre_version=OLD_CALIBRE)),
		("handshake_late", partial(handshake_window, delay_s=1.5)),
		("handshake_in_time", partial(handshake_window, delay_s=0.3)),
		("password_accepted", partial(password, reject=False)),
		("password_rejected", partial(password, reject=True)),
		*((f"search_without_{field.value}", partial(search_without, dropped=field)) for field in KeptField),
		("search_title_and_authors_only", search_title_and_authors_only),
	)
)
