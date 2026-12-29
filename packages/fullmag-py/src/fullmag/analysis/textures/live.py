"""Causal live texture analysis using the same detector and tracker as replay."""
from __future__ import annotations

import json
from pathlib import Path
import sys
from typing import Any, Mapping

from .models import TextureConfigV1
from .sources import open_texture_source
from .tracking import TextureTracker, TextureTrackerState


def process_live_frame(
    snapshot: Mapping[str, Any],
    state: Mapping[str, Any] | None = None,
    *,
    analysis_id: str,
    sequence: int,
) -> dict[str, Any]:
    """Analyze one physical frame and return a JSON-serializable checkpoint."""
    stream = open_texture_source({**snapshot, "sequence": sequence})
    frame = next(iter(stream))
    if frame.time_kind != "physical_s":
        raise ValueError("Live texture tracking requires physical solver time")
    config_data = dict(snapshot.get("monitor_config") or {})
    config_data["texture_family"] = snapshot.get("texture_family", config_data.get("texture_family", "auto"))
    config = TextureConfigV1.from_dict(config_data)
    tracker = TextureTracker(analysis_id=analysis_id, config=config)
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


def _process_file(request_path: Path, output_path: Path) -> None:
    request = json.loads(request_path.read_text(encoding="utf-8"))
    result = process_live_frame(
        request["snapshot"], request.get("state"),
        analysis_id=request["analysis_id"], sequence=int(request["sequence"]),
    )
    output_path.write_text(json.dumps(result, allow_nan=False), encoding="utf-8")


def _serve(directory: Path, memory_limit: int) -> None:
    """Serve sequential private requests until the supervisor closes stdin."""
    import resource

    _, hard = resource.getrlimit(resource.RLIMIT_AS)
    limit = memory_limit if hard == resource.RLIM_INFINITY else min(memory_limit, hard)
    resource.setrlimit(resource.RLIMIT_AS, (limit, hard))
    for command in sys.stdin:
        if command.strip() != "process":
            raise ValueError("Invalid live texture worker command")
        try:
            _process_file(directory / "request.json", directory / "output.json")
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
