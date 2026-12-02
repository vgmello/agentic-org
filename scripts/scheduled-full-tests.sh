#!/usr/bin/env bash
# The scheduled whole-workspace test run (owner, 2026-12-02). Nobody runs the whole suite
# by hand; this job does, about every 5 hours (scripts/launchd, scripts/systemd), on a
# dedicated clean checkout of v1, and files each failing test as a Backlog bug.
#
#  1. Takes a lock; when the previous run still holds it, skips this run.
#  2. Fetches origin/v1 and fast-forwards the checkout. Refuses a dirty checkout or one
#     that is not on v1.
#  3. Runs every test except the perf category with nextest (--no-fail-fast), the doctests,
#     then the perf tests serially, with a target directory of its own.
#  4. Writes JUnit reports, logs and a summary to <state>/runs/<UTC timestamp>/ and keeps
#     the newest --keep runs.
#  5. Files bugs from the parent repository's Backlog (scripts/full_tests_report.py).
#
# Exit status: 0 when the run completed (test failures become bugs) or was skipped, 2 for a
# usage error, 3 for an infrastructure error (checkout, build, Backlog).

set -euo pipefail

usage() {
  cat <<'EOF'
Usage: scripts/scheduled-full-tests.sh [--checkout <path>] [--backlog-root <path>]
                                       [--state-dir <path>] [--keep <n>] [--no-fetch]
                                       [--dry-run] [--junit <file>] [--perf-junit <file>]
                                       [--doctest-log <file>] [--commit <sha>]

  --checkout <path>      dedicated clean checkout of v1
                         (default: $ORG_PROJECT_ROOT/repos/agentic-org, with
                         ORG_PROJECT_ROOT defaulting to ~/projects/agentic-org)
  --backlog-root <path>  parent repository whose Backlog receives the bugs
                         (default: $ORG_PROJECT_ROOT)
  --state-dir <path>     runs, logs, lock and Cargo target directory
                         (default: ${XDG_STATE_HOME:-~/.local/state}/agentic-org/full-tests)
  --keep <n>             run folders to keep (default: 20)
  --no-fetch             use the checkout as it is (still refuses a dirty one)
  --dry-run              print the commands and the bugs it would create or update; run no
                         tests and change no Backlog task (it still reads Backlog)
  --junit <file>, --perf-junit <file>, --doctest-log <file>
                         use these results instead of running tests (fixtures); with
                         --commit <sha>, the checkout is not touched
  -h, --help             show this help
EOF
}

die() {
  printf 'full-tests: %s\n' "$1" >&2
  exit "${2:-3}"
}

project_root=${ORG_PROJECT_ROOT:-$HOME/projects/agentic-org}
checkout=$project_root/repos/agentic-org
backlog_root=$project_root
state_dir=${XDG_STATE_HOME:-$HOME/.local/state}/agentic-org/full-tests
keep=20
fetch=1
dry_run=0
commit=
fixtures=0
junit_fixtures=()
perf_fixtures=()
doctest_fixtures=()
here=$(cd "$(dirname "$0")" && pwd -P)

while [ $# -gt 0 ]; do
  case "$1" in
    --checkout) [ $# -ge 2 ] || die "--checkout needs a path" 2; checkout=$2; shift 2 ;;
    --backlog-root) [ $# -ge 2 ] || die "--backlog-root needs a path" 2; backlog_root=$2; shift 2 ;;
    --state-dir) [ $# -ge 2 ] || die "--state-dir needs a path" 2; state_dir=$2; shift 2 ;;
    --keep) [ $# -ge 2 ] || die "--keep needs a number" 2; keep=$2; shift 2 ;;
    --no-fetch) fetch=0; shift ;;
    --dry-run) dry_run=1; shift ;;
    --commit) [ $# -ge 2 ] || die "--commit needs a sha" 2; commit=$2; shift 2 ;;
    --junit) [ $# -ge 2 ] || die "--junit needs a file" 2; junit_fixtures+=("$2"); fixtures=1; shift 2 ;;
    --perf-junit) [ $# -ge 2 ] || die "--perf-junit needs a file" 2; perf_fixtures+=("$2"); fixtures=1; shift 2 ;;
    --doctest-log) [ $# -ge 2 ] || die "--doctest-log needs a file" 2; doctest_fixtures+=("$2"); fixtures=1; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) usage >&2; die "unknown argument: $1" 2 ;;
  esac
done
case "$keep" in
  ''|*[!0-9]*) die "--keep needs a number" 2 ;;
