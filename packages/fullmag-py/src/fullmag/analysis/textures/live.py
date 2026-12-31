"""Causal live texture analysis using the same detector and tracker as replay."""
from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import stat
import sys
from typing import Any, Mapping

from .models import TextureConfigV1
from .sources import _unpack_fdm_mask, open_texture_source
from .tracking import TextureTracker, TextureTrackerState


class _LiveTrackerCache:
    """Retain at most one tracker and its qualified geometry in a worker.

    The tracker carries no trajectory state. Each request supplies its own
    checkpoint, and its geometry cache verifies the complete support before
    reuse. A change of analysis or configuration evicts the previous tracker.
    """

    def __init__(self) -> None:
        self._tracker: TextureTracker | None = None

    def get(self, analysis_id: str, config: TextureConfigV1) -> TextureTracker:
        tracker = self._tracker
        if (tracker is None or tracker.analysis_id != analysis_id
                or tracker.config.config_hash() != config.config_hash()):
            tracker = TextureTracker(analysis_id=analysis_id, config=config)
            self._tracker = tracker
        return tracker


def process_live_frame(
    snapshot: Mapping[str, Any],
    state: Mapping[str, Any] | None = None,
    *,
    analysis_id: str,
    sequence: int,
    _tracker_cache: _LiveTrackerCache | None = None,
) -> dict[str, Any]:
    """Analyze one physical frame and return a JSON-serializable checkpoint."""
    stream = open_texture_source({**snapshot, "sequence": sequence})
    frame = next(iter(stream))
    if frame.time_kind != "physical_s":
        raise ValueError("Live texture tracking requires physical solver time")
    config_data = dict(snapshot.get("monitor_config") or {})
    config_data["texture_family"] = snapshot.get("texture_family", config_data.get("texture_family", "auto"))
    config = TextureConfigV1.from_dict(config_data)
    tracker = (_tracker_cache.get(analysis_id, config) if _tracker_cache is not None
               else TextureTracker(analysis_id=analysis_id, config=config))
    checkpoint = TextureTrackerState.from_dict(state) if state else tracker.initial_state()
    if checkpoint.analysis_id != analysis_id:
        raise ValueError("Live texture checkpoint belongs to a different analysis")
    if checkpoint.config.config_hash() != config.config_hash():
        raise ValueError("Live texture configuration changed within a tracking segment")
    analysis_method = "full"
    if snapshot.get("storage_policy") == "preview":
        # Import lazily so replayable and tracks always use the full detector.
        from .preview import PreviewUnavailable, detect_textures_preview
        try:
            detected = detect_textures_preview(frame, config=checkpoint.config)
        except PreviewUnavailable:
            output = tracker.step(frame, checkpoint)
        else:
            output = tracker.step_detections(
                detected, checkpoint, support=frame.support,
                space_fingerprint=frame.space_fingerprint or frame.support.space_fingerprint(),
            )
            analysis_method = "partial_fdm_preview"
    else:
        output = tracker.step(frame, checkpoint)
    detections = []
    for detection in output.detections:
        d = detection.to_dict(include_contours=False)
        if d["center_m"] is None:
            continue
        d["quality_code"] = d["quality"]
        detections.append({k: d.get(k) for k in (
            "detection_id", "object_id", "texture_class", "center_m", "center_method",
            "q_local", "winding", "polarity", "circulation", "helicity_rad", "radius_m",
            "axes_m", "orientation_rad", "quality_code",
        )} | {"position_uncertainty_m": d.get("center_uncertainty_m")})
    samples = []
    for sample in output.tracks:
        s = sample.to_dict()
        if s["wrapped_m"] is None or s["unwrapped_m"] is None or s["detection_id"] is None:
            continue
        s["source_time_s"] = s["time_s"]
        s["quality_code"] = s["quality"]
        samples.append({k: s.get(k) for k in (
            "analysis_id", "track_id", "segment_id", "frame_id", "sequence",
            "source_time_s", "detection_id", "wrapped_m", "unwrapped_m", "image_shift",
            "velocity_m_s", "q_local", "radius_m", "polarity", "association_cost",
            "ambiguity_margin", "quality_code",
        )})
    events = []
    for event in output.events:
        e = event.to_dict()
        events.append({k: e.get(k) for k in (
            "event_id", "kind", "status", "t_begin_s", "t_end_s",
            "before_ids", "after_ids", "reason_codes", "confidence",
        )})
    return {
        "frame_id": frame.frame_id,
        "analysis_method": analysis_method,
        "warnings": ["Partial FDM preview; morphology and winding require full analysis"]
            if analysis_method == "partial_fdm_preview" else [],
        "detections": detections,
        "track_samples": samples,
        "events": events,
        "q_total": output.frame_result.q_total,
        "q_unassigned_residual": output.frame_result.q_unassigned_residual,
        "support": frame.support.to_dict(),
        "state": output.next_state.to_dict(),
    }


_MAGNETIZATION_SCHEMA = "fullmag.live_texture_magnetization.v1"
_MAX_MAGNETIZATION_BYTES = 512 * 1024 * 1024


