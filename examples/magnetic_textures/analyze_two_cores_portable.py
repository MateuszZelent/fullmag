"""Track two saved cores, resume a partial window, and export a portable analysis."""

from __future__ import annotations

import argparse
import json
import math
from dataclasses import replace
from pathlib import Path
from zipfile import ZipFile

import numpy as np

from fullmag.analysis.textures import (
    TextureConfigV1,
    TextureFrameV1,
    export_texture_result_zip,
    load_texture_result,
    open_texture_source,
    open_textures,
    track_textures,
)

STAGE = "drive_opposing"
OBJECT = "nanotrack"


def resolve_store(path: Path) -> Path:
    """Accept the simulation bundle or its exact completed main.zarr."""
    if path.is_symlink() or not path.is_dir():
        raise ValueError(f"Expected an unlinked result directory: {path}")
    path = path.resolve()
    if (path / "stages").is_dir():
        candidates = [path]
    else:
        candidates = []
        runs = list(path.glob("run-live-*"))
        if len(runs) != 1 or runs[0].is_symlink() or not runs[0].is_dir():
            raise ValueError("Expected exactly one unlinked run-live directory")
        for store in runs[0].glob("*-attempt-*/main.zarr"):
            if store.is_symlink() or store.parent.is_symlink():
                raise ValueError("Linked stores cannot establish run identity")
            candidates.append(store)
    matching = []
    for store in candidates:
        for manifest in store.glob("stages/*/manifest.json"):
            info = json.loads(manifest.read_text(encoding="utf-8"))
            if info.get("stage_id") == STAGE and info.get("complete") is True:
                matching.append(store)
    if len(matching) != 1:
        raise ValueError(f"Expected one completed {STAGE} stage, found {len(matching)}")
    return matching[0]


def changed_first_frame(stream):
    """Simulate a changed source in memory without touching the saved field."""
    for frame in stream:
        if frame.sequence == 0:
            field = frame.magnetization.copy()
            field.flat[0] += 1e-3
            frame = TextureFrameV1.build(
                sequence=frame.sequence, magnetization=field, support=frame.support,
                source_id=frame.source_id, source_step=frame.source_step,
                source_time_s=frame.source_time_s, time_kind=frame.time_kind,
                field_revision=frame.field_revision, mesh_revision=frame.mesh_revision,
            )
        yield frame


def measurements(result) -> dict:
    """Reconstruct endpoint quantities from stored SI trajectory samples."""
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
        first, last = track[0], track[-1]
        dt = last.time_s - first.time_s
        if dt <= 0:
            raise ValueError("Expected increasing physical times")
        displacement = [b - a for a, b in zip(first.unwrapped_m, last.unwrapped_m)]
        rows.append({
            "track_id": track_id,
            "samples": len(track),
            "first_time_s": first.time_s, "last_time_s": last.time_s,
            "first_position_m": list(first.unwrapped_m), "last_position_m": list(last.unwrapped_m),
            "displacement_m": displacement,
            "mean_velocity_m_s": [v / dt for v in displacement],
            "first_q": first.q_local, "last_q": last.q_local,
            "polarity": first.polarity,
        })
    return {"frames": len(result.frame_summaries), "tracks": rows}


def window_records(result, start: int, stop: int) -> list[dict]:
    """Read an inclusive sequence window from an already stored result."""
    return [point.to_dict() for point in result.iter_tracks(seq_min=start, seq_max=stop)]


