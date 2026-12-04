#!/usr/bin/env bash
# Self-test for affected-tests.sh: a throwaway Cargo workspace in a temporary git repository
# (no build, no test run: every case uses --dry-run), plus consistency checks of the category
# profiles in .config/nextest.toml. Prints "ok" and exits 0 when every check passes.

set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd -P)
repo=$(cd "$here/.." && pwd -P)
script="$here/affected-tests.sh"
root=$(mktemp -d "${TMPDIR:-/tmp}/affected-tests-test.XXXXXX")
root=$(cd "$root" && pwd -P)
trap 'rm -rf "$root"' EXIT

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

# Runs the script in the fixture workspace; the output is in $out, the exit status in $status.
run() {
  status=0
  out=$(cd "$ws" && "$script" --no-gortex "$@" 2>&1) || status=$?
}

crate() {
  local name=$1 deps=$2 dev=$3
  mkdir -p "$ws/crates/$name/src"
  {
    printf '[package]\nname = "%s"\nversion = "0.0.0"\nedition = "2021"\n' "$name"
    printf '\n[dependencies]\n%s\n\n[dev-dependencies]\n%s\n' "$deps" "$dev"
  } >"$ws/crates/$name/Cargo.toml"
  printf 'fn private() {}\n\npub fn api() {}\n' >"$ws/crates/$name/src/lib.rs"
}

# --- Fixture workspace -------------------------------------------------------------------
#   alpha              a library with a doctest
#   beta               depends on alpha
#   org-office-sessions dev-depends on alpha; holds perf tests (named in the perf profile)
#   org-office         depends on nothing; its engine_boundary gate joins the gates
#   tool               a binary-only package
# beta and org-office-sessions compile in files from outside their folders.
ws=$root/ws
mkdir -p "$ws/docs" "$ws/.config" "$ws/apps/agentic-org-ui/src"
printf '[workspace]\nmembers = ["crates/*"]\nresolver = "2"\n' >"$ws/Cargo.toml"
crate alpha '' ''
# shellcheck disable=SC2016 # a literal doc comment
printf '/// ```\n/// alpha::api();\n/// ```\npub fn documented() {}\n' >>"$ws/crates/alpha/src/lib.rs"
crate beta 'alpha = { path = "../alpha" }' ''
crate org-office-sessions '' 'alpha = { path = "../alpha" }'
crate org-office '' ''
mkdir -p "$ws/crates/tool/src" "$ws/shared"
printf '[package]\nname = "tool"\nversion = "0.0.0"\nedition = "2021"\n' >"$ws/crates/tool/Cargo.toml"
printf 'fn main() {}\n' >"$ws/crates/tool/src/main.rs"
cat >>"$ws/crates/beta/src/lib.rs" <<'RS'
pub const SCHEMA: &str = include_str!(
    "../../../docs/schema.sql"
);
RS
cat >>"$ws/crates/org-office-sessions/src/lib.rs" <<'RS'
const VECTORS: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../shared/vectors.json"));
RS
printf 'create table t (x);\n' >"$ws/docs/schema.sql"
printf '{}\n' >"$ws/shared/vectors.json"
# Two test targets compile the same test-only module without a production dependency.
for name in beta org-office; do
  mkdir -p "$ws/crates/$name/tests"
  printf '#[path = "../../../shared/test_support.rs"]\nmod support;\n' >"$ws/crates/$name/tests/shared.rs"
done
printf 'pub(crate) fn helper() {}\n' >"$ws/shared/test_support.rs"
printf '# Docs\n' >"$ws/docs/guide.md"
printf 'x\n' >"$ws/apps/agentic-org-ui/src/app.ts"
cp "$repo/.config/nextest.toml" "$ws/.config/nextest.toml"
printf 'target/\n' >"$ws/.gitignore"
git -C "$ws" init -q -b main
git -C "$ws" -c user.name=t -c user.email=t@example.invalid add -A
git -C "$ws" -c user.name=t -c user.email=t@example.invalid commit -qm base
git -C "$ws" update-ref refs/remotes/origin/v1 HEAD

reset() {
  git -C "$ws" checkout -q -- .
  git -C "$ws" clean -qfd
}

# --- Selection ---------------------------------------------------------------------------

# Nothing changed: nothing to run.
run --dry-run
[ "$status" -eq 0 ] || fail "no change: exit $status"
has 'packages: none' 'no change'
has 'nothing to run' 'no change'

