"""Image-owned, fail-closed DEV linker policy. No package is rewritten in place."""

from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import re
import subprocess

from backend_package_metrics import PackageMetricsError, _elf, _open_artifact, _stamp


PROFILE_ENV = "FULLMAG_DEV_PACKAGE_PROFILE"
BASELINE = "baseline-v1"
COMPACT = "link-zlib-v1"
CANDIDATE = "candidate-zlib-v1"
SCHEMA = "fullmag.dev-package-profile.v1"
TOOLS = ("gcc", "ld.bfd", "patchelf", "addr2line")
FLAGS = ("-Clinker=/usr/bin/gcc", "-Clink-arg=-fuse-ld=bfd",
         "-Clink-arg=-Wl,--compress-debug-sections=zlib")
CHECKS = (
    "docker-linux", "docker-desktop-windows", "podman-rootless", "offline-symbols",
    "api-stack", "worker-stacks", "cli-stack", "python-stack", "abi", "rpath", "child-processes",
    "fem-after-cleanup", "fdm-cpu", "fdm-gpu", "fem-cpu", "fem-gpu", "performance", "size",
    *(f"T{number:02d}" for number in range(1, 17)),
)
# Pin reviewed qualification reports in the trusted image only after the
# managed runtime matrix passes. Neither environment nor package data supplies
# approvals. Each exact subject maps each check to its immutable evidence SHA.
REVIEWED_QUALIFICATIONS: dict[str, dict[str, str]] = {}


class PackageProfileError(RuntimeError):
    """The requested profile cannot be safely built or published."""


def _run(name: str, arguments: list[str], *, pass_fds: tuple[int, ...] = ()) -> str:
    if name not in (*TOOLS, "objcopy", "readelf"):
        raise PackageProfileError("unknown packaging tool")
    try:
        result = subprocess.run(
            ["/usr/bin/" + name, *arguments], stdin=subprocess.DEVNULL, capture_output=True,
            pass_fds=pass_fds, timeout=120 if name == "addr2line" else 30, check=True,
            env={"LC_ALL": "C", "PATH": "/usr/bin:/bin"},
        )
        if result.stderr or not 0 < len(result.stdout) <= 64 * 1024:
            raise PackageProfileError(f"{name} returned unreliable diagnostics")
        return result.stdout.decode("utf-8").strip()
    except subprocess.TimeoutExpired as error:
        raise PackageProfileError(f"timed out running DEV packaging tool {name}") from error
    except subprocess.CalledProcessError as error:
        raise PackageProfileError(f"DEV packaging tool {name} exited with {error.returncode}") from error
    except (OSError, UnicodeError, subprocess.SubprocessError) as error:
        raise PackageProfileError(f"unavailable or failed DEV packaging tool {name}") from error


def tool_versions(tools=TOOLS) -> dict[str, str]:
    versions = {}
    for name in tools:
        version = _run(name, ["--version"]).splitlines()
        if not version or not 0 < len(version[0]) <= 256:
            raise PackageProfileError(f"invalid {name} version")
        versions[name] = version[0]
    return versions


def _sha(value: object) -> str:
    return hashlib.sha256(json.dumps(value, separators=(",", ":"), sort_keys=True).encode()).hexdigest()


def qualification_key(toolchain, cuda_architectures, versions) -> str:
    return _sha({"schema": SCHEMA, "name": COMPACT, "flags": FLAGS, "tools": versions,
                 "toolchain": toolchain, "cuda_architectures": cuda_architectures})


def baseline() -> dict:
    return {"schema": SCHEMA, "name": BASELINE, "algorithm": "none", "rustflags": [], "tools": {}}


def _pinned_versions(toolchain, cuda_architectures, *, trial=False):
    if (not isinstance(cuda_architectures, str) or not re.fullmatch(r"[1-9][0-9]{1,2}-real", cuda_architectures)
            or not re.fullmatch("sha256:[0-9a-f]{64}", str(toolchain.get("image_id", "")))
            or any(os.environ.get(key) for key in ("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS"))):
        raise PackageProfileError("compact DEV packaging requires a pinned single target and unmodified flags")
    return tool_versions(("readelf", "addr2line", "objcopy")) if trial else tool_versions()


def trial_profile(requested, toolchain, cuda_architectures) -> dict:
    """A private post-link trial never authorizes publishing its output."""
    if requested not in (BASELINE, CANDIDATE):
        raise PackageProfileError("unknown DEV packaging experiment")
    versions = _pinned_versions(toolchain, cuda_architectures, trial=True)
    return {**baseline(), "name": requested, "tools": versions, "trial_only": True,
            "algorithm": "none" if requested == BASELINE else "zlib-gabi",
            "objcopy_flags": [] if requested == BASELINE else ["--compress-debug-sections=zlib"]}


def resolve(toolchain, cuda_architectures) -> dict:
    requested = os.environ.get(PROFILE_ENV, BASELINE)
    if requested == BASELINE:
        return baseline()
    if requested != COMPACT:
        raise PackageProfileError("unknown DEV package profile")
    versions = _pinned_versions(toolchain, cuda_architectures)
    key = qualification_key(toolchain, cuda_architectures, versions)
    proof = REVIEWED_QUALIFICATIONS.get(key)
    if (not isinstance(proof, dict) or set(proof) != set(CHECKS)
            or any(not isinstance(sha, str) or not re.fullmatch("[0-9a-f]{64}", sha)
                   for sha in proof.values())):
        raise PackageProfileError("compact DEV package qualification is NOT VERIFIED for this toolchain")
    return {"schema": SCHEMA, "name": requested, "algorithm": "zlib-gabi", "tools": versions,
            "rustflags": list(FLAGS), "qualification_sha256": _sha({"key": key, "checks": proof})}


