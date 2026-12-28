#!/usr/bin/env python3
# ---
# relationships:
#   validates: publishing
# ---
"""Verify the intentional-release workflow wiring, Homebrew formula, and pinning."""
import json
from pathlib import Path
import re
import subprocess
import tempfile
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[2]
VERSION = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]


def workflow(name):
    return json.loads(subprocess.check_output(
        ["yq", "-o=json", ".", str(ROOT / ".github/workflows" / name)], text=True
    ))


class IntentionalReleaseTests(unittest.TestCase):
    def test_release_plan_declares_all_targets_and_docs_hook(self):
        plan = json.loads((ROOT / ".github/intentional/plan.json").read_text())
        self.assertEqual(
            set(plan["targets"]),
            {"github-release", "crates-io", "npm", "homebrew", "github-action-major-tag"},
        )
        self.assertEqual(plan["targets"]["crates-io"]["consumer_path"]["packages"], ["beholder", "beholder-cli"])
        self.assertEqual(
            plan["targets"]["npm"]["consumer_path"]["packages"],
            [
                "@wyrd-company/beholder-linux-x64",
                "@wyrd-company/beholder-linux-arm64",
                "@wyrd-company/beholder-darwin-arm64",
                "@wyrd-company/beholder-win32-x64",
                "@wyrd-company/beholder",
            ],
        )
        self.assertEqual(plan["targets"]["npm"]["follows"], [])
        self.assertEqual(plan["targets"]["homebrew"]["consumer_path"], {
            "repository": "wyrd-company/homebrew-tools",
            "path": "Formula/beholder.rb",
        })
        self.assertEqual(plan["targets"]["homebrew"]["follows"], ["github-release"])
        self.assertEqual(plan["hooks"]["docs"]["release_unit"], "beholder-docs")
        self.assertEqual(plan["hooks"]["docs"]["follows"], ["github-release"])
        self.assertEqual(plan["workflows"]["ran:docs"], "publish-docs.yml")

    def test_legacy_release_workflows_are_retired(self):
        self.assertFalse((ROOT / ".github/workflows/cd.yml").exists())
        self.assertFalse((ROOT / ".github/workflows/versions.yml").exists())
        for name in (
            "version.yml",
            "release.yml",
            "build.yml",
            "smoke.yml",
            "abandon.yml",
            "publish-github-release.yml",
            "publish-crates-io.yml",
            "publish-npm.yml",
            "publish-homebrew.yml",
            "publish-github-action-major-tag.yml",
        ):
            self.assertTrue((ROOT / ".github/workflows" / name).exists(), name)

    def test_docs_publish_is_a_workflow_call_release_hook(self):
        docs = workflow("publish-docs.yml")
        on = docs["on"]
        self.assertNotIn("push", on)
        self.assertNotIn("workflow_run", on)
        self.assertIn("workflow_call", on)
        self.assertIn("workflow_dispatch", on)
        self.assertEqual(
            sorted(on["workflow_call"]["secrets"]),
            ["WYRD_TOOLS_DOCS_PUBLISHER_APP_ID", "WYRD_TOOLS_DOCS_PUBLISHER_PRIVATE_KEY"],
        )
        job = docs["jobs"]["publish"]
        self.assertRegex(
            job["uses"],
            r"^wyrd-company/wyrd\.foo/\.github/workflows/publish-docs\.yml@[0-9a-f]{40}$",
        )

    def test_homebrew_formula_declares_macos_arm_requirement_and_top_level_url(self):
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            for asset in (
                "beholder-linux-x86_64.tar.gz",
                "beholder-linux-arm64.tar.gz",
                "beholder-macos-arm64.tar.gz",
            ):
                (dist / asset).write_bytes(asset.encode())
            output = dist / "beholder.rb"

            def render(release, version=VERSION):
                subprocess.run(
                    [
                        "bash",
                        str(ROOT / "scripts/release/render-homebrew-formula.sh"),
                        version,
                        release,
                        str(dist),
                        str(output),
                    ],
                    check=True,
                )
                return output.read_text()

            # brew audit rejects a version that the archive URL already carries.
            self.assertNotIn('  version "', render(VERSION))
            self.assertIn('  version "1.2.3-rc.1"', render("1.2.3-rc.1", "1.2.3-rc.1"))
            formula = render(f"staging-{VERSION}")
            self.assertIn(
                f'  url "https://github.com/wyrd-company/beholder/releases/download/staging-{VERSION}/beholder-macos-arm64.tar.gz"',
                formula,
            )
            self.assertIn(f'  version "{VERSION}"', formula)
            self.assertIn("  on_macos do\n    depends_on arch: :arm\n  end", formula)
            self.assertIn("beholder-linux-arm64.tar.gz", formula)
            self.assertIn("beholder-linux-x86_64.tar.gz", formula)

    def test_verify_versions_accepts_current_manifests(self):
        result = subprocess.run(
            ["python3", str(ROOT / "scripts/release/verify-versions.py"), "--expected", VERSION],
            cwd=ROOT,
            capture_output=True,
            text=True,
        )
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_github_action_major_tag_skips_zero_major_and_prereleases(self):
        plan_path = ROOT / ".github/intentional/plan.json"
        jq_dir = ROOT / ".github/actions/intentional-release"

        def select_targets(version):
            units = json.dumps([{"id": "beholder", "version": version, "tag": version}])
            output = subprocess.check_output(
                [
                    "jq",
                    "-L",
                    str(jq_dir),
                    "--argjson",
                    "units",
                    units,
                    'include "release-targets"; release_targets($units)',
                    str(plan_path),
                ],
                text=True,
            )
            return json.loads(output)

        self.assertNotIn("github-action-major-tag", select_targets("0.2.0"))
        self.assertNotIn("github-action-major-tag", select_targets("1.0.0-rc.1"))
        v1_targets = select_targets("1.0.0")
        self.assertIn("github-action-major-tag", v1_targets)
        self.assertEqual(
            v1_targets["github-action-major-tag"]["consumer_path"]["tag"],
            "1",
        )

    def test_hosted_ci_runs_full_gate_and_supported_platform_tests(self):
        ci = workflow("ci.yml")
        self.assertIn("pull_request", ci["on"])
        self.assertIn("workflow_call", ci["on"])
        self.assertEqual(ci["on"]["push"]["branches"], ["main"])
        runs = [s.get("run") for s in ci["jobs"]["ci"]["steps"]]
        self.assertTrue("task check" in runs or "task ci" in runs, runs)
        versions = ci["jobs"]["versions"]
        checkout_steps = [s for s in versions["steps"] if str(s.get("uses", "")).startswith("actions/checkout@")]
        self.assertEqual(len(checkout_steps), 1)
        self.assertEqual(checkout_steps[0]["with"]["fetch-depth"], 0)
        self.assertIn("intentional check", [s.get("run") for s in versions["steps"]])
        platforms = ci["jobs"]["platforms"]
        self.assertEqual(
            set(platforms["strategy"]["matrix"]["os"]),
            {"ubuntu-latest", "ubuntu-26.04-arm", "macos-latest", "windows-latest"},
        )
        self.assertIn("cargo test --workspace --locked", [s.get("run") for s in platforms["steps"]])
        self.assertIn("npm test --prefix npm", [s.get("run") for s in platforms["steps"]])

    def test_external_actions_are_commit_pinned(self):
        files = [
            *ROOT.glob(".github/workflows/*.yml"),
            *ROOT.glob(".github/actions/**/action.yml"),
            ROOT / "action.yml",
        ]
        count = 0
        for path in files:
            for action in re.findall(r"^\s*(?:- )?uses:\s*([^\s#]+)", path.read_text(), re.MULTILINE):
                action = action.strip("'\"")
                if action.startswith("./"):
                    continue
                count += 1
                self.assertRegex(action, r"@[0-9a-f]{40}$", str(path))
        self.assertGreater(count, 10)


if __name__ == "__main__":
    unittest.main()
