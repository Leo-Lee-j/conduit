#!/usr/bin/env python3
"""Compress cold Windows Cargo dependencies without removing build results.

Dry-run by default. Run while Cargo is idle. This only visits direct children of
target/debug/deps; incremental caches and worktrees are never traversed.
"""

import argparse
import ctypes
from ctypes import wintypes
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time


ROOT = Path(__file__).resolve().parents[1]
EXTENSIONS = {".rlib", ".rmeta", ".pdb"}
REPARSE_POINT = 0x400
COMPRESSED = 0x800


class WindowsCompression:
    def __init__(self):
        self.api = ctypes.WinDLL("kernel32", use_last_error=True)
        self.api.CreateFileW.argtypes = [
            wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD, ctypes.c_void_p,
            wintypes.DWORD, wintypes.DWORD, wintypes.HANDLE,
        ]
        self.api.CreateFileW.restype = wintypes.HANDLE
        self.api.DeviceIoControl.argtypes = [
            wintypes.HANDLE, wintypes.DWORD, ctypes.c_void_p, wintypes.DWORD,
            ctypes.c_void_p, wintypes.DWORD, ctypes.POINTER(wintypes.DWORD),
            ctypes.c_void_p,
        ]
        self.api.DeviceIoControl.restype = wintypes.BOOL
        self.api.GetCompressedFileSizeW.argtypes = [
            wintypes.LPCWSTR, ctypes.POINTER(wintypes.DWORD),
        ]
        self.api.GetCompressedFileSizeW.restype = wintypes.DWORD
        self.api.CloseHandle.argtypes = [wintypes.HANDLE]
        self.api.CloseHandle.restype = wintypes.BOOL

    def disk_size(self, path):
        high = wintypes.DWORD()
        ctypes.set_last_error(0)
        low = self.api.GetCompressedFileSizeW(str(path), ctypes.byref(high))
        if low == 0xFFFFFFFF and ctypes.get_last_error():
            raise ctypes.WinError(ctypes.get_last_error())
        return (high.value << 32) | low

    def transform(self, path, decompress, expected):
        import msvcrt

        # Existing file only; allow readers but exclude writers/deletion while
        # hashing and changing compression. In-use files are skipped by caller.
        handle = self.api.CreateFileW(
            str(path), 0xC0000000, 1, None, 3, 0x00200000, None,
        )
        if handle == ctypes.c_void_p(-1).value:
            raise ctypes.WinError(ctypes.get_last_error())
        try:
            descriptor = msvcrt.open_osfhandle(handle, os.O_RDWR | os.O_BINARY)
        except BaseException:
            self.api.CloseHandle(handle)
            raise
        with os.fdopen(descriptor, "r+b", buffering=0) as stream:
            before = os.fstat(stream.fileno())
            if (before.st_ino, before.st_size, before.st_mtime_ns) != expected:
                raise OSError("File changed since inventory; retained")
            if before.st_file_attributes & REPARSE_POINT or before.st_nlink != 1:
                raise OSError("Linked file retained")
            digest = hashlib.file_digest(stream, "sha256").hexdigest()
            allocated_before = self.disk_size(path)
            # FSCTL_SET_COMPRESSION, COMPRESSION_FORMAT_NONE / DEFAULT (NTFS).
            compression = wintypes.USHORT(0 if decompress else 1)
            returned = wintypes.DWORD()
            if not self.api.DeviceIoControl(
                handle, 0x0009C040, ctypes.byref(compression),
                ctypes.sizeof(compression), None, 0, ctypes.byref(returned), None,
            ):
                raise ctypes.WinError(ctypes.get_last_error())
            stream.seek(0)
            after_digest = hashlib.file_digest(stream, "sha256").hexdigest()
            after = os.fstat(stream.fileno())
            if digest != after_digest or before.st_mtime_ns != after.st_mtime_ns:
                raise RuntimeError(f"Content/mtime verification failed: {path}")
        # Windows can defer timestamp updates until the last writable handle closes.
        after = path.stat()
        if before.st_mtime_ns != after.st_mtime_ns:
            raise RuntimeError(f"Modification time changed after close: {path}")
        if bool(after.st_file_attributes & COMPRESSED) == decompress:
            raise RuntimeError(f"Compression state did not change: {path}")
        return {
            "path": path.relative_to(ROOT).as_posix(),
            "logical_bytes": before.st_size,
            "disk_bytes_before": allocated_before,
            "disk_bytes_after": self.disk_size(path),
            "sha256": digest,
            "mtime_ns": before.st_mtime_ns,
            "verified": True,
        }


