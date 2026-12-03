"""Run the workflow's PowerShell publication step against a local fake GitHub CLI."""

import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
ARTIFACTS = REPO / "target" / "release-publication-tests"
TAG = "v1.2.3"
RELEASE_ID = 123

MOCK_GH = r'''
import json
import os
import sys
from pathlib import Path

path = Path(os.environ["MOCK_STATE"])
state = json.loads(path.read_text(encoding="utf-8"))
args = sys.argv[1:]
state["calls"].append(args)
if args[0] == "release":
    release = {"tagName": state["tag"], "isDraft": state["draft"],
               "isPrerelease": state["prerelease"], "databaseId": state.get("id", 123),
               "assets": state.get("assets", [])}
    if args[1] == "view":
        state["views"] = state.get("views", 0) + 1
        release.update(state.get("view_overrides", {}).get(str(state["views"]), {}))
    elif args[1] == "create":
        if state.get("exists", True):
            print("Release already exists", file=sys.stderr)
            sys.exit(1)
        state.update(exists=True, draft=True, tag=args[2],
                     prerelease="--prerelease=true" in args)
    elif args[1] in ("edit", "upload"):
        if not state["draft"]:
            print("Published versions are immutable", file=sys.stderr)
            sys.exit(1)
        if args[1] == "upload":
            state["assets"] = [{"name": Path(item).name, "size": Path(item).stat().st_size}
                               for item in args[3:] if item != "--clobber"]
    elif args[1] != "list":
        print("Unexpected release mutation", file=sys.stderr)
        sys.exit(1)
    path.write_text(json.dumps(state), encoding="utf-8")
    print(json.dumps(([release] if state.get("exists", True) else []) if args[1] == "list" else release))
    sys.exit(0)
is_patch = "PATCH" in args
is_latest = any(arg.endswith("/latest") for arg in args)
kind = "publish" if "draft=false" in args else "latest_patch" if is_patch else "latest" if is_latest else "read"
state["counts"][kind] = state["counts"].get(kind, 0) + 1
failure = next((item for item in state["failures"]
                if item["kind"] == kind and item["at"] == state["counts"][kind]), None)

def respond_failure():
    path.write_text(json.dumps(state), encoding="utf-8")
    print(failure["message"], file=sys.stderr)
    sys.exit(1)

if failure and not failure.get("after"):
    respond_failure()
if kind == "publish":
    state["draft"] = False
    state["latest"] = "make_latest=true" in args and not state.get("skip_latest", False)
    state["prerelease"] = "prerelease=true" in args
    state.update(state.get("after_publish", {}))
elif kind == "latest_patch" and not state.get("ignore_latest", False):
    state["latest"] = True
if failure:
    respond_failure()
path.write_text(json.dumps(state), encoding="utf-8")
release = {"id": state.get("id", 123) if not is_latest or state["latest"] else 122,
           "tag_name": state["tag"], "prerelease": state["prerelease"], "draft": state["draft"]}
if is_latest:
    release.update(state.get("latest_overrides", {}))
print(json.dumps(release))
'''


def workflow_script(step_name="Publish verified draft with retry"):
    workflow = (REPO / ".github/workflows/release.yml").read_text(encoding="utf-8")
    step = workflow.split(f"      - name: {step_name}\n", 1)[1]
    lines = step.split("        run: |\n", 1)[1].splitlines()
    body = []
    for line in lines:
        if line and not line.startswith("          "):
            break
        body.append(line[10:])
    return "\n".join(body)


