#!/usr/bin/env bash
# Self-test for scheduled-full-tests.sh on fixtures in a temporary folder: JUnit and doctest
# result files instead of a test run, and a fake `backlog` CLI that keeps tasks in a JSON
# file, so no real Backlog task is ever created. Covers bug creation, labels, redaction and
# bounds, deduplication, pass notes, dry runs, the lock, checkout checks and retention.
# Prints "ok" and exits 0 when every check passes.

# shellcheck disable=SC2016 # expected text holds literal Markdown backticks

set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd -P)
script="$here/scheduled-full-tests.sh"
root=$(mktemp -d "${TMPDIR:-/tmp}/full-tests-test.XXXXXX")
root=$(cd "$root" && pwd -P)
holder=
cleanup() {
  if [ -n "$holder" ]; then kill "$holder" 2>/dev/null || true; fi
  rm -rf "$root"
}
trap cleanup EXIT

fail() {
  printf 'FAIL: %s\n' "$1" >&2
  if [ -n "${out:-}" ]; then
    printf -- '--- last output ---\n%s\n' "$out" >&2
  fi
  exit 1
}

has() {
  printf '%s\n' "$out" | grep -qF -- "$1" || fail "$2: expected '$1'"
}

lacks() {
  if printf '%s\n' "$out" | grep -qF -- "$1"; then
    fail "$2: did not expect '$1'"
  fi
}

# --- Fake Backlog ------------------------------------------------------------------------

project=$root/project
mkdir -p "$project/backlog"
tasks=$root/tasks.json
calls=$root/calls.log
printf '[]\n' >"$tasks"
: >"$calls"
fake=$root/fake-backlog
cat >"$fake" <<'PY'
#!/usr/bin/env python3
"""A fake `backlog` CLI: the task subcommands scheduled-full-tests.sh uses."""
import json, os, sys

store, calls = os.environ["FAKE_TASKS"], os.environ["FAKE_CALLS"]
args = sys.argv[1:]
with open(calls, "a") as f:
    f.write(" ".join(args[:2]) + "\n")
tasks = json.load(open(store))

def option(name, default=None):
    return args[args.index(name) + 1] if name in args else default

def save():
    json.dump(tasks, open(store, "w"), indent=1)

if args[:2] == ["task", "list"]:
    assert option("--type") == "bug" and option("--labels") == "test-failure"
    excluded = option("--exclude-status")
    rows = [t for t in tasks if t["type"] == "bug" and "test-failure" in t["labels"]
            and t["status"] != excluded]
    skip, count = int(option("--skip", "0")), int(option("--max-count", "100"))
    page = rows[skip:skip + count]
    out = {"tasks": [{"id": t["id"], "title": t["title"], "archived": False} for t in page]}
    if skip + count < len(rows):
        out["nextSkip"] = skip + count
    print(json.dumps(out))
elif args[:2] == ["task", "view"]:
    task = next(t for t in tasks if t["id"] == args[2])
    print(json.dumps({"task": task}))
elif args[:2] == ["task", "create"]:
    task = {"id": "TASK-%d" % (len(tasks) + 1), "title": args[2], "type": option("--type"),
            "status": "To Do", "labels": option("--labels").split(","),
            "description": option("--description"), "acceptanceCriteria": [option("--ac")],
            "implementationNotes": option("--notes", "")}
    tasks.append(task)
    save()
    print("Created " + task["id"])
elif args[:2] == ["task", "edit"]:
    task = next(t for t in tasks if t["id"] == args[2])
    note = option("--append-notes")
    task["implementationNotes"] = (task["implementationNotes"] + "\n" + note).strip()
    save()
else:
    sys.exit("fake backlog: unsupported " + " ".join(args))
PY
chmod +x "$fake"
export FAKE_TASKS="$tasks" FAKE_CALLS="$calls" FULL_TESTS_BACKLOG="$fake"

# --- Fixtures ----------------------------------------------------------------------------