def ensure_idle():
    result = subprocess.run(
        ["powershell.exe", "-NoProfile", "-NonInteractive", "-Command",
         "if (Get-Process cargo,rustc,link,lld-link -ErrorAction SilentlyContinue) "
         "{ exit 2 } else { exit 0 }"],
        stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
    )
    if result.returncode:
        raise RuntimeError("Build tools are running or their status is unknown; retry when idle")


def inventory(root, cutoff, min_bytes, decompress):
    deps = root / "target" / "debug" / "deps"
    for directory in (root / "target", deps.parent, deps):
        if directory.stat().st_file_attributes & REPARSE_POINT:
            raise RuntimeError(f"Refusing linked cache directory: {directory}")
    candidates = []
    for path in deps.iterdir():
        info = path.lstat()
        if (path.suffix.lower() not in EXTENSIONS or not path.is_file()
                or info.st_file_attributes & REPARSE_POINT or info.st_nlink != 1
                or info.st_size < min_bytes or info.st_mtime > cutoff
                or bool(info.st_file_attributes & COMPRESSED) != decompress):
            continue
        candidates.append((path, (info.st_ino, info.st_size, info.st_mtime_ns)))
    return sorted(candidates)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--apply", action="store_true", help="Apply and verify every file")
    parser.add_argument("--decompress", action="store_true", help="Undo compression on eligible files")
    parser.add_argument("--min-age-hours", type=float, default=24)
    parser.add_argument("--min-size-mib", type=float, default=1)
    args = parser.parse_args()
    if os.name != "nt":
        parser.error("This maintenance command requires Windows with NTFS compression support")
    if args.min_age_hours < 0 or args.min_size_mib < 0:
        parser.error("Age and size must be nonnegative")
    cutoff = time.time() - args.min_age_hours * 3600
    candidates = inventory(ROOT, cutoff, args.min_size_mib * 2**20, args.decompress)
    api = WindowsCompression()
    logical = sum(expected[1] for _, expected in candidates)
    allocated = sum(api.disk_size(path) for path, _ in candidates)
    print(f"Eligible: {len(candidates)} files, {logical / 2**30:.3f} GiB logical, "
          f"{allocated / 2**30:.3f} GiB stored", flush=True)
    if not args.apply or not candidates:
        print("Dry run; pass --apply to change compression." if not args.apply else "Nothing to do.")
        return 0
    ensure_idle()
    # Records are outside target: no build output metadata or inherited directory
    # compression flags are changed. The transcript is also the verification log.
    import tempfile
    log_path = Path(tempfile.gettempdir()) / f"conduit-cache-compression-{time.time_ns()}.jsonl"
    started = time.monotonic()
    free_before = shutil.disk_usage(ROOT).free
    saved = done = skipped = 0
    last_check = last_progress = started
    print(f"Verification log: {log_path}", flush=True)
    with log_path.open("x", encoding="utf-8", buffering=1) as log:
        for index, (path, expected) in enumerate(candidates, 1):
            now = time.monotonic()
            if now - last_check >= 5:
                ensure_idle()
                last_check = now
            try:
                record = api.transform(path, args.decompress, expected)
            except OSError as error:
                skipped += 1
                record = {"path": path.relative_to(ROOT).as_posix(), "skipped": str(error)}
            else:
                done += 1
                saved += record["disk_bytes_before"] - record["disk_bytes_after"]
            log.write(json.dumps(record) + "\n")
            if time.monotonic() - last_progress >= 10:
                print(f"{index}/{len(candidates)} checked; verified={done}, "
                      f"skipped={skipped}, saved={saved / 2**30:.3f} GiB", flush=True)
                last_progress = time.monotonic()
        summary = {
            "verified_files": done, "skipped_files": skipped,
            "saved_bytes": saved,
            "volume_free_delta_bytes": shutil.disk_usage(ROOT).free - free_before,
            "elapsed_seconds": round(time.monotonic() - started, 2),
            "operation": "decompress" if args.decompress else "compress",
        }
        log.write(json.dumps({"summary": summary}) + "\n")
    print(json.dumps(summary, indent=2), flush=True)
    return 1 if skipped else 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (OSError, RuntimeError) as error:
        print(f"Stopped: {error}", file=sys.stderr)
        raise SystemExit(1)
