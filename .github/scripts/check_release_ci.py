#!/usr/bin/env python3
"""Refuse publication without successful CI for the exact release commit.

The canonical ci.yml defines the checks. Use the newest same-repository push or
manual run for this SHA, then its current attempt; PR runs and older green runs
cannot replace that evidence. All jobs returned for the attempt must succeed.
This is a point-in-time publication check, not a replacement for CI or tag rules.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import sys
import urllib.error
import urllib.parse
import urllib.request
from collections.abc import Callable

CI_PATH = ".github/workflows/ci.yml"
API_ROOT = "https://api.github.com"
PAGE_SIZE = 100
MAX_ITEMS = 1000
MAX_RESPONSE_BYTES = 4 * 1024 * 1024
SHA_RE = re.compile(r"[0-9a-f]{40}")
JsonGetter = Callable[[str], dict]


class ReleaseBlocked(Exception):
    """No complete, current, successful CI evidence is available."""


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        # Never forward the Actions token to a redirect target.
        return None


class GitHubAPI:
    def __init__(self, token: str = "") -> None:
        self.token = token
        self.opener = urllib.request.build_opener(NoRedirect())

    def get(self, path: str) -> dict:
        if not path.startswith("/repos/") or "\n" in path or "\r" in path:
            raise ReleaseBlocked("invalid GitHub API path")
        headers = {
            "Accept": "application/vnd.github+json",
            "X-GitHub-Api-Version": "2022-11-28",
            "User-Agent": "agentic-org-release-ci",
        }
        if self.token:
            headers["Authorization"] = f"Bearer {self.token}"
        request = urllib.request.Request(API_ROOT + path, headers=headers)
        try:
            with self.opener.open(request, timeout=15) as response:
                raw = response.read(MAX_RESPONSE_BYTES + 1)
            if len(raw) > MAX_RESPONSE_BYTES:
                raise ReleaseBlocked("GitHub API response exceeds the evidence limit")
            result = json.loads(raw)
        except urllib.error.HTTPError as exc:
            raise ReleaseBlocked(f"GitHub API returned HTTP {exc.code}") from None
        except (urllib.error.URLError, OSError, TimeoutError):
            raise ReleaseBlocked("GitHub API connection failed or timed out") from None
        except (ValueError, UnicodeError):
            raise ReleaseBlocked("GitHub API returned invalid JSON") from None
        if not isinstance(result, dict):
            raise ReleaseBlocked("GitHub API response must be an object")
        return result


def positive_int(value: object, field: str) -> int:
    if type(value) is not int or value < 1:
        raise ReleaseBlocked(f"missing or invalid {field}")
    return value


def list_all(get: JsonGetter, path: str, key: str) -> list[dict]:
    """Bounded pagination; incomplete/changing evidence never grants a pass."""
    items: list[dict] = []
    total = None
    separator = "&" if "?" in path else "?"
    for page in range(1, MAX_ITEMS // PAGE_SIZE + 1):
        result = get(f"{path}{separator}per_page={PAGE_SIZE}&page={page}")
        count, batch = result.get("total_count"), result.get(key)
        if type(count) is not int or not 0 <= count <= MAX_ITEMS:
            raise ReleaseBlocked("missing, invalid or excessive evidence count")
        if total is not None and count != total:
            raise ReleaseBlocked("evidence changed during pagination; retry")
        total = count
        if not isinstance(batch, list) or any(not isinstance(row, dict) for row in batch):
            raise ReleaseBlocked("invalid evidence page")
        if len(batch) > PAGE_SIZE or len(items) + len(batch) > total:
            raise ReleaseBlocked("inconsistent evidence count")
        items.extend(batch)
        ids = [positive_int(row.get("id"), "evidence id") for row in items]
        if len(ids) != len(set(ids)):
            raise ReleaseBlocked("duplicate evidence across pages")
        if len(items) == total:
            return items
        if len(batch) != PAGE_SIZE:
            raise ReleaseBlocked("incomplete evidence pagination")
    raise ReleaseBlocked("evidence pagination limit reached")


def validate_run(run: dict, repository: str, sha: str, workflow_id: int) -> None:
    for field in ("id", "run_number", "run_attempt"):
        positive_int(run.get(field), field)
    if (
        run.get("head_sha") != sha
        or run.get("workflow_id") != workflow_id
        or not isinstance(run.get("path"), str)
        or run["path"].split("@", 1)[0] != CI_PATH
        or run.get("event") not in ("push", "workflow_dispatch")
    ):
        raise ReleaseBlocked("CI run does not match the release SHA and canonical workflow")
    for field in ("repository", "head_repository"):
        value = run.get(field)
        name = value.get("full_name") if isinstance(value, dict) else None
        if not isinstance(name, str) or name.lower() != repository.lower():
            raise ReleaseBlocked("CI evidence is not from this repository")


def require_success(run: dict, repository: str) -> None:
    if run.get("status") != "completed" or run.get("conclusion") != "success":
        url = f"https://github.com/{repository}/actions/runs/{run['id']}"
        raise ReleaseBlocked(f"newest eligible CI run has not completed successfully: {url}")


def require_tag(get: JsonGetter, prefix: str, tag: str, sha: str) -> None:
    ref = get(f"{prefix}/git/ref/tags/{urllib.parse.quote(tag, safe='')}")
    if ref.get("ref") != f"refs/tags/{tag}":
        raise ReleaseBlocked("release tag reference is missing or mismatched")
    obj = ref.get("object")
    for _ in range(8):
        if not isinstance(obj, dict) or not SHA_RE.fullmatch(str(obj.get("sha", ""))):
            raise ReleaseBlocked("invalid release tag object")
        if obj.get("type") == "commit":
            if obj["sha"] != sha:
                raise ReleaseBlocked("release tag no longer points to the built commit")
            return
        if obj.get("type") != "tag":
            raise ReleaseBlocked("release tag does not point to a commit")
        obj = get(f"{prefix}/git/tags/{obj['sha']}").get("object")
    raise ReleaseBlocked("release tag nesting limit reached")


def verify_release_ci(get: JsonGetter, repository: str, sha: str, tag: str = "") -> dict:
    if not re.fullmatch(r"[A-Za-z0-9_-]+/[A-Za-z0-9_.-]+", repository):
        raise ReleaseBlocked("repository must be owner/name")
    if not SHA_RE.fullmatch(sha):
        raise ReleaseBlocked("release SHA must be a full lowercase commit SHA")
    prefix = f"/repos/{repository}"
    workflow = get(f"{prefix}/actions/workflows/ci.yml")
    workflow_id = positive_int(workflow.get("id"), "workflow id")
    if workflow.get("path") != CI_PATH or workflow.get("state") != "active":
        raise ReleaseBlocked("canonical CI workflow is missing or inactive")
    runs = list_all(
        get, f"{prefix}/actions/workflows/{workflow_id}/runs?head_sha={sha}", "workflow_runs",
    )
    eligible = []
    for run in runs:
        if run.get("event") in ("pull_request", "pull_request_target"):
            continue
        validate_run(run, repository, sha, workflow_id)
        eligible.append(run)
    if not eligible:
        raise ReleaseBlocked(f"no push/manual CI run exists for release commit {sha}")
    if len({run["run_number"] for run in eligible}) != len(eligible):
        raise ReleaseBlocked("ambiguous CI run numbers")
    selected = max(eligible, key=lambda run: run["run_number"])
    run_path = f"{prefix}/actions/runs/{selected['id']}"
    current = get(run_path)
    validate_run(current, repository, sha, workflow_id)
    if (current["id"], current["run_number"]) != (selected["id"], selected["run_number"]):
        raise ReleaseBlocked("CI run identity changed")
    require_success(current, repository)
    attempt = current["run_attempt"]
    jobs = list_all(get, f"{run_path}/attempts/{attempt}/jobs", "jobs")
    if not jobs:
        raise ReleaseBlocked("CI attempt has no job evidence")
    for job in jobs:
        if (
            job.get("run_id") != current["id"] or job.get("head_sha") != sha
            or job.get("status") != "completed" or job.get("conclusion") != "success"
        ):
            raise ReleaseBlocked(f"CI job {job['id']} has no matching successful completion")
    refreshed = get(run_path)
    validate_run(refreshed, repository, sha, workflow_id)
    require_success(refreshed, repository)
    if any(refreshed[field] != current[field] for field in ("id", "run_number", "run_attempt")):
        raise ReleaseBlocked("CI attempt changed during verification; retry")
    if tag:
        require_tag(get, prefix, tag, sha)
    return {
        "sha": sha,
        "run_id": current["id"],
        "run_attempt": attempt,
        "url": f"https://github.com/{repository}/actions/runs/{current['id']}/attempts/{attempt}",
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repository", required=True)
    parser.add_argument("--sha", required=True)
    parser.add_argument("--tag", default="", help="also require the tag to resolve to this SHA")
    args = parser.parse_args(argv)
    api = GitHubAPI(os.environ.get("GH_TOKEN") or os.environ.get("GITHUB_TOKEN", ""))
    try:
        evidence = verify_release_ci(api.get, args.repository, args.sha, args.tag)
    except ReleaseBlocked as exc:
        print(f"Release blocked: {exc}. Resolve the evidence and retry the release.", file=sys.stderr)
        return 1
    print(f"Release CI verified for {evidence['sha']}: {evidence['url']}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