long=$(python3 -c 'print("x" * 6000)')
junit() {
  # $1: output file; $2: pass or fail for the store_open test; $3: whether to include it.
  local store_case
  if [ "$2" = fail ]; then
    store_case='<testcase name="messaging::delivers_once" classname="org-office-sqlite::store_open"><failure message="thread panicked" type="test failure">thread &apos;messaging::delivers_once&apos; panicked at crates/org-office-sqlite/tests/store_open/messaging.rs:10:5:
assertion failed: token=supersecretvalue Authorization: Bearer abc.def
https://user:hunter2@example.invalid/x
---
'"$long"'</failure></testcase>'
  else
    store_case='<testcase name="messaging::delivers_once" classname="org-office-sqlite::store_open"/>'
  fi
  cat >"$1" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<testsuites name="nextest-run" tests="3" failures="1" errors="0">
  <testsuite name="org-office-sqlite::store_open" tests="1">${store_case}</testsuite>
  <testsuite name="org-office" tests="2">
    <testcase name="office::tests::passes" classname="org-office"/>
    <testcase name="office::tests::skipped" classname="org-office"><skipped/></testcase>
    <testcase name="office::tests::crashes" classname="org-office"><error message="SIGSEGV" type="test crash">process crashed</error></testcase>
  </testsuite>
</testsuites>
EOF
}
cat >"$root/perf.xml" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<testsuites name="nextest-run" tests="1" failures="1" errors="0">
  <testsuite name="org-office-sessions" tests="1">
    <testcase name="binding::external::tests::hot_path_external_verification_is_sub_millisecond" classname="org-office-sessions"><failure message="median 3ms" type="test failure">thread 'x' panicked at src/binding/external/tests.rs:143:5:
median 3ms</failure></testcase>
  </testsuite>
</testsuites>
EOF
cat >"$root/doctests.log" <<'EOF'
   Doc-tests org_proto

running 2 tests
test crates/org-proto/src/retired.rs - retired (line 8) ... FAILED
test crates/org-proto/src/web/mod.rs - web (line 247) - compile fail ... ok

failures:

---- crates/org-proto/src/retired.rs - retired (line 8) stdout ----
error[E0425]: cannot find value `x` in this scope

failures:
    crates/org-proto/src/retired.rs - retired (line 8)

test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out
EOF
junit "$root/fail.xml" fail
junit "$root/pass.xml" pass

state=$root/state
fixture_args=(--commit 0123456789abcdef0123456789abcdef01234567 --backlog-root "$project"
  --state-dir "$state" --doctest-log "$root/doctests.log" --perf-junit "$root/perf.xml")

run() {
  status=0
  out=$("$script" "$@" 2>&1) || status=$?
}

task_field() {
  python3 - "$tasks" "$1" "$2" <<'PY'
import json, sys
tasks = json.load(open(sys.argv[1]))
task = next(t for t in tasks if sys.argv[2] in t["title"])
value = task[sys.argv[3]]
print(",".join(value) if isinstance(value, list) else value)
PY
}

count_tasks() {
  python3 -c 'import json,sys; print(len(json.load(open(sys.argv[1]))))' "$tasks"
}

# --- Dry run: shows the bugs, changes nothing --------------------------------------------

run --dry-run --junit "$root/fail.xml" "${fixture_args[@]}"
[ "$status" -eq 0 ] || fail "dry run: exit $status"
has 'results: 6 tests, 4 failed' 'dry run'
has "would create bug 'Test failure: messaging::delivers_once in org-office-sqlite'" 'dry run'
has "would create bug 'Test failure: office::tests::crashes in org-office'" 'dry run: crash'
has "would create bug 'Perf budget failure: binding::external::tests::hot_path_external_verification_is_sub_millisecond in org-office-sessions' labels=test-failure,org-office-sessions,perf" 'dry run: perf'
has "would create bug 'Test failure: crates/org-proto/src/retired.rs - retired in org-proto'" 'dry run: doctest'
[ "$(count_tasks)" -eq 0 ] || fail 'dry run created tasks'
if grep -qE '^task (create|edit)' "$calls"; then fail 'dry run wrote to Backlog'; fi

