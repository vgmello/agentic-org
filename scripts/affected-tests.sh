#!/usr/bin/env bash
# Runs only the tests a change affects, by category. See DEVELOPMENT.md, "Required local checks".
#
# The change is every file that differs from the merge-base of --base and HEAD: commits,
# staged and unstaged edits, and untracked files. Each changed file maps to the workspace
# package whose directory holds it (`cargo metadata --no-deps`). Files outside every package
# (docs, scripts) select no Rust tests. With --dependents, or when a package's public API
# changed, the packages that depend on it directly (normal, dev or build dependency; depth 1)
# are added. The categories are cargo-nextest profiles in .config/nextest.toml.
#
# Needs git, python3, cargo and cargo-nextest.

set -euo pipefail

usage() {
  cat <<'EOF'
Usage: scripts/affected-tests.sh [--base <ref>] [--category <category>] [--dependents]
                                 [--package <name>]... [--files-from <file>]
                                 [--dry-run]

Runs the full selected test category for each workspace package a change affects.

  --base <ref>         compare with the merge-base of <ref> and HEAD (default: origin/v1)
  --category <name>    unit         lib and bin tests, and doctests (default)
                       integration  tests/ targets, without the gates
                       gates        mechanical architecture gates: the org-platform gates always,
                                    engine_boundary and dependency_closure when their crate is
                                    affected
                       perf         performance-budget tests, serially and alone
                       ui           the apps/agentic-org-ui checks, when the UI changed
                       all          unit, integration, gates, then perf; prints the UI
                                    checks when the UI changed
  --dependents         add the direct dependents of every changed package (otherwise only of
                       packages whose public API changed)
  --package <name>     add a package (repeatable), e.g. after a Cargo.lock change
  --files-from <file>  take the changed paths from <file> ('-' for stdin) instead of git
  --dry-run            print the selection and the commands without running them
  -h, --help           show this help

Never run `cargo test --workspace`: the full suite runs on a schedule
(scripts/scheduled-full-tests.sh).
EOF
}

die() {
  printf 'affected-tests: %s\n' "$1" >&2
  exit 2
}

base_ref=origin/v1
category=unit
dependents=0
dry_run=0
files_from=
extra_packages=()

while [ $# -gt 0 ]; do
  case "$1" in
    --base) [ $# -ge 2 ] || die "--base needs a ref"; base_ref=$2; shift 2 ;;
    --base=*) base_ref=${1#--base=}; shift ;;
    --category) [ $# -ge 2 ] || die "--category needs a name"; category=$2; shift 2 ;;
    --category=*) category=${1#--category=}; shift ;;
    --dependents) dependents=1; shift ;;
    --package|-p) [ $# -ge 2 ] || die "--package needs a name"; extra_packages+=("$2"); shift 2 ;;
    --package=*) extra_packages+=("${1#--package=}"); shift ;;
    --files-from) [ $# -ge 2 ] || die "--files-from needs a file"; files_from=$2; shift 2 ;;
    --files-from=*) files_from=${1#--files-from=}; shift ;;
    --dry-run) dry_run=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) usage >&2; die "unknown argument: $1" ;;
  esac
done

case "$category" in
  unit|integration|gates|perf|ui|all) ;;
  timing) die "the timing category is named perf" ;;
  *) die "unknown category: $category (unit, integration, gates, perf, ui or all)" ;;
esac

root=$(git rev-parse --show-toplevel 2>/dev/null) || die "run inside a git checkout"
cd "$root"

work=$(mktemp -d "${TMPDIR:-/tmp}/affected-tests.XXXXXX")
trap 'rm -rf "$work"' EXIT

# --- The change --------------------------------------------------------------------------

merge_base=
if [ -n "$files_from" ]; then
  if [ "$files_from" = - ]; then
    cat >"$work/changed"
  else
    [ -f "$files_from" ] || die "no such file: $files_from"
    cat "$files_from" >"$work/changed"
  fi
  base_label="paths from ${files_from}"
else
  git rev-parse --verify -q "${base_ref}^{commit}" >/dev/null \
    || die "unknown base ref '$base_ref' (fetch it, or pass --base <ref>)"
  merge_base=$(git merge-base "$base_ref" HEAD) || die "no merge-base of $base_ref and HEAD"
  {
    # Commits since the merge-base plus staged and unstaged edits, old and new rename paths.
    git diff --name-only --no-renames "$merge_base"
    git ls-files --others --exclude-standard
  } >"$work/changed"
  base_label="$(git rev-parse --short "$merge_base") (merge-base of $base_ref and HEAD)"
