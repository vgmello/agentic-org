#!/usr/bin/env python3
"""Release admission tests with synthetic API evidence and temporary shell tools."""

from __future__ import annotations

import copy
import io
import json
import os
import re
import subprocess
import sys
import tempfile
import textwrap
import unittest
import urllib.error
import urllib.parse
from contextlib import redirect_stderr
from pathlib import Path
from unittest.mock import Mock, patch

import check_release_ci as gate

ROOT = Path(__file__).resolve().parents[2]
REPO = "fixture/agentic-org"
SHA = "a" * 40
TAG = "v1.2.3"
PREFIX = f"/repos/{REPO}"


def run(number: int = 1, **changes) -> dict:
    return {
        "id": 1000 + number, "run_number": number, "run_attempt": 1,
        "workflow_id": 42, "path": gate.CI_PATH, "name": "CI",
        "head_sha": SHA, "event": "push", "head_branch": "v1",
        "repository": {"full_name": REPO}, "head_repository": {"full_name": REPO},
        "status": "completed", "conclusion": "success", **changes,
    }


def job(number: int = 1, **changes) -> dict:
    return {
        "id": number, "run_id": 1001, "head_sha": SHA,
        "status": "completed", "conclusion": "success", **changes,
    }


class FakeAPI:
    def __init__(self) -> None:
        self.workflow = {"id": 42, "path": gate.CI_PATH, "state": "active"}
        self.runs = [run()]
        self.jobs = [job()]
        self.current: list[dict] = []
        self.tag = {"ref": f"refs/tags/{TAG}", "object": {"type": "commit", "sha": SHA}}
        self.tag_objects: dict[str, dict] = {}
        self.paths: list[str] = []

    def __call__(self, url: str) -> dict:
        self.paths.append(url)
        path = urllib.parse.urlsplit(url).path
        query = urllib.parse.parse_qs(urllib.parse.urlsplit(url).query)
        if path == f"{PREFIX}/actions/workflows/ci.yml":
            result = self.workflow
        elif path == f"{PREFIX}/actions/workflows/42/runs" or path.endswith("/jobs"):
            is_runs = path.endswith("/runs")
            rows = self.runs if is_runs else self.jobs
            size, page = int(query["per_page"][0]), int(query["page"][0])
            result = {
                "total_count": len(rows),
                "workflow_runs" if is_runs else "jobs": rows[(page - 1) * size:page * size],
            }
        elif re.fullmatch(re.escape(PREFIX) + r"/actions/runs/\d+", path):
            if self.current:
                result = self.current.pop(0) if len(self.current) > 1 else self.current[0]
            else:
                result = next(row for row in self.runs if row["id"] == int(path.rsplit("/", 1)[1]))
        elif path.startswith(f"{PREFIX}/git/ref/tags/"):
            result = self.tag
        elif path.startswith(f"{PREFIX}/git/tags/"):
            result = self.tag_objects[path.rsplit("/", 1)[1]]
        else:
            raise AssertionError(f"unexpected API request: {url}")
        return copy.deepcopy(result)


