# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""Recordings reproduce in any environment: these run real calibre and KOReader, so only in the oracle shell."""

import asyncio
import tempfile
from typing import Final
lazy from pathlib import Path

import pytest

from wire_oracle.fixture import Variant, first_difference, fixture_path, load
from wire_oracle.sessions import execute

LONG_TEMP_DIR_CHARS: Final = 80


@pytest.mark.live
def test_session_reproduces_under_a_long_temp_dir(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
	long_temp_dir = tmp_path / ("t" * LONG_TEMP_DIR_CHARS)
	long_temp_dir.mkdir()
	monkeypatch.setattr(tempfile, "tempdir", str(long_temp_dir))
	judged = asyncio.run(execute("one_book", Variant.STABLE))
	assert len(str(long_temp_dir)) > 60
	assert judged.passed
	assert first_difference(judged.session, load(fixture_path("one_book", Variant.STABLE))) is None
