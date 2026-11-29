# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""Committed fixtures are public: none may name the recording machine, and each decodes as its model."""

from typing import Final
lazy from pathlib import Path

import pytest

from wire_oracle.discovery import load_discovery
from wire_oracle.fixture import FIXTURES, load
from wire_oracle.masks import leaks, private_strings
from wire_oracle.observe import load_probe

SESSIONS: Final = sorted((FIXTURES / "sessions").rglob("*.json"))
PROBES: Final = sorted((FIXTURES / "probes").rglob("*.json"))
DISCOVERIES: Final = sorted((FIXTURES / "discovery").glob("*.json"))


@pytest.mark.parametrize(
	"path", SESSIONS + PROBES + DISCOVERIES, ids=lambda path: str(path.relative_to(FIXTURES))
)
def test_fixture_names_nothing_private(path: Path) -> None:
	assert leaks(path.read_text(), private_strings()) == ()


@pytest.mark.parametrize("path", SESSIONS, ids=lambda path: str(path.relative_to(FIXTURES)))
def test_session_decodes(path: Path) -> None:
	assert load(path).events


@pytest.mark.parametrize("path", PROBES, ids=lambda path: str(path.relative_to(FIXTURES)))
def test_probe_decodes(path: Path) -> None:
	assert load_probe(path).probe == path.stem


@pytest.mark.parametrize("path", DISCOVERIES, ids=lambda path: str(path.relative_to(FIXTURES)))
def test_discovery_decodes(path: Path) -> None:
	assert load_discovery(path).session.events


@pytest.mark.parametrize("private", private_strings())
def test_leak_detection_bites(private: str) -> None:
	assert leaks(f'{{"cover": "/{private}/y.jpg"}}', private_strings()) != ()