def configure_make(environment: dict[str, str], profile: dict | None) -> None:
    # Only the trusted direct DEV builder may opt in. Release/legacy Make never
    # sees the internal selector, and baseline keeps the caller's exact flags.
    environment.pop("FULLMAG_INTERNAL_PACKAGE_PROFILE", None)
    if profile and profile["name"] == COMPACT:
        environment["FULLMAG_INTERNAL_PACKAGE_PROFILE"] = COMPACT
        environment["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(FLAGS)


def _check_symbols(fd: int, elf: dict, path: str) -> None:
    text = next((s for s in elf["loadable_sections"] if s["name"] == ".text"), None)
    if not text or not text["bytes"]:
        raise PackageProfileError(f"no executable text in {path}")
    # Probe code addresses through the verified descriptor. The separate
    # qualification matrix exercises the known error stacks for each role.
    addresses = [hex(text["address"] + text["bytes"] * n // 32) for n in range(32)]
    alias = f"/proc/self/fd/{fd}"
    # Resolving all 32 addresses in one process can exhaust the time
    # budget on large GPU binaries. Spread each batch over the text section.
    for offset in range(8):
        try:
            rows = _run("addr2line", ["-f", "-C", "-e", alias, *addresses[offset::8]],
                        pass_fds=(fd,)).splitlines()
        except PackageProfileError as error:
            raise PackageProfileError(f"{path}: {error}") from error
        if any(fn and fn != "??" and re.match(r"^(?!\?\?).+:[1-9][0-9]*(?: \(discriminator [0-9]+\))?$", line)
               for fn, line in zip(rows[::2], rows[1::2])):
            return
    raise PackageProfileError(f"offline function/file/line lookup failed in {path}")


def _dynamic_paths(fd):
    """Read both tags. Unpatched legacy DEV executables can have neither."""
    doc = _run("readelf", ["-Wd", f"/proc/self/fd/{fd}"], pass_fds=(fd,))
    if not doc.startswith("Dynamic section at offset ") or "(NULL)" not in doc:
        raise PackageProfileError("incomplete DEV dynamic table")
    paths = []
    for line in doc.splitlines():
        if "(RPATH)" not in line and "(RUNPATH)" not in line:
            continue
        match = re.fullmatch(r"\s*0x[0-9a-f]+ \((RPATH|RUNPATH)\)\s+Library (?:rpath|runpath): \[([^\]]+)\]", line)
        if not match or paths or match[2] != "$ORIGIN/../lib":
            raise PackageProfileError("unexpected DEV dynamic search path")
        paths.append([match[1], match[2]])
    return paths


def validate_linked_candidate(root: Path, paths: tuple[str, ...], *, compact: bool = True) -> None:
    """Publication always requires a patched executable."""
    _validate_outputs(root, paths, compact, None)


def measure_trial_copy(root, paths, *, compact, original):
    """Trials must reproduce the original dynamic search paths without editing either copy."""
    if not isinstance(original, Path) or original == root:
        raise PackageProfileError("a distinct original package is required for measurement")
    return _validate_outputs(root, paths, compact, original)


def _diagnostic_inventory(elf):
    return sorted((row["name"], row["uncompressed_bytes"], row["decoded_sha256"])
                  for row in elf["dwarf_sections"])


def _validate_outputs(root, paths, compact, original):
    observed = {}
    for path in paths:
        if not path.startswith("bin/") and path != "_fullmag_core.so":
            continue
        try:
            with _open_artifact(root, path) as (fd, info):
                if info.st_nlink != 1:
                    raise PackageProfileError(f"DEV candidate must be private: {path}")
                elf = _elf(fd, info.st_size, verify_dwarf=original is not None)
                if (elf["state"] != "measured" or not elf["build_id"]
                        or not elf["symbol_table_bytes"] or (compact and elf["compression"] != ["zlib"])
                        or not any(section["name"] == ".debug_line" and section["uncompressed_bytes"]
                                   for section in elf["dwarf_sections"])):
                    raise PackageProfileError(f"missing required DEV debug information in {path}")
                if original is not None:
                    with _open_artifact(original, path) as (source, initial):
                        source_elf = _elf(source, initial.st_size, verify_dwarf=True)
                        if (source_elf.get("state") != "measured"
                                or _diagnostic_inventory(source_elf) != _diagnostic_inventory(elf)):
                            raise PackageProfileError(f"decoded DEV diagnostics differ in {path}")
                        paths_seen = _dynamic_paths(source)
                        if paths_seen != _dynamic_paths(fd) or _stamp(os.fstat(source)) != _stamp(initial):
                            raise PackageProfileError(f"DEV trial search paths differ in {path}")
                        observed[path] = paths_seen
                elif path.startswith("bin/") and _run(
                        "patchelf", ["--print-rpath", f"/proc/self/fd/{fd}"], pass_fds=(fd,)) != "$ORIGIN/../lib":
                    raise PackageProfileError(f"DEV executable RPATH differs in {path}")
                # A nonpublishing trial checks all debug bytes. It cannot
                # attest a working symbol reader or substitute for qualification.
                if original is None:
                    _check_symbols(fd, elf, path)
                with _open_artifact(root, path) as (_, current):
                    if _stamp(info) != _stamp(current) or _stamp(info) != _stamp(os.fstat(fd)):
                        raise PackageProfileError(f"DEV candidate changed during verification: {path}")
        except (OSError, PackageMetricsError) as error:
            raise PackageProfileError(f"cannot verify DEV candidate: {path}") from error
    return observed