# A doc-only change selects nothing, in every category but gates.
printf 'more\n' >>"$ws/docs/guide.md"
for category in unit integration perf all; do
  run --dry-run --category "$category"
  [ "$status" -eq 0 ] || fail "doc-only $category: exit $status"
  has 'packages: none' "doc-only $category"
  has 'nothing to run' "doc-only $category"
  lacks 'cargo ' "doc-only $category"
done
# An explicit gates run always runs the org-platform gates.
run --dry-run --category gates
has '+ cargo nextest run --locked --no-fail-fast --no-tests=pass --profile gates -p org-platform --test file_size_ratchet --test vsa_structure --test rust_hygiene --test platform_conditionals --test libc_only' 'doc-only gates'
reset

# A private change in one crate selects that crate only.
printf 'fn more_private() {}\n' >>"$ws/crates/beta/src/lib.rs"
run --dry-run
has '  beta (changed)' 'private change'
has '+ cargo nextest run --locked --no-fail-fast --no-tests=pass --profile unit -p beta --lib --bins' 'private change'
lacks 'alpha' 'private change'
lacks 'cargo test --locked --no-fail-fast --doc' 'private change: beta has no doctests'
reset

# A committed change counts as well as an uncommitted one.
printf 'fn committed() {}\n' >>"$ws/crates/beta/src/lib.rs"
git -C "$ws" -c user.name=t -c user.email=t@example.invalid commit -qam 'beta change'
run --dry-run
has '  beta (changed)' 'committed change'
git -C "$ws" reset -q --hard origin/v1

# An untracked file in a crate selects it.
printf 'pub fn new_module() {}\n' >"$ws/crates/org-office/src/extra.rs"
run --dry-run
has '  org-office (changed, public API changed)' 'untracked file'
reset

# --dependents adds the direct dependents (normal and dev) of a changed crate.
printf 'fn private_two() {}\n' >>"$ws/crates/alpha/src/lib.rs"
run --dry-run
has '  alpha (changed)' 'private change in alpha'
lacks 'beta' 'private change in alpha'
run --dry-run --dependents
has '  beta (dependent of alpha)' '--dependents'
has '  org-office-sessions (dependent of alpha)' '--dependents'
has '+ cargo nextest run --locked --no-fail-fast --no-tests=pass --profile unit -p alpha -p beta -p org-office-sessions --lib --bins' '--dependents'
has '+ cargo test --locked --no-fail-fast --doc -p alpha' 'doctests of alpha'
lacks 'org-office (' '--dependents'
reset

# A public API change adds the dependents without --dependents.
printf 'pub fn api_two() {}\n' >>"$ws/crates/alpha/src/lib.rs"
run --dry-run
has '  alpha (changed, public API changed)' 'public change'
has '  beta (dependent of alpha)' 'public change'
reset

# A pub(crate) item is not public API.
printf 'pub(crate) fn internal() {}\n' >>"$ws/crates/alpha/src/lib.rs"
run --dry-run
has '  alpha (changed)' 'pub(crate) change'
lacks 'beta' 'pub(crate) change'
reset

# A manifest change counts as a public API change.
printf '\n[features]\nextra = []\n' >>"$ws/crates/alpha/Cargo.toml"
run --dry-run
has '  alpha (changed, public API changed)' 'manifest change'
reset

# A file compiled in with include_str!/include_bytes! selects the package that includes it.
printf 'create table u (y);\n' >>"$ws/docs/schema.sql"
run --dry-run --category all
has '  beta (includes docs/schema.sql)' 'include_str! of a relative path'
lacks 'alpha' 'include_str! of a relative path'
reset
printf '{"a":1}\n' >"$ws/shared/vectors.json"
run --dry-run
has '  org-office-sessions (includes shared/vectors.json)' 'include_bytes! of CARGO_MANIFEST_DIR'
reset

# A shared source module selected with #[path] selects both consuming packages.
printf 'pub(crate) fn helper_two() {}\n' >>"$ws/shared/test_support.rs"
run --dry-run --category gates
has '  beta (includes shared/test_support.rs)' 'shared test module consumer'
has '  org-office (includes shared/test_support.rs)' 'shared test module gate consumer'
has '--test engine_boundary' 'shared module selects engine boundary gate'
lacks '  alpha (' 'shared module does not select unrelated package'
reset

