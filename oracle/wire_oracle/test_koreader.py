# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins

import asyncio
import os
import subprocess
import sys
import time
from contextlib import contextmanager
lazy from collections.abc import Iterator
lazy from pathlib import Path

import pytest

from wire_oracle.koreader import cover_reader_ended, processes

pytestmark = pytest.mark.skipif(sys.platform != "linux", reason="KOReader runs only on Linux here")


@contextmanager
def outliving(home: Path, seconds: float) -> Iterator[subprocess.Popen[bytes]]:
	"""In a group of its own, as KOReader's is."""
	with subprocess.Popen(
		[sys.executable, "-c", f"import time; time.sleep({seconds})"],
		env={**os.environ, "KO_HOME": str(home)},
		start_new_session=True,
	) as process:
		try:
			while process.pid not in processes(home):
				time.sleep(0.01)
			yield process
		finally:
			process.kill()


def test_a_process_that_outlives_koreader_is_waited_for(tmp_path: Path) -> None:
	with outliving(tmp_path, 1.0) as process:
		asyncio.run(cover_reader_ended(tmp_path))
		assert not any(processes(tmp_path))
		assert process.wait(5.0) == 0


def test_one_that_goes_on_is_ended_and_that_of_another_home_is_not(tmp_path: Path) -> None:
	with outliving(tmp_path / "home", 60.0) as process, outliving(tmp_path / "home2", 60.0) as other:
		asyncio.run(cover_reader_ended(tmp_path / "home", 0.1))
		assert not any(processes(tmp_path / "home"))
		assert process.wait(5.0) < 0
		assert other.poll() is None