fi
sort -u "$work/changed" | sed '/^$/d' >"$work/changed.sorted"

cargo metadata --no-deps --format-version 1 >"$work/metadata.json" 2>"$work/metadata.err" \
  || { cat "$work/metadata.err" >&2; die "cargo metadata failed"; }

# --- Packages ----------------------------------------------------------------------------

# Prints, one per line:
#   PKG <name> <reason>     a selected package and why
#   DOC <name>              a selected package whose library has doctests
#   LIB <name>              a selected package with a library target
#   UI <path>               a changed path in apps/agentic-org-ui
#   RUST <path>             a changed path that feeds the gates (Rust, manifests, gate lists)
#   WORKSPACE <path>        a changed workspace-wide build input
#   UNKNOWN <name>          a --package that is not a workspace member
python3 - "$work/metadata.json" "$work/changed.sorted" "$merge_base" "$dependents" \
  ${extra_packages[@]+"${extra_packages[@]}"} >"$work/selection" <<'PY'
import json, os, re, subprocess, sys

metadata_path, changed_path, merge_base, dependents = sys.argv[1:5]
requested = sys.argv[5:]
meta = json.load(open(metadata_path))
root = meta["workspace_root"].rstrip("/") + "/"
members = set(meta["workspace_members"])

packages = {}  # name -> (relative directory, has lib, workspace dependency names)
for p in meta["packages"]:
    if p["id"] not in members:
        continue
    directory = os.path.dirname(p["manifest_path"])
    rel = os.path.relpath(directory, root.rstrip("/"))
    kinds = {k for t in p["targets"] for k in t["kind"]}
    deps = {d["name"] for d in p["dependencies"] if d.get("path")}
    packages[p["name"]] = ("" if rel == "." else rel + "/", "lib" in kinds or "proc-macro" in kinds, deps)

def owner(path):
    best = None
    for name, (rel, _, _) in packages.items():
        if rel and path.startswith(rel) and (best is None or len(rel) > len(packages[best][0])):
            best = name
    return best

WORKSPACE_INPUTS = re.compile(
    r"^(Cargo\.toml|Cargo\.lock|rust-toolchain(\.toml)?|\.cargo/.*|\.config/nextest\.toml"
    r"|clippy\.toml|\.clippy\.toml|rustfmt\.toml|\.rustfmt\.toml|deny\.toml)$")
GATE_LISTS = re.compile(r"^\.github/[^/]+\.allow$")
TEST_PATH = re.compile(r"(^|/)(tests|[^/]+_tests|[^/]+-tests)(/|\.rs$)")
PUBLIC_LINE = re.compile(r"^[+-]\s*pub(\s|$)")

changed = [line.rstrip("\n") for line in open(changed_path) if line.strip()]
out = []
reasons = {}
for path in changed:
    if path.startswith("apps/agentic-org-ui/"):
        out.append("UI " + path)
        continue
    if WORKSPACE_INPUTS.match(path):
        out.append("WORKSPACE " + path)
        out.append("RUST " + path)
        continue
    if GATE_LISTS.match(path):
        out.append("RUST " + path)
        continue
    name = owner(path)
    if name is None:
        continue
    reasons.setdefault(name, set()).add("changed")
    if path.endswith(".rs") or path.endswith("Cargo.toml"):
        out.append("RUST " + path)

# Files a package compiles in from outside its folder: include_str!/include_bytes! of a
# literal path (relative to the including file) or of
# concat!(env!("CARGO_MANIFEST_DIR"), "...") (relative to the package).
INCLUDE = re.compile(r'include_(?:str|bytes)!\s*\(\s*(?:"([^"]+)"|concat!\s*\(\s*'
                     r'env!\s*\(\s*"CARGO_MANIFEST_DIR"\s*\)\s*,\s*"([^"]+)"\s*\))')

def includers():
    """Workspace-relative included path -> packages that include it."""
    table = {}
    for name, (rel, _, _) in packages.items():
        for directory, subdirs, files in os.walk(rel or "."):
            subdirs[:] = [d for d in subdirs if d not in ("target", "node_modules", ".git")]
            for file in files:
                path = os.path.join(directory, file)
                if not file.endswith(".rs") or owner(os.path.normpath(path)) != name:
                    continue
                for m in INCLUDE.finditer(open(path, errors="replace").read()):
                    base = directory if m.group(1) else rel
                    target = os.path.normpath(os.path.join(base, (m.group(1) or m.group(2)).lstrip("/")))
                    table.setdefault(target, set()).add(name)
    return table

