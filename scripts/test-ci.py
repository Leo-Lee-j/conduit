"""Offline regression checks for cache invalidation and split CI verification."""
import importlib.util
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent.parent
spec = importlib.util.spec_from_file_location("rust_cache", ROOT / ".github/actions/rust-cache/prepare.py")
cache = importlib.util.module_from_spec(spec)
spec.loader.exec_module(cache)


class CacheTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="conduit-ci-cache-")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name).resolve()
        self.files = {
            "Cargo.toml": '[package]\nname="app"\nversion="1.0.0"\n[dependencies]\nvendor={path="vendor/lib"}\n',
            "Cargo.lock": 'version=4\n[[package]]\nname="app"\nversion="1.0.0"\n[[package]]\nname="external"\nversion="1.0.0"\nsource="registry+example"\nchecksum="abc"\n',
            "vendor/lib/Cargo.toml": '[package]\nname="vendor"\nversion="1.0.0"\n',
            "vendor/lib/src/lib.rs": 'pub fn value() -> i32 { 1 }\n',
            "src/main.rs": 'fn main() {}\n',
            "docs/test.md": 'Documentation\n',
            "scripts/check-core.ps1": 'cargo test --features ui-tests\n',
            "scripts/package-windows.ps1": 'cargo build --release\n',
        }
        for name, value in self.files.items():
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(value, encoding="utf-8")

    def key(self, kind="verify", compiler="pinned compiler", env=None):
        return cache.cache_key(self.root, self.files, kind, compiler, "pinned cargo", env or {})

    def test_vendor_changes_invalidate_but_checkout_timestamps_do_not(self):
        before = self.key()
        path = self.root / "vendor/lib/src/lib.rs"
        os.utime(path, (1700000000, 1700000000))
        self.assertEqual(before, self.key())
        path.write_text('pub fn value() -> i32 { 2 }\n', encoding="utf-8")
        self.assertNotEqual(before, self.key())

    def test_dependencies_configuration_and_actual_compiler_invalidate(self):
        before = self.key()
        for kind in ("build", "release"):
            self.assertNotEqual(before, self.key(kind=kind))
        self.assertNotEqual(before, self.key(compiler="another compiler"))
        self.assertNotEqual(before, self.key(env={"RUSTFLAGS": "-C target-cpu=native"}))
        self.assertNotEqual(before, self.key(env={"CARGO_PROFILE_DEV_OPT_LEVEL": "0"}))
        for name, value in (("Cargo.lock", self.files["Cargo.lock"].replace('checksum="abc"', 'checksum="def"')),
                            ("Cargo.toml", self.files["Cargo.toml"] + '[features]\nnew=[]\n')):
            with self.subTest(name=name):
                (self.root / name).write_text(value, encoding="utf-8")
                self.assertNotEqual(before, self.key())
                (self.root / name).write_text(self.files[name], encoding="utf-8")

    def test_application_release_and_unrelated_edits_keep_dependency_cache(self):
        before = self.key()
        (self.root / "Cargo.toml").write_text(self.files["Cargo.toml"].replace('version="1.0.0"', 'version="1.0.1"'), encoding="utf-8")
        (self.root / "Cargo.lock").write_text(self.files["Cargo.lock"].replace('name="app"\nversion="1.0.0"', 'name="app"\nversion="1.0.1"'), encoding="utf-8")
        (self.root / "src/main.rs").write_text('fn main() { println!("changed"); }', encoding="utf-8")
        self.assertEqual(before, self.key())
        self.assertEqual(before, self.key(env={"ImageVersion": "new image", "GITHUB_SHA": "new commit"}))

    def test_changed_build_recipe_cannot_reuse_an_incomplete_feature_set(self):
        verify, release = self.key(), self.key(kind="release")
        (self.root / "scripts/check-core.ps1").write_text('cargo test --features another-feature\n', encoding="utf-8")
        self.assertNotEqual(verify, self.key())
        self.assertEqual(release, self.key(kind="release"))
        (self.root / "scripts/package-windows.ps1").write_text('cargo build --release --features another-feature\n', encoding="utf-8")
        self.assertNotEqual(release, self.key(kind="release"))

    def test_vendor_normalization_leaves_application_sources_and_local_cache_alone(self):
        path = self.root / "src/main.rs"
        before = path.stat().st_mtime_ns
        cache.normalize_vendor(self.root, self.files)
        self.assertEqual(path.stat().st_mtime_ns, before)
        self.assertEqual((self.root / "vendor/lib/src/lib.rs").stat().st_mtime, cache.VENDOR_MTIME)
        self.assertEqual((self.root / "vendor/lib/src").stat().st_mtime, cache.VENDOR_MTIME)
        env = os.environ.copy()
        env.pop("GITHUB_ACTIONS", None)
        result = subprocess.run(["python", str(ROOT / ".github/actions/rust-cache/prepare.py"), "--kind", "verify"],
                                cwd=self.root, env=env, capture_output=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b"disposable GitHub-hosted runner", result.stderr)