class ReleaseCITests(unittest.TestCase):
    def setUp(self) -> None:
        self.api = FakeAPI()

    def verify(self) -> dict:
        return gate.verify_release_ci(self.api, REPO, SHA, TAG)

    def test_exact_commit_success_and_lightweight_tag(self) -> None:
        result = self.verify()
        self.assertEqual((result["sha"], result["run_id"], result["run_attempt"]), (SHA, 1001, 1))
        self.assertIn(f"head_sha={SHA}", self.api.paths[1])
        self.assertIn(f"{PREFIX}/actions/runs/1001/attempts/1/jobs?per_page=100&page=1", self.api.paths)

    def test_manual_run_is_eligible_but_pr_evidence_is_not(self) -> None:
        self.api.runs = [run(event="workflow_dispatch"), run(2, event="pull_request")]
        self.assertEqual(self.verify()["run_id"], 1001)
        for event in ("pull_request", "pull_request_target"):
            with self.subTest(event=event):
                self.api.runs = [run(event=event)]
                with self.assertRaises(gate.ReleaseBlocked):
                    self.verify()

    def test_no_run_and_wrong_identity_refuse(self) -> None:
        candidates = [
            [], [run(head_sha="b" * 40)], [run(workflow_id=99)],
            [run(path=".github/workflows/other.yml")],
            [run(head_repository={"full_name": "fork/agentic-org"})],
            [run(repository={"full_name": "fork/agentic-org"})],
            [run(head_repository=None)], [run(repository={"full_name": None})],
            [run(run_attempt=None)], [run(run_number=True)],
            [run(), run(id=1002)],
        ]
        for rows in candidates:
            with self.subTest(rows=rows):
                self.api.runs = rows
                with self.assertRaises(gate.ReleaseBlocked):
                    self.verify()

    def test_inactive_or_wrong_canonical_workflow_refuses(self) -> None:
        for changes in ({"state": "disabled_manually"}, {"path": "other.yml"}, {"id": None}):
            with self.subTest(changes=changes):
                self.api.workflow = {"id": 42, "path": gate.CI_PATH, "state": "active", **changes}
                with self.assertRaises(gate.ReleaseBlocked):
                    self.verify()

    def test_old_green_run_cannot_hide_newer_non_success(self) -> None:
        for status, conclusion in (
            ("queued", None), ("in_progress", None), ("waiting", None),
            ("completed", "failure"), ("completed", "cancelled"),
            ("completed", "skipped"), ("completed", "neutral"),
            ("completed", "timed_out"), ("completed", "action_required"),
            ("completed", None),
        ):
            with self.subTest(status=status, conclusion=conclusion):
                self.api.runs = [run(2, status=status, conclusion=conclusion), run()]
                with self.assertRaises(gate.ReleaseBlocked):
                    self.verify()

    def test_current_attempt_overrides_stale_success_in_run_list(self) -> None:
        self.api.current = [run(run_attempt=2, status="in_progress", conclusion=None)]
        with self.assertRaises(gate.ReleaseBlocked):
            self.verify()
        self.api.current = [run(run_attempt=2)]
        self.assertEqual(self.verify()["run_attempt"], 2)
        self.assertTrue(any("/attempts/2/jobs?" in path for path in self.api.paths))

    def test_attempt_change_during_job_read_refuses(self) -> None:
        self.api.current = [run(), run(run_attempt=2)]
        with self.assertRaisesRegex(gate.ReleaseBlocked, "attempt changed"):
            self.verify()

    def test_failed_skipped_missing_or_wrong_job_evidence_refuses(self) -> None:
        for rows in (
            [], [job(status="queued", conclusion=None)], [job(conclusion="failure")],
            [job(conclusion="skipped")], [job(conclusion="neutral")],
            [job(head_sha="b" * 40)], [job(run_id=1002)],
        ):
            with self.subTest(rows=rows):
                self.api.jobs = rows
                with self.assertRaises(gate.ReleaseBlocked):
                    self.verify()

    def test_all_run_and_job_pages_are_checked(self) -> None:
        self.api.runs = [run(number) for number in range(1, 102)]
        self.api.jobs = [job(number, run_id=1101) for number in range(1, 102)]
        self.assertEqual(self.verify()["run_id"], 1101)
        self.api.jobs[-1]["conclusion"] = "failure"
        with self.assertRaises(gate.ReleaseBlocked):
            self.verify()
        self.api.jobs[-1]["conclusion"] = "success"
        self.api.runs[-1]["conclusion"] = "failure"
        with self.assertRaises(gate.ReleaseBlocked):
            self.verify()

    def test_annotated_tag_resolves_to_same_commit(self) -> None:
        tag_sha = "b" * 40
        self.api.tag["object"] = {"type": "tag", "sha": tag_sha}
        self.api.tag_objects[tag_sha] = {"object": {"type": "commit", "sha": SHA}}
        self.assertEqual(self.verify()["sha"], SHA)

    def test_moved_malformed_or_non_commit_tag_refuses(self) -> None:
        for obj in ({"type": "commit", "sha": "b" * 40}, {"type": "blob", "sha": SHA}, {}, None):
            with self.subTest(obj=obj):
                self.api.tag["object"] = obj
                with self.assertRaises(gate.ReleaseBlocked):
                    self.verify()

    def test_cyclic_tag_refuses_after_bounded_reads(self) -> None:
        obj = {"type": "tag", "sha": "b" * 40}
        self.api.tag["object"] = obj
        self.api.tag_objects["b" * 40] = {"object": obj}
        with self.assertRaisesRegex(gate.ReleaseBlocked, "nesting limit"):
            self.verify()

    def test_invalid_inputs_do_not_reach_network(self) -> None:
        for repo, sha in (("https://example.com", SHA), (REPO, "main"), (REPO, SHA[:8])):
            get = Mock()
            with self.subTest(repo=repo, sha=sha), self.assertRaises(gate.ReleaseBlocked):
                gate.verify_release_ci(get, repo, sha)
            get.assert_not_called()