# A binary-only package gets no --lib, which cargo refuses for it.
printf 'fn other() {}\n' >>"$ws/crates/tool/src/main.rs"
run --dry-run
has '+ cargo nextest run --locked --no-fail-fast --no-tests=pass --profile unit -p tool --bins' 'binary-only package'
lacks '--lib' 'binary-only package'
printf 'fn private_five() {}\n' >>"$ws/crates/beta/src/lib.rs"
run --dry-run
has '+ cargo nextest run --locked --no-fail-fast --no-tests=pass --profile unit -p beta -p tool --lib --bins' 'mixed packages'
reset

# --- Categories --------------------------------------------------------------------------

printf 'pub fn api_three() {}\n' >>"$ws/crates/alpha/src/lib.rs"
printf 'fn private_three() {}\n' >>"$ws/crates/org-office/src/lib.rs"
run --dry-run --category integration
has '+ cargo nextest run --locked --no-fail-fast --no-tests=pass --profile integration -p alpha -p beta -p org-office -p org-office-sessions --tests' 'integration'
lacks 'profile unit' 'integration'
run --dry-run --category gates
has '+ cargo nextest run --locked --no-fail-fast --no-tests=pass --profile gates -p org-platform -p org-office --test file_size_ratchet --test vsa_structure --test rust_hygiene --test platform_conditionals --test libc_only --test engine_boundary' 'gates with org-office'
run --dry-run --category perf
has '+ cargo nextest run --locked --no-fail-fast --no-tests=pass --profile perf -p org-office-sessions' 'perf'
lacks 'profile unit' 'perf'
run --dry-run --category all
has '--profile unit -p alpha -p beta -p org-office -p org-office-sessions --lib --bins' 'all: unit'
has '+ cargo test --locked --no-fail-fast --doc -p alpha' 'all: doctests'
has '--profile integration -p alpha' 'all: integration'
has '--profile gates -p org-platform -p org-office' 'all: gates'
has '--profile perf -p org-office-sessions' 'all: perf'
[ "$(printf '%s\n' "$out" | grep -c '^+ ')" -eq 5 ] || fail 'all: five commands'
has 'dry run: nothing ran' 'all'
# Every nextest step reports all failures (no fail-fast) and passes when it selects no tests.
[ "$(printf '%s\n' "$out" | grep -c '^+ cargo nextest run')" -eq 4 ] || fail 'all: four nextest steps'
[ "$(printf '%s\n' "$out" | grep '^+ cargo nextest run' | grep -c -- ' --no-fail-fast ')" -eq 4 ] \
  || fail 'all: every nextest step has --no-fail-fast'
[ "$(printf '%s\n' "$out" | grep '^+ cargo nextest run' | grep -c -- ' --no-tests=pass ')" -eq 4 ] \
  || fail 'all: every nextest step passes with no tests'
reset

# UI changes print the UI checks, or run them with --category ui.
printf 'y\n' >>"$ws/apps/agentic-org-ui/src/app.ts"
run --dry-run --category all
has 'UI changed' 'ui in all'
has '  cd apps/agentic-org-ui && bun run check' 'ui in all'
run --dry-run --category ui
has '+ cd apps/agentic-org-ui && bun run lint' 'ui category'
has '+ cd apps/agentic-org-ui && bun run test' 'ui category'
reset

# --files-from replaces the git diff; --package adds a package; workspace inputs are noted.
printf 'crates/beta/src/lib.rs\nCargo.lock\n' >"$root/paths"
run --dry-run --files-from "$root/paths" --package org-office
has '  beta (changed)' '--files-from'
has '  org-office (requested)' '--package'
has 'workspace build inputs changed (Cargo.lock)' 'workspace input'

# Gortex narrows unit runs only when it answers in time and maps every changed symbol; a
# fake `gortex` on PATH stands in for the daemon.
mkdir -p "$root/bin"
cat >"$root/bin/gortex" <<'PY'
#!/usr/bin/env python3
import json, os, sys, time
mode = os.environ.get("FAKE_GORTEX_MODE", "covered")
request = json.loads(sys.argv[sys.argv.index("--json") + 1])
if mode == "slow":
    time.sleep(30)
if request["operation"] == "detect":
    symbols = [] if mode == "nosymbol" else [{"id": "ws/crates/beta/src/lib.rs::private",
                                             "file_path": "ws/crates/beta/src/lib.rs",
                                             "kind": "function", "name": "private"}]
    print(json.dumps({"freshness": {"exact": True}, "changed_files": ["ws/crates/beta/src/lib.rs"],
                      "changed_symbols": symbols}))
else:
    name = "x'); rm -rf /; ('" if mode == "badname" else "covers_private"
    print(json.dumps({"test_targets": [{"file": "ws/crates/beta/src/tests.rs",
                                        "functions": [name]}],
                      "uncovered": [] if mode != "uncovered" else ["ws/crates/beta/src/lib.rs::private"]}))
