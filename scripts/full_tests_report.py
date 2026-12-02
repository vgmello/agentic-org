#!/usr/bin/env python3
"""Turns the results of a scheduled full test run into Backlog bugs.

Used by scripts/scheduled-full-tests.sh. It reads nextest JUnit reports and a doctest log,
then, for each failing test, creates a Backlog bug or appends a note to the open bug that
already tracks it. For each open bug whose test passed in this run, it appends a note
saying so (once per change of state). It never closes a bug.

Each bug carries a stable key line in its description, `Full-test key: `<key>``, where the
key is `<nextest binary id> <test name>` (`<package>::doctest <name>` for a doctest). The
key finds the open bug of a test again in later runs.
"""

from __future__ import annotations

import argparse
import datetime
import json
import os
import re
import subprocess
import sys
import xml.etree.ElementTree as ET
from dataclasses import dataclass

KEY_LINE = re.compile(r"^Full-test key: `([^`]+)`\s*$", re.M)
STATE_LINE = re.compile(r"^- (\S+) v1 \S+: (FAILS|passes)\b", re.M)
STAMP = "%Y%m%dT%H%M%SZ"
NOTE_INTERVAL = datetime.timedelta(hours=24)
EXCERPT_BYTES = 2000
AC = "The test passes on v1, or is fixed or removed with a reason"


@dataclass
class Result:
    key: str
    package: str
    test: str
    perf: bool
    failed: bool
    output: str = ""


@dataclass
class Bug:
    id: str
    key: str | None
    notes: str


# --- Results ---------------------------------------------------------------------------


def read_junit(path: str, perf: bool) -> list[Result]:
    results = []
    tree = ET.parse(path)
    for case in tree.iter("testcase"):
        binary_id = case.get("classname") or ""
        name = case.get("name") or ""
        if not binary_id or not name or case.find("skipped") is not None:
            continue
        problems = [case.find(tag) for tag in ("failure", "error")]
        problems = [p for p in problems if p is not None]
        output = ""
        if problems:
            parts = []
            for p in problems:
                parts.append(p.get("message") or "")
                parts.append(p.text or "")
            for tag in ("system-out", "system-err"):
                node = case.find(tag)
                if node is not None and node.text:
                    parts.append(node.text)
            output = "\n".join(x for x in parts if x)
        results.append(Result(key=f"{binary_id} {name}", package=binary_id.split("::")[0],
                              test=name, perf=perf, failed=bool(problems), output=output))
    return results


DOCTEST_SUITE = re.compile(r"^\s*Doc-tests (\S+)\s*$")
DOCTEST_RESULT = re.compile(r"^test (.+?) \.\.\. (ok|FAILED|ignored)\s*$")
DOCTEST_STDOUT = re.compile(r"^---- (.+?) stdout ----\s*$")


def read_doctests(path: str, crate_packages: dict[str, str]) -> list[Result]:
    """Parses `cargo test --doc` output: one suite per `Doc-tests <crate>` header."""
    results: list[Result] = []
    package = None
    outputs: dict[tuple[str, str], list[str]] = {}
    capturing = None
    with open(path, errors="replace") as f:
        for raw in f:
            line = raw.rstrip("\n")
            m = DOCTEST_SUITE.match(line)
            if m:
                package = crate_packages.get(m.group(1), m.group(1).replace("_", "-"))
                capturing = None
                continue
            if package is None:
                continue
            m = DOCTEST_RESULT.match(line)
            if m and m.group(2) != "ignored":
                results.append(Result(key=f"{package}::doctest {m.group(1)}", package=package,
                                      test=m.group(1), perf=False, failed=m.group(2) == "FAILED"))
                continue
            m = DOCTEST_STDOUT.match(line)
            if m:
                capturing = (package, m.group(1))
                outputs[capturing] = []
                continue
            if capturing is not None:
                if line.startswith("failures:") or line.startswith("test result:"):
                    capturing = None
                else:
                    outputs[capturing].append(line)
    for r in results:
        if r.failed:
            r.output = "\n".join(outputs.get((r.package, r.test), []))
    # The key leaves out "(line N)", so lines added above a doctest keep its key; several
    # doctests of one item are numbered in line order.
    named: dict[tuple[str, str], list[Result]] = {}
    for r in results:
        named.setdefault((r.package, re.sub(r"\s*\(line \d+\)", "", r.test)), []).append(r)
    for (package, name), group in named.items():
        group.sort(key=lambda r: int((re.search(r"\(line (\d+)\)", r.test) or [0, 0])[1]))
        for index, r in enumerate(group, 1):
            r.test = name if len(group) == 1 else f"{name} #{index}"
            r.key = f"{package}::doctest {r.test}"
    return results


# --- Redaction and excerpts -------------------------------------------------------------

SECRET_NAME = (r"(?:[a-z0-9_-]*(?:token|secret|passw(?:or)?d|api[_-]?key|access[_-]?key|"
               r"private[_-]?key|credential|cookie|session[_-]?id|signature|bearer)[a-z0-9_-]*)")
