# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""Copy the cross-built calibre-files.exe from WSL to a folder that stays put on Windows.

Windows Firewall allows a program by its full path, and a nix store path changes with every build.
"""

import os
import shutil
import sys
from pathlib import Path
from typing import Final, NamedTuple
lazy from collections.abc import Mapping

DESTINATION: Final = "CALIBRE_FILES_WINDOWS_DIR"
BUILT: Final = Path(__file__).resolve().parent.parent / "target" / "windows" / "bin" / "calibre-files.exe"
WSL_INTEROP: Final = Path("/proc/sys/fs/binfmt_misc/WSLInterop")


class Copy(NamedTuple):
	source: Path
	destination: Path


class Refusal(NamedTuple):
	reason: str


type Plan = Copy | Refusal


def plan(environment: Mapping[str, str], in_wsl: bool, built: Path) -> Plan:
	match (in_wsl, environment.get(DESTINATION, "")):
		case (False, _):
			return Refusal("it copies to a Windows folder from WSL; run it inside WSL")
		case (True, ""):
			return Refusal(
				f"set {DESTINATION} to the Windows folder to copy into, e.g. /mnt/c/Users/<you>/calibre-files"
			)
		case (True, folder) if not Path(folder).is_absolute():
			return Refusal(
				f"{DESTINATION}={folder!r} isn't an absolute WSL path, e.g. /mnt/c/Users/<you>/calibre-files"
			)
		case (True, folder):
			return Copy(built, Path(folder) / built.name)


def carry_out(chosen: Plan) -> int:
	match chosen:
		case Copy(source, destination):
			destination.parent.mkdir(parents=True, exist_ok=True)
			shutil.copyfile(source, destination)
			print(destination)
			return 0
		case Refusal(reason):
			print(f"windows_dev: {reason}", file=sys.stderr)
			return 2


def checked(chosen: Plan) -> int:
	"""What `carry_out` would refuse, refused now, so nothing is built for a copy that can't happen."""
	match chosen:
		case Copy():
			return 0
		case Refusal():
			return carry_out(chosen)


def in_wsl() -> bool:
	return "WSL_DISTRO_NAME" in os.environ or WSL_INTEROP.exists()


def main(arguments: list[str]) -> int:
	match arguments:
		case []:
			return carry_out(plan(os.environ, in_wsl(), BUILT))
		case ["--check"]:
			return checked(plan(os.environ, in_wsl(), BUILT))
		case _:
			print("usage: python -m tools.windows_dev [--check]", file=sys.stderr)
			return 2


if __name__ == "__main__":
	sys.exit(main(sys.argv[1:]))
