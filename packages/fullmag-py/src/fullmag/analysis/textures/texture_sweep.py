"""Conservative population statistics for cross-run texture comparisons."""
from __future__ import annotations

import hashlib
import math
from collections import Counter, defaultdict
from typing import Any

import numpy as np


def population_window_drift(result: Any) -> dict[str, Any]:
    """Fit the population centroid in a fully observed physical-time window.

    Track IDs are local to a run. This statistic compares populations grouped by
    stable object and texture class, without pairing IDs across runs. A linear
    window fit alone does not establish a steady-state regime.
    """
    def unavailable(reason: str) -> dict[str, Any]:
        return {"available": False, "reason": reason}

    frames = result.frame_summaries
    if not result.complete or result.gaps:
        return unavailable("incomplete_source")
    if len(frames) < 2 or any(f.quality != "ok" or f.time_kind != "physical_s" or f.time_s is None
                              or not math.isfinite(f.time_s) for f in frames):
        return unavailable("physical_time_required")
    times = np.asarray([f.time_s for f in frames], dtype="<f8")
    if np.any(np.diff(times) <= 0) or len({f.frame_id for f in frames}) != len(frames):
        return unavailable("invalid_frame_clock")
    tracks: dict[str, list[Any]] = defaultdict(list)
    for sample in result.tracks:
        tracks[sample.track_id].append(sample)
    if not tracks:
        return unavailable("no_tracks")
    counts: Counter[tuple[str, str]] = Counter()
    positions = []
    for track in tracks.values():
        if len(track) != len(frames) or len({s.segment_id for s in track}) != 1:
            return unavailable("incomplete_track")
        by_frame = {s.frame_id: s for s in track}
        if len(by_frame) != len(frames):
            return unavailable("incomplete_track")
        ordered = [by_frame.get(f.frame_id) for f in frames]
        if any(s is None or s.quality != "ok" or s.time_s != f.time_s
               or s.unwrapped_m is None or not all(math.isfinite(x) for x in s.unwrapped_m)
               for s, f in zip(ordered, frames)):
            return unavailable("invalid_track")
        scopes = {(s.object_id, s.texture_class) for s in ordered}
        if len(scopes) != 1:
            return unavailable("changing_track_scope")
        object_id, texture_class = next(iter(scopes))
        if not object_id or not texture_class or texture_class == "unknown":
            return unavailable("unresolved_track_scope")
        counts[(object_id, texture_class)] += 1
        positions.append([s.unwrapped_m for s in ordered])
    # Center both axes before fitting to limit cancellation at small SI scales.
    centroid = np.mean(np.asarray(positions, dtype=np.float64), axis=0)
    dt = times - times[0]
    dt -= np.mean(dt)
    centered = centroid - centroid[0]
    slope = (dt @ centered) / float(dt @ dt)
    if not np.all(np.isfinite(slope)):
        return unavailable("invalid_fit")
    return {"available": True, "method": "population_centroid_linear_fit",
            "start_s": float(times[0]), "end_s": float(times[-1]), "sample_count": len(times),
            "time_grid_sha256": hashlib.sha256(times.tobytes()).hexdigest(),
            "object_counts": [{"object_id": obj, "texture_class": cls, "count": n}
                              for (obj, cls), n in sorted(counts.items())],
            "velocity_m_s": slope.tolist(), "speed_m_s": float(np.linalg.norm(slope)),
            "steady_state_verified": False}
