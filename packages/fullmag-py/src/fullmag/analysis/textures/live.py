"""Causal live texture analysis using the same detector and tracker as replay."""
from __future__ import annotations

import json
from pathlib import Path
import sys
from typing import Any, Mapping

from .models import TextureConfigV1, TextureFrameV1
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
    stream = open_texture_source(snapshot)
    source_frame = next(iter(stream))
    frame = TextureFrameV1.build(
        sequence=sequence,
        magnetization=source_frame.magnetization,
        support=source_frame.support,
        source_id=source_frame.source_id,
        source_step=source_frame.source_step,
        source_time_s=source_frame.source_time_s,
        time_kind=source_frame.time_kind,
        field_revision=source_frame.field_revision,
        mesh_revision=source_frame.mesh_revision,
    )
    if frame.time_kind != "physical_s":
        raise ValueError("Live texture tracking requires physical solver time")
    tracker = TextureTracker(
        analysis_id=analysis_id,
        config=TextureConfigV1(texture_family=snapshot.get("texture_family", "auto")),
    )
    checkpoint = TextureTrackerState.from_dict(state) if state else tracker.initial_state()
    if checkpoint.analysis_id != analysis_id:
        raise ValueError("Live texture checkpoint belongs to a different analysis")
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


def main() -> None:
    """Process a supervised request from a private file."""
    request = json.loads(Path(sys.argv[1]).read_text(encoding="utf-8"))
    result = process_live_frame(
        request["snapshot"], request.get("state"),
        analysis_id=request["analysis_id"], sequence=int(request["sequence"]),
    )
    Path(sys.argv[2]).write_text(json.dumps(result, allow_nan=False), encoding="utf-8")


if __name__ == "__main__":
    main()