class EvidenceTransportTests(unittest.TestCase):
    def test_invalid_incomplete_duplicate_or_excessive_pages_refuse(self) -> None:
        for page in (
            {}, {"total_count": None, "jobs": []}, {"total_count": 1001, "jobs": []},
            {"total_count": 1, "jobs": "invalid"}, {"total_count": 1, "jobs": [None]},
            {"total_count": 2, "jobs": [{"id": 1}]},
            {"total_count": 2, "jobs": [{"id": 1}, {"id": 1}]},
            {"total_count": 0, "jobs": [{"id": 1}]},
        ):
            with self.subTest(page=page), self.assertRaises(gate.ReleaseBlocked):
                gate.list_all(Mock(return_value=page), "/repos/x/y/jobs", "jobs")

    def test_changing_page_count_refuses(self) -> None:
        get = Mock(side_effect=[
            {"total_count": 101, "jobs": [{"id": n} for n in range(1, 101)]},
            {"total_count": 102, "jobs": [{"id": 101}, {"id": 102}]},
        ])
        with self.assertRaisesRegex(gate.ReleaseBlocked, "changed during pagination"):
            gate.list_all(get, "/repos/x/y/jobs", "jobs")

    def test_api_request_is_bounded_and_authenticated(self) -> None:
        api = gate.GitHubAPI("fixture-token")
        api.opener = Mock()
        api.opener.open.return_value = io.BytesIO(b'{"id":42}')
        self.assertEqual(api.get("/repos/x/y/actions/workflows/ci.yml"), {"id": 42})
        args, kwargs = api.opener.open.call_args
        self.assertEqual(args[0].full_url, gate.API_ROOT + "/repos/x/y/actions/workflows/ci.yml")
        self.assertEqual(args[0].get_header("Authorization"), "Bearer fixture-token")
        self.assertEqual(kwargs["timeout"], 15)

    def test_http_network_and_json_errors_refuse_without_token_echo(self) -> None:
        failures = [
            urllib.error.HTTPError("https://api.github.com", code, "fixture-token", {}, None)
            for code in (301, 401, 403, 404, 429, 500)
        ] + [urllib.error.URLError("fixture-token"), TimeoutError("fixture-token")]
        for failure in failures:
            api = gate.GitHubAPI("fixture-token")
            api.opener = Mock()
            api.opener.open.side_effect = failure
            with self.subTest(error=type(failure).__name__):
                with self.assertRaises(gate.ReleaseBlocked) as raised:
                    api.get("/repos/x/y/actions/runs")
                self.assertNotIn("fixture-token", str(raised.exception))
        for payload in (b"{", b"[]", b"null", b"\xff"):
            api.opener = Mock()
            api.opener.open.return_value = io.BytesIO(payload)
            with self.subTest(payload=payload), self.assertRaises(gate.ReleaseBlocked):
                api.get("/repos/x/y/actions/runs")

    def test_oversized_response_and_redirect_refuse(self) -> None:
        api = gate.GitHubAPI("fixture-token")
        api.opener = Mock()
        api.opener.open.return_value = io.BytesIO(b"x" * 9)
        with patch.object(gate, "MAX_RESPONSE_BYTES", 8), self.assertRaises(gate.ReleaseBlocked):
            api.get("/repos/x/y/actions/runs")
        self.assertIsNone(gate.NoRedirect().redirect_request(None, None, 302, "", {}, "https://elsewhere"))

    def test_cli_reports_refusal_with_nonzero_exit(self) -> None:
        stderr = io.StringIO()
        with patch.object(gate.GitHubAPI, "get", side_effect=gate.ReleaseBlocked("CI unavailable")):
            with redirect_stderr(stderr):
                self.assertEqual(gate.main(["--repository", REPO, "--sha", SHA]), 1)
        self.assertIn("Release blocked:", stderr.getvalue())


