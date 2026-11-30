#!/usr/bin/env python3
"""Exercise the macOS workflow's build/sign/package boundary without Apple keys.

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
    print("Darwin" if args == ["-s"] else "arm64")
    raise SystemExit(0)

if tool == "cargo":
    if args[:3] != ["build", "--locked", "--release"]:
        raise SystemExit(f"unexpected cargo invocation: {args}")
    rest = args[3:]
    if not rest or len(rest) % 2 or any(x != "-p" for x in rest[::2]):
        raise SystemExit(f"unexpected cargo package selection: {rest}")
    inventory = json.loads((root / "cargo-binaries.json").read_text())
    for package in rest[1::2]:
        for name in inventory[package]:
            target = root / "target/release" / name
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
    log.write(json.dumps({"tool": tool, "args": args}) + "\n")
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

    def test_macos_signs_built_executables_and_packages_signed_bytes(self) -> None:
        with tempfile.TemporaryDirectory(prefix="release-packaging-") as td:
            root = Path(td)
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
                "SIGNED": "true",
                "PLATFORM": "macos",
                "ORG_APP_TEAM_ID": "TESTTEAM01",
                "ORG_HOST_KEYCHAIN_GROUP": "TESTTEAM01.com.vgmello.agentic-org.host",
                "MACOS_IDENTITY": "Fixture Developer ID",
            }
            keys = json.loads(self.run_ok([
                sys.executable, "scripts/release_tool.py", "keygen",
                "--out-dir", str(runner / "release-keys"),
            ], root, env))
            self.run_ok(["bash", "-e", "-o", "pipefail", "-c", packaging_step()], root, env)

            events = [
                json.loads(line) for line in (root / "events.jsonl").read_text().splitlines()
            ]
            self.assertEqual([e["tool"] for e in events], ["cargo"] + ["codesign"] * 4)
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
                    self.assertEqual(payload, (ui / "index.html").read_bytes())
                    self.assertIsNone(entry["macos_cdhash"])
            self.assertEqual(
                Path(str(archive) + ".sha256").read_text(),
                f"{hashlib.sha256(archive.read_bytes()).hexdigest()}  {archive.name}\n",
            )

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


if __name__ == "__main__":
    unittest.main()
