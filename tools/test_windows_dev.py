# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins

from pathlib import Path
from typing import Final
lazy from collections.abc import Mapping

import pytest

from tools.windows_dev import DESTINATION, PROGRAMS, Copy, Refusal, carry_out, checked, main, plan

BUILT: Final = Path("/repo/target/windows/bin")


def test_inside_wsl_with_a_folder_it_copies_the_programs_there() -> None:
	assert plan({DESTINATION: "/mnt/c/Users/june/calibre-files"}, True, BUILT) == Copy(
		BUILT, Path("/mnt/c/Users/june/calibre-files")
	)


@pytest.mark.parametrize(
	("environment", "in_wsl", "reason"),
	[
		pytest.param({DESTINATION: "/mnt/c/x"}, False, "run it inside WSL", id="outside_wsl"),
		pytest.param({}, True, f"set {DESTINATION}", id="no_folder"),
		pytest.param({DESTINATION: ""}, True, f"set {DESTINATION}", id="empty_folder"),
		pytest.param(
			{DESTINATION: "C:\\Users\\june"}, True, "isn't an absolute WSL path", id="a_windows_path"
		),
		pytest.param({DESTINATION: "calibre-files"}, True, "isn't an absolute WSL path", id="relative"),
	],
)
def test_it_refuses_without_a_folder_or_outside_wsl(
	environment: Mapping[str, str], in_wsl: bool, reason: str
) -> None:
	match plan(environment, in_wsl, BUILT):
		case Refusal(said):
			assert reason in said
		case other:
			pytest.fail(f"expected a refusal, got {other}")


def test_a_refusal_exits_2_and_copies_nothing(capsys: pytest.CaptureFixture[str]) -> None:
	assert carry_out(Refusal("run it inside WSL")) == 2
	assert capsys.readouterr().err == "windows_dev: run it inside WSL\n"


def test_a_copy_creates_the_folder_and_prints_where(
	tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
	for name in PROGRAMS:
		(tmp_path / name).write_bytes(name.encode())
	destination = tmp_path / "Users" / "june" / "calibre-files"
	assert carry_out(Copy(tmp_path, destination)) == 0
	assert tuple((destination / name).read_bytes() for name in PROGRAMS) == tuple(map(str.encode, PROGRAMS))
	assert capsys.readouterr().out == "".join(f"{destination / name}\n" for name in PROGRAMS)


def test_a_program_that_wasnt_built_is_an_error(tmp_path: Path) -> None:
	(tmp_path / PROGRAMS[0]).write_bytes(b"MZ")
	with pytest.raises(FileNotFoundError):
		carry_out(Copy(tmp_path, tmp_path / "copied"))


def test_the_check_refuses_before_anything_is_built_and_copies_nothing(tmp_path: Path) -> None:
	assert checked(plan({}, True, BUILT)) == 2
	assert checked(plan({DESTINATION: str(tmp_path)}, False, BUILT)) == 2
	assert checked(plan({DESTINATION: str(tmp_path)}, True, tmp_path / "not-built")) == 0
	assert list(tmp_path.iterdir()) == []


@pytest.mark.parametrize("arguments", [["--chek"], ["--check", "-v"]], ids=["typo", "extra"])
def test_any_other_argument_is_a_usage_error_and_copies_nothing(arguments: list[str]) -> None:
	assert main(arguments) == 2