PY
chmod +x "$root/bin/gortex"
printf 'fn private_four() {}\n' >>"$ws/crates/beta/src/lib.rs"
status=0
out=$(cd "$ws" && env PATH="$root/bin:$PATH" "$script" --dry-run 2>&1) || status=$?
has 'gortex: narrowed to 1 mapped tests' 'gortex narrowing'
has "--lib --bins -E '(package(beta) & test(/(^|::)covers_private\$/))'" 'gortex filter'
out=$(cd "$ws" && env PATH="$root/bin:$PATH" "$script" --dry-run --category all 2>&1)
lacks ' -E ' 'gortex never narrows all'
out=$(cd "$ws" && env FAKE_GORTEX_MODE=uncovered PATH="$root/bin:$PATH" "$script" --dry-run 2>&1)
has 'fell back to whole packages (1 changed symbols have no mapped test)' 'gortex uncovered'
lacks ' -E ' 'gortex uncovered'
printf 'fn more() {}\n' >>"$ws/crates/alpha/src/lib.rs"
out=$(cd "$ws" && env PATH="$root/bin:$PATH" "$script" --dry-run 2>&1)
has 'Gortex did not see the change to crates/alpha/src/lib.rs' 'gortex missed a file'
git -C "$ws" checkout -q -- crates/alpha
out=$(cd "$ws" && env FAKE_GORTEX_MODE=nosymbol PATH="$root/bin:$PATH" "$script" --dry-run 2>&1)
has 'no changed symbol reported in crates/beta/src/lib.rs' 'gortex reports no symbol'
out=$(cd "$ws" && env FAKE_GORTEX_MODE=badname PATH="$root/bin:$PATH" "$script" --dry-run 2>&1)
has 'fell back to whole packages (unexpected test name from Gortex)' 'gortex bad name'
if printf '%s\n' "$out" | grep '^+ ' | grep -q 'rm -rf'; then
  fail 'gortex bad name reached the command'
fi
printf 'data\n' >"$ws/crates/beta/data.txt"
out=$(cd "$ws" && env PATH="$root/bin:$PATH" "$script" --dry-run 2>&1)
has 'fell back to whole packages (non-Rust change crates/beta/data.txt)' 'gortex non-Rust change'
rm "$ws/crates/beta/data.txt"
out=$(cd "$ws" && env FAKE_GORTEX_MODE=slow AFFECTED_TESTS_GORTEX_TIMEOUT=1 PATH="$root/bin:$PATH" "$script" --dry-run 2>&1)
has 'fell back to whole packages (no answer within 1s)' 'gortex timeout'
reset

# Errors.
run --dry-run --package no-such-crate
[ "$status" -eq 2 ] || fail "unknown package: exit $status"
has 'not a workspace package: no-such-crate' 'unknown package'
run --dry-run --category timing
[ "$status" -eq 2 ] || fail "timing category: exit $status"
run --dry-run --base no-such-ref
[ "$status" -eq 2 ] || fail "unknown base: exit $status"

# --- Machine-wide lock -------------------------------------------------------------------

# A second run waits while a live process holds the lock, then breaks it once that process
# is gone, and releases its own lock on exit. The commands are replaced with `true`.
lock=$root/lock
mkdir "$lock"
sleep 30 &
holder=$!
printf '%s /elsewhere\n' "$holder" >"$lock/owner"
(cd "$ws" && AFFECTED_TESTS_LOCK=$lock AFFECTED_TESTS_RUNNER=true \
  "$script" --no-gortex --package alpha >"$root/locked.out" 2>&1) &
waiter=$!
sleep 2
out=$(cat "$root/locked.out")
kill -0 "$waiter" 2>/dev/null || fail "lock: the second run did not wait"
has "waiting for the run of pid $holder in /elsewhere" 'lock'
lacks '+ cargo' 'lock'
kill "$holder"
wait "$holder" 2>/dev/null || true
wait "$waiter" || fail "lock: the second run failed"
out=$(cat "$root/locked.out")
has '+ cargo nextest run' 'lock'
[ ! -e "$lock" ] || fail "lock: not released"

# A lock without an owner, older than a minute, is stale.
mkdir "$lock"
touch -t 200001010000 "$lock"
status=0
out=$(cd "$ws" && AFFECTED_TESTS_LOCK=$lock AFFECTED_TESTS_RUNNER=true \
  "$script" --no-gortex --package alpha 2>&1) || status=$?
