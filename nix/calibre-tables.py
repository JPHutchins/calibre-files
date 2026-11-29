# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""Dump calibre's transliteration, ISO 639 and decimal-digit tables for calibre-files-naming.

Runs in calibre's own interpreter (``calibre-debug -e calibre-tables.py <out-dir>``) from the nix build
of the pinned calibre; nothing it writes is committed. Every text field is UTF-8 hex, so the
Rust side parses lines with no escaping rules.
"""

import sys
import unicodedata
from pathlib import Path

from calibre.ebooks.unihandecode.unicodepoints import CODEPOINTS
from calibre.ebooks.unihandecode.zhcodepoints import CODEPOINTS as HANCODES
from calibre.utils.localization import _load_iso639


def hexed(text: str) -> str:
	return text.encode('utf-8').hex()


def unihandecode_lines() -> list[str]:
	return [
		f'{int(group[1:], 16) * 256 + index:x}\t{hexed(value)}\n'
		for group, values in sorted({**CODEPOINTS, **HANCODES}.items())
		for index, value in enumerate(values)
	]


def iso639_lines() -> list[str]:
	iso639 = _load_iso639()
	return (
		[f'3\t{code}\n' for code in sorted(iso639['by_3'])]
		+ [f'2\t{two}\t{three}\n' for two, three in sorted(iso639['2to3'].items())]
		+ [f'n\t{hexed(name)}\t{three}\n' for name, three in sorted(iso639['name_map'].items())]
	)


def decimal_lines() -> list[str]:
	return [
		f'{code:x}\t{unicodedata.decimal(chr(code))}\n'
		for code in range(0x80, sys.maxunicode + 1)
		if unicodedata.decimal(chr(code), None) is not None
	]


out = Path(sys.argv[-1])
out.mkdir(parents=True, exist_ok=True)
(out / 'unihandecode.tsv').write_text(''.join(unihandecode_lines()), encoding='ascii')
(out / 'iso639.tsv').write_text(''.join(iso639_lines()), encoding='ascii')
(out / 'decimal.tsv').write_text(''.join(decimal_lines()), encoding='ascii')
