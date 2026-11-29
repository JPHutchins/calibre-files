# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""Every probe by name, grouped by what runs alongside it safely."""

from functools import partial
from typing import TYPE_CHECKING, Final

from wire_oracle.books import PLAIN, RICH
from wire_oracle.link_probes import (
	discovered_by_name,
	discovery_without_client_string,
	held_link,
	pushed,
	stale_reply_on_reconnect,
)
from wire_oracle.plan import Hold
from wire_oracle.probe_set import (
	NEW_CALIBRE,
	OLD_CALIBRE,
	books_on_device,
	eject_with_book,
	free_space_with_book,
	handshake_window,
	minimal,
	next_book_with_bytes,
	no_send_ok,
	password,
	refusal_lpath,
	refusal_metadata,
	search_title_and_authors_only,
	search_without,
	skip_set_device_info,
)
from wire_oracle.subsets import KeptField

if TYPE_CHECKING:
	from wire_oracle.observe import Probe

KEEPALIVE_EVERY_S: Final = 5.0

SCRIPTED_PROBES: Final[frozendict[str, Probe]] = frozendict(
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
		("push_one_book", partial(pushed, books=(PLAIN,))),
		("push_two_books", partial(pushed, books=(PLAIN, RICH))),
		("stale_reply_on_reconnect", stale_reply_on_reconnect),
	)
)
DISCOVERY_PROBES: Final[frozendict[str, Probe]] = frozendict(
	(
		("discovered_by_name", discovered_by_name),
		("discovery_without_client_string", discovery_without_client_string),
	)
)
HELD_PROBES: Final[frozendict[str, Probe]] = frozendict(
	(
		*(
			(f"held_idle_{seconds}s", partial(held_link, how=Hold(float(seconds))))
			for seconds in (30, 120, 330)
		),
		(
			"held_with_keepalives_330s",
			partial(held_link, how=Hold(330.0, keepalive_every_s=KEEPALIVE_EVERY_S)),
		),
	)
)
PROBES: Final = frozendict((*SCRIPTED_PROBES.items(), *DISCOVERY_PROBES.items(), *HELD_PROBES.items()))
