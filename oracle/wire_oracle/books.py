# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""Deterministic EPUB 3 test books, our own work, so no third-party book ever enters a fixture."""

import hashlib
import io
import zipfile
from pathlib import Path
from typing import Annotated, Final, NamedTuple
from xml.sax.saxutils import escape, quoteattr

from cyclopts import App, Parameter


class BookSpec(NamedTuple):
	slug: str
	title: str
	authors: tuple[str, ...]
	series: str | None
	series_index: float | None
	identifier: str


PLAIN: Final = BookSpec(
	"plain", "Plain Oracle Book", ("Ada Author",), None, None, "urn:uuid:6f0c1b9e-6a51-4c8e-9a51-000000000001"
)
RICH: Final = BookSpec(
	"rich",
	"Ünïcødé Bøøk — 測試",
	("Zoë Ångström", "José Núñez", "李小龍"),
	"Oracle Séries",
	2.5,
	"urn:uuid:6f0c1b9e-6a51-4c8e-9a51-000000000002",
)
BOOKS: Final = {book.slug: book for book in (PLAIN, RICH)}

CONTAINER: Final = (
	'<?xml version="1.0" encoding="utf-8"?>\n'
	'<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">'
	'<rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>'
	"</rootfiles></container>\n"
)


def opf(book: BookSpec) -> str:
	return (
		'<?xml version="1.0" encoding="utf-8"?>\n'
		'<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">'
		'<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">'
		f'<dc:identifier id="id">{escape(book.identifier)}</dc:identifier>'
		f"<dc:title>{escape(book.title)}</dc:title>"
		+ "".join(f"<dc:creator>{escape(author)}</dc:creator>" for author in book.authors)
		+ "<dc:language>en</dc:language>"
		'<meta property="dcterms:modified">2026-01-01T00:00:00Z</meta>'
		+ (
			""
			if book.series is None
			else f'<meta name="calibre:series" content={quoteattr(book.series)}/>'
			f'<meta name="calibre:series_index" content="{book.series_index}"/>'
		)
		+ "</metadata>"
		'<manifest><item id="text" href="text.xhtml" media-type="application/xhtml+xml" properties="nav"/>'
		'</manifest><spine><itemref idref="text"/></spine></package>\n'
	)


def text(book: BookSpec) -> str:
	return (
		'<?xml version="1.0" encoding="utf-8"?>\n'
		'<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">'
		f"<head><title>{escape(book.title)}</title></head><body>"
		'<nav epub:type="toc"><ol><li><a href="text.xhtml">Text</a></li></ol></nav>'
		f"<h1>{escape(book.title)}</h1><p>{escape(', '.join(book.authors))}</p></body></html>\n"
	)


def epub(book: BookSpec) -> bytes:
	"""Every entry is STORED with a fixed date, so the bytes depend on nothing but `book`.

	>>> hashlib.sha256(epub(PLAIN)).hexdigest()
	'16f0b009d6483ad1251a6741e45b23b7cdf48def3eb489ef8887393475b37a88'
	>>> hashlib.sha256(epub(RICH)).hexdigest()
	'51f93d3425ed3ca3391ebdd0dae31a92fa091d53a8174c2edf24006b114c6a5e'
	"""
	buffer = io.BytesIO()
	with zipfile.ZipFile(buffer, "w", zipfile.ZIP_STORED) as archive:
		for name, data in (
			("mimetype", "application/epub+zip"),
			("META-INF/container.xml", CONTAINER),
			("OEBPS/content.opf", opf(book)),
			("OEBPS/text.xhtml", text(book)),
		):
			archive.writestr(zipfile.ZipInfo(name, date_time=(2026, 1, 1, 0, 0, 0)), data.encode())
	return buffer.getvalue()


def write(book: BookSpec, directory: Path) -> Path:
	path = directory / f"{book.slug}.epub"
	path.write_bytes(epub(book))
	return path


app: Final = App()


@app.default
def main(directory: Annotated[Path, Parameter(help="where the EPUBs are written")]) -> None:
	directory.mkdir(parents=True, exist_ok=True)
	for book in BOOKS.values():
		print(write(book, directory), hashlib.sha256(epub(book)).hexdigest())


if __name__ == "__main__":
	app()
