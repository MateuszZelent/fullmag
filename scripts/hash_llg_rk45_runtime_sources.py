#!/usr/bin/env python3
"""Hash the byte-identical RK45 runtime inputs on a host or a read-only mount."""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess

MANIFEST = "scripts/llg_rk45_runtime_source_inputs.v1.txt"
DOMAIN = b"fullmag.llg_rk45_runtime_inputs.v1\0"
PATCH_DOMAIN = b"fullmag.llg_rk45_runtime_dirty_patch.v1\0"
SUFFIXES = {".rs", ".cpp", ".cc", ".c", ".cu", ".cuh", ".h", ".hpp", ".def",
            ".toml", ".lock", ".py", ".txt", ".cmake", ".inc", ".in", ".json",
            ".sql", ".sha256", ".ttf", ".cxx", ".hxx", ".hh", ".ipp", ".tpp",
            ".proto", ".wgsl", ".ptx", ".s", ".asm", ".yaml", ".yml"}
# Docker COPY inputs include extensionless files, shell scripts, patches and
# Dockerfile-specific ignore files. Hash their entire declared context trees.
FULL_TREE_INPUTS = {"docker/fem-gpu", "docker/all-in-one"}
EXCLUDED_DIRS = {".git", "__pycache__", "target", "build", "CMakeFiles", ".pytest_cache",
                 "node_modules", ".cache", ".venv", "out"}


def selected(path: Path) -> bool:
    return path.name == "CMakeLists.txt" or path.suffix.lower() in SUFFIXES


def manifest_entries(root: Path) -> list[tuple[str, bool]]:
    # A leading ? declares an optional root input, such as a Cargo config
    # that may be absent today but must be hashed if it appears later.
    lines = (root / MANIFEST).read_text(encoding="utf-8").splitlines()
    entries = [(line.removeprefix("?"), line.startswith("?")) for line in lines]
    if not entries or len({name for name, _ in entries}) != len(entries):
        raise ValueError("invalid input manifest")
    for name, _ in entries:
        rel = Path(name)
        if not name or "\\" in name or rel.is_absolute() or ".." in rel.parts or rel.as_posix() != name or name == ".":
            raise ValueError(f"unsafe input {name}")
    return entries


def input_paths(root: Path) -> list[Path]:
    root = root.resolve()
    paths: set[Path] = set()
    def fail_walk(error):
        raise error
    for entry, optional in manifest_entries(root):
        rel = Path(entry)
        base = root / rel
        if any((root / parent).is_symlink() for parent in (rel, *rel.parents) if parent != Path(".")):
            raise ValueError(f"symlink in input path {entry}")
        if optional and not base.exists():
            continue
        if not base.exists() or not base.resolve().is_relative_to(root):
            raise ValueError(f"missing or unsafe input {entry}")
        if base.is_file():
            paths.add(rel)
            continue
        if not base.is_dir():
            raise ValueError(f"non-regular input {entry}")
        for directory, dirs, files in os.walk(base, followlinks=False, onerror=fail_walk):
            parent = Path(directory)
            dirs[:] = sorted(d for d in dirs if d not in EXCLUDED_DIRS)
            for name in dirs + files:
                candidate = parent / name
                if candidate.is_symlink():
                    raise ValueError(f"symlink in input tree: {candidate}")
            for name in files:
                candidate = parent / name
                if entry in FULL_TREE_INPUTS or selected(candidate):
                    if not candidate.is_file():
                        raise ValueError(f"non-regular input: {candidate}")
                    paths.add(candidate.relative_to(root))
    return sorted(paths, key=lambda p: p.as_posix())


def add_record(digest, path: str, data: bytes) -> None:
    name = path.encode("utf-8")
    digest.update(len(name).to_bytes(8, "big"))
    digest.update(name)
    digest.update(len(data).to_bytes(8, "big"))
    digest.update(data)


def snapshot(root: Path) -> tuple[str, list[Path]]:
    root = root.resolve()
    paths = input_paths(root)
    digest = hashlib.sha256(DOMAIN)
    for path in paths:
        add_record(digest, path.as_posix(), (root / path).read_bytes())
    return digest.hexdigest(), paths


def git(root: Path, *args: str) -> bytes:
    return subprocess.run(["git", "-C", str(root), *args], check=True,
                          env={**os.environ, "GIT_OPTIONAL_LOCKS": "0"}, capture_output=True).stdout