REDACTIONS = [
    (re.compile(r"-----BEGIN [A-Z0-9 ]*-----.*?(?:-----END [A-Z0-9 ]*-----|\Z)", re.S),
     "[REDACTED PEM BLOCK]"),
    (re.compile(r"(?i)\b(authorization|proxy-authorization|x-api-key|cookie|set-cookie)"
                r"(\s*[:=]\s*)[^\r\n]*"), r"\1\2[REDACTED]"),
    (re.compile(r"(?i)\bbearer\s+[A-Za-z0-9._~+/=-]+"), "Bearer [REDACTED]"),
    (re.compile(r"(?i)([\"']?" + SECRET_NAME + r"[\"']?\s*[:=]\s*)([\"'])(?:\\.|(?!\2).)*\2"),
     r"\1\2[REDACTED]\2"),
    (re.compile(r"(?i)(\b" + SECRET_NAME + r"\s*[:=]\s*)[^\s\"',;&]+"), r"\1[REDACTED]"),
    (re.compile(r"(?i)([?&](?:token|access_token|sig|signature|key|code)=)[^&\s]+"),
     r"\1[REDACTED]"),
    (re.compile(r"\b([a-z][a-z0-9+.-]*://)[^/\s:@]+:[^/\s@]+@", re.I), r"\1[REDACTED]@"),
    (re.compile(r"\b(?:ghp|gho|ghs|ghu|github_pat|sk|xox[abp])[-_][A-Za-z0-9_-]{16,}"),
     "[REDACTED TOKEN]"),
    (re.compile(r"[A-Za-z0-9+/=_-]{32,}"), lambda m: redact_opaque(m.group(0))),
]


def redact_opaque(value: str) -> str:
    """Redacts a long opaque value (a key, token or digest), but not an identifier made of
    words (`a_search_over_hundreds_of_documents`) or a path of short segments."""
    if value.count("_") >= 3 or value.count("-") >= 3:
        return value
    if "/" in value and all(len(part) < 32 for part in value.split("/")):
        return value
    digits = sum(c.isdigit() for c in value)
    letters = sum(c.isalpha() for c in value)
    if digits >= 4 and letters >= 4:
        return "[REDACTED LONG VALUE]"
    return value


def redact(text: str) -> str:
    for pattern, replacement in REDACTIONS:
        text = pattern.sub(replacement, text)
    home = os.path.expanduser("~")
    if home and home != "/":
        text = text.replace(home, "~")
    return text


def excerpt(output: str, limit: int = EXCERPT_BYTES) -> str:
    """The redacted panic or failure lines of `output`, at most `limit` UTF-8 bytes."""
    lines = output.splitlines()
    start = next((i for i, l in enumerate(lines) if "panicked at" in l), None)
    if start is None:
        start = next((i for i, l in enumerate(lines) if "error" in l.lower()), 0)
    text = redact("\n".join(lines[start:]).strip()) or "(no output captured)"
    text = text.replace("```", "'''")
    text = "\n".join("- - -" if l.strip() == "---" else l for l in text.splitlines())
    suffix = "\n… [truncated]"
    data = text.encode()
    if len(data) <= limit:
        return text
    cut = data[: max(0, limit - len(suffix.encode()))].decode("utf-8", errors="ignore")
    return cut + suffix


# --- Backlog ----------------------------------------------------------------------------


class Backlog:
    def __init__(self, binary: str, root: str, dry_run: bool):
        self.binary, self.root, self.dry_run = binary, root, dry_run
        self.actions: list[str] = []

    def run(self, args: list[str], write: bool) -> str:
        if write and self.dry_run:
            return ""
        done = subprocess.run([self.binary] + args, cwd=self.root, capture_output=True,
                              text=True)
        if done.returncode != 0:
            raise RuntimeError("backlog %s failed: %s" % (args[:2], done.stderr.strip()[:500]))
        return done.stdout

    def open_test_bugs(self) -> list[Bug]:
        bugs, skip = [], 0
        while True:
            listed = json.loads(self.run(
                ["task", "list", "--type", "bug", "--labels", "test-failure",
                 "--exclude-status", "Done", "--json", "--max-count", "100", "--skip",
                 str(skip)], write=False))
            for task in listed.get("tasks", []):
                if task.get("archived"):
                    continue
                view = json.loads(self.run(["task", "view", task["id"], "--json"],
                                           write=False))["task"]
                m = KEY_LINE.search(view.get("description") or "")
                bugs.append(Bug(id=view["id"], key=m.group(1) if m else None,
                                notes=view.get("implementationNotes") or ""))
            nxt = listed.get("nextSkip")
            if nxt is None or nxt <= skip:
                return bugs
            skip = nxt

    def create(self, title: str, description: str, labels: list[str], notes: str) -> None:
        self.run(["task", "create", title, "--type", "bug", "--labels", ",".join(labels),
                  "--description", description, "--ac", AC, "--notes", notes, "--plain"],
                 write=True)
        self.actions.append("create bug %r labels=%s" % (title, ",".join(labels)))

    def note(self, bug: Bug, text: str, why: str) -> None:
        self.run(["task", "edit", bug.id, "--append-notes", text, "--plain"], write=True)
        self.actions.append("append note to %s (%s): %s" % (bug.id, why, text))


