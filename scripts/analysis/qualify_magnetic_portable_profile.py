"""Qualify a two-core FDM Zarr ZIP in a temporary Python profile.

Requires the portable Zarr identity option and the Fullmag Python dependencies.
Only derived results are copied to the requested output directory.
"""

from __future__ import annotations

import argparse
from dataclasses import replace
import hashlib
import json
import math
import os
from pathlib import Path
import shutil
import site
import subprocess
import sys
import sysconfig
import tempfile
from zipfile import ZipFile


def within(path: Path, root: Path) -> bool:
    return path == root or root in path.parents


def make_audit_hook(profile: Path, archive: Path, read_roots: list[Path], counters: dict):
    """Limit Python-level file opens and mutations. This is not an OS sandbox."""
    def audit(event, args):
        if event.startswith(("socket.", "subprocess.", "os.system", "os.exec", "os.posix_spawn")):
            counters["denied"] += 1
            raise PermissionError("Network and subprocess operations are disabled")
        mutation_paths = {
            "os.mkdir": (0,), "os.remove": (0,), "os.rmdir": (0,),
            "os.rename": (0, 1), "os.link": (0, 1), "os.symlink": (0, 1),
            "os.chmod": (0,), "os.chown": (0,), "os.truncate": (0,), "os.utime": (0,),
            "os.chdir": (0,),
        }
        for index in mutation_paths.get(event, ()):
            if index < len(args) and isinstance(args[index], (str, bytes, os.PathLike)):
                path = Path(os.fsdecode(args[index])).resolve()
                if not within(path, profile):
                    counters["denied"] += 1
                    raise PermissionError("Mutation outside the temporary profile")
        if event == "open" and isinstance(args[0], (str, bytes, os.PathLike)):
            path = Path(os.fsdecode(args[0])).resolve()
            flags = args[2] if isinstance(args[2], int) else 0
            mode = args[1] if isinstance(args[1], str) else ""
            writing = bool(flags & (os.O_WRONLY | os.O_RDWR | os.O_CREAT | os.O_TRUNC | os.O_APPEND))
            writing = writing or any(c in mode for c in "wax+")
            if writing:
                allowed = within(path, profile)
            else:
                allowed = (within(path, profile) or path == archive
                           or any(within(path, root) for root in read_roots))
            if not allowed:
                counters["denied"] += 1
                raise PermissionError("File outside the qualification allowlist")
            counters["opens"] += 1
    return audit


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def dependency_roots(explicit: list[str]) -> list[Path]:
    candidates = [*explicit, *site.getsitepackages(),
                  sysconfig.get_path("purelib"), sysconfig.get_path("platlib")]
    return list(dict.fromkeys(Path(p).resolve() for p in candidates if p and Path(p).is_dir()))


def trajectory_measurements(result) -> dict:
    if not result.complete or result.gaps or len(result.track_ids()) != 2:
        raise ValueError("Expected two complete tracks without gaps")
    rows = []
    for track_id in result.track_ids():
        track = result.get_track(track_id)
        if len(track) != len(result.frame_summaries) or len({p.segment_id for p in track}) != 1:
            raise ValueError("Expected one continuous segment per core")
        for point in track:
            if (point.quality != "ok" or point.time_s is None or point.unwrapped_m is None
                    or point.q_local is None or not all(math.isfinite(x) for x in
                    (*point.unwrapped_m, point.time_s, point.q_local))):
                raise ValueError("Missing or invalid trajectory measurement")
        if any(b.time_s <= a.time_s for a, b in zip(track, track[1:])):
            raise ValueError("Expected strictly increasing physical times")
        first, last = track[0], track[-1]
        dt = last.time_s - first.time_s
        if dt <= 0:
            raise ValueError("Expected increasing physical times")
        displacement = [b - a for a, b in zip(first.unwrapped_m, last.unwrapped_m)]
        rows.append({
            "track_id": track_id, "samples": len(track),
            "first_time_s": first.time_s, "last_time_s": last.time_s,
            "first_position_m": list(first.unwrapped_m), "last_position_m": list(last.unwrapped_m),
            "displacement_m": displacement, "mean_velocity_m_s": [v / dt for v in displacement],
            "first_q": first.q_local, "last_q": last.q_local, "polarity": first.polarity,
        })
    return {"frames": len(result.frame_summaries), "tracks": rows}


def compare_results(left, right) -> None:
    if trajectory_measurements(left) != trajectory_measurements(right):
        raise AssertionError("Reconstructed measurements differ")
    if left.data_hashes != right.data_hashes:
        raise AssertionError("Record hashes differ")
    if [p.to_dict() for p in left.tracks] != [p.to_dict() for p in right.tracks]:
        raise AssertionError("Trajectory records differ")