def host_provenance(root: Path, paths: list[Path]) -> dict:
    entries = [name for name, _ in manifest_entries(root)]
    # Include deletions and untracked source files in the dirty classification.
    changed = git(root, "diff", "--name-only", "-z", "HEAD", "--", *entries)
    untracked = git(root, "ls-files", "--others", "--exclude-standard", "-z", "--", *entries)
    tracked = {p.decode("utf-8") for p in git(root, "ls-files", "-z", "--", *entries).split(b"\0") if p}
    # A source file ignored by Git can still change the executable. Include every
    # hashed input absent from the index, including ignored files.
    names = {p.decode("utf-8") for p in (changed + untracked).split(b"\0") if p}
    names.update(path.as_posix() for path in paths if path.as_posix() not in tracked)
    names = sorted(n for n in names if (n in entries or selected(Path(n)) or
                   any(n.startswith(tree + "/") for tree in FULL_TREE_INPUTS)) and
                   not any(part in EXCLUDED_DIRS for part in Path(n).parts))
    if not names:
        return {"dirty": False, "dirty_patch_sha256": None}
    digest = hashlib.sha256(PATCH_DOMAIN)
    tracked_patch = git(root, "diff", "--binary", "HEAD", "--", *names)
    add_record(digest, "git-diff-binary-HEAD", tracked_patch)
    for name in names:
        path = root / name
        if path.is_file() and not path.is_symlink():
            add_record(digest, name, path.read_bytes())
    return {"dirty": True, "dirty_patch_sha256": digest.hexdigest()}


# Capture the same compiler overrides as the managed package identity.
# Use the parent Make environment, before Cargo replaces RUSTFLAGS.
BUILD_KEYS = (
    "FULLMAG_TOOLCHAIN_IMAGE_ID", "FULLMAG_BACKEND_CARGO_PROFILE",
    "FULLMAG_CUDA_ARCHITECTURES", "FULLMAG_FDM_CUDA_ARCHITECTURES",
    "FULLMAG_POSTPROCESS_CUDA_ARCHITECTURES", "FULLMAG_USE_MFEM_STACK",
    "FULLMAG_FEM_ENABLE_CUDA", "FULLMAG_FEM_WITH_SLEPC", "RUSTUP_TOOLCHAIN",
    "RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "CFLAGS", "CXXFLAGS", "CPPFLAGS",
    "LDFLAGS", "CMAKE_BUILD_TYPE", "CUDAHOSTCXX", "NVCC_PREPEND_FLAGS",
    "NVCC_APPEND_FLAGS", "CC", "CXX", "CUDACXX", "RUSTC", "RUSTC_WRAPPER",
)


def build_configuration(env) -> str:
    image = env.get("FULLMAG_TOOLCHAIN_IMAGE_ID", "")
    if (not image.startswith("sha256:") or len(image) != 71
            or any(c not in "0123456789abcdef" for c in image[7:])
            or not env.get("FULLMAG_CUDA_ARCHITECTURES")
            or env.get("FULLMAG_BACKEND_CARGO_PROFILE") != "backend-dev"):
        raise ValueError("managed RK45 build needs the toolchain, profile and CUDA target")
    keys = set(BUILD_KEYS)
    keys.update(k for k in env if k.startswith(("CARGO_PROFILE_", "CARGO_TARGET_", "CMAKE_CUDA_"))
                and k not in {"CARGO_TARGET_DIR", "CARGO_TARGET_ROOT"})
    data = {k: env.get(k, "") for k in keys}
    payload = json.dumps(data, sort_keys=True, separators=(",", ":")).encode()
    return hashlib.sha256(b"fullmag.llg_rk45_build_configuration.v1\0" + payload).hexdigest()


def main() -> None:
    parser = argparse.ArgumentParser(allow_abbrev=False)
    parser.add_argument("--repo-root", type=Path, default=Path.cwd())
    parser.add_argument("--snapshot-inputs-only", action="store_true")
    parser.add_argument("--allow-dirty", action="store_true")
    parser.add_argument("--build-configuration-only", action="store_true")
    args = parser.parse_args()
    root = args.repo_root.resolve()
    try:
        if args.build_configuration_only:
            print(build_configuration(os.environ))
            return
        digest, paths = snapshot(root)
        provenance = {"source_inputs_sha256": digest, "source_input_manifest": MANIFEST}
        if not args.snapshot_inputs_only:
            provenance.update(host_provenance(root, paths))
            if provenance["dirty"] and not args.allow_dirty:
                raise ValueError("RK45 runtime inputs are dirty; use --allow-dirty for diagnostics only")
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        raise SystemExit(f"FAIL: {error}") from error
    print(json.dumps({"schema_version": "fullmag.llg_rk45_source_provenance.v1",
                      "source_provenance": provenance}, sort_keys=True))


if __name__ == "__main__":
    main()
