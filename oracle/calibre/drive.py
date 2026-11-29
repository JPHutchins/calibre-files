# SPDX-License-Identifier: GPL-3.0-only
# SPDX-FileCopyrightText: 2008 Kovid Goyal <kovid at kovidgoyal.net>
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""Drive calibre's wireless driver headless, in the order calibre's GUI calls it (`gui2/device.py`).

Run as `calibre-debug -e drive.py -- <arguments.json>`; it writes the result JSON the arguments name.
"""

import json
import os
import sys
import time
from contextlib import suppress
from pathlib import Path
from typing import TYPE_CHECKING, Final

from calibre.customize.ui import device_plugins
from calibre.devices.smart_device_app.driver import SMART_DEVICE_APP
from calibre.ebooks.metadata.meta import set_metadata
from calibre.gui2 import ensure_app
from calibre.library import db as open_library
from calibre.library.save_to_disk import find_plugboard
from calibre.ptempfile import PersistentTemporaryFile
from calibre.utils.config import device_prefs
from calibre.utils.filenames import ascii_filename
from calibre.utils.img import scale_image

if TYPE_CHECKING:
	from calibre.db.cache import Cache
	from calibre.devices.interface import BookList
	from calibre.ebooks.metadata.book.base import Metadata

SLEEP_TIME_S: Final = 2
CONNECT_TIMEOUT_S: Final = 60


def main(arguments_path: str) -> None:
	arguments = json.loads(Path(arguments_path).read_text(encoding="utf-8"))
	ensure_app()
	library = open_library(arguments["library"]).new_api
	device = next(plugin for plugin in device_plugins() if isinstance(plugin, SMART_DEVICE_APP))
	device.set_option("use_fixed_port", True)
	device.set_option("port_number", str(arguments["port"]))
	device.set_option("password", arguments["password"] or "")
	device.set_option("autostart", True)
	device.startup()
	if (failure := device.start_plugin()) is not None:
		sys.exit(f"drive.py: start_plugin failed: {failure}")
	print("drive: listening", flush=True)
	connect(device, library)
	booklists = after_connect(device, library, arguments["library"])
	device.detect_managed_devices([])
	locations = sync_to_device(device, library, booklists)
	device.eject()
	device.stop_plugin()
	with Path(arguments["result"]).open("w", encoding="utf-8") as result:
		json.dump({"locations": [[lpath, size] for lpath, size in locations]}, result)


def connect(device: SMART_DEVICE_APP, library: Cache) -> None:
	"""`DeviceManager.detect_device`, unmanaged-device path: probe until a client connects, then `open`."""
	deadline = time.monotonic() + CONNECT_TIMEOUT_S
	while (detected := device.detect_managed_devices([])) is None:
		if time.monotonic() > deadline:
			sys.exit("drive.py: no client connected")
		time.sleep(SLEEP_TIME_S / 20)
	device.open(detected, library.library_id)
	device.set_progress_reporter(ignore_progress)
	with suppress(NotImplementedError):
		device.get_device_uid()
	device.specialize_global_preferences(device_prefs)


def ignore_progress(percent: float, message: str = "") -> None:
	"""`DeviceJob.report_progress`, which the GUI hands the driver before each job; nothing displays it."""


def after_connect(
	device: SMART_DEVICE_APP, library: Cache, library_path: str
) -> tuple[BookList, BookList, BookList]:
	"""`device_detected` → `_get_device_information`, then `info_read` → library info and `_books`."""
	device.get_device_information(end_session=False)
	device.card_prefix(end_session=False)
	device.free_space()
	device.set_library_info(Path(library_path).name, library.library_id, library.field_metadata)
	return (
		device.books(oncard=None, end_session=False),
		device.books(oncard="carda"),
		device.books(oncard="cardb"),
	)


def sync_to_device(
	device: SMART_DEVICE_APP, library: Cache, booklists: tuple[BookList, BookList, BookList]
) -> list[tuple[str, int]]:
	"""`sync_to_device` → `_upload_books` → `books_uploaded` → `upload_booklists`, for every library book."""
	ids = sorted(library.all_book_ids())
	files = [temporary_format(library, book_id) for book_id in ids]
	metadata = [with_thumbnail(device, library.get_metadata(book_id, get_cover=True)) for book_id in ids]
	names = [
		f"{ascii_filename(mi.title + ' - ' + mi.format_authors())}_{book_id}{Path(path).suffix}"
		for book_id, mi, path in zip(ids, metadata, files, strict=True)
	]
	device.set_plugboards(library.pref("plugboards", {}), find_plugboard)
	for path, mi in zip(files, metadata, strict=True):
		with Path(path).open("r+b") as stream:
			set_metadata(stream, mi, stream_type="epub")
	locations = device.upload_books(files, names, on_card=None, end_session=False, metadata=metadata)
	device.add_books_to_metadata(locations, metadata, booklists)
	device.sync_booklists(booklists, end_session=False)
	device.card_prefix(end_session=False)
	device.free_space()
	return locations


def temporary_format(library: Cache, book_id: int) -> str:
	"""`get_preferred_formats_from_ids`: a `caltmpfmt.` copy of the book's EPUB."""
	copy = PersistentTemporaryFile(suffix="caltmpfmt.epub")
	library.copy_format_to(book_id, "EPUB", copy)
	copy.close()
	return copy.name


def with_thumbnail(device: SMART_DEVICE_APP, mi: Metadata) -> Metadata:
	"""`update_thumbnail` → `cover_to_thumbnail`, for a driver without `THUMBNAIL_WIDTH`."""
	if mi.cover and os.access(mi.cover, os.R_OK):
		with Path(mi.cover).open("rb") as cover:
			mi.thumbnail = scale_image(
				cover.read(),
				device.THUMBNAIL_HEIGHT,
				device.THUMBNAIL_HEIGHT,
				compression_quality=device.THUMBNAIL_COMPRESSION_QUALITY,
			)
	return mi


if __name__ == "__main__":
	main(sys.argv[-1])