class ReleaseWorkflowTests(unittest.TestCase):
    def test_checkouts_use_verified_sha_and_only_publication_needs_gate(self) -> None:
        workflow = (ROOT / ".github/workflows/release.yml").read_text()
        jobs = dict(re.findall(r"(?ms)^  ([a-z-]+):\n(.*?)(?=^  [a-z-]+:\n|\Z)", workflow))
        for name in ("build-ui", "package", "publish"):
            with self.subTest(job=name):
                checkout = re.search(r"(?m)^      - uses: actions/checkout@.*\n        with:\n((?:          .*\n)+)", jobs[name])
                self.assertIsNotNone(checkout)
                self.assertIn("ref: ${{ github.sha }}", checkout[1])
        self.assertIn("if: startsWith(github.ref, 'refs/tags/v')", jobs["publish"])
        self.assertIn("actions: read", jobs["publish"])
        self.assertIn("RELEASE_SHA: ${{ github.sha }}", jobs["publish"])
        for name in ("build-ui", "package"):
            self.assertNotIn("check_release_ci.py", jobs[name])
        self.assertIn("workflow_dispatch:", workflow)

    def test_actual_publish_shell_stops_before_gh_on_gate_refusal(self) -> None:
        workflow = (ROOT / ".github/workflows/release.yml").read_text()
        step = workflow.split("      - name: Publish GitHub Release\n")[1]
        body = textwrap.dedent(step.split("        run: |\n")[1])
        shim = f"#!{sys.executable}\n" + textwrap.dedent("""
            import json, os, sys
            from pathlib import Path
            tool = Path(sys.argv[0]).name
            with Path("calls.jsonl").open("a") as log:
                log.write(json.dumps({"tool": tool, "args": sys.argv[1:]}) + "\\n")
            sys.exit(int(os.environ["FIXTURE_GATE_EXIT"]) if tool == "python3" else 0)
        """)
        for gate_exit in (0, 1, 2):
            with self.subTest(gate_exit=gate_exit), tempfile.TemporaryDirectory() as td:
                root = Path(td)
                (root / "bin").mkdir()
                (root / "artifacts").mkdir()
                (root / "artifacts/bundle.tar.gz").write_bytes(b"fixture")
                for tool in ("python3", "gh"):
                    path = root / "bin" / tool
                    path.write_text(shim)
                    path.chmod(0o755)
                env = {
                    "PATH": str(root / "bin") + os.pathsep + os.environ["PATH"],
                    "GITHUB_REPOSITORY": REPO, "GITHUB_REF_NAME": TAG, "RELEASE_SHA": SHA,
                    "FIXTURE_GATE_EXIT": str(gate_exit), "GH_TOKEN": "fixture-token",
                }
                result = subprocess.run(
                    ["bash", "-e", "-o", "pipefail", "-c", body],
                    cwd=root, env=env, capture_output=True, text=True, timeout=10,
                )
                self.assertEqual(result.returncode, gate_exit, result.stderr)
                calls = [json.loads(line) for line in (root / "calls.jsonl").read_text().splitlines()]
                self.assertEqual(calls[0], {
                    "tool": "python3",
                    "args": [".github/scripts/check_release_ci.py", "--repository", REPO,
                             "--sha", SHA, "--tag", TAG],
                })
                self.assertEqual([call["tool"] for call in calls], ["python3"] if gate_exit else ["python3", "gh"])
                if gate_exit == 0:
                    self.assertEqual(calls[1]["args"][:3], ["release", "create", TAG])
                    self.assertIn("--verify-tag", calls[1]["args"])


if __name__ == "__main__":
    unittest.main()
