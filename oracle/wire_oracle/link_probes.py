# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""How KOReader finds a server and keeps or drops its link: discovery, the push-only session, holds and reconnects."""

from functools import partial
from typing import TYPE_CHECKING, Final

from wire_oracle.books import PLAIN
from wire_oracle.koreader import KoreaderConfig
from wire_oracle.observe import Check, Observed, ProbeResult, observe, result
from wire_oracle.plan import Held, Hold, Plan, Tail, close_with_reply_owed, run_plan, stale_reply_then_eject
from wire_oracle.probe_set import LUA_RE_NIL, OK, in_inbox, listed, received, sent
from wire_oracle.udp import KOREADER_PORT, announce, bare

if TYPE_CHECKING:
	from pathlib import Path

	from wire_oracle.books import BookSpec
	from wire_oracle.fixture import Variant

NO_ACTIVITY_S: Final = 300.0
SERVER_NAME: Final = "calibre-files"
NO_CONTENT_SERVER: Final = "0"


def hello_checks(observed: Observed) -> tuple[Check, ...]:
	return (
		Check(
			name="koreader_said_hello",
			expected=True,
			observed=observed.hello is not None and observed.hello.data == b"hello",
		),
		Check(
			name="from_koreader_port",
			expected=True,
			observed=observed.hello is not None and observed.hello.source_port == KOREADER_PORT,
		),
	)


async def discovered_by_name(name: str, variant: Variant, workdir: Path) -> ProbeResult:
	"""Discovery answered with a fixed server name in place of calibre's hostname, then the minimal session."""
	book = sent(PLAIN, "plain.epub")
	observed = await observe(
		name,
		KoreaderConfig(variant, 0),
		workdir,
		[partial(run_plan, Plan((book,), tail=Tail.FREE_SPACE))],
		partial(announce, SERVER_NAME, NO_CONTENT_SERVER),
	)
	return result(
		name,
		variant,
		observed,
		(
			*hello_checks(observed),
			Check(
				name="koreader_logged_discovered", expected=True, observed=observed.run.logged("(discovered)")
			),
			*received("book", observed.run, book),
		),
	)


async def discovery_without_client_string(name: str, variant: Variant, workdir: Path) -> ProbeResult:
	"""Discovery answered with only the name and ports; KOReader's pattern needs calibre's client string."""
	observed = await observe(
		name, KoreaderConfig(variant, 0), workdir, [], partial(bare, SERVER_NAME, NO_CONTENT_SERVER)
	)
	return result(
		name,
		variant,
		observed,
		(
			*hello_checks(observed),
			Check(
				name="could_not_discover_shown",
				expected=True,
				observed=observed.run.logged("Couldn't discover a calibre instance"),
			),
			Check(name="koreader_connected", expected=False, observed=observed.unscripted_connections > 0),
		),
	)


async def pushed(name: str, variant: Variant, workdir: Path, books: tuple[BookSpec, ...]) -> ProbeResult:
	"""The push-only session: handshake, each SEND_BOOK after the previous bytes, FREE_SPACE with the last, eject."""
	sending = tuple(sent(book, f"{book.slug}.epub") for book in books)
	observed = await observe(
		name,
		KoreaderConfig(variant, 0),
		workdir,
		[partial(run_plan, Plan(sending, set_device_info=False, coalesce_books=True, tail=Tail.FREE_SPACE))],
	)
	return result(
		name,
		variant,
		observed,
		(
			*(
				check
				for index, book in enumerate(sending)
				for check in (
					Check(
						name=f"book_{index}_in_inbox", expected=True, observed=in_inbox(observed.run, book)
					),
					Check(
						name=f"book_{index}_in_metadata_calibre",
						expected=True,
						observed=listed(observed.run, book.lpath),
					),
				)
			),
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
			Check(
				name="disconnected_by_calibre_logged",
				expected=True,
				observed=observed.run.logged("disconnected by calibre"),
			),
		),
	)


async def stale_reply_on_reconnect(name: str, variant: Variant, workdir: Path) -> ProbeResult:
	"""The server closes while KOReader owes a reply: KOReader reconnects at once and opens with that reply."""
	observed = await observe(
		name, KoreaderConfig(variant, 0), workdir, [close_with_reply_owed, stale_reply_then_eject]
	)
	return result(
		name,
		variant,
		observed,
		(
			Check(name="reconnected", expected=True, observed=len(observed.sessions) == 2),
			Check(
				name="stale_reply_opens_reconnection",
				expected=True,
				observed=any(outcome.stale_reply == OK for outcome in observed.outcomes),
			),
			Check(
				name="eject_answered_on_reconnection",
				expected=True,
				observed=any(outcome.eject == OK for outcome in observed.outcomes),
			),
		),
	)


async def held_link(name: str, variant: Variant, workdir: Path, how: Hold) -> ProbeResult:
	"""The link held after GET_DEVICE_INFORMATION, as while a user confirms the device; then one book."""
	book = sent(PLAIN, "plain.epub")
	observed = await observe(
		name,
		KoreaderConfig(variant, 0, timeout_s=how.seconds + 90.0),
		workdir,
		[partial(run_plan, Plan((book,), tail=Tail.FREE_SPACE, hold=how))],
	)
	gives_up = how.keepalive_every_s is None and how.seconds >= NO_ACTIVITY_S
	return result(
		name,
		variant,
		observed,
		(
			Check(
				name="closed_by_koreader_while_held",
				expected=gives_up,
				observed=any(outcome.held is Held.CLOSED for outcome in observed.outcomes),
			),
			Check(
				name="no_activity_logged",
				expected=gives_up,
				observed=observed.run.logged("calibre: no activity"),
			),
			Check(
				name="keepalives_all_answered",
				expected=True,
				observed=any(outcome.keepalives_answered == how.keepalives for outcome in observed.outcomes),
			),
			Check(name="book_in_inbox", expected=not gives_up, observed=in_inbox(observed.run, book)),
			Check(
				name="reconnected_unprompted", expected=False, observed=observed.unscripted_connections > 0
			),
		),
	)