class VerificationStages(unittest.TestCase):
    def run_stage(self, stage=None, fail="", runner=None):
        # Exercise the real script with command stand-ins, avoiding Rust builds
        # and ensuring that a failure in any stage still blocks later commands.
        with tempfile.TemporaryDirectory(prefix="conduit-ci-stage-") as directory:
            root = Path(directory)
            script = root / "harness.ps1"
            script.write_text(r'''
$ErrorActionPreference = 'Stop'
function Record([string]$Program, [object[]]$Arguments) {
    $call = "$Program $($Arguments -join ' ')"
    Add-Content -LiteralPath $env:CI_TEST_CALLS -Value $call
    $global:LASTEXITCODE = if ($call -eq $env:CI_TEST_FAIL) { 1 } else { 0 }
}
function python { Record 'python' $args }
function node { Record 'node' $args }
function cargo { Record 'cargo' $args }
try {
    $parameters = @{}
    if ($env:CI_TEST_STAGE) { $parameters.Stage = $env:CI_TEST_STAGE }
    if ($env:CI_TEST_RUNNER) { $parameters.TestRunner = $env:CI_TEST_RUNNER }
    & $env:CI_TEST_SCRIPT @parameters
} finally {
    (Get-Location).Path | Set-Content -LiteralPath $env:CI_TEST_LOCATION
}
''', encoding="utf-8")
            env = os.environ.copy()
            env.update(CI_TEST_SCRIPT=str(ROOT / "scripts/check-core.ps1"),
                       CI_TEST_STAGE=stage or "", CI_TEST_FAIL=fail, CI_TEST_RUNNER=runner or "",
                       CI_TEST_CALLS=str(root / "calls.txt"), CI_TEST_LOCATION=str(root / "location.txt"),
                       GITHUB_STEP_SUMMARY=str(root / "summary.md"))
            result = subprocess.run(["pwsh", "-NoProfile", "-NonInteractive", "-File", str(script)],
                                    cwd=root, env=env, capture_output=True)
            calls = (root / "calls.txt").read_text(encoding="utf-8").splitlines()
            # PowerShell expands Windows 8.3 aliases such as RUNNER~1 in TEMP.
            # Compare directory identity so either spelling verifies restoration.
            restored = Path((root / "location.txt").read_text(encoding="utf-8").strip())
            self.assertTrue(restored.samefile(root), f"Working directory was not restored: {restored}")
            self.assertTrue((root / "summary.md").is_file())
            return result, calls

    def test_split_stages_preserve_complete_default_verification(self):
        result, all_calls = self.run_stage()
        self.assertEqual(result.returncode, 0, result.stderr)
        result, verify = self.run_stage("Verify")
        self.assertEqual(result.returncode, 0, result.stderr)
        result, build = self.run_stage("Build")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(all_calls, verify + build)
        self.assertEqual(len(build), 1)
        self.assertIn("--bin conduit --bin conduit-updater --bin conduit-launcher", build[0])
        self.assertNotIn("--features", build[0])
        self.assertTrue(any("--features ui-tests" in call and "--test-threads=1" in call for call in verify))

    def test_failure_stops_default_and_split_stages(self):
        for stage in (None, "Verify", "Build"):
            with self.subTest(stage=stage):
                _, expected = self.run_stage(stage)
                failed = expected[0]
                result, calls = self.run_stage(stage, fail=failed)
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(calls, [failed])

    def test_nextest_preserves_packages_features_and_doctests(self):
        result, calls = self.run_stage("Verify", runner="Nextest")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("cargo test --locked -p pet-core", calls)
        nextest = "cargo nextest run --locked --features ui-tests --timings --profile ci"
        doctests = "cargo test --doc --locked --features ui-tests"
        self.assertEqual(calls[-2:], [nextest, doctests])
        self.assertFalse(any("--test-threads=1" in call for call in calls))
        for command in (nextest, doctests):
            with self.subTest(command=command):
                result, failed_calls = self.run_stage(fail=command, runner="Nextest")
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(failed_calls, calls[:calls.index(command) + 1])

    def test_install_rejects_unverified_nextest_archive(self):
        with tempfile.TemporaryDirectory(prefix="conduit-ci-installer-") as directory:
            root = Path(directory)
            (root / "cargo-nextest.zip").write_bytes(b"untrusted archive")
            result = subprocess.run(["pwsh", "-NoProfile", "-NonInteractive", "-File",
                                     str(ROOT / "scripts/install-nextest.ps1"),
                                     "-InstallDirectory", str(root)], capture_output=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(b"checksum mismatch", result.stderr)
            self.assertFalse((root / "cargo-nextest.exe").exists())


if __name__ == "__main__":
    unittest.main()