esac
[ "$keep" -ge 1 ] || die "--keep needs at least 1" 2

mkdir -p "$state_dir/runs"
state_dir=$(cd "$state_dir" && pwd -P)

# --- Lock --------------------------------------------------------------------------------

# A lock directory holding the owner's process ID. mkdir is atomic; a lock whose process no
# longer exists is stale and is taken over.
lock=$state_dir/lock
take_lock() {
  if mkdir "$lock" 2>/dev/null; then
    printf '%s\n' "$$" >"$lock/pid"
    return 0
  fi
  local owner
  owner=$(cat "$lock/pid" 2>/dev/null || true)
  if [ -n "$owner" ] && kill -0 "$owner" 2>/dev/null; then
    return 1
  fi
  # Stale: its process is gone. Replace it atomically, then check that we own it.
  local aside="$lock.stale.$$"
  mv "$lock" "$aside" 2>/dev/null || return 1
  rm -rf "$aside"
  mkdir "$lock" 2>/dev/null || return 1
  printf '%s\n' "$$" >"$lock/pid"
}
if ! take_lock; then
  printf 'full-tests: the previous run (pid %s) is still going; skipping this run\n' \
    "$(cat "$lock/pid" 2>/dev/null || printf unknown)"
  exit 0
fi
trap 'rm -rf "$lock"' EXIT

# FULL_TESTS_STAMP lets the self-test move the clock.
stamp=${FULL_TESTS_STAMP:-$(date -u +%Y%m%dT%H%M%SZ)}
run_dir=$state_dir/runs/$stamp
mkdir -p "$run_dir/logs"
printf 'full-tests: run %s, results in %s\n' "$stamp" "$run_dir"

# --- Checkout ----------------------------------------------------------------------------

if [ "$fixtures" -eq 1 ] && [ -n "$commit" ]; then
  checkout_used=0
else
  checkout_used=1
  [ -d "$checkout" ] || die "no checkout at $checkout (pass --checkout)"
  checkout=$(cd "$checkout" && pwd -P)
  git -C "$checkout" rev-parse --is-inside-work-tree >/dev/null 2>&1 \
    || die "$checkout is not a git checkout"
  branch=$(git -C "$checkout" symbolic-ref --quiet --short HEAD || true)
  [ "$branch" = v1 ] || die "$checkout is on '${branch:-a detached HEAD}', not v1"
  if [ -n "$(git -C "$checkout" status --porcelain --untracked-files=normal)" ]; then
    die "$checkout has uncommitted changes; it must be a dedicated clean checkout"
  fi
  if [ "$fetch" -eq 1 ] && [ "$dry_run" -eq 0 ]; then
    git -C "$checkout" fetch --quiet origin v1 >"$run_dir/logs/fetch.log" 2>&1 \
      || die "git fetch failed (see $run_dir/logs/fetch.log)"
    git -C "$checkout" merge --ff-only --quiet FETCH_HEAD >>"$run_dir/logs/fetch.log" 2>&1 \
      || die "cannot fast-forward $checkout to origin/v1 (see $run_dir/logs/fetch.log)"
  fi
  commit=$(git -C "$checkout" rev-parse HEAD)
fi
[ -n "$commit" ] || die "no commit"
printf 'full-tests: v1 commit %s\n' "$commit"

# --- Tests -------------------------------------------------------------------------------

export CARGO_TARGET_DIR="$state_dir/target"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"
export CARGO_TERM_COLOR=never
nextest_all="cargo nextest run --locked --workspace --profile scheduled --no-fail-fast"
doctests="cargo test --locked --workspace --doc --no-fail-fast"
nextest_perf="cargo nextest run --locked --workspace --profile scheduled-perf --no-fail-fast"

junits=()
perf_junits=()
doctest_logs=()
metadata_args=()