class ReleasePublicationTests(unittest.TestCase):
    def setUp(self):
        ARTIFACTS.mkdir(parents=True, exist_ok=True)
        temporary = tempfile.TemporaryDirectory(dir=ARTIFACTS)
        self.root = Path(temporary.name).resolve()
        assert self.root.is_relative_to(ARTIFACTS.resolve())
        self.addCleanup(temporary.cleanup)
        self.state_path = self.root / "state.json"
        self.mock = self.root / "gh.py"
        self.mock.write_text(MOCK_GH, encoding="utf-8")
        self.sleep_path = self.root / "sleeps.txt"
        self.script = self.root / "publish.ps1"
        # All gh calls go to the local fake, even when a real gh is installed.
        # A strict native-error preference verifies that nonzero exits are caught.
        self.harness = """
$PSNativeCommandUseErrorActionPreference = $true
function gh {
    & python $env:MOCK_GH @args
    $global:LASTEXITCODE = $LASTEXITCODE
}
function Start-Sleep([double]$Seconds) {
    Add-Content -LiteralPath $env:MOCK_SLEEPS -Value $Seconds
}
"""
        self.script.write_text(self.harness + workflow_script(), encoding="utf-8")

    def publish(self, failures=(), release_id=str(RELEASE_ID), requested_tag=TAG,
                upload=False, **overrides):
        state = {"calls": [], "counts": {}, "failures": list(failures),
                 "draft": True, "latest": False, "tag": requested_tag,
                 "prerelease": "-beta." in requested_tag}
        state.update(overrides)
        self.state_path.write_text(json.dumps(state), encoding="utf-8")
        env = os.environ.copy()
        env.update(MOCK_GH=str(self.mock), MOCK_STATE=str(self.state_path),
                   MOCK_SLEEPS=str(self.sleep_path), RELEASE_TAG=requested_tag,
                   RELEASE_ID=release_id, GITHUB_REPOSITORY="example/conduit",
                   GITHUB_OUTPUT=str(self.root / "output.txt"))
        if upload:
            self.script.write_text(self.harness + workflow_script("Upload and verify draft assets"),
                                   encoding="utf-8")
            dist = self.root / "target" / "dist"
            dist.mkdir(parents=True, exist_ok=True)
            installer = f"Conduit-{requested_tag[1:]}-windows-x64-setup.exe"
            for name in [installer, f"{installer}.sha256", "update.json", "update.json.sig", "release-notes.md"]:
                (dist / name).write_text("local publication fixture", encoding="utf-8")
        result = subprocess.run(["pwsh", "-NoProfile", "-File", str(self.script)],
                                cwd=self.root, env=env, capture_output=True, timeout=30)
        self.state = json.loads(self.state_path.read_text(encoding="utf-8"))
        self.sleeps = ([float(line) for line in self.sleep_path.read_text().splitlines()]
                       if self.sleep_path.exists() else [])
        # The retry step must never re-upload assets or alter release notes.
        for call in self.state["calls"]:
            if call[0] == "release":
                if not upload:
                    self.assertIn(call[1], ("list", "view"))
                continue
            self.assertEqual(call[0], "api")
            self.assertNotIn("body", call)
            if "PATCH" in call:
                self.assertIn(f"tag_name={requested_tag}", call)
        return result

    def assert_success(self, result):
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertFalse(self.state["draft"])
        self.assertTrue(self.state["latest"])

    def test_publishes_and_checks_latest(self):
        self.assert_success(self.publish())
        self.assertEqual(self.state["counts"], {"read": 2, "publish": 1, "latest": 1})
        self.assertEqual(self.sleeps, [])

    def test_500_before_publication_retries_without_uploading(self):
        failures = [dict(kind="publish", at=attempt, message="HTTP 500 (release endpoint)")
                    for attempt in [1, 2]]
        self.assert_success(self.publish(failures))
        self.assertEqual(self.state["counts"]["publish"], 3)
        self.assertEqual(self.sleeps, [5, 10])

    def test_500_after_publication_only_reads_on_retry(self):
        failure = dict(kind="publish", at=1, message="HTTP 500 (release endpoint)", after=True)
        self.assert_success(self.publish([failure]))
        self.assertEqual(self.state["counts"]["publish"], 1)
        self.assertNotIn("latest_patch", self.state["counts"])

    def test_partial_publication_repairs_only_latest(self):
        failure = dict(kind="publish", at=1, message="HTTP 502 (release endpoint)", after=True)
        self.assert_success(self.publish([failure], skip_latest=True))
        self.assertEqual(self.state["counts"]["publish"], 1)
        self.assertEqual(self.state["counts"]["latest_patch"], 1)

    def test_failed_read_after_success_does_not_publish_again(self):
        failure = dict(kind="read", at=2, message="HTTP 503 (release endpoint)")
        self.assert_success(self.publish([failure]))
        self.assertEqual(self.state["counts"]["publish"], 1)

    def test_latest_response_lost_after_server_success(self):
        failure = dict(kind="latest_patch", at=1, message="connection reset by peer", after=True)
        self.assert_success(self.publish([failure], skip_latest=True))
        self.assertEqual(self.state["counts"]["latest_patch"], 1)

    def test_already_published_and_latest_needs_no_write(self):
        self.assert_success(self.publish(draft=False, latest=True))
        self.assertFalse(any("PATCH" in call for call in self.state["calls"]))

    def test_transient_reads_retry(self):
        failures = [dict(kind="read", at=attempt, message=message)
                    for attempt, message in enumerate(
                        ["HTTP 429 (rate limit)", "TLS handshake timeout", "HTTP 408 (timeout)"], 1)]
        self.assert_success(self.publish(failures))
        self.assertEqual(self.sleeps, [5, 10, 20])

    def test_permanent_api_error_fails_without_retry(self):
        result = self.publish([dict(kind="publish", at=1, message="HTTP 403 (forbidden)")])
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.sleeps, [])
        self.assertTrue(self.state["draft"])

    def test_persistent_server_failure_is_bounded_and_retains_draft(self):
        failures = [dict(kind="publish", at=attempt, message="HTTP 500 (release endpoint)")
                    for attempt in range(1, 6)]
        result = self.publish(failures)
        self.assertNotEqual(result.returncode, 0)
        self.assertTrue(self.state["draft"])
        self.assertEqual(self.state["counts"]["publish"], 5)
        self.assertEqual(self.sleeps, [5, 10, 20, 40])
        self.assertIn(b"inspect the release", result.stderr)

    def test_published_but_latest_never_changes_does_not_report_success(self):
        result = self.publish(skip_latest=True, ignore_latest=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(self.state["draft"])
        self.assertEqual(self.state["counts"]["publish"], 1)
        self.assertEqual(self.state["counts"]["latest_patch"], 5)

    def test_wrong_tag_is_rejected_without_mutation(self):
        result = self.publish(tag="v1.2.4")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.state["counts"], {"read": 1})

    def test_prerelease_is_rejected_without_mutation(self):
        result = self.publish(prerelease=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.state["counts"], {"read": 1})

    def test_missing_release_id_never_contacts_api(self):
        result = self.publish(release_id="")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.state["calls"], [])

    def test_beta_is_published_without_requesting_or_changing_latest(self):
        result = self.publish(requested_tag="v1.2.3-beta.10")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertFalse(self.state["draft"])
        self.assertTrue(self.state["prerelease"])
        self.assertFalse(self.state["latest"])
        self.assertEqual(self.state["counts"], {"read": 2, "publish": 1})
        patch = next(call for call in self.state["calls"] if "PATCH" in call)
        self.assertIn("prerelease=true", patch)
        self.assertIn("make_latest=false", patch)

    def test_stable_publication_explicitly_disables_prerelease(self):
        self.assert_success(self.publish())
        patch = next(call for call in self.state["calls"] if "PATCH" in call)
        self.assertIn("prerelease=false", patch)
        self.assertIn("make_latest=true", patch)

    def test_beta_500_before_publication_retries_without_uploading(self):
        result = self.publish([dict(kind="publish", at=1, message="HTTP 500 (release endpoint)")],
                              requested_tag="v1.2.3-beta.1")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(self.state["counts"], {"read": 3, "publish": 2})
        self.assertEqual(self.sleeps, [5])
        self.assertTrue(self.state["prerelease"])
        self.assertFalse(self.state["latest"])

    def test_beta_500_after_publication_only_reads_on_retry(self):
        failure = dict(kind="publish", at=1, message="HTTP 500 (release endpoint)", after=True)
        result = self.publish([failure], requested_tag="v1.2.3-beta.1")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(self.state["counts"], {"read": 2, "publish": 1})
        self.assertEqual(self.sleeps, [5])
        self.assertFalse(self.state["latest"])

    def test_already_published_beta_needs_no_write(self):
        result = self.publish(requested_tag="v1.2.3-beta.2", draft=False)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(self.state["counts"], {"read": 1})

    def test_beta_marked_stable_is_rejected_without_mutation(self):
        result = self.publish(requested_tag="v1.2.3-beta.1", prerelease=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.state["counts"], {"read": 1})

    def test_wrong_release_id_is_rejected_without_mutation(self):
        result = self.publish(id=999)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.state["counts"], {"read": 1})

    def test_non_boolean_channel_and_draft_are_rejected(self):
        for field in [dict(prerelease="false"), dict(prerelease=None), dict(draft="false")]:
            with self.subTest(field=field):
                result = self.publish(**field)
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(self.state["counts"], {"read": 1})

    def test_changed_identity_after_publication_is_not_repaired(self):
        for changed in [dict(tag="v1.2.4-beta.1"), dict(prerelease=False), dict(id=999)]:
            with self.subTest(changed=changed):
                result = self.publish(requested_tag="v1.2.3-beta.1", after_publish=changed)
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(self.state["counts"], {"read": 2, "publish": 1})

    def test_latest_must_match_identity_channel_and_public_state(self):
        for changed in [dict(tag_name="v1.2.4"), dict(prerelease=True), dict(draft=True)]:
            with self.subTest(changed=changed):
                result = self.publish(latest_overrides=changed)
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(self.state["counts"]["publish"], 1)
                self.assertNotIn("latest_patch", self.state["counts"])

    def test_invalid_tags_never_contact_api(self):
        for tag in ["v1.2.3-beta.0", "v1.2.3-beta.01", "v1.2.3-beta", "v1.2.3-rc.1",
                    "v1.2.3-beta.1+build", "v1.2.3+build", "v01.2.3", "V1.2.3",
                    "v1.2.3-Beta.1", "v1.2.3-beta.١", "v1.2.3\n"]:
            with self.subTest(tag=tag):
                result = self.publish(requested_tag=tag)
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(self.state["calls"], [])

    def test_upload_step_rejects_published_release_before_any_mutation(self):
        self.script.write_text(self.harness + workflow_script("Upload and verify draft assets"),
                               encoding="utf-8")
        result = self.publish(draft=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual([call[:2] for call in self.state["calls"]],
                         [["release", "list"], ["release", "view"]])
        self.assertIn(b"Expected a draft release", result.stderr)

    def test_upload_checks_channel_before_changing_notes_or_assets(self):
        self.script.write_text(self.harness + workflow_script("Upload and verify draft assets"),
                               encoding="utf-8")
        for tag, prerelease in [(TAG, True), ("v1.2.3-beta.1", False)]:
            with self.subTest(tag=tag):
                result = self.publish(requested_tag=tag, prerelease=prerelease)
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual([call[:2] for call in self.state["calls"]],
                                 [["release", "list"], ["release", "view"]])

    def test_new_beta_draft_preserves_full_tag_and_uploads_expected_assets(self):
        tag = "v1.2.3-beta.10"
        result = self.publish(requested_tag=tag, upload=True, exists=False)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertTrue(self.state["draft"])
        self.assertTrue(self.state["prerelease"])
        create = next(call for call in self.state["calls"] if call[1] == "create")
        self.assertEqual(create[2], tag)
        self.assertIn("--prerelease=true", create)
        self.assertIn("--latest=false", create)
        self.assertEqual({asset["name"] for asset in self.state["assets"]},
                         {"Conduit-1.2.3-beta.10-windows-x64-setup.exe",
                          "Conduit-1.2.3-beta.10-windows-x64-setup.exe.sha256",
                          "update.json", "update.json.sig"})
        self.assertIn("release-id=123", (self.root / "output.txt").read_text())

    def test_new_stable_draft_waits_for_verified_publication_to_become_latest(self):
        result = self.publish(upload=True, exists=False)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        create = next(call for call in self.state["calls"] if call[1] == "create")
        self.assertIn("--prerelease=false", create)
        self.assertIn("--latest=false", create)
        self.assertTrue(self.state["draft"])

    def test_upload_rejects_identity_changes_after_asset_upload(self):
        for changed in [dict(databaseId=999), dict(tagName="v1.2.4"), dict(isPrerelease=True)]:
            with self.subTest(changed=changed):
                output = self.root / "output.txt"
                if output.exists():
                    output.unlink()
                result = self.publish(upload=True, view_overrides={"2": changed})
                self.assertNotEqual(result.returncode, 0)
                self.assertFalse(output.exists())


if __name__ == "__main__":
    unittest.main()