included = includers()
for path in changed:
    for name in included.get(os.path.normpath(path), ()):
        if name != owner(path):
            reasons.setdefault(name, set()).add("includes " + path)

def public_api_changed(name):
    """Whether a change to `name` may affect its dependents: a `pub` item line added or
    removed under src/ (outside test-only files), or its manifest changed."""
    rel = packages[name][0]
    mine = [p for p in changed if p.startswith(rel)]
    if rel + "Cargo.toml" in mine:
        return True
    sources = [p for p in mine if p.startswith(rel + "src/") and p.endswith(".rs")
               and not TEST_PATH.search(p[len(rel):])]
    if not sources:
        return False
    if not merge_base:
        return False  # --files-from: no diff to read; use --dependents
    diff = subprocess.run(["git", "diff", "--no-renames", "-U0", merge_base, "--"] + sources,
                          capture_output=True, text=True, errors="replace").stdout
    for line in diff.splitlines():
        if line.startswith(("+++", "---")):
            continue
        if PUBLIC_LINE.match(line):
            return True
    tracked = set(subprocess.run(["git", "ls-files", "--"] + sources, capture_output=True,
                                 text=True).stdout.split())
    for path in sources:
        if path not in tracked and os.path.isfile(path):
            with open(path, errors="replace") as f:
                if any(re.match(r"\s*pub(\s|$)", l) for l in f):
                    return True
    return False

for name in requested:
    if name not in packages:
        out.append("UNKNOWN " + name)
        continue
    reasons.setdefault(name, set()).add("requested")

changed_packages = sorted(n for n, r in reasons.items() if "changed" in r)
for name in changed_packages:
    api = public_api_changed(name)
    if api:
        reasons[name].add("public API changed")
    if api or dependents == "1":
        for other, (_, _, deps) in packages.items():
            if name in deps and other != name:
                reasons.setdefault(other, set()).add("dependent of " + name)

FENCE = re.compile(r"\s*//[/!]\s?```(.*)$")

def has_doctests(name):
    """Whether the library of `name` has a Rust code block in its doc comments."""
    if not packages[name][1]:
        return False
    for directory, subdirs, files in os.walk(os.path.join(packages[name][0], "src")):
        subdirs.sort()
        for file in sorted(files):
            if not file.endswith(".rs"):
                continue
            inside = False
            with open(os.path.join(directory, file), errors="replace") as f:
                for line in f:
                    m = FENCE.match(line)
                    if not m:
                        continue
                    if not inside:
                        words = [w for w in re.split(r"[\s,]+", m.group(1).strip()) if w]
                        if (not words or words[0] == "rust" or words[0] in
                                ("no_run", "should_panic", "compile_fail")) \
                                and "ignore" not in words:
                            return True
                    inside = not inside
    return False

for name in sorted(reasons):
    out.append("PKG %s %s" % (name, ", ".join(sorted(reasons[name]))))
    if has_doctests(name):
        out.append("DOC " + name)
    if packages[name][1]:
        out.append("LIB " + name)
print("\n".join(out))
PY

unknown=$(sed -n 's/^UNKNOWN //p' "$work/selection")
[ -z "$unknown" ] || die "not a workspace package: $(printf '%s' "$unknown" | tr '\n' ' ')"

packages=$(sed -n 's/^PKG \([^ ]*\) .*/\1/p' "$work/selection")
doctest_packages=$(sed -n 's/^DOC //p' "$work/selection")
library_packages=$(sed -n 's/^LIB //p' "$work/selection")
ui_changed=$(grep -c '^UI ' "$work/selection" || true)
rust_changed=$(grep -c '^RUST ' "$work/selection" || true)
workspace_inputs=$(sed -n 's/^WORKSPACE //p' "$work/selection")

has_package() {
  printf '%s\n' "$packages" | grep -qx "$1"
}

# --- Commands ----------------------------------------------------------------------------