# nextest exits 0 when every test passed and 100 when some failed; anything else (a build
# or setup failure) is an infrastructure error.
run_nextest() {
  local name=$1 profile=$2 cmd=$3 status=0
  printf '+ %s\n' "$cmd" | tee -a "$run_dir/logs/commands.log"
  (cd "$checkout" && $cmd) >"$run_dir/logs/$name.log" 2>&1 || status=$?
  if [ "$status" -ne 0 ] && [ "$status" -ne 100 ]; then
    die "$name: nextest exited with $status (see $run_dir/logs/$name.log)"
  fi
  local report="$CARGO_TARGET_DIR/nextest/$profile/junit.xml"
  [ -f "$report" ] || die "$name: no JUnit report at $report"
  cp "$report" "$run_dir/$name.junit.xml"
}

if [ "$fixtures" -eq 1 ]; then
  junits=(${junit_fixtures[@]+"${junit_fixtures[@]}"})
  perf_junits=(${perf_fixtures[@]+"${perf_fixtures[@]}"})
  doctest_logs=(${doctest_fixtures[@]+"${doctest_fixtures[@]}"})
  printf 'full-tests: using result files instead of running tests\n'
elif [ "$dry_run" -eq 1 ]; then
  printf '+ %s\n+ %s\n+ %s\n' "$nextest_all" "$doctests" "$nextest_perf"
  printf 'dry run: no tests ran; pass --junit/--perf-junit/--doctest-log to preview bugs\n'
  exit 0
else
  [ -f "$checkout/.config/nextest.toml" ] || die "$checkout has no .config/nextest.toml"
  rm -f "$CARGO_TARGET_DIR/nextest/scheduled/junit.xml" \
    "$CARGO_TARGET_DIR/nextest/scheduled-perf/junit.xml"
  run_nextest tests scheduled "$nextest_all"
  junits=("$run_dir/tests.junit.xml")
  printf '+ %s\n' "$doctests" | tee -a "$run_dir/logs/commands.log"
  status=0
  (cd "$checkout" && $doctests) >"$run_dir/logs/doctests.log" 2>&1 || status=$?
  # cargo test exits 101 for failing doctests as well as for build errors: a log without
  # any doctest summary is an infrastructure error.
  if [ "$status" -ne 0 ] && ! grep -q '^test result:' "$run_dir/logs/doctests.log"; then
    die "doctests: cargo exited with $status (see $run_dir/logs/doctests.log)"
  fi
  doctest_logs=("$run_dir/logs/doctests.log")
  run_nextest perf scheduled-perf "$nextest_perf"
  perf_junits=("$run_dir/perf.junit.xml")
fi

if [ "$checkout_used" -eq 1 ]; then
  (cd "$checkout" && cargo metadata --no-deps --format-version 1) >"$run_dir/metadata.json" \
    2>"$run_dir/logs/metadata.log" || die "cargo metadata failed"
  metadata_args=(--metadata "$run_dir/metadata.json")
fi

# --- Bugs --------------------------------------------------------------------------------

report_args=(--commit "$commit" --stamp "$stamp" --run-dir "$run_dir"
  --backlog-root "$backlog_root" --backlog-bin "${FULL_TESTS_BACKLOG:-backlog}"
  --summary "$run_dir/summary.json")
for f in ${junits[@]+"${junits[@]}"}; do report_args+=(--junit "$f"); done
for f in ${perf_junits[@]+"${perf_junits[@]}"}; do report_args+=(--perf-junit "$f"); done
for f in ${doctest_logs[@]+"${doctest_logs[@]}"}; do report_args+=(--doctest-log "$f"); done
[ "$dry_run" -eq 0 ] || report_args+=(--dry-run)
[ -d "$backlog_root/backlog" ] || die "no Backlog at $backlog_root/backlog"

status=0
python3 "$here/full_tests_report.py" ${metadata_args[@]+"${metadata_args[@]}"} \
  "${report_args[@]}" 2>&1 | tee "$run_dir/logs/backlog.log" || status=$?
[ "$status" -eq 0 ] || die "Backlog update failed (see $run_dir/logs/backlog.log)"

# --- Retention ---------------------------------------------------------------------------

# Run folders are named by UTC timestamp, so name order is age order.
# shellcheck disable=SC2012 # the names are our own timestamps
old=$(ls -1 "$state_dir/runs" | sort -r | tail -n +"$((keep + 1))")
for name in $old; do
  case "$name" in
    *[!0-9TZ]*) ;;
    *) rm -rf "${state_dir:?}/runs/$name" ;;
  esac
done
printf 'full-tests: done\n'
