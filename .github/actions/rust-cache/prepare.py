"""Prepare dependency caches on disposable GitHub runners; never clean target/."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tomllib

SCHEMA = "conduit-rust-v1"
VENDOR_MTIME = 946684800  # 2000-01-01 UTC, older than every cached compilation.
KINDS = {"verify": "debug", "build": "debug", "release": "release"}


def run(*args):
    return subprocess.check_output(args, text=True, encoding="utf-8").strip()


def tracked_files(root):
    return subprocess.check_output(
        ["git", "ls-files", "-z"], cwd=root
    ).decode("utf-8").rstrip("\0").split("\0")


def dependency_file(name):
    path = Path(name)
    return (name.startswith("vendor/")
            or name in {"Cargo.toml", "Cargo.lock", "rust-toolchain", "rust-toolchain.toml"}
            or (name.startswith("crates/") and path.name == "Cargo.toml")
            or name.startswith(".cargo/"))


def dependency_bytes(name, data):
    if name == "Cargo.lock":
        value = tomllib.loads(data.decode("utf-8"))
        # Local package versions change on releases; their dependencies remain
        # covered by the manifests, registry lock entries, and full vendor tree.
        value["package"] = [p for p in value.get("package", []) if "source" in p]
        return json.dumps(value, sort_keys=True).encode()
    if not name.startswith("vendor/") and Path(name).name == "Cargo.toml":
        value = tomllib.loads(data.decode("utf-8"))
        if "package" in value:
            value["package"].pop("version", None)
        return json.dumps(value, sort_keys=True).encode()
    return data


def cache_key(root, names, kind, compiler, cargo, environ):
    # Only the compiler actually used by Cargo matters, not unrelated toolchains
    # preinstalled in the weekly runner image. Keep build-affecting overrides.
    variables = {k: v for k, v in environ.items()
                 if k.startswith(("CARGO_", "RUST", "CC", "CXX", "CFLAGS", "CMAKE"))
                 and k not in {"CARGO_HOME", "RUSTUP_HOME", "RUSTUP_TOOLCHAIN"}}
    identity = {"kind": kind, "compiler": compiler, "cargo": cargo,
                "os": environ.get("RUNNER_OS", ""),
                "arch": environ.get("RUNNER_ARCH", ""), "env": variables}
    digest = hashlib.sha256(json.dumps(identity, sort_keys=True).encode())
    # Changing the build recipe can introduce another feature set even if no
    # dependency version changed. A successful old recipe is then insufficient.
    recipe = "scripts/package-windows.ps1" if kind == "release" else "scripts/check-core.ps1"
    for name in sorted(name for name in names if dependency_file(name) or name == recipe):
        path = root / name
        if path.is_symlink() or not path.resolve().is_relative_to(root.resolve()):
            raise ValueError(f"Dependency must be a regular repository file: {name}")
        data = dependency_bytes(name, path.read_bytes())
        digest.update(name.encode() + b"\0" + hashlib.sha256(data).digest())
    return f"{SCHEMA}-{kind}-{digest.hexdigest()}"


def normalize_vendor(root, names):
    # This is safe only with content-keyed caches and no fallback restore key.
    # Application sources retain checkout mtimes, so Cargo rechecks/rebuilds them.
    directories = set()
    for name in names:
        if not name.startswith("vendor/"):
            continue
        path = root / name
        if path.is_symlink() or not path.resolve().is_relative_to(root.resolve()):
            raise ValueError(f"Unsafe vendor path: {name}")
        os.utime(path, (VENDOR_MTIME, VENDOR_MTIME))
        directories.update(parent for parent in path.parents if parent != root and root in parent.parents)
    for directory in sorted(directories, key=lambda p: len(p.parts), reverse=True):
        os.utime(directory, (VENDOR_MTIME, VENDOR_MTIME))


def cache_paths(kind, cargo_home):
    profile = f"target/{KINDS[kind]}"
    return [str(cargo_home / "registry/index"), str(cargo_home / "registry/cache"),
            str(cargo_home / "git/db"), str(cargo_home / "git/checkouts"),
            f"{profile}/.fingerprint", f"{profile}/build", f"{profile}/deps",
            # Tests and final app binaries are rebuilt; avoid large test images.
            f"!{profile}/deps/*.exe", f"!{profile}/deps/conduit*.pdb"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kind", choices=KINDS, required=True)
    args = parser.parse_args()
    if os.environ.get("GITHUB_ACTIONS") != "true" or os.environ.get("RUNNER_ENVIRONMENT") != "github-hosted":
        parser.error("Run only on a disposable GitHub-hosted runner; local caches are not modified.")
    root = Path.cwd().resolve()
    names = tracked_files(root)
    key = cache_key(root, names, args.kind, run("rustc", "-vV"), run("cargo", "-V"), os.environ)
    normalize_vendor(root, names)
    cargo_home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
    with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as output:
        output.write(f"key={key}\npaths<<CACHE_PATHS\n")
        output.write("\n".join(cache_paths(args.kind, cargo_home)))
        output.write("\nCACHE_PATHS\n")
    print(f"Rust cache: {key}")


if __name__ == "__main__":
    main()
