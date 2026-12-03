"""Exercise release-note preparation without publishing or accessing credentials."""

import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
ARTIFACTS = REPO / "target" / "release-notes-tests"
TAG = "v1.2.3"
NOTES = f"# Conduit {TAG}\n\n让更新更省心。\n\n## 改进\n\n- 更新重启后保留草稿。\n"


class ReleaseNotesTests(unittest.TestCase):
    def setUp(self):
        ARTIFACTS.mkdir(parents=True, exist_ok=True)
        temporary = tempfile.TemporaryDirectory(dir=ARTIFACTS)
        self.root = Path(temporary.name).resolve()
        assert self.root.is_relative_to(ARTIFACTS.resolve())
        self.addCleanup(temporary.cleanup)
        self.script = self.root / "scripts" / "prepare-release-notes.ps1"
        self.script.parent.mkdir()
        shutil.copyfile(REPO / "scripts" / self.script.name, self.script)
        self.notes = self.root / "release-notes" / f"{TAG}.md"
        self.notes.parent.mkdir()
        self.notes.write_text(NOTES, encoding="utf-8")
        self.output = self.root / "dist" / "release-notes.md"

    def prepare(self, tag=TAG, copy=True):
        command = ["pwsh", "-NoProfile", "-File", str(self.script), "-Tag", tag]
        if copy:
            command.extend(["-OutputPath", str(self.output)])
        return subprocess.run(command, cwd=ARTIFACTS, capture_output=True)

    def assert_rejected(self, tag=TAG):
        result = self.prepare(tag)
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertFalse(self.output.exists())
        return result

    def test_copies_chinese_notes_from_other_working_directory(self):
        # CRLF and UTF-8 BOM are accepted; the signing input retains the text.
        text = NOTES.replace("\n", "\r\n")
        self.notes.write_bytes(b"\xef\xbb\xbf" + text.encode("utf-8"))
        result = self.prepare()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(self.output.read_bytes(), text.encode("utf-8"))

    def test_validation_does_not_create_a_signing_input(self):
        result = self.prepare(copy=False)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertFalse(self.output.exists())

    def test_missing_or_empty_notes_cannot_be_published(self):
        self.notes.unlink()
        self.assert_rejected()
        self.notes.write_text("\n ", encoding="utf-8")
        self.assert_rejected()

    def test_wrong_version_cannot_be_published(self):
        self.notes.write_text(NOTES.replace(TAG, "v1.2.2"), encoding="utf-8")
        self.assert_rejected()

    def test_invalid_tags_cannot_select_other_files(self):
        for tag in ["../TEMPLATE", "v01.2.3", "v1.02.3", "v1.2.03", "V1.2.3",
                    "v1.2.3-beta.0", "v1.2.3-beta.01", "v1.2.3-beta.-1",
                    "v1.2.3-beta", "v1.2.3-beta.1.2", "v1.2.3-Beta.1",
                    "v1.2.3-rc.1", "v1.2.3+build.1", "v1.2.3-beta.1+build.1",
                    "v1.2.3-beta.١", "v1.2.3\n"]:
            with self.subTest(tag=tag):
                result = self.assert_rejected(tag)
                self.assertIn(b"Release notes require", result.stderr)

    def test_beta_notes_preserve_complete_version_and_text(self):
        for tag in ["v0.0.0-beta.1", "v1.2.3-beta.2", "v1.2.3-beta.10"]:
            with self.subTest(tag=tag):
                text = NOTES.replace(TAG, tag)
                (self.notes.parent / f"{tag}.md").write_text(text, encoding="utf-8")
                result = self.prepare(tag)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertEqual(self.output.read_text(encoding="utf-8"), text)

    def test_beta_notes_must_match_full_tag(self):
        tag = "v1.2.3-beta.2"
        for title in [TAG, "v1.2.3-beta.1", "v1.2.3-Beta.2"]:
            with self.subTest(title=title):
                (self.notes.parent / f"{tag}.md").write_text(NOTES.replace(TAG, title), encoding="utf-8")
                self.assert_rejected(tag)

    def test_unfinished_templates_cannot_be_published(self):
        for suffix in ["\n{{SUMMARY}}\n", "\n<!-- fill this in -->\n"]:
            with self.subTest(suffix=suffix):
                self.notes.write_text(NOTES + suffix, encoding="utf-8")
                self.assert_rejected()

    def test_notes_without_highlights_are_accepted(self):
        for text in [NOTES, NOTES.split("## 改进")[0]]:
            with self.subTest(text=text):
                self.notes.write_text(text, encoding="utf-8")
                result = self.prepare()
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_invalid_encoding_and_oversize_notes_are_rejected(self):
        for content in [NOTES.encode("utf-8") + b"\xff", (NOTES + "中" * 90000).encode("utf-8")]:
            with self.subTest(size=len(content)):
                self.notes.write_bytes(content)
                self.assert_rejected()


if __name__ == "__main__":
    unittest.main()