# --- First run: one bug per failing test -------------------------------------------------

run --junit "$root/fail.xml" "${fixture_args[@]}"
[ "$status" -eq 0 ] || fail "first run: exit $status"
[ "$(count_tasks)" -eq 4 ] || fail "first run: $(count_tasks) tasks, expected 4"
out=$(task_field 'messaging::delivers_once' labels)
[ "$out" = 'test-failure,org-office-sqlite' ] || fail "labels: $out"
out=$(task_field 'hot_path_external' labels)
[ "$out" = 'test-failure,org-office-sessions,perf' ] || fail "perf labels: $out"
out=$(task_field 'messaging::delivers_once' acceptanceCriteria)
[ "$out" = 'The test passes on v1, or is fixed or removed with a reason' ] || fail "AC: $out"
out=$(task_field 'messaging::delivers_once' description)
has 'Full-test key: `org-office-sqlite::store_open messaging::delivers_once`' 'key line'
has 'v1 commit: `0123456789abcdef0123456789abcdef01234567`' 'commit'
has "$state/runs/" 'log path'
has 'panicked at crates/org-office-sqlite/tests/store_open/messaging.rs:10:5' 'excerpt'
has '[truncated]' 'bounded excerpt'
lacks 'supersecretvalue' 'redaction'
lacks 'hunter2' 'redaction'
lacks 'abc.def' 'redaction'
printf '%s\n' "$out" | grep -qx -- '---' && fail 'a standalone --- line'
size=$(printf '%s' "$out" | wc -c | tr -d ' ')
[ "$size" -lt 3000 ] || fail "description is $size bytes"
out=$(task_field 'retired.rs' description)
has 'Full-test key: `org-proto::doctest crates/org-proto/src/retired.rs - retired`' 'doctest key'
has 'cannot find value' 'doctest excerpt'

# --- Later runs: the same failures update the open bugs, at most once a day --------------

# Lines added above the failing doctest keep its key.
sed 's/(line 8)/(line 12)/g' "$root/doctests.log" >"$root/doctests-moved.log"
run --junit "$root/fail.xml" --commit 0123456789abcdef0123456789abcdef01234567 \
  --backlog-root "$project" --state-dir "$state" --doctest-log "$root/doctests-moved.log" \
  --perf-junit "$root/perf.xml"
[ "$status" -eq 0 ] || fail "second run: exit $status"
[ "$(count_tasks)" -eq 4 ] || fail 'second run created duplicates'
lacks 'append note' 'second run within a day'
id=$(task_field 'messaging::delivers_once' id)
out=$(task_field 'messaging::delivers_once' implementationNotes)
has 'v1 0123456789ab: FAILS' 'failure note at creation'
FULL_TESTS_STAMP=20991231T000000Z run --junit "$root/fail.xml" "${fixture_args[@]}"
has "append note to $id (still failing)" 'a day later'

# Several doctests of one item are numbered in line order.
sed 's|web/mod.rs - web (line 247) - compile fail \.\.\. ok|retired.rs - retired (line 20) ... FAILED|' \
  "$root/doctests.log" >"$root/doctests-two.log"
run --dry-run --junit "$root/pass.xml" --commit 0123456789abcdef0123456789abcdef01234567 \
  --backlog-root "$project" --state-dir "$state" --doctest-log "$root/doctests-two.log"
has 'retired #1 in org-proto' 'first doctest of an item'
has 'retired #2 in org-proto' 'second doctest of an item'

# --- The test passes: one note, once -----------------------------------------------------