def last_state(notes: str) -> tuple[str | None, str | None]:
    """The stamp and state (FAILS or passes) of the newest state line in `notes`."""
    states = STATE_LINE.findall(notes)
    return states[-1] if states else (None, None)


def due(stamp: str, since: str | None) -> bool:
    """Whether a day has passed since the `since` stamp (always, when it is unreadable)."""
    try:
        then = datetime.datetime.strptime(since or "", STAMP)
        now = datetime.datetime.strptime(stamp, STAMP)
    except ValueError:
        return True
    return now - then >= NOTE_INTERVAL


def sync(results: list[Result], backlog: Backlog, commit: str, stamp: str, run_dir: str) -> None:
    short = commit[:12]
    log = os.path.join(run_dir, "logs")
    bugs = backlog.open_test_bugs()
    by_key = {b.key: b for b in bugs if b.key}
    failing = {r.key: r for r in results if r.failed}
    passing = {r.key for r in results if not r.failed} - set(failing)

    for key, r in sorted(failing.items()):
        state_line = f"- {stamp} v1 {short}: FAILS (log: {log})"
        if key in by_key:
            # One note a day for a test that keeps failing; at once when it fails again.
            since, state = last_state(by_key[key].notes)
            if state != "FAILS":
                backlog.note(by_key[key], state_line, "failing again")
            elif due(stamp, since):
                backlog.note(by_key[key], state_line, "still failing")
            continue
        kind = "Perf budget failure" if r.perf else "Test failure"
        title = f"{kind}: {r.test} in {r.package}"
        labels = ["test-failure", r.package] + (["perf"] if r.perf else [])
        description = "\n".join([
            f"The scheduled full test run (scripts/scheduled-full-tests.sh) found this "
            f"{'performance-budget ' if r.perf else ''}test failing on v1.",
            "",
            f"Full-test key: `{key}`",
            f"- Package: `{r.package}`",
            f"- Test: `{r.test}`",
            f"- v1 commit: `{commit}`",
            f"- Run: {stamp}; logs: `{log}`",
            "",
            "Failure excerpt (redacted, bounded):",
            "",
            "```text",
            excerpt(r.output),
            "```",
        ])
        backlog.create(title, description, labels, state_line)

    for bug in bugs:
        if bug.key in passing and last_state(bug.notes)[1] != "passes":
            backlog.note(bug, f"- {stamp} v1 {short}: passes (log: {log})", "passes now")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--junit", action="append", default=[], help="nextest JUnit report")
    parser.add_argument("--perf-junit", action="append", default=[],
                        help="nextest JUnit report of the perf profile")
    parser.add_argument("--doctest-log", action="append", default=[])
    parser.add_argument("--metadata", help="cargo metadata JSON (maps doctest crates)")
    parser.add_argument("--commit", required=True)
    parser.add_argument("--stamp", required=True)
    parser.add_argument("--run-dir", required=True)
    parser.add_argument("--backlog-root", required=True)
    parser.add_argument("--backlog-bin", default="backlog")
    parser.add_argument("--summary", help="write a JSON summary of the results here")
    parser.add_argument("--dry-run", action="store_true",
                        help="read Backlog but create and edit nothing; print the actions")
    args = parser.parse_args()

    crate_packages = {}
    if args.metadata:
        meta = json.load(open(args.metadata))
        for p in meta["packages"]:
            for t in p["targets"]:
                if "lib" in t["kind"] or "proc-macro" in t["kind"]:
                    crate_packages[t["name"].replace("-", "_")] = p["name"]

    results: list[Result] = []
    for path in args.junit:
        results += read_junit(path, perf=False)
    for path in args.perf_junit:
        results += read_junit(path, perf=True)
    for path in args.doctest_log:
        results += read_doctests(path, crate_packages)

    failed = [r for r in results if r.failed]
    print("results: %d tests, %d failed" % (len(results), len(failed)))
    for r in failed:
        print("  FAILED %s%s" % (r.key, " (perf)" if r.perf else ""))
    if args.summary:
        with open(args.summary, "w") as f:
            json.dump({"commit": args.commit, "stamp": args.stamp, "tests": len(results),
                       "failed": [{"key": r.key, "package": r.package, "test": r.test,
                                   "perf": r.perf} for r in failed]}, f, indent=2)

    backlog = Backlog(args.backlog_bin, args.backlog_root, args.dry_run)
    try:
        sync(results, backlog, args.commit, args.stamp, args.run_dir)
    except (RuntimeError, ValueError, KeyError) as error:
        print("full-tests: Backlog update failed: %s" % error, file=sys.stderr)
        for action in backlog.actions:
            print("  done before the failure: " + action, file=sys.stderr)
        return 3
    prefix = "would " if args.dry_run else ""
    for action in backlog.actions:
        print(prefix + action)
    if not backlog.actions:
        print("Backlog: nothing to change")
    return 0


if __name__ == "__main__":
    sys.exit(main())
