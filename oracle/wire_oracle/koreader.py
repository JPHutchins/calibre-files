# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""Headless KOReader from the flake: an isolated home per run, driven by the oracle's user patch."""

import asyncio
import hashlib
import os
import signal
from pathlib import Path
from typing import Final, NamedTuple

import msgspec
from msgspec import UNSET, UnsetType

from wire_oracle.fixture import Variant
from wire_oracle.messages.metadata import KeptMetadata, Model

PATCH: Final = Path(__file__).parent.parent / "koreader" / "patches" / "2-oracle.lua"


class KoreaderConfig(NamedTuple):
	variant: Variant
	port: int
	connects: int = 1
	password: str | UnsetType = UNSET
	searches: tuple[str, ...] = ()
	timeout_s: float = 90.0
	discover: bool = False


class WirelessUrl(Model, frozen=True):
	address: str
	port: int


class Settings(Model, frozen=True):
	"""The `settings.reader.lua` keys the oracle seeds."""

	inbox_dir: str
	home_dir: str
	start_with: str
	quickstart_shown_version: int
	debug: bool
	debug_verbose: bool
	calibre_wireless_url: WirelessUrl | UnsetType = UNSET
	calibre_wireless_password: str | UnsetType = UNSET


class KoreaderRun(NamedTuple):
	exit_code: int | None
	log: tuple[str, ...]
	sandbox: Path
	inbox: Path

	@property
	def books(self) -> tuple[KeptMetadata, ...]:
		return (
			msgspec.json.decode(metadata.read_bytes(), type=tuple[KeptMetadata, ...])
			if (metadata := self.inbox / ".metadata.calibre").exists()
			else ()
		)

	def logged(self, needle: str) -> bool:
		return any(needle in line for line in self.log)


type LuaValue = str | int | bool | Model


def lua(value: LuaValue) -> str:
	r"""A Lua literal: a struct becomes a table of its set fields.

	>>> lua(WirelessUrl(address='127.0.0.1"', port=9))
	'{["address"] = "127.0.0.1\\"", ["port"] = 9}'
	"""
	match value:
		case bool():
			return "true" if value else "false"
		case int():
			return str(value)
		case str():
			return '"' + value.replace("\\", "\\\\").replace('"', '\\"').replace("\n", "\\n") + '"'
		case Model():
			return (
				"{"
				+ ", ".join(
					f'["{name}"] = {lua(getattr(value, name))}'
					for name in value.__struct_fields__
					if getattr(value, name) is not UNSET
				)
				+ "}"
			)


def koreader_root(variant: Variant) -> Path:
	"""The flake's KOReader package for `variant`, from the dev shell."""
	match variant:
		case Variant.STABLE:
			return Path(os.environ["ORACLE_KOREADER_STABLE"])
		case Variant.MASTER_PLUGIN:
			return Path(os.environ["ORACLE_KOREADER_MASTER_PLUGIN"])


def koreader_version(variant: Variant) -> str:
	"""The packaged git revision, plus the plugin pin for the patched variant."""
	return (koreader_root(variant) / "lib" / "koreader" / "git-rev").read_text().strip() + (
		""
		if variant is Variant.STABLE
		else "+calibre.koplugin@" + koreader_root(variant).name.rpartition("-")[2]
	)


def prepare(config: KoreaderConfig, workdir: Path) -> KoreaderRun:
	home, inbox = workdir / "home", workdir / "sandbox" / "inbox"
	(home / "patches").mkdir(parents=True)
	inbox.mkdir(parents=True)
	(home / "patches" / PATCH.name).write_bytes(PATCH.read_bytes())
	(home / "settings.reader.lua").write_text(
		"return "
		+ lua(
			Settings(
				inbox_dir=str(inbox),
				home_dir=str(inbox),
				start_with="filemanager",
				quickstart_shown_version=999999999999,
				calibre_wireless_url=UNSET
				if config.discover
				else WirelessUrl(address="127.0.0.1", port=config.port),
				debug=True,
				debug_verbose=True,
				calibre_wireless_password=config.password,
			)
		)
		+ "\n"
	)
	return KoreaderRun(None, (), inbox.parent, inbox)


async def run_koreader(config: KoreaderConfig, workdir: Path) -> KoreaderRun:
	"""Run KOReader to its own exit, or kill its process group after `timeout_s`; the log survives either."""
	prepared = prepare(config, workdir)
	with (workdir / "koreader.log").open("wb") as log:
		process = await asyncio.create_subprocess_exec(
			str(koreader_root(config.variant) / "bin" / "koreader"),
			cwd=workdir,
			env=frozendict(
				os.environ,
				KO_HOME=str(workdir / "home"),
				SDL_VIDEODRIVER="dummy",
				ORACLE_CONNECTS=str(config.connects),
				ORACLE_SEARCH="\n".join(config.searches),
			),
			stdin=asyncio.subprocess.DEVNULL,
			stdout=log,
			stderr=asyncio.subprocess.STDOUT,
			start_new_session=True,
		)
		exit_code = await exited(process, config.timeout_s)
	return prepared._replace(
		exit_code=exit_code,
		log=tuple((workdir / "koreader.log").read_bytes().decode(errors="replace").splitlines()),
	)


async def exited(process: asyncio.subprocess.Process, timeout_s: float) -> int | None:
	"""The exit code, or None when `timeout_s` passed and the whole process group was killed."""
	try:
		return await asyncio.wait_for(process.wait(), timeout_s)
	except TimeoutError:
		os.killpg(process.pid, signal.SIGKILL)
		await process.wait()
		return None


def sha256(path: Path) -> str:
	return hashlib.sha256(path.read_bytes()).hexdigest()