run --junit "$root/pass.xml" "${fixture_args[@]}"
has "append note to $id (passes now)" 'passes'
out=$(task_field 'messaging::delivers_once' implementationNotes)
has 'v1 0123456789ab: passes' 'pass note'
run --junit "$root/pass.xml" "${fixture_args[@]}"
lacks 'passes now' 'pass note repeated'
out=$(task_field 'messaging::delivers_once' status)
[ "$out" = 'To Do' ] || fail "a bug was closed: $out"
# It fails again: a new note on the same bug, not a new bug.
run --junit "$root/fail.xml" "${fixture_args[@]}"
[ "$(count_tasks)" -eq 4 ] || fail 'a returning failure created a duplicate'
has "append note to $id (failing again)" 'returning failure'

# A bug in Done is not open: a new failure files a new bug.
python3 - "$tasks" <<'PY'
import json, sys
tasks = json.load(open(sys.argv[1]))
tasks[0]["status"] = "Done"
json.dump(tasks, open(sys.argv[1], "w"))
PY
run --junit "$root/fail.xml" "${fixture_args[@]}"
[ "$(count_tasks)" -eq 5 ] || fail 'a failure after Done did not file a new bug'

# --- Retention ---------------------------------------------------------------------------

run --keep 2 --junit "$root/pass.xml" "${fixture_args[@]}"
[ "$status" -eq 0 ] || fail "retention: exit $status"
runs=$(find "$state/runs" -mindepth 1 -maxdepth 1 -type d | wc -l | tr -d ' ')
[ "$runs" -eq 2 ] || fail "retention kept $runs runs"

# --- Lock --------------------------------------------------------------------------------

mkdir "$state/lock"
sleep 300 &
holder=$!
printf '%s\n' "$holder" >"$state/lock/pid"
run --junit "$root/pass.xml" "${fixture_args[@]}"
[ "$status" -eq 0 ] || fail "locked: exit $status"
has 'still going; skipping this run' 'lock held'
kill "$holder" 2>/dev/null || true
wait "$holder" 2>/dev/null || true
holder=
# A lock whose process is gone is stale and taken over.
run --junit "$root/pass.xml" "${fixture_args[@]}"
[ "$status" -eq 0 ] || fail "stale lock: exit $status"
lacks 'skipping' 'stale lock'
[ ! -e "$state/lock" ] || fail 'the lock outlived the run'

# --- Checkout checks ---------------------------------------------------------------------

co=$root/checkout
git init -q -b main "$co"
git -C "$co" -c user.name=t -c user.email=t@example.invalid commit -q --allow-empty -m base
run --dry-run --no-fetch --checkout "$co" --backlog-root "$project" --state-dir "$state"
[ "$status" -eq 3 ] || fail "not on v1: exit $status"
has "is on 'main', not v1" 'not on v1'
git -C "$co" checkout -q -b v1
printf 'x\n' >"$co/dirty"
run --dry-run --no-fetch --checkout "$co" --backlog-root "$project" --state-dir "$state"
[ "$status" -eq 3 ] || fail "dirty: exit $status"
has 'uncommitted changes' 'dirty'
rm "$co/dirty"
run --dry-run --no-fetch --checkout "$co" --backlog-root "$project" --state-dir "$state"
[ "$status" -eq 0 ] || fail "clean dry run: exit $status"
has '+ cargo nextest run --locked --workspace --profile scheduled --no-fail-fast' 'commands'
has '+ cargo test --locked --workspace --doc --no-fail-fast' 'commands'
has '+ cargo nextest run --locked --workspace --profile scheduled-perf --no-fail-fast' 'commands'
run --checkout "$root/missing" --backlog-root "$project" --state-dir "$state"
[ "$status" -eq 3 ] || fail "missing checkout: exit $status"

# A Backlog failure is an infrastructure error.
FULL_TESTS_BACKLOG=/usr/bin/false run --junit "$root/fail.xml" "${fixture_args[@]}"
[ "$status" -eq 3 ] || fail "backlog failure: exit $status"

printf 'ok\n'