[ "$status" -eq 0 ] || fail "ownerless lock: exit $status"
has '+ cargo nextest run' 'ownerless lock'
[ ! -e "$lock" ] || fail "ownerless lock: not released"

# An integration run of a package that spawns workspace programs builds them first.
run --dry-run --category integration --package alpha
lacks 'cargo build' 'integration build'
mkdir -p "$ws/crates/agentic-org/src"
printf '[package]\nname = "agentic-org"\nversion = "0.0.0"\nedition = "2021"\n' \
  >"$ws/crates/agentic-org/Cargo.toml"
printf 'fn main() {}\n' >"$ws/crates/agentic-org/src/main.rs"
run --dry-run --category integration --package agentic-org
has '+ cargo build --locked --bins -p agentic-org -p agentic-org-web' 'integration build'

# A unit run of org-host builds the examples its tests spawn.
mkdir -p "$ws/crates/org-host/src"
printf '[package]\nname = "org-host"\nversion = "0.0.0"\nedition = "2021"\n' \
  >"$ws/crates/org-host/Cargo.toml"
: >"$ws/crates/org-host/src/lib.rs"
run --dry-run --category unit --package org-host
has '+ cargo build --locked --bins -p agentic-org -p agentic-org-web -p agentic-org-office -p agent-os -p org-host --examples' 'org-host build'

# An integration run builds the examples of an affected crates/ package and apps/ package.
mkdir -p "$ws/crates/with-examples/src" "$ws/crates/with-examples/examples" \
  "$ws/apps/app-examples/src" "$ws/apps/app-examples/examples"
for pkg in crates/with-examples apps/app-examples; do
  printf '[package]\nname = "%s"\nversion = "0.0.0"\nedition = "2021"\n' "${pkg#*/}" \
    >"$ws/$pkg/Cargo.toml"
  : >"$ws/$pkg/src/lib.rs"
  printf 'fn main() {}\n' >"$ws/$pkg/examples/demo.rs"
done
printf '[workspace]\nmembers = ["crates/*", "apps/app-examples"]\nresolver = "2"\n' >"$ws/Cargo.toml"
run --dry-run --category integration --package with-examples
has '+ cargo build --locked -p with-examples --examples' 'crates examples'
run --dry-run --category integration --package app-examples
has '+ cargo build --locked -p app-examples --examples' 'apps examples'
run --dry-run --category integration --package alpha
lacks 'cargo build --locked -p alpha --examples' 'no examples'
run --dry-run --category unit --package app-examples
lacks 'cargo build --locked -p app-examples --examples' 'unit run'

# --- nextest.toml ------------------------------------------------------------------------

# Every copy of the perf filterset is the same expression, the profiles exist, and the perf
# tests are a test group of one thread.
python3 - "$repo/.config/nextest.toml" <<'PY' || fail "nextest.toml categories"
import re, sys, tomllib
config = tomllib.load(open(sys.argv[1], "rb"))
profiles = config["profile"]
for name in ("default", "unit", "integration", "gates", "perf", "scheduled", "scheduled-perf"):
    assert name in profiles, name
assert config["test-groups"]["perf"]["max-threads"] == 1
squash = lambda s: re.sub(r"\s+", " ", s).strip()
perf = squash(profiles["perf"]["default-filter"])
assert squash(profiles["scheduled-perf"]["default-filter"]) == perf
override = profiles["default"]["overrides"][0]
assert override["test-group"] == "perf" and squash(override["filter"]) == perf
for name in ("default", "unit", "integration"):
    assert ("not ( " + perf + " )") in squash(profiles[name]["default-filter"]), name
assert profiles["perf"]["test-threads"] == 1 and profiles["scheduled-perf"]["test-threads"] == 1
gates = squash(profiles["gates"]["default-filter"])
for gate in ("file_size_ratchet", "vsa_structure", "rust_hygiene", "platform_conditionals",
             "libc_only"):
    assert "binary_id(org-platform::%s)" % gate in gates, gate
for gate in ("org-office::engine_boundary", "org-host::engine_boundary",
             "agentic-org-web::dependency_closure"):
    assert "binary_id(%s)" % gate in gates, gate
    assert "binary_id(%s)" % gate in squash(profiles["integration"]["default-filter"]), gate
assert profiles["scheduled"]["fail-fast"] is False
for name in ("scheduled", "scheduled-perf"):
    assert profiles[name]["slow-timeout"]["terminate-after"] >= 1, name
PY

printf 'ok\n'
