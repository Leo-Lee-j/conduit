#!/usr/bin/env python3
"""Check repository-local Markdown file links and retained design inputs offline.

Uses Git's file inventory so ignored local artifacts cannot hide broken links in
a fresh checkout. Heading anchors and external URLs are intentionally not checked.
"""

from pathlib import Path
import re
import subprocess
from urllib.parse import unquote


ROOT = Path(__file__).resolve().parents[1]
FENCES = re.compile(r"^ {0,3}(`{3,}|~{3,})")
INLINE_CODE = re.compile(r"(`+).*?\1")
INLINE_LINK = re.compile(r"!?\[[^\]\n]*\]\(\s*(<[^>\n]+>|[^\s)]+)")
REFERENCE = re.compile(r"^ {0,3}\[[^\]\n]+\]:\s*(<[^>\n]+>|\S+)", re.M)
HTML_LINK = re.compile(r'''\b(?:src|href)=["']([^"']+)["']''')
SCHEME = re.compile(r"^[a-zA-Z][a-zA-Z0-9+.-]*:")
APP_LINK_FIXTURE = "docs/design/fixtures/chat-content.md"


def markdown_targets(text):
    lines = []
    fence = None
    for line in text.splitlines():
        marker = FENCES.match(line)
        if marker:
            token = marker.group(1)
            if fence is None:
                fence = token
            elif token[0] == fence[0] and len(token) >= len(fence):
                fence = None
            lines.append("")
        elif fence is None:
            lines.append(INLINE_CODE.sub("", line))
        else:
            lines.append("")
    body = "\n".join(lines)
    for pattern in (INLINE_LINK, REFERENCE, HTML_LINK):
        for match in pattern.finditer(body):
            yield body.count("\n", 0, match.start()) + 1, match.group(1).strip("<>")


def validate(root, files):
    root = root.resolve()
    available = {name for name in files if (root / name).is_file()}
    directories = {
        parent.as_posix()
        for name in available
        for parent in Path(name).parents
    }
    errors = []
    checked = 0
    for name in sorted(available):
        if name.startswith("docs/design/") and not name.endswith(
            (".md", ".mmd", ".openapi.json")
        ):
            errors.append(f"{name}: design artifacts belong under target/design/")
        if not name.endswith(".md") or name.startswith("vendor/"):
            continue
        checked += 1
        text = (root / name).read_text(encoding="utf-8-sig")
        for line, href in markdown_targets(text):
            if SCHEME.match(href) or href.startswith(("#", "//")):
                continue
            path = unquote(href.split("#", 1)[0].split("?", 1)[0])
            if not path:
                continue
            base = (root / name).parent
            if name == APP_LINK_FIXTURE:
                # This fixture deliberately exercises Conduit's workspace links.
                path = re.sub(r":\d+(?::\d+)?$", "", path)
                base = root
            target = (root / path.lstrip("/")) if path.startswith("/") else base / path
            try:
                relative = target.resolve().relative_to(root).as_posix()
            except ValueError:
                errors.append(f"{name}:{line}: link escapes repository: {href}")
                continue
            if relative not in available and relative not in directories:
                errors.append(f"{name}:{line}: missing repository file: {href}")
    return checked, errors


def main():
    result = subprocess.run(
        ["git", "ls-files", "--cached", "--others", "--exclude-standard", "-z"],
        cwd=ROOT,
        check=True,
        stdout=subprocess.PIPE,
    )
    files = set(result.stdout.decode("utf-8").rstrip("\0").split("\0"))
    checked, errors = validate(ROOT, files)
    if errors:
        print("\n".join(errors))
        print(f"Documentation check failed: {len(errors)} error(s).")
        return 1
    print(f"Documentation check passed: {checked} Markdown files; local links and design inputs.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
