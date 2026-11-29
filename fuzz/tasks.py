# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""cargo-fuzz targets on the pinned nightly: linted, license-checked, built, and each run briefly."""

from pathlib import Path

from camas import Claude, Config, Parallel, Task
from nightly_report import layout

FUZZ = Path(__file__).parent
ROOT = FUZZ.parent
NIGHTLY = ROOT / "nightly"
TARGET_DIR = ROOT / "target"
MANIFEST = FUZZ / "Cargo.toml"
TARGETS = tuple(sorted(target.stem for target in (FUZZ / "fuzz_targets").glob("*.rs")))
SMOKE_SECONDS = 30
CARGO_FUZZ = f"cargo fuzz {{}} --fuzz-dir {FUZZ}"
FUZZ_ENV = {"CARGO_TARGET_DIR": f"{TARGET_DIR / 'fuzz'}"}
NIGHTLY_SECONDS = 900
REPORT = "uv run python -m nightly_report"
RUN = layout.fuzzed("{TARGET}")
CORPUS = layout.corpus("{TARGET}")
LIMITS = "-timeout=10 -rss_limit_mb=2048"

fmt = Task(f"cargo fmt --manifest-path {MANIFEST}", mutates=True)
fmt_check = Task(f"cargo fmt --manifest-path {MANIFEST} --check")
clippy = Task(
	f"cargo clippy --manifest-path {MANIFEST} --all-targets --locked -- -D warnings",
	env={"CARGO_TARGET_DIR": f"{TARGET_DIR / 'fuzz-clippy'}"},
)
deny = Task(f"cargo deny --manifest-path {MANIFEST} check")
build = Task(CARGO_FUZZ.format("build"), cwd=NIGHTLY, env=FUZZ_ENV)
smoke = Parallel(
	Task(
		f"{CARGO_FUZZ.format('run')} {{TARGET}} -- -max_total_time={SMOKE_SECONDS} -rss_limit_mb=2048",
		cwd=NIGHTLY,
		env=FUZZ_ENV,
		mutates=True,
	),
	matrix={"TARGET": TARGETS},
	help=f"each target from an empty corpus for {SMOKE_SECONDS} s; a crash, leak or timeout fails it",
)
nightly = Parallel(
	Task(f"{REPORT} prepare {{TARGET}}", mutates=True)
	+ Task(
		f"{REPORT} capture --log {RUN / layout.LOG} --record {RUN / layout.CAPTURED} -- "
		f"{CARGO_FUZZ.format('run')} {{TARGET}} {CORPUS} -- -max_total_time={{SECONDS}} {LIMITS} "
		f"-print_final_stats=1 -create_missing_dirs=1 -artifact_prefix={layout.findings('{TARGET}')}/",
		cwd=NIGHTLY,
		env=FUZZ_ENV,
		mutates=True,
	)
	+ Task(f"{REPORT} corpus {{TARGET}} fuzzed", mutates=True)
	+ Task(f"{CARGO_FUZZ.format('cmin')} {{TARGET}} {CORPUS}", cwd=NIGHTLY, env=FUZZ_ENV, mutates=True)
	+ Task(f"{REPORT} corpus {{TARGET}} minimized", mutates=True),
	matrix={"TARGET": TARGETS, "SECONDS": (str(NIGHTLY_SECONDS),)},
	help="fuzz each target from its rolling corpus, then minimize the corpus; "
	"a crash, timeout or out-of-memory input fails it",
)
minimize = Parallel(
	Task(
		f"{CARGO_FUZZ.format('tmin')} {{TARGET}} {{INPUT}} -- -max_total_time=120 {LIMITS} "
		f"-exact_artifact_path={RUN / layout.MINIMIZED}",
		cwd=NIGHTLY,
		env=FUZZ_ENV,
		mutates=True,
	),
	matrix={"TARGET": TARGETS, "INPUT": (str(RUN / layout.FINDINGS),)},
	help="minimize the crash input given as --INPUT=<absolute path> into the target's nightly run",
)
reproduce = Parallel(
	Task(f"{CARGO_FUZZ.format('run')} {{TARGET}} {{INPUT}} -- -runs=1 {LIMITS}", cwd=NIGHTLY, env=FUZZ_ENV),
	matrix={"TARGET": TARGETS, "INPUT": (str(RUN / layout.FINDINGS),)},
	help="run one target once, with the nightly run's limits, on the input given as --INPUT=<absolute path>",
)
tasks_fix = Task("uv run ruff check --fix --exit-zero tasks.py", mutates=True) + Task(
	"uv run ruff format tasks.py", mutates=True
)
tasks_check = (
	Task("uv run ruff format --check tasks.py")
	| Task("uv run ruff check tasks.py")
	| Task("uv run mypy tasks.py")
)
fix = fmt | tasks_fix
check = fmt_check | clippy | deny | tasks_check
ci = check + build + smoke
all = fix + check

_ = Config(default_task=all, github_task=ci, agent=Claude(fix=fix, check=check))