def _decode_live_magnetization(directory: Path, request: Mapping[str, Any]) -> dict[str, Any]:
    """Decode a bounded, authenticated frame from the fixed private IPC path.

    Legacy requests without a descriptor keep their original JSON decoding.
    No path is accepted from the request and a frame may have only one source.
    """
    snapshot = request.get("snapshot")
    if not isinstance(snapshot, dict):
        raise ValueError("Live texture request requires a snapshot")
    if "magnetization_binary" not in request:
        return snapshot
    descriptor = request["magnetization_binary"]
    if not isinstance(descriptor, dict) or set(descriptor) != {
        "schema", "dtype", "count", "byte_length", "sha256"
    }:
        raise ValueError("Invalid live magnetization descriptor")
    if descriptor["schema"] != _MAGNETIZATION_SCHEMA or descriptor["dtype"] != "f64_le":
        raise ValueError("Unsupported live magnetization format")
    count, size, digest = descriptor["count"], descriptor["byte_length"], descriptor["sha256"]
    if (type(count) is not int or count <= 0 or count % 3 or type(size) is not int
            or size != count * 8 or size > _MAX_MAGNETIZATION_BYTES):
        raise ValueError("Invalid live magnetization size")
    if (not isinstance(digest, str) or len(digest) != 64
            or any(c not in "0123456789abcdef" for c in digest)):
        raise ValueError("Invalid live magnetization checksum")
    if "latest_magnetization" in snapshot or "magnetization" in snapshot:
        raise ValueError("Ambiguous live magnetization sources")
    kind = snapshot.get("kind")
    if kind == "active_session_snapshot":
        grid = snapshot.get("grid")
        dims = [grid.get(k) for k in ("nx", "ny", "nz")] if isinstance(grid, dict) else []
        if len(dims) != 3 or any(type(n) is not int or n <= 0 for n in dims):
            raise ValueError("Invalid live FDM grid")
        expected = 3 * dims[0] * dims[1] * dims[2]
        key = "latest_magnetization"
    elif kind == "active_fem_snapshot":
        nodes = snapshot.get("nodes_world_m")
        if not isinstance(nodes, list) or not nodes:
            raise ValueError("Invalid live FEM nodes")
        expected = 3 * len(nodes)
        key = "magnetization"
    else:
        raise ValueError("Binary magnetization requires an active FDM or FEM snapshot")
    if count != expected:
        raise ValueError("Live magnetization count does not match snapshot geometry")

    import numpy as np

    # Read once into NumPy storage and verify the bytes actually passed onward.
    flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0)
    fd = os.open(directory / "magnetization.f64le", flags)
    with os.fdopen(fd, "rb") as file:
        info = os.fstat(file.fileno())
        if not stat.S_ISREG(info.st_mode) or info.st_size != size:
            raise ValueError("Live magnetization file size mismatch")
        values = np.fromfile(file, dtype="<f8", count=count)
        if values.size != count or os.fstat(file.fileno()).st_size != size:
            raise ValueError("Live magnetization file size changed")
    if hashlib.sha256(memoryview(values).cast("B")).hexdigest() != digest:
        raise ValueError("Live magnetization checksum mismatch")
    if any(not np.isfinite(chunk).all() for chunk in
           (values[i:i + 65536] for i in range(0, count, 65536))):
        raise ValueError("Live magnetization contains non-finite values")
    snapshot = dict(snapshot)
    if "active_mask_lsb0" in snapshot:
        if kind != "active_session_snapshot" or "active_mask" in snapshot or "object_is_full_grid" in snapshot:
            raise ValueError("Ambiguous live FDM mask")
        # Restore the same array before hashing the source or validating geometry.
        snapshot["active_mask"] = _unpack_fdm_mask(snapshot.pop("active_mask_lsb0"), count // 3)
    snapshot[key] = values.reshape((-1, 3)) if key == "magnetization" else values
    return snapshot


def _process_file(
    request_path: Path, output_path: Path, tracker_cache: _LiveTrackerCache | None = None,
) -> None:
    request = json.loads(request_path.read_text(encoding="utf-8"))
    snapshot = _decode_live_magnetization(request_path.parent, request)
    result = process_live_frame(
        snapshot, request.get("state"),
        analysis_id=request["analysis_id"], sequence=int(request["sequence"]),
        _tracker_cache=tracker_cache,
    )
    output_path.write_text(json.dumps(result, allow_nan=False), encoding="utf-8")


def _serve(directory: Path, memory_limit: int) -> None:
    """Serve sequential private requests until the supervisor closes stdin."""
    import resource

    _, hard = resource.getrlimit(resource.RLIMIT_AS)
    limit = memory_limit if hard == resource.RLIM_INFINITY else min(memory_limit, hard)
    resource.setrlimit(resource.RLIMIT_AS, (limit, hard))
    # Every tracking step needs SciPy. Import it before waiting so a
    # prewarmed worker does not pay its import cost on the first frame.
    from .tracking import _require_scipy_linear_sum_assignment
    _require_scipy_linear_sum_assignment()
    tracker_cache = _LiveTrackerCache()
    for command in sys.stdin:
        if command.strip() != "process":
            raise ValueError("Invalid live texture worker command")
        try:
            _process_file(directory / "request.json", directory / "output.json", tracker_cache)
        except Exception as exc:
            (directory / "error.json").write_text(
                json.dumps({"error": f"{type(exc).__name__}: {exc}"}), encoding="utf-8"
            )
            print("FULLMAG_TEXTURE_WORKER_ERROR", flush=True)
        else:
            print("FULLMAG_TEXTURE_WORKER_OK", flush=True)


def main() -> None:
    """Process a private request or serve a supervised sequence of requests."""
    if sys.argv[1] == "--serve":
        _serve(Path(sys.argv[2]), int(sys.argv[3]))
    else:
        _process_file(Path(sys.argv[1]), Path(sys.argv[2]))


if __name__ == "__main__":
    main()