commands=()   # one shell-quoted command per entry, run with eval
# Every step reports all failures, and a step that selects no tests passes.
nextest="cargo nextest run --locked --no-fail-fast --no-tests=pass"
ui_commands=(
  "cd apps/agentic-org-ui && bun run lint"
  "cd apps/agentic-org-ui && bun run format:check"
  "cd apps/agentic-org-ui && bun run check"
  "cd apps/agentic-org-ui && bun run test"
  "cd apps/agentic-org-ui && bun run build"
)

package_flags() {
  local name flags=
  for name in "$@"; do
    flags="$flags -p $name"
  done
  printf '%s' "$flags"
}

# shellcheck disable=SC2086 # word splitting of package lists is intended
add_unit() {
  [ -n "$packages" ] || return 0
  local cmd
  # cargo refuses --lib when no selected package has a library.
  cmd="$nextest --profile unit$(package_flags $packages)"
  if [ -n "$library_packages" ]; then
    cmd="$cmd --lib"
  fi
  cmd="$cmd --bins"
  commands+=("$cmd")
  # nextest does not run doctests; cargo test does, for the packages that have them.
  if [ -n "$doctest_packages" ]; then
    commands+=("cargo test --locked --no-fail-fast --doc$(package_flags $doctest_packages)")
  fi
}

# shellcheck disable=SC2086
add_integration() {
  [ -n "$packages" ] || return 0
  commands+=("$nextest --profile integration$(package_flags $packages) --tests")
}

add_gates() {
  local cmd="$nextest --profile gates -p org-platform"
  local tests=" --test file_size_ratchet --test vsa_structure --test rust_hygiene"
  tests="$tests --test platform_conditionals --test libc_only"
  if has_package org-office || has_package org-host; then
    has_package org-office && cmd="$cmd -p org-office"
    has_package org-host && cmd="$cmd -p org-host"
    tests="$tests --test engine_boundary"
  fi
  if has_package agentic-org-web; then
    cmd="$cmd -p agentic-org-web"
    tests="$tests --test dependency_closure"
  fi
  commands+=("$cmd$tests")
}

# The packages that hold performance-budget tests: those the perf profile names.
perf_packages() {
  [ -f .config/nextest.toml ] || return 0
  awk '/^\[profile\.perf\]/ { on = 1; next } /^\[/ { on = 0 } on' .config/nextest.toml \
    | grep -o 'package([a-z0-9_-]*)' | sed 's/^package(//; s/)$//' | sort -u
}

# shellcheck disable=SC2086
add_perf() {
  local name selected=
  for name in $(perf_packages); do
    if has_package "$name"; then
      selected="$selected $name"
    fi
  done
  [ -n "$selected" ] || return 0
  commands+=("$nextest --profile perf$(package_flags $selected)")
}

gates_wanted() {
  [ -n "$packages" ] || [ "$rust_changed" -gt 0 ]
}

case "$category" in
  unit) add_unit ;;
  integration) add_integration ;;
  gates) add_gates ;;
  perf) add_perf ;;
  ui)
    if [ "$ui_changed" -gt 0 ]; then
      for cmd in "${ui_commands[@]}"; do
        commands+=("$cmd")
      done
    fi
    ;;
  all)
    add_unit
    add_integration
    if gates_wanted; then add_gates; fi
    add_perf
    ;;
esac

# --- Report ------------------------------------------------------------------------------

printf 'affected-tests: base %s\n' "$base_label"
printf 'changed files: %s\n' "$(wc -l <"$work/changed.sorted" | tr -d ' ')"
if [ -n "$packages" ]; then
  printf 'packages:\n'
  sed -n 's/^PKG \([^ ]*\) \(.*\)/  \1 (\2)/p' "$work/selection"
else
  printf 'packages: none\n'
fi
printf 'category: %s\n' "$category"
if [ -n "$workspace_inputs" ]; then
  printf 'note: workspace build inputs changed (%s); they select no package. Add packages with\n' \
    "$(printf '%s' "$workspace_inputs" | tr '\n' ' ' | sed 's/ $//')"
  printf '      --package; the scheduled full run covers the rest.\n'
fi
if [ "$ui_changed" -gt 0 ] && [ "$category" != ui ]; then
  printf 'UI changed: run scripts/affected-tests.sh --category ui, or:\n'
  for cmd in "${ui_commands[@]}"; do
    printf '  %s\n' "$cmd"
  done
  printf '  and the browser suites in DEVELOPMENT.md that cover the change\n'
fi