def expect_rejection(fn, message: str) -> None:
    try:
        fn()
    except ValueError as error:
        if message not in str(error):
            raise
        return
    raise AssertionError("Expected rejection: " + message)


def changed_first_frame(stream, frame_type):
    for frame in stream:
        if frame.sequence == 0:
            field = frame.magnetization.copy()
            field.flat[0] += 1e-3
            frame = frame_type.build(
                sequence=frame.sequence, magnetization=field, support=frame.support,
                source_id=frame.source_id, source_step=frame.source_step,
                source_time_s=frame.source_time_s, time_kind=frame.time_kind,
                field_revision=frame.field_revision, mesh_revision=frame.mesh_revision,
            )
        yield frame


def qualify(config: dict) -> None:
    profile = Path(config["profile"])
    archive = Path(config["archive"])
    package = Path(config["package"])
    deps = [Path(p) for p in config["dependencies"]]
    config_paths = sysconfig.get_paths()
    stdlib = [Path(config_paths[key]).resolve()
              for key in ("stdlib", "platstdlib", "purelib", "platlib") if config_paths.get(key)]
    system = [Path(p).resolve() for p in ("/usr", "/lib", "/lib64", "/proc", "/dev") if Path(p).exists()]
    # The worker is launched with -I -S, so dependency paths are explicit.
    sys.path.extend([str(package), *(str(p) for p in deps)])
    counters = {"opens": 0, "denied": 0}
    roots = [package, *deps, *stdlib, *system, Path(__file__).resolve().parent]
    # Permit the platform loader's small, non-user configuration files.
    roots.extend(Path(p).resolve() for p in ("/etc/ld.so.cache", "/etc/localtime") if Path(p).exists())
    sys.addaudithook(make_audit_hook(profile, archive, roots, counters))

    from fullmag.analysis.textures import (
        TextureConfigV1, TextureFrameV1, export_texture_result_zip, load_texture_result,
        open_texture_source, open_textures, track_textures,
    )

    initial_sha = sha256_file(archive)
    out = profile / "derived"
    out.mkdir()
    relocated = profile / "relocated.zarr.zip"
    shutil.copyfile(archive, relocated)
    if sha256_file(relocated) != initial_sha:
        raise AssertionError("Relocated archive differs")
    selection = dict(stage_id=config["stage"], object_id=config["object"],
                     plane=config["plane"], portable_identity=True)
    stream = open_texture_source(archive, **selection)
    moved = open_texture_source(relocated, **selection)
    evidence = stream.source.manifest_meta.get("fdm_support", {})
    if stream.support.discretization != "fdm" or any(
        evidence.get(key) != "source" for key in ("ownership", "mask")
    ):
        raise ValueError("Qualification requires source-certified FDM ownership and mask")
    if stream.source.source_id != moved.source.source_id or stream.source.content_hash != moved.source.content_hash:
        raise AssertionError("Relocated source identity differs")
    checkpoint_frames = config["checkpoint_frames"]
    if stream.frame_count is None or not 3 <= checkpoint_frames < stream.frame_count:
        raise ValueError("Checkpoint frames must be at least three and fewer than the source frames")
    missing = {**selection, "object_id": config["object"] + "__qualification_missing__"}
    expect_rejection(lambda: open_texture_source(archive, **missing), "object_mismatch")

    recipe = TextureConfigV1(texture_family="skyrmion", max_cores=2)
    full = track_textures(stream, config=recipe, output_path=out / "full.textures.zarr")
    checkpoint = out / "resumed.textures.zarr"
    try:
        track_textures(stream, config=recipe, output_path=checkpoint,
                       chunk_size=1, interrupt_after_frames=checkpoint_frames)
    except RuntimeError as error:
        if "checkpoint saved at" not in str(error):
            raise
    else:
        raise AssertionError("Expected a checkpoint interruption")
    partial = load_texture_result(checkpoint)
    if partial.complete or len(partial.frame_summaries) != checkpoint_frames:
        raise AssertionError("Unexpected checkpoint window")
    expect_rejection(lambda: track_textures(moved, config=replace(recipe, max_cores=3),
                     output_path=checkpoint, resume=True), "configuration changed")
    expect_rejection(lambda: track_textures(moved, source=replace(moved.source, content_hash="0" * 64),
                     config=recipe, output_path=checkpoint, resume=True), "Portable source identity changed")
    expect_rejection(lambda: track_textures(changed_first_frame(moved, TextureFrameV1),
                     source=moved.source, support=moved.support, config=recipe, output_path=checkpoint,
                     resume=True), "changed; refusing stale checkpoint")
    resumed = track_textures(moved, config=recipe, output_path=checkpoint, resume=True, chunk_size=3)
    compare_results(full, resumed)
    exported = export_texture_result_zip(checkpoint, out / "analysis.textures.zip")
    portable = load_texture_result(exported)
    compare_results(full, portable)
    compare_results(portable, open_textures(exported))
    start, stop = checkpoint_frames // 2, checkpoint_frames - 1
    window = lambda result: [p.to_dict() for p in result.iter_tracks(seq_min=start, seq_max=stop)]
    if window(partial) != window(portable):
        raise AssertionError("Restored window differs from the checkpoint")
    with ZipFile(exported) as zipped:
        if any("/fields/m/" in ("/" + name) for name in zipped.namelist()):
            raise AssertionError("Analysis ZIP contains a source field")
    if sha256_file(archive) != initial_sha or sha256_file(relocated) != initial_sha:
        raise AssertionError("Source archive changed")
    report = {
        "schema": "fullmag.magnetic-portable-qualification.v1",
        "archive_sha256": initial_sha, "source_content_hash": stream.source.content_hash,
        "archive_unchanged": True, "relocated_resume_equal": True,
        "missing_object_rejected": True, "changed_recipe_rejected": True,
        "changed_identity_rejected": True, "changed_frame_rejected": True,
        "full_resume_and_zip_equal": True, "checkpoint_frames": checkpoint_frames,
        "partial_window_inclusive": [start, stop], "partial_window_samples": len(window(portable)),
        "raw_source_field_in_analysis_zip": False, "measurements": trajectory_measurements(portable),
        "python_audit": counters,
    }
    (out / "measurements.json").write_text(json.dumps(report, indent=2, allow_nan=False) + "\n", encoding="utf-8")


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path, help="Read-only FDM Zarr ZIP")
    parser.add_argument("--stage", required=True)
    parser.add_argument("--object", required=True)
    parser.add_argument("--plane", choices=("xy", "xz", "yz"), default="xy")
    parser.add_argument("--checkpoint-frames", type=int, default=5)
    parser.add_argument("--output-dir", type=Path, required=True, help="New directory for derived outputs")
    parser.add_argument("--package-root", type=Path, default=Path(__file__).resolve().parents[2] / "packages/fullmag-py/src")
    parser.add_argument("--dependency-root", action="append", default=[], help="Optional installed dependency directory")
    args = parser.parse_args(argv)
    archive = args.archive.resolve(strict=True)
    package = args.package_root.resolve(strict=True)
    output = args.output_dir.absolute()
    if not archive.is_file() or not archive.name.lower().endswith(".zip"):
        parser.error("Expected a Zarr ZIP file")
    if output.exists() or output.is_symlink():
        parser.error("Output directory must not exist")
    deps = dependency_roots(args.dependency_root)
    with tempfile.TemporaryDirectory(prefix="magnetic-profile-") as tmp:
        profile = Path(tmp).resolve()
        home, work = profile / "home", profile / "work"
        home.mkdir()
        work.mkdir()
        env = {
            "HOME": str(home), "USERPROFILE": str(home), "PATH": os.defpath,
            "XDG_CONFIG_HOME": str(home / "config"), "XDG_CACHE_HOME": str(home / "cache"),
            "OPENBLAS_NUM_THREADS": "1", "OMP_NUM_THREADS": "1",
        }
        if "SystemRoot" in os.environ:
            env["SystemRoot"] = os.environ["SystemRoot"]
        payload = dict(profile=str(profile), archive=str(archive), package=str(package),
                       dependencies=[str(p) for p in deps], stage=args.stage, object=args.object,
                       plane=args.plane, checkpoint_frames=args.checkpoint_frames)
        subprocess.run([sys.executable, "-I", "-S", "-B", str(Path(__file__).resolve()), "--_worker"],
                       input=json.dumps(payload), text=True, cwd=work, env=env, check=True)
        output.mkdir(parents=True, exist_ok=False)
        for name in ("analysis.textures.zip", "measurements.json"):
            shutil.copyfile(profile / "derived" / name, output / name)
    print(f"Derived results written to {output}")
    return 0


if __name__ == "__main__":
    if sys.argv[1:] == ["--_worker"]:
        qualify(json.load(sys.stdin))
    else:
        raise SystemExit(main())
