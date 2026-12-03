#!/usr/bin/env python3
"""Exercise the release workflow's build/sign/package boundary without Apple keys.

The actual workflow shell and packagers run in a temporary repository. Only
Cargo, codesign and uname are fixture tools; publisher signatures use OpenSSL.
This checks command routing and archive integrity, not native macOS admission.
"""

from __future__ import annotations

import hashlib
import json
import os
import plistlib
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib
import unittest
from contextlib import contextmanager
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SIGNING_IDS = {
    "agentic-org": "com.vgmello.agentic-org.org-office-host",
    "agentic-org-office": "com.vgmello.agentic-org.office",
    "agentic-org-web": "com.vgmello.agentic-org.web",
    "agent-os": "com.vgmello.agentic-org.agent-os",
}


def packaging_step() -> str:
    """Read the one literal run block, failing if its structure changes."""
    lines = (ROOT / ".github/workflows/release.yml").read_text().splitlines()
    starts = [
        i for i, line in enumerate(lines)
        if line == "      - name: Build and package release archive"
    ]
    if len(starts) != 1:
        raise AssertionError("expected exactly one release packaging step")
    start = starts[0] + 1
    end = next(
        (i for i in range(start, len(lines)) if lines[i].startswith("      - ")),
        len(lines),
    )
    runs = [i for i in range(start, end) if lines[i] == "        run: |"]
    if len(runs) != 1:
        raise AssertionError("expected one literal packaging run block")
    body = lines[runs[0] + 1:end]
    if not body or any(line and not line.startswith("          ") for line in body):
        raise AssertionError("packaging run block indentation changed")
    return "\n".join(line[10:] for line in body) + "\n"


# Deliberately small, strict platform fixtures, not general command emulators.
# Inspection only succeeds for files this fixture signed, with unchanged bytes.
TOOL_SHIM = r"""#!/usr/bin/env python3
import hashlib
import json
import os
import sys
from pathlib import Path

tool = Path(sys.argv[0]).name
args = sys.argv[1:]
root = Path.cwd()
if tool == "uname":
    if args not in (["-s"], ["-m"]):
        raise SystemExit(f"unexpected uname invocation: {args}")
    macos = os.environ["PLATFORM"] == "macos"
    print(("Darwin" if macos else "Linux") if args == ["-s"] else ("arm64" if macos else "x86_64"))
    raise SystemExit(0)

if tool == "cargo":
    if args[:2] != ["build", "--locked"]:
        raise SystemExit(f"unexpected cargo invocation: {args}")
    rest = args[2:]
    if rest[:1] == ["--manifest-path"]:
        if len(rest) < 2 or Path(rest[1]) != root / "Cargo.toml":
            raise SystemExit(f"unexpected cargo manifest: {rest}")
        rest = rest[2:]
    release = rest[:1] == ["--release"]
    if release:
        rest = rest[1:]
    if not rest or len(rest) % 2 or any(x != "-p" for x in rest[::2]):
        raise SystemExit(f"unexpected cargo package selection: {rest}")
    inventory = json.loads((root / "cargo-binaries.json").read_text())
    for package in rest[1::2]:
        for name in inventory[package]:
            target = root / "target" / ("release" if release else "debug") / name
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(f"fixture {name}\n".encode())
            target.chmod(0o755)
elif tool == "codesign":
    target = Path(args[-1])
    if not target.is_file():
        raise SystemExit(f"missing signing target: {target}")
    record = Path(os.environ["RUNNER_TEMP"]) / (target.name + ".signature.json")
    if args[0] == "-dvvv":
        if len(args) != 2:
            raise SystemExit(f"unexpected codesign inspection: {args}")
        state = json.loads(record.read_text())
        digest = hashlib.sha256(target.read_bytes()).hexdigest()
        if digest != state["sha256"]:
            raise SystemExit(f"file changed after signing: {target}")
        print(f'Identifier={state["identifier"]}')
        print("Authority=Developer ID Application: Fixture")
        print("TeamIdentifier=" + os.environ["ORG_APP_TEAM_ID"])
        print("CodeDirectory v=20500 flags=0x10000(runtime)")
        print("CDHash=" + digest[:40])
        raise SystemExit(0)
    if args[:4] != ["--force", "--options", "runtime", "--timestamp"]:
        raise SystemExit(f"unexpected codesign invocation: {args}")
    if target.name == os.environ.get("FIXTURE_CODESIGN_FAIL"):
        raise SystemExit("fixture codesign failure")
    rest = args[4:-1]
    if len(rest) % 2:
        raise SystemExit(f"unexpected codesign options: {rest}")
    options = dict(zip(rest[::2], rest[1::2]))
    if len(options) != len(rest) // 2 or not (
        {"--identifier", "--sign"} <= options.keys()
        <= {"--identifier", "--sign", "--entitlements"}
    ):
        raise SystemExit(f"unexpected codesign options: {rest}")
    target.write_bytes(target.read_bytes() + b"\nfixture signature\n")
    record.write_text(json.dumps({
        "identifier": options["--identifier"],
        "sha256": hashlib.sha256(target.read_bytes()).hexdigest(),
    }))
else:
    raise SystemExit(f"unexpected fixture tool: {tool}")

with (root / "events.jsonl").open("a") as log:
    log.write(json.dumps({
        "tool": tool, "args": args,
        "trust_registry": os.environ.get("ORG_RELEASE_TRUST_REGISTRY"),
        "min_sequence": os.environ.get("ORG_RELEASE_MIN_SEQUENCE"),
        "team_id": os.environ.get("ORG_APP_TEAM_ID"),
        "host_keychain_group": os.environ.get("ORG_HOST_KEYCHAIN_GROUP"),
    }) + "\n")
"""


