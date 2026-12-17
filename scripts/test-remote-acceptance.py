"""Regression tests for the acceptance gate (stdlib only)."""

import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch


spec = importlib.util.spec_from_file_location("remote_acceptance", Path(__file__).with_name("remote-acceptance.py"))
acceptance = importlib.util.module_from_spec(spec)
spec.loader.exec_module(acceptance)


def required_names():
    return sorted({name for group in acceptance.REQUIRED.values() for name in group} | {acceptance.HELPER})


def successful_output(names):
    lines = [f"test {name} ... {'ignored, subprocess fixture' if name == acceptance.HELPER else 'ok'}" for name in names]
    lines.append(f"test result: ok. {len(names) - 1} passed; 0 failed; 1 ignored; 200 filtered out; finished in 0.01s")
    return "\n".join(lines)


class AcceptanceGateTests(unittest.TestCase):
    def test_discovery_requires_all_milestones_and_excludes_unrelated_tests(self):
        names = required_names()
        listing = "\n".join(f"{name}: test" for name in names)
        self.assertEqual(acceptance.discover(listing + "\nreview::remote::case: test"), names)
        for output in ("", listing.replace(names[0], "removed_test"), listing + f"\n{names[0]}: test"):
            with self.assertRaises(ValueError):
                acceptance.discover(output)

    def test_complete_suite_accepts_only_the_documented_ignored_helper(self):
        names = required_names()
        results, errors = acceptance.evaluate(successful_output(names), names, 0)
        self.assertEqual(errors, [])
        self.assertEqual(results[acceptance.HELPER], "ignored")

    def test_zero_tests_truncation_duplicates_failure_exit_and_skips_fail_closed(self):
        names = required_names()
        output = successful_output(names)
        cases = [
            ("test result: ok. 0 passed; 0 failed; 0 ignored;", 0),
            ("\n".join(output.splitlines()[:-1]), 0),
            (output + f"\ntest {names[0]} ... ok", 0),
            (output.replace(f"test {names[0]} ... ok", f"test {names[0]} ... FAILED"), 0),
            (output.replace(f"test {names[0]} ... ok", f"test {names[0]} ... ignored"), 0),
            (output.replace("0 failed;", "1 failed;"), 0),
            (output + "\ntest unexpected::case ... ok", 0),
            (output, 7),
        ]
        for altered, exit_code in cases:
            with self.subTest(output=altered[-90:], exit_code=exit_code):
                self.assertTrue(acceptance.evaluate(altered, names, exit_code)[1])

    def test_cargo_uses_only_its_reported_test_artifact(self):
        with tempfile.TemporaryDirectory() as directory:
            binary = Path(directory) / "test.exe"
            binary.write_bytes(b"fixture")
            artifact = {"reason": "compiler-artifact", "target": {"name": "conduit", "kind": ["bin"]},
                        "profile": {"test": True}, "executable": str(binary)}
            self.assertEqual(acceptance.built_binary("compiler noise\n" + json.dumps(artifact)), binary.resolve())
            artifact["profile"]["test"] = False
            with self.assertRaises(ValueError):
                acceptance.built_binary(json.dumps(artifact))
            with self.assertRaises(ValueError):
                acceptance.built_binary("[]\n{}\nnot JSON")

    def test_timeout_stops_the_owned_process_and_preserves_log(self):
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / "timeout.log"
            started = time.monotonic()
            with self.assertRaises(TimeoutError):
                acceptance.run_process(
                    [sys.executable, "-c", "import time; print('started', flush=True); time.sleep(30)"],
                    log, os.environ.copy(), 0.5,
                )
            self.assertLess(time.monotonic() - started, 10)
            self.assertIn("started", log.read_text())

    def run_fixture(self, directory, prebuilt=False, changed=False, build_failed=False):
        root = Path(directory)
        binary = root / "fixture.exe"
        binary.write_bytes(b"test executable fixture")
        names = required_names()
        calls = []

        def process(command, log, env, timeout):
            calls.append(command)
            self.assertNotEqual(env["CONDUIT_DATA_DIR"], os.environ.get("CONDUIT_DATA_DIR"))
            self.assertTrue(Path(env["CONDUIT_DATA_DIR"]).is_relative_to(root))
            if command[0] == "cargo":
                log.write_text(json.dumps({"reason": "compiler-artifact", "target": {"name": "conduit", "kind": ["bin"]},
                                           "profile": {"test": True}, "executable": str(binary)}))
                return 1 if build_failed else 0
            if "--list" in command:
                log.write_text("\n".join(f"{name}: test" for name in names))
            else:
                self.assertIn("--exact", command)
                log.write_text(successful_output(names))
            return 0

        before = {"head": "fixture", "files": {"src/main.rs": "first"}}
        after = {"head": "fixture", "files": {"src/main.rs": "changed" if changed else "first"}}
        with patch.object(acceptance, "ROOT", root), patch.object(acceptance, "run_process", process), \
                patch.object(acceptance, "source_snapshot", side_effect=[before, after, after]):
            code = acceptance.main(["--test-binary", str(binary)] if prebuilt else [])
        report_path = next((root / "target" / "remote-acceptance").glob("*/report.json"))
        return code, json.loads(report_path.read_text()), calls

    def test_default_build_reports_coverage_and_keeps_manual_checks_pending(self):
        with tempfile.TemporaryDirectory() as directory:
            code, report, calls = self.run_fixture(directory)
            self.assertEqual(code, 0)
            self.assertEqual(report["status"], "passed")
            self.assertIn("built by this run", report["provenance"])
            self.assertTrue(all(item["status"] == "pending" for item in report["manual"]))
            self.assertEqual(calls[0], ["cargo", "test", "--locked", "--features", "ui-tests", "--bin", "conduit",
                                       "--no-run", "--message-format=json"])

    def test_prebuilt_results_never_claim_current_source_verification(self):
        with tempfile.TemporaryDirectory() as directory:
            code, report, calls = self.run_fixture(directory, prebuilt=True, changed=True)
            self.assertEqual(code, 0)
            self.assertIn("source correspondence unverified", report["provenance"])
            self.assertFalse(any(command[0] == "cargo" for command in calls))

    def test_build_failure_and_source_race_retain_failed_report(self):
        for kwargs in ({"changed": True}, {"build_failed": True}):
            with tempfile.TemporaryDirectory() as directory:
                code, report, calls = self.run_fixture(directory, **kwargs)
                self.assertEqual(code, 1)
                self.assertEqual(report["status"], "failed")
                self.assertTrue(report["errors"])
                self.assertEqual(len(calls), 1)


if __name__ == "__main__":
    unittest.main()