if [ ${#commands[@]} -eq 0 ]; then
  printf 'nothing to run\n'
  exit 0
fi

if [ "$dry_run" -eq 0 ] && [ "$category" != ui ] \
  && [ ! -f .config/nextest.toml ]; then
  die "this checkout has no .config/nextest.toml, which defines the categories"
fi

# One heavy run per machine, across worktrees: parallel runs only contend for the CPU.
# macOS has no flock, so the lock is a directory holding the owner's pid and worktree.
lock_dir=${XDG_RUNTIME_DIR:-/tmp}
if { [ ! -d "$lock_dir" ] || [ ! -w "$lock_dir" ] || [ ! -x "$lock_dir" ]; } \
  && [ -n "${TMPDIR:-}" ] && [ -d "$TMPDIR" ] && [ -w "$TMPDIR" ] && [ -x "$TMPDIR" ]; then
  lock_dir=$TMPDIR
fi
lock=${AFFECTED_TESTS_LOCK:-$lock_dir/agentic-org-affected-tests.lock}
take_lock() {
  local waited=0 holder
  [ -w "$(dirname "$lock")" ] && [ -x "$(dirname "$lock")" ] \
    || die "lock parent is not writable and searchable: $lock"
  until mkdir "$lock" 2>/dev/null; do
    holder=$(cat "$lock/owner" 2>/dev/null || true)
    # Stale: the holder is gone, or a run died before writing its owner a minute ago.
    if { [ -n "$holder" ] && ! kill -0 "${holder%% *}" 2>/dev/null; } \
      || { [ -z "$holder" ] && find "$lock" -maxdepth 0 -mmin +1 2>/dev/null | grep -q .; }; then
      # A rename, so a racing waiter cannot delete a lock taken meanwhile.
      mv "$lock" "$lock.stale.$$" 2>/dev/null && rm -rf "$lock.stale.$$"
      continue
    fi
    if [ "$waited" -eq 0 ] && [ -n "$holder" ]; then
      printf 'affected-tests: waiting for the run of pid %s in %s\n' "${holder%% *}" "${holder#* }"
      waited=1
    fi
    sleep 1
  done
  trap 'rm -rf "$work"; [ "$(cat "$lock/owner" 2>/dev/null)" != "$$ $root" ] || rm -rf "$lock"' EXIT
  printf '%s %s\n' "$$" "$root" >"$lock/owner"
}

# Integration tests spawn other workspace programs from the target folder they were built
# in; nextest builds only the selected packages' own, so build the ones they look for.
# org-host's unit tests spawn them too, plus its examples (recording_worker, fake_web).
build="cargo build --locked --bins -p agentic-org -p agentic-org-web -p agentic-org-office -p agent-os"
if has_package org-host; then
  commands=("$build -p org-host --examples" "${commands[@]}")
elif [ "$category" = integration ] || [ "$category" = all ]; then
  for name in agentic-org agentic-org-web agentic-org-office agent-os; do
    if has_package "$name"; then
      commands=("$build" "${commands[@]}")
      break
    fi
  done
fi

# Integration tests of any other affected crate may exec that crate's examples too
# (org-socket's confinement tests run gateway_confinement); build them up front.
if [ "$category" = integration ] || [ "$category" = all ]; then
  for name in $packages; do
    [ "$name" != org-host ] || continue
    # App crates (apps/) have examples too (agentic-org-web's csp_harness).
    for dir in crates apps; do
      if [ -d "$root/$dir/$name/examples" ]; then
        commands=("cargo build --locked -p $name --examples" "${commands[@]}")
        break
      fi
    done
  done
fi

# Bypass any rustc wrapper: an sccache rustc once hung at 0% CPU for 47 minutes holding the
# lock, and the incremental target folder already gives the reuse sccache would.
export RUSTC_WRAPPER=

[ "$dry_run" -eq 1 ] || take_lock
runner=${AFFECTED_TESTS_RUNNER:-eval}  # the self-test replaces the commands with `true`
failed=0
for cmd in "${commands[@]}"; do
  printf '+ %s\n' "$cmd"
  if [ "$dry_run" -eq 0 ]; then
    if ! ($runner "$cmd"); then
      failed=$((failed + 1))
    fi
  fi
done
if [ "$dry_run" -eq 1 ]; then
  printf 'dry run: nothing ran\n'
elif [ "$failed" -gt 0 ]; then
  printf 'affected-tests: %d of %d commands failed\n' "$failed" "${#commands[@]}" >&2
  exit 1
fi