class ReleasePackagingTests(unittest.TestCase):
    def run_ok(self, args: list[str], root: Path, env: dict[str, str]) -> str:
        result = subprocess.run(
            args, cwd=root, env=env, text=True, capture_output=True, timeout=30,
        )
        self.assertEqual(
            result.returncode, 0,
            f"{args[0]} failed:\n{result.stdout}\n{result.stderr}",
        )
        return result.stdout

    def verify_signature(
        self, root: Path, env: dict[str, str], keys: dict[str, str], files: dict[str, bytes],
    ) -> None:
        # Verify the real publisher signature over the exact archived bytes.
        (root / "manifest.json").write_bytes(files["release.v1.json"])
        (root / "manifest.sig").write_bytes(files["release.v1.sig"])
        self.run_ok([
            "openssl", "pkey", "-in", keys["key_path"], "-pubout", "-out", "publisher.pub.pem",
        ], root, env)
        self.run_ok([
            "openssl", "pkeyutl", "-verify", "-pubin", "-inkey", "publisher.pub.pem",
            "-rawin", "-in", "manifest.json", "-sigfile", "manifest.sig",
        ], root, env)

    @contextmanager
    def fixture(self, platform: str = "macos", signed: bool = True):
        with tempfile.TemporaryDirectory(prefix="release packaging ") as td:
            root = Path(td).resolve()
            (root / "scripts").mkdir()
            for script in ("package-release.sh", "release_tool.py"):
                shutil.copy2(ROOT / "scripts" / script, root / "scripts" / script)
            ui = root / "apps/agentic-org-ui/build"
            ui.mkdir(parents=True)
            (ui / "index.html").write_text("<!doctype html><title>Fixture</title>\n")
            runner = root / "runner"
            runner.mkdir()
            shims = root / "fixture-tools"
            shims.mkdir()
            for tool in ("cargo", "codesign", "uname"):
                path = shims / tool
                path.write_text(TOOL_SHIM)
                path.chmod(0o755)

            # Use Cargo declarations rather than the workflow's signing names.
            # The release invocation enables no features; skip gated test bins.
            inventory = {}
            for app in SIGNING_IDS:
                manifest = tomllib.loads((ROOT / "apps" / app / "Cargo.toml").read_text())
                inventory[manifest["package"]["name"]] = [
                    target["name"] for target in manifest["bin"]
                    if not target.get("required-features")
                ]
            (root / "cargo-binaries.json").write_text(json.dumps(inventory))
            self.assertCountEqual(
                [name for names in inventory.values() for name in names],
                SIGNING_IDS,
            )
            env = {
                "PATH": str(shims) + os.pathsep + os.environ["PATH"],
                "PYTHONDONTWRITEBYTECODE": "1",
                "RUNNER_TEMP": str(runner),
                "RELEASE_ID": "v0.0.0-fixture",
                "SEQUENCE": "7",
                "MIN_SEQUENCE": "3",
                "SIGNED": "true" if signed else "false",
                "PLATFORM": platform,
                "ORG_APP_TEAM_ID": "TESTTEAM01",
                "ORG_HOST_KEYCHAIN_GROUP": "TESTTEAM01.com.vgmello.agentic-org.host",
                "MACOS_IDENTITY": "Fixture Developer ID",
            }
            keys = json.loads(self.run_ok([
                sys.executable, "scripts/release_tool.py", "keygen",
                "--out-dir", str(runner / "release-keys"),
            ], root, env))
            yield root, env, keys

    def test_macos_signs_built_executables_and_packages_signed_bytes(self) -> None:
        with self.fixture() as (root, env, keys):
            self.run_ok(["bash", "-e", "-o", "pipefail", "-c", packaging_step()], root, env)

            events = [
                json.loads(line) for line in (root / "events.jsonl").read_text().splitlines()
            ]
            self.assertEqual([e["tool"] for e in events], ["cargo"] + ["codesign"] * 4)
            self.assertEqual(events[0]["args"][3:], [arg for name in SIGNING_IDS for arg in ("-p", name)])
            self.assertEqual(events[0]["trust_registry"], keys["registry_path"])
            self.assertEqual(events[0]["min_sequence"], env["MIN_SEQUENCE"])
            self.assertEqual(events[0]["team_id"], env["ORG_APP_TEAM_ID"])
            self.assertEqual(events[0]["host_keychain_group"], env["ORG_HOST_KEYCHAIN_GROUP"])
            signed = {Path(e["args"][-1]).name: e["args"] for e in events[1:]}
            self.assertEqual(set(signed), set(SIGNING_IDS))
            for name, identifier in SIGNING_IDS.items():
                args = signed[name]
                self.assertEqual(args[args.index("--identifier") + 1], identifier)
                self.assertEqual(args[args.index("--sign") + 1], env["MACOS_IDENTITY"])
                self.assertEqual("--entitlements" in args, name == "agentic-org")
            host_args = signed["agentic-org"]
            entitlement_path = Path(host_args[host_args.index("--entitlements") + 1])
            self.assertEqual(plistlib.loads(entitlement_path.read_bytes()), {
                "keychain-access-groups": [env["ORG_HOST_KEYCHAIN_GROUP"]],
            })

            archives = list((root / "dist").glob("*.tar.gz"))
            self.assertEqual(len(archives), 1)
            archive = archives[0]
            self.assertEqual(archive.name, "agentic-org-v0.0.0-fixture-macos-aarch64.tar.gz")
            with tarfile.open(archive, "r:gz") as bundle:
                self.assertTrue(all(member.isfile() for member in bundle.getmembers()))
                self.assertCountEqual(
                    bundle.getnames(),
                    [*SIGNING_IDS, "ui/index.html", "release.v1.json", "release.v1.sig"],
                )
                files = {name: bundle.extractfile(name).read() for name in bundle.getnames()}
            manifest = json.loads(files["release.v1.json"])
            self.assertEqual(manifest["format"], "agentic-org-release-v1")
            self.assertEqual(manifest["release_id"], env["RELEASE_ID"])
            self.assertEqual(manifest["sequence"], 7)
            self.assertEqual(manifest["platform"], "macos")
            self.assertEqual(manifest["architecture"], "aarch64")
            self.assertEqual(manifest["installer_contract"], 1)
            self.assertEqual(manifest["key_id"], keys["key_id"])
            self.assertCountEqual(
                [entry["path"] for entry in manifest["files"]],
                [*SIGNING_IDS, "ui/index.html"],
            )
            for entry in manifest["files"]:
                name = entry["path"]
                payload = files[name]
                is_executable = name in SIGNING_IDS
                self.assertEqual(entry["size"], len(payload))
                self.assertEqual(entry["sha256"], hashlib.sha256(payload).hexdigest())
                self.assertEqual(entry["role"], "executable" if is_executable else "data")
                if is_executable:
                    self.assertTrue(payload.endswith(b"\nfixture signature\n"))
                    self.assertEqual(payload, (root / "target/release" / name).read_bytes())
                    self.assertEqual(entry["macos_cdhash"], entry["sha256"][:40])
                else:
                    self.assertEqual(payload, (root / "apps/agentic-org-ui/build/index.html").read_bytes())
                    self.assertIsNone(entry["macos_cdhash"])
            self.assertEqual(
                Path(str(archive) + ".sha256").read_text(),
                f"{hashlib.sha256(archive.read_bytes()).hexdigest()}  {archive.name}\n",
            )

            self.verify_signature(root, env, keys, files)

    def test_inventory_matches_independent_cargo_declarations(self) -> None:
        with self.fixture() as (root, env, _keys):
            names = self.run_ok([
                sys.executable, "scripts/release_tool.py", "executables",
            ], root, env).splitlines()
            self.assertEqual(names, list(SIGNING_IDS))
            self.assertEqual(
                {name: [name] for name in names},
                json.loads((root / "cargo-binaries.json").read_text()),
            )

    def test_linux_signed_and_development_builds_package_exact_inventory(self) -> None:
        for platform, signed in (("linux", True), ("linux", False), ("macos", False)):
            with (
                self.subTest(platform=platform, signed=signed),
                self.fixture(platform, signed) as (root, env, keys),
            ):
                self.run_ok(["bash", "-e", "-o", "pipefail", "-c", packaging_step()], root, env)
                events = [json.loads(line) for line in (root / "events.jsonl").read_text().splitlines()]
                self.assertEqual([event["tool"] for event in events], ["cargo"])
                self.assertEqual(events[0]["args"], [
                    "build", "--locked", "--manifest-path", str(root / "Cargo.toml"),
                    *(["--release"] if signed else []),
                    *[arg for name in SIGNING_IDS for arg in ("-p", name)],
                ])
                self.assertEqual(events[0]["trust_registry"], keys["registry_path"] if signed else None)
                self.assertEqual(events[0]["min_sequence"], env["MIN_SEQUENCE"] if signed else None)
                archives = list((root / "dist").glob("*.tar.gz"))
                self.assertEqual(len(archives), 1)
                arch = "aarch64" if platform == "macos" else "x86_64"
                suffix = "" if signed else "-dev"
                self.assertEqual(
                    archives[0].name, f"agentic-org-v0.0.0-fixture-{platform}-{arch}{suffix}.tar.gz",
                )
                with tarfile.open(archives[0], "r:gz") as bundle:
                    metadata = ["release.v1.json", "release.v1.sig"] if signed else ["SHA256SUMS"]
                    self.assertTrue(all(member.isfile() for member in bundle.getmembers()))
                    self.assertCountEqual(bundle.getnames(), [*SIGNING_IDS, "ui/index.html", *metadata])
                    files = {name: bundle.extractfile(name).read() for name in bundle.getnames()}
                profile = "release" if signed else "debug"
                for name in SIGNING_IDS:
                    self.assertEqual(files[name], (root / "target" / profile / name).read_bytes())
                if signed:
                    manifest = json.loads(files["release.v1.json"])
                    self.assertEqual(manifest["platform"], platform)
                    self.assertCountEqual(
                        [entry["path"] for entry in manifest["files"]], [*SIGNING_IDS, "ui/index.html"],
                    )
                    for entry in manifest["files"]:
                        self.assertEqual(entry["sha256"], hashlib.sha256(files[entry["path"]]).hexdigest())
                        self.assertIsNone(entry["macos_cdhash"])
                    self.verify_signature(root, env, keys, files)
                else:
                    self.assertCountEqual(files["SHA256SUMS"].decode().splitlines(), [
                        f"{hashlib.sha256(files[name]).hexdigest()}  {name}"
                        for name in [*SIGNING_IDS, "ui/index.html"]
                    ])

    def test_failed_or_empty_inventory_stops_before_build(self) -> None:
        for platform, signed in (("macos", True), ("linux", True), ("linux", False)):
            for failure in ("failed", "empty"):
                with (
                    self.subTest(platform=platform, signed=signed, failure=failure),
                    self.fixture(platform, signed) as (root, env, _keys),
                ):
                    shim = root / "fixture-tools/python3"
                    shim.write_text(
                        '#!/bin/sh\nif [ "${2:-}" = executables ]; then\n'
                        '  if [ "$FIXTURE_INVENTORY_FAILURE" = empty ]; then exit 0; fi\n'
                        '  echo "fixture inventory failure" >&2\n  exit 19\nfi\n'
                        'exec "$FIXTURE_PYTHON" "$@"\n'
                    )
                    shim.chmod(0o755)
                    env.update(FIXTURE_INVENTORY_FAILURE=failure, FIXTURE_PYTHON=sys.executable)
                    result = subprocess.run(
                        ["bash", "-e", "-o", "pipefail", "-c", packaging_step()],
                        cwd=root, env=env, text=True, capture_output=True, timeout=30,
                    )
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn("inventory", result.stderr)
                    self.assertFalse((root / "events.jsonl").exists())
                    self.assertFalse((root / "dist").exists())

    def test_signing_failure_prevents_archive(self) -> None:
        with self.fixture() as (root, env, _keys):
            env["FIXTURE_CODESIGN_FAIL"] = "agentic-org-office"
            result = subprocess.run(
                ["bash", "-e", "-o", "pipefail", "-c", packaging_step()],
                cwd=root, env=env, text=True, capture_output=True, timeout=30,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("fixture codesign failure", result.stderr)
            self.assertFalse((root / "dist").exists())

    def test_signer_checks_all_inputs_before_signing(self) -> None:
        for missing in ("agent-os", "entitlements"):
            with self.subTest(missing=missing), self.fixture() as (root, env, _keys):
                bins = root / "bins"
                bins.mkdir()
                for name in SIGNING_IDS:
                    if name != missing:
                        (bins / name).write_bytes(b"fixture executable")
                entitlements = root / "host.plist"
                if missing != "entitlements":
                    entitlements.write_bytes(plistlib.dumps({
                        "keychain-access-groups": [env["ORG_HOST_KEYCHAIN_GROUP"]],
                    }))
                result = subprocess.run([
                    sys.executable, "scripts/release_tool.py", "sign-macos",
                    "--bin-dir", str(bins), "--identity", env["MACOS_IDENTITY"],
                    "--host-entitlements", str(entitlements),
                ], cwd=root, env=env, text=True, capture_output=True, timeout=30)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("missing", result.stderr)
                self.assertFalse((root / "events.jsonl").exists())

    def test_packaging_preserves_macos_identifier_admission_policy(self) -> None:
        with self.fixture() as (root, env, keys):
            self.run_ok(["bash", "-e", "-o", "pipefail", "-c", packaging_step()], root, env)
            for name in SIGNING_IDS:
                with self.subTest(executable=name):
                    record = Path(env["RUNNER_TEMP"]) / (name + ".signature.json")
                    original = record.read_text()
                    signature = json.loads(original)
                    signature["identifier"] = "com.fixture.other"
                    record.write_text(json.dumps(signature))
                    output = root / ("repack-" + name)
                    result = subprocess.run([
                        sys.executable, "scripts/release_tool.py", "package",
                        "--bin-dir", str(root / "target/release"),
                        "--ui-dir", str(root / "apps/agentic-org-ui/build"),
                        "--release-id", env["RELEASE_ID"], "--sequence", env["SEQUENCE"],
                        "--platform", "macos", "--arch", "aarch64", "--out-dir", str(output),
                        "--signing-key", keys["key_path"],
                    ], cwd=root, env=env, text=True, capture_output=True, timeout=30)
                    if name == "agent-os":
                        self.assertEqual(result.returncode, 0, result.stderr)
                        self.assertEqual(len(list(output.glob("*.tar.gz"))), 1)
                    else:
                        self.assertNotEqual(result.returncode, 0)
                        self.assertIn("does not match", result.stderr)
                        self.assertEqual(list(output.glob("*.tar.gz")), [])
                    record.write_text(original)


if __name__ == "__main__":
    unittest.main()