def compare_results(left, right) -> None:
    """Compare every trajectory sample, as well as reconstructed endpoints."""
    if measurements(left) != measurements(right):
        raise AssertionError("Reconstructed measurements differ")
    if left.data_hashes != right.data_hashes:
        raise AssertionError("Record hashes differ")
    if [p.to_dict() for p in left.tracks] != [p.to_dict() for p in right.tracks]:
        raise AssertionError("Trajectory records differ")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path, help="Saved simulation bundle or main.zarr")
    parser.add_argument("--output-dir", type=Path, required=True, help="New directory for analysis outputs")
    parser.add_argument("--checkpoint-frames", type=int, default=5)
    args = parser.parse_args()
    store = resolve_store(args.source)
    output = args.output_dir.resolve()
    source_root = args.source.resolve()
    if output == source_root or source_root in output.parents or output in source_root.parents:
        parser.error("Output must be outside the source")
    stream = open_texture_source(store, stage_id=STAGE, object_id=OBJECT, plane="xy")
    if stream.frame_count is None or not 1 <= args.checkpoint_frames < stream.frame_count:
        parser.error("Checkpoint must contain fewer frames than the complete source")
    if stream.support.object_id != OBJECT or stream.support.discretization != "fdm":
        parser.error("Expected the FDM nanotrack")
    output.mkdir(parents=True, exist_ok=False)
    config = TextureConfigV1(texture_family="skyrmion", max_cores=2)
    full_path = output / "full.textures.zarr"
    checkpoint = output / "resumed.textures.zarr"
    full = track_textures(stream, config=config, output_path=full_path, persist=True)
    measurements(full)

    # The interruption publishes an incomplete prefix to the checkpoint path.
    try:
        track_textures(stream, config=config, output_path=checkpoint, persist=True,
                       chunk_size=1, interrupt_after_frames=args.checkpoint_frames)
    except RuntimeError as error:
        if "checkpoint saved at" not in str(error):
            raise
    else:
        raise AssertionError("Expected an interrupted checkpoint")
    partial = load_texture_result(checkpoint)
    if partial.complete or len(partial.frame_summaries) != args.checkpoint_frames:
        raise AssertionError("Unexpected checkpoint window")

    # A different source identity is rejected before any frame is processed.
    try:
        track_textures(stream, source=replace(stream.source, source_id="src_other"),
                       config=config, output_path=checkpoint, persist=True, resume=True)
    except ValueError as error:
        if "Source identity mismatch" not in str(error):
            raise
    else:
        raise AssertionError("Changed source identity was not rejected")

    # A changed first frame must not be silently accepted by resume.
    try:
        track_textures(changed_first_frame(stream), source=stream.source, support=stream.support,
                       config=config, output_path=checkpoint, persist=True, resume=True)
    except ValueError as error:
        if "changed; refusing stale checkpoint" not in str(error):
            raise
        mismatch_rejected = True
    else:
        raise AssertionError("Changed source frame was not rejected")

    resumed = track_textures(stream, config=config, output_path=checkpoint, persist=True,
                             resume=True, chunk_size=3)
    compare_results(full, resumed)
    archive = export_texture_result_zip(checkpoint, output / "analysis.textures.zip")
    portable = load_texture_result(archive)
    compare_results(resumed, portable)
    compare_results(portable, open_textures(archive))
    # A partial query on the restored archive must match the saved prefix.
    window_end = args.checkpoint_frames - 1
    prefix = window_records(partial, 0, window_end)
    if prefix != window_records(portable, 0, window_end):
        raise AssertionError("Restored prefix differs from the checkpoint")
    # Also exercise a window whose start need not be the first frame.
    window_start = args.checkpoint_frames // 2
    selected = window_records(portable, window_start, window_end)
    if selected != window_records(full, window_start, window_end):
        raise AssertionError("Restored partial window differs from the full result")
    with ZipFile(archive) as zipped:
        if any("/fields/m/" in ("/" + name) for name in zipped.namelist()):
            raise AssertionError("Analysis archive unexpectedly contains a source field")
    summary = {
        "source_id": stream.source.source_id,
        "source_content_hash": stream.source.content_hash,
        "checkpoint_frames": len(partial.frame_summaries),
        "changed_source_rejected": mismatch_rejected,
        "changed_source_identity_rejected": True,
        "partial_window_sequence_inclusive": [window_start, window_end],
        "partial_window_track_samples": len(selected),
        "full_resume_and_zip_equal": True,
        "measurements": measurements(portable),
    }
    (output / "measurements.json").write_text(json.dumps(summary, indent=2, allow_nan=False) + "\n",
                                              encoding="utf-8")
    print(json.dumps(summary, indent=2, allow_nan=False))


if __name__ == "__main__":
    main()
