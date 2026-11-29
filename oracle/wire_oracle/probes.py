# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""Record or check one probe."""

import asyncio
import tempfile
from pathlib import Path
from typing import Annotated, Final

from cyclopts import App, Parameter

from wire_oracle.fixture import Variant
from wire_oracle.observe import ProbeResult, difference, dump_probe, load_probe, probe_path
from wire_oracle.probe_catalog import PROBES

app: Final = App()


async def execute(probe: str, variant: Variant) -> ProbeResult:
	with tempfile.TemporaryDirectory(prefix="oracle-") as workdir:
		return await PROBES[probe](probe, variant, Path(workdir))


@app.command
def record(probe: Annotated[str, Parameter(choices=tuple(PROBES))], variant: Variant = Variant.STABLE) -> int:
	fresh = asyncio.run(execute(probe, variant))
	probe_path(probe, variant).parent.mkdir(parents=True, exist_ok=True)
	probe_path(probe, variant).write_bytes(dump_probe(fresh))
	print(probe, variant.value, *fresh.checks, sep="\n")
	return 0 if fresh.passed else 1


@app.command
def check(probe: Annotated[str, Parameter(choices=tuple(PROBES))], variant: Variant = Variant.STABLE) -> int:
	fresh = asyncio.run(execute(probe, variant))
	differs = difference(fresh, load_probe(probe_path(probe, variant)))
	print(
		probe,
		variant.value,
		*fresh.checks,
		"reproduces" if differs is None else f"DIFFERS at {differs}",
		sep="\n",
	)
	return 0 if fresh.passed and differs is None else 1


if __name__ == "__main__":
	app()
