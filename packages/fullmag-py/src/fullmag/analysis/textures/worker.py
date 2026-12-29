"""Persistent stdin/stdout JSON-header + binary-frame worker and API v2 batch job dispatcher."""

from __future__ import annotations

import argparse
import hashlib
import json
import math
from pathlib import Path
import sys
from typing import Any, BinaryIO, Mapping

import numpy as np

from .detectors import detect_textures
from .models import (
    WORKER_SCHEMA_V1,
    TextureConfigV1,
    TextureFrameV1,
    TextureResultV1,
    TextureSourceV1,
    TextureSupportV1,
    deterministic_id,
)
from .pipeline import open_textures, track_textures
from .sources import execution_provenance_from_meta, open_texture_source, validate_physical_time_axis
from .tracking import TextureTracker, TextureTrackerState

SUPPORTED_JOB_OPERATIONS: tuple[str, ...] = (
    "detect",
    "track",
    "lattice",
    "collective",
    "waveguide",
    "classify_modes",
    "thiele_fit",
    "bicoherence_3ms",
    "export_pptx",
)


def _read_exact_bytes(stream: BinaryIO, count: int) -> bytes:
    if count == 0:
        return b""
    chunks: list[bytes] = []
    remaining = count
    while remaining > 0:
        piece = stream.read(remaining)
        if not piece:
            raise EOFError(
                f"Unexpected EOF while reading binary frame payload ({count - remaining}/{count} bytes read)"
            )
        chunks.append(piece)
        remaining -= len(piece)
    return b"".join(chunks)


def _write_response(
    out_stream: BinaryIO,
    header: Mapping[str, Any],
    binary_payload: bytes = b"",
) -> None:
    payload = dict(header)
    if binary_payload:
        payload["binary_bytes"] = len(binary_payload)
        payload["binary_sha256"] = hashlib.sha256(binary_payload).hexdigest()
    else:
        payload.setdefault("binary_bytes", 0)
    line = (json.dumps(payload, separators=(",", ":"), allow_nan=False) + "\n").encode("utf-8")
    out_stream.write(line)
    if binary_payload:
        out_stream.write(binary_payload)
    out_stream.flush()


def _pack_binary_overlay_samples(samples: Any) -> bytes:
    """Pack track samples as compact little-endian float64 rows:
    ``[wrapped_u, wrapped_v, unwrapped_u, unwrapped_v, vx, vy, q_local, radius_m]`` (64 bytes/core).
    """
    if not samples:
        return b""
    rows = np.full((len(samples), 8), np.nan, dtype="<f8")
    for idx, smp in enumerate(samples):
        if smp.wrapped_m is not None:
            rows[idx, 0] = smp.wrapped_m[0]
            rows[idx, 1] = smp.wrapped_m[1]
        if smp.unwrapped_m is not None:
            rows[idx, 2] = smp.unwrapped_m[0]
            rows[idx, 3] = smp.unwrapped_m[1]
        if smp.velocity_m_s is not None:
            rows[idx, 4] = smp.velocity_m_s[0]
            rows[idx, 5] = smp.velocity_m_s[1]
        if smp.q_local is not None:
            rows[idx, 6] = smp.q_local
        if smp.radius_m is not None:
            rows[idx, 7] = smp.radius_m
    return rows.tobytes()


def _result_to_api_v2_job_payload(
    res: TextureResultV1,
    *,
    operation: str,
    cache_key: str = "",
) -> dict[str, Any]:
    """Format ``TextureResultV1`` into the ``TextureAnalysisResultManifestV2`` worker payload consumed by ``fullmag-api``."""
    samples_v2: list[dict[str, Any]] = []
    tracks_v2: list[dict[str, Any]] = []
    events_v2: list[dict[str, Any]] = []

    projection_gaps: list[dict[str, Any]] = []
    valid_tracks = []
    for smp in res.tracks:
        if (smp.time_s is None or not math.isfinite(smp.time_s) or smp.wrapped_m is None or
            smp.unwrapped_m is None or not all(math.isfinite(v) for v in (*smp.wrapped_m, *smp.unwrapped_m))):
            projection_gaps.append({"reason": "missing_track_time_or_position",
                                    "first_missing_sequence": max(0, smp.sequence),
                                    "last_missing_sequence": max(0, smp.sequence),
                                    "t_begin_s": smp.time_s if smp.time_s is not None and math.isfinite(smp.time_s) else None,
                                    "t_end_s": smp.time_s if smp.time_s is not None and math.isfinite(smp.time_s) else None})
            continue
        valid_tracks.append(smp)
        pos_w = list(smp.wrapped_m)
        pos_u = list(smp.unwrapped_m)
        samples_v2.append(
            {
                "analysis_id": res.analysis_id or cache_key[:16],
                "track_id": smp.track_id,
                "segment_id": smp.segment_id,
                "frame_id": smp.frame_id,
                "sequence": smp.sequence,
                "source_time_s": float(smp.time_s or 0.0),
                "detection_id": smp.detection_id or "",
                "wrapped_m": pos_w,
                "unwrapped_m": pos_u,
                "image_shift": list(smp.image_shift),
                "velocity_m_s": list(smp.velocity_m_s) if smp.velocity_m_s is not None else None,
                "q_local": smp.q_local,
                "radius_m": smp.radius_m,
                "polarity": smp.polarity,
                "association_cost": smp.association_cost,
                "ambiguity_margin": smp.ambiguity_margin,
                "quality_code": smp.quality,
            }
        )

    for tid in res.track_ids():
        t_samples = [s for s in valid_tracks if s.track_id == tid]
        if not t_samples:
            continue
        ts_valid = [s.time_s for s in t_samples if s.time_s is not None]
        t0 = min(ts_valid) if ts_valid else 0.0
        t1 = max(ts_valid) if ts_valid else 0.0
        if len(t_samples) >= 2 and (t1 - t0) > 0.0:
            p0 = t_samples[0].unwrapped_m
            p1 = t_samples[-1].unwrapped_m
            assert p0 is not None and p1 is not None
            mean_v: list[float] | None = [(p1[0] - p0[0]) / (t1 - t0), (p1[1] - p0[1]) / (t1 - t0)]
        else:
            mean_v = None
        qs = [s.q_local for s in t_samples if s.q_local is not None]
        segs = {s.segment_id for s in t_samples}
        tracks_v2.append(
            {
                "track_id": tid,
                "object_id": t_samples[0].object_id,
                "dominant_class": t_samples[0].texture_class,
                "sample_count": len(t_samples),
                "segment_count": len(segs),
                "t_begin_s": t0,
                "t_end_s": t1,
                "mean_velocity_m_s": mean_v,
                "mean_q_local": float(np.mean(qs)) if qs else None,
            }
        )

    for ev in res.events:
        ev_dict = ev.to_dict()
        if (ev.t_begin_s is None or ev.t_end_s is None or not math.isfinite(ev.t_begin_s) or
            not math.isfinite(ev.t_end_s) or ev.t_end_s < ev.t_begin_s):
            projection_gaps.append({"reason": "missing_event_time",
                                    "first_missing_sequence": max(0, ev.frame_begin_seq),
                                    "last_missing_sequence": max(0, ev.frame_end_seq),
                                    "t_begin_s": None, "t_end_s": None})
            continue
        ev_dict["t_begin_s"] = float(ev.t_begin_s)
        ev_dict["t_end_s"] = float(ev.t_end_s)
        events_v2.append(ev_dict)

    return {
        "analysis_id": res.analysis_id,
        "store_path": str(res.store_path) if res.store_path is not None else None,
        "tracks": tracks_v2,
        "samples": samples_v2,
        "events": events_v2,
        "raw_blocks": [],
        "detection_count": len(res.detections),
        "planned_sample_count": len(res.frame_summaries),
        "recorded_sample_count": len(res.frame_summaries),
        "summary": {"operation": operation, "coverage": res.coverage},
        "warnings": ["Some records lack physical times or positions and were omitted from the API projection."]
                    if projection_gaps else [],
        "projection_gaps": projection_gaps,
        "manifest": res.to_dict(include_records=False),
    }


def _json_safe(value: Any) -> Any:
    """Convert numerical results to strict JSON without inventing missing values."""
    if isinstance(value, np.ndarray):
        return _json_safe(value.tolist())
    if isinstance(value, np.generic):
        return _json_safe(value.item())
    if isinstance(value, complex):
        return {"real": _json_safe(value.real), "imag": _json_safe(value.imag)}
    if isinstance(value, float) and not math.isfinite(value):
        return None
    if isinstance(value, Mapping):
        return {str(k): _json_safe(v) for k, v in value.items()}
    if isinstance(value, (list, tuple)):
        return [_json_safe(v) for v in value]
    return value


def _finish_job_payload(base: dict[str, Any]) -> Any:
    """Keep native support evidence in the public summary for every operation."""
    manifest = base.get("manifest", {})
    source = manifest.get("source", {})
    meta = source.get("manifest_meta", {})
    execution = execution_provenance_from_meta(meta)
    if execution:
        manifest["provenance"] = {**(manifest.get("provenance") or {}), **execution}
        base["summary"]["source_execution_provenance"] = execution["source_execution_provenance"]
        if "resolved_execution" not in execution:
            base["warnings"].append("Recorded execution resolution is incomplete or fallback lossiness is unknown.")
    fdm_support = meta.get("fdm_support")
    if fdm_support is not None:
        base["summary"]["fdm_support"] = fdm_support
        if any(fdm_support.get(k) == "operator_declared" for k in ("ownership", "mask", "periodicity")):
            base["warnings"].append("Native FDM support includes operator-declared ownership, mask or periodicity.")
    return _json_safe(base)


def _source_options(spec: Mapping[str, Any], src_input: Any) -> tuple[dict[str, Any], dict[str, Any]]:
    """Resolve the public support request or fail if the source cannot honor it."""
    support = spec.get("support") or {}
    if not isinstance(support, Mapping):
        raise ValueError("support must be a mapping")
    allowed = {"plane", "slice_mode", "slice_coordinate_m", "layer_index", "slab_thickness_m",
               "region_id", "mask_id", "roi_bounds_m", "flip_normal"}
    if set(support) - allowed:
        raise ValueError(f"Unsupported support options: {sorted(set(support) - allowed)}")
    region = support.get("region_id")
    if support.get("mask_id") is not None or (region is not None and not (
        isinstance(src_input, Mapping) and src_input.get("kind") == "active_session_snapshot"
        and src_input.get("region_id") == region and src_input.get("active_mask") is not None
    )):
        raise ValueError("ERR_CODE:unsupported_support: named regions and masks require resolved geometry")
    mode = support.get("slice_mode", "auto")
    if mode not in ("auto", "midplane", "coordinate", "layer_index"):
        raise ValueError(f"ERR_CODE:unsupported_support: {mode} is not a single plane")
    if support.get("slab_thickness_m") is not None:
        raise ValueError("ERR_CODE:unsupported_support: slab averaging is not a single plane")
    plane = spec.get("plane") or support.get("plane") or "auto"
    if plane not in ("auto", "xy", "xz", "yz"):
        raise ValueError("Invalid support plane")
    layer = spec.get("layer", support.get("layer_index"))
    coord = support.get("slice_coordinate_m")
    if mode == "coordinate" and coord is None:
        raise ValueError("Coordinate slice requires slice_coordinate_m")
    if mode == "layer_index" and layer is None:
        raise ValueError("Layer slice requires layer_index")
    if coord is not None and (not math.isfinite(float(coord)) or layer is not None):
        raise ValueError("Select either a finite slice_coordinate_m or a layer_index")
    flip = support.get("flip_normal", False)
    if not isinstance(flip, bool):
        raise ValueError("flip_normal must be boolean")
    roi = support.get("roi_bounds_m")
    bounds = None
    if roi is not None:
        if not isinstance(roi, Mapping):
            raise ValueError("roi_bounds_m must be a bounds object")
        bounds = tuple(float(roi[k]) for k in ("u_min_m", "u_max_m", "v_min_m", "v_max_m"))
        if not all(math.isfinite(v) for v in bounds) or bounds[0] >= bounds[1] or bounds[2] >= bounds[3]:
            raise ValueError("Invalid roi_bounds_m")
    requested = {"plane": plane, "layer": layer, "coordinate": coord,
                 "flip": flip, "bounds": bounds, "mode": mode}
    if isinstance(src_input, Mapping) and src_input.get("kind") in ("active_session_snapshot", "active_fem_snapshot"):
        # Active snapshots are already sliced. Never silently reinterpret their geometry.
        if plane != "auto" and src_input.get("plane") != plane:
            raise ValueError("ERR_CODE:support_mismatch: snapshot plane differs from request")
        if layer is not None and src_input.get("layer") != layer:
            raise ValueError("ERR_CODE:support_mismatch: snapshot layer differs from request")
        if coord is not None and not math.isclose(float(src_input.get("slice_coordinate_m", float("nan"))),
                                                  float(coord), rel_tol=1e-10, abs_tol=1e-18):
            raise ValueError("ERR_CODE:support_mismatch: snapshot coordinate differs from request")
        if flip != bool(src_input.get("flip_normal", False)):
            raise ValueError("ERR_CODE:support_mismatch: snapshot orientation differs from request")
        if bounds is not None and tuple(src_input.get("roi_bounds_uv_m") or ()) != bounds:
            raise ValueError("ERR_CODE:support_mismatch: snapshot ROI differs from request")
        return {}, requested
    options = {"plane": plane, "orientation_sign": -1 if flip else 1}
    if spec.get("object_id"):
        options["object_id"] = spec["object_id"]
    if layer is not None:
        options["layer"] = layer
    if coord is not None:
        options["slice_coordinate_m"] = coord
    if bounds is not None:
        options["roi_bounds_uv_m"] = bounds
    return options, requested


def _validate_resolved_support(support: TextureSupportV1, requested: Mapping[str, Any], object_id: str | None) -> None:
    if object_id and support.object_id != object_id:
        raise ValueError(f"ERR_CODE:object_mismatch: requested {object_id!r}, source contains {support.object_id!r}")
    if requested["plane"] != "auto" and support.plane != requested["plane"]:
        raise ValueError("ERR_CODE:support_mismatch: resolved plane differs from request")
    if requested["layer"] is not None and support.layer_index != requested["layer"]:
        raise ValueError("ERR_CODE:support_mismatch: resolved layer differs from request")
    if requested["flip"] != (support.orientation_sign == -1):
        raise ValueError("ERR_CODE:support_mismatch: resolved orientation differs from request")
    if requested["bounds"] is not None and support.roi_bounds_uv_m != requested["bounds"]:
        raise ValueError("ERR_CODE:support_mismatch: resolved ROI differs from request")
    coord = requested["coordinate"]
    if coord is not None and abs(support.slice_coordinate_m - float(coord)) > max(
        support.characteristic_cell_size_m * 1e-6, 1e-18
    ):
        raise ValueError("ERR_CODE:support_mismatch: coordinate must match the resolved grid plane")


def _selected_track(result: TextureResultV1, params: Mapping[str, Any]) -> tuple[str, list[Any]]:
    ids = result.track_ids()
    tid = params.get("track_id")
    if tid is None:
        if len(ids) != 1:
            raise ValueError("ERR_CODE:track_selection_required: select one track_id")
        tid = ids[0]
    if tid not in ids:
        raise ValueError(f"ERR_CODE:unknown_track: {tid!r}")
    samples = list(result.get_track(str(tid)))
    if params.get("segment_id") is not None:
        samples = [s for s in samples if s.segment_id == params["segment_id"]]
    elif len({s.segment_id for s in samples}) > 1:
        raise ValueError("ERR_CODE:segment_selection_required: select a continuous segment_id")
    if not samples:
        raise ValueError("ERR_CODE:empty_track: selected track segment has no samples")
    return str(tid), samples


def _selected_hall(result: TextureResultV1, track: list[Any]) -> Any:
    from dataclasses import replace
    from .transport import analyze_skyrmion_hall_angle_v1
    selected = replace(result, tracks=tuple(track))
    return analyze_skyrmion_hall_angle_v1(selected, track_id=track[0].track_id)


def _waveguide_from_parameters(params: Mapping[str, Any]) -> Any:
    from .transport import (
        CircularArcWaveguide, ConstrictedWaveguide, PolylineWaveguide, StraightWaveguide,
    )
    g = params.get("waveguide")
    if not isinstance(g, Mapping):
        raise ValueError("ERR_CODE:waveguide_geometry_required: provide measured waveguide geometry")
    kind = g.get("kind", "polyline" if "centerline_points_m" in g else "straight")
    if kind == "polyline":
        return PolylineWaveguide(tuple(tuple(p) for p in g["centerline_points_m"]), float(g["width_m"]))
    if kind == "arc":
        return CircularArcWaveguide(tuple(g["center_m"]), float(g["radius_m"]),
                                    float(g["start_angle_rad"]), float(g["arc_angle_rad"]), float(g["width_m"]))
    if kind == "constricted":
        return ConstrictedWaveguide(**{k: g[k] for k in (
            "origin_m", "direction", "length_m", "nominal_width_m", "neck_width_m", "neck_s_m", "neck_length_m"
        )})
    if kind == "straight":
        return StraightWaveguide(tuple(g["origin_m"]), tuple(g["direction"]),
                                 float(g["length_m"]), float(g["width_m"]))
    raise ValueError(f"Unsupported waveguide kind {kind!r}")


def _control_analysis(params: Mapping[str, Any]) -> dict[str, Any] | None:
    from .backaction import WaveguideControlRun, align_waveguide_control_protocol
    controls = params.get("controls")
    if controls is None:
        return None
    if not isinstance(controls, Mapping) or not controls:
        raise ValueError("controls must map W0–W5 to measured runs")
    runs = {}
    array_fields = ("upstream_probe_signal", "downstream_probe_signal", "trajectory_s_m",
                    "trajectory_u_m", "radii_m", "charges_q", "orientations_rad", "local_energy_j")
    for key, raw in controls.items():
        if key not in {"W0", "W1", "W2", "W3", "W4", "W5", "W1_trap"} or not isinstance(raw, Mapping):
            raise ValueError("Invalid waveguide control case")
        kwargs = {name: np.asarray(raw[name], dtype=np.float64) for name in array_fields if raw.get(name) is not None}
        times = np.asarray(raw["times_s"], dtype=np.float64)
        if times.ndim != 1 or len(times) < 3 or not np.all(np.isfinite(times)) or np.any(np.diff(times) <= 0):
            raise ValueError(f"{key}: times_s must contain increasing finite samples")
        if any(v.shape != times.shape or not np.all(np.isfinite(v)) for v in kwargs.values()):
            raise ValueError(f"{key}: control signals must match times_s")
        kwargs.update({name: raw[name] for name in (
            "drive_frequency_hz", "drive_direction", "has_pinning_trap", "direct_drive_field_at_core_t"
        ) if name in raw})
        runs[key] = WaveguideControlRun(case_id=key, times_s=times, **kwargs)
    aligned = align_waveguide_control_protocol(
        runs, **{k: params[k] for k in ("core_initial_s_m", "upstream_probe_s_m", "group_velocity_m_s")
                 if k in params},
        # Verification must come from an independent momentum-flux calculation.
        momentum_flux_balance_verified=False,
    )
    return {"times_s": aligned.times_s, "aligned_times_s": aligned.aligned_times_s,
            "wave_arrival_time_s": aligned.wave_arrival_time_s, "present_cases": aligned.present_cases,
            "background_subtracted_incident": aligned.background_subtracted_incident,
            "net_wave_displacement_s_m": aligned.net_wave_displacement_s_m,
            "net_wave_displacement_u_m": aligned.net_wave_displacement_u_m,
            "net_wave_velocity_s_m_s": aligned.net_wave_velocity_s_m_s,
            "magnonic_force_attributed": aligned.magnonic_force_attributed, "warnings": aligned.warnings}


def _protocol_from_sources(spec: Mapping[str, Any], params: Mapping[str, Any], result: TextureResultV1,
                           guide: Any, source_track: list[Any], source_options: Mapping[str, Any],
                           config: TextureConfigV1) -> dict[str, Any] | None:
    """Compare two authorized source selections using their measured field sections."""
    protocol = params.get("protocol")
    if protocol is None:
        return None
    if not isinstance(protocol, Mapping):
        raise ValueError("protocol must identify source_case and reference_case")
    source_case, reference_case = protocol.get("source_case"), protocol.get("reference_case")
    if (source_case, reference_case) not in {
        ("W1", "W0"), ("W3", "W1"), ("W3", "W1_trap"),
        ("W4", "W2"), ("W5", "W2"),
    }:
        raise ValueError("Supported control pairs are W1/W0, W3/W1, W3/W1_trap, W4/W2 and W5/W2")
    ref_raw = spec.get("reference_path")
    if not isinstance(ref_raw, str) or ".." in Path(ref_raw).parts:
        raise ValueError("Protocol analysis requires an authorized reference_path")
    if (not spec.get("source_path") or not result.source.path or
        Path(spec["source_path"]).resolve() != Path(result.source.path).resolve() or
        result.source.source_kind not in ("zarr", "zarr_zip")):
        raise ValueError("Protocol analysis requires the selected source Zarr field series")
    ref_stream = open_texture_source(Path(ref_raw).resolve(), stage_id=spec.get("reference_stage_id"),
                                     dataset=spec.get("reference_dataset_id"), **dict(source_options))
    if ref_stream.source.source_kind not in ("zarr", "zarr_zip"):
        raise ValueError("Protocol reference must be a Zarr field series")
    if result.source.source_id == ref_stream.source.source_id:
        raise ValueError("Protocol source and reference must be distinct field series")
    ref_support = ref_stream.support
    support = result.support
    if (ref_support.plane != support.plane or ref_support.orientation_sign != support.orientation_sign or
        ref_support.layer_index != support.layer_index or ref_support.object_id != support.object_id or
        ref_support.grid_shape_uv != support.grid_shape_uv or
        ref_support.cell_size_uv_m != support.cell_size_uv_m or ref_support.origin_m != support.origin_m):
        raise ValueError("Protocol sources must share the same object and physical plane geometry")
    from .backaction import WaveguideControlRun, align_waveguide_control_protocol
    from .transport import project_trajectory_to_waveguide
    runs = {}
    if source_case in ("W3", "W4", "W5"):
        if not source_track:
            raise ValueError("The texture-bearing source requires a selected track")
        src_proj = project_trajectory_to_waveguide(source_track, guide)
        runs[source_case] = WaveguideControlRun(
            case_id=source_case, times_s=src_proj.times_s, trajectory_s_m=src_proj.s_m,
            trajectory_u_m=src_proj.u_m,
            radii_m=np.asarray([s.radius_m for s in source_track], dtype=float)
                    if all(s.radius_m is not None for s in source_track) else None,
            has_pinning_trap=bool(protocol.get("has_pinning_trap", source_case == "W3")),
            drive_direction=-1 if source_case == "W5" else 1,
        )
    if reference_case == "W2":
        ref_result = track_textures(ref_stream, config=config)
        ref_params = {"track_id": params.get("reference_track_id"),
                      "segment_id": params.get("reference_segment_id")}
        _, ref_track = _selected_track(ref_result, ref_params)
        if any(s.time_s is None or s.unwrapped_m is None for s in ref_track):
            raise ValueError("Reference trajectory requires physical times and positions")
        ref_proj = project_trajectory_to_waveguide(ref_track, guide)
        runs["W2"] = WaveguideControlRun(case_id="W2", times_s=ref_proj.times_s,
                                         trajectory_s_m=ref_proj.s_m, trajectory_u_m=ref_proj.u_m)
    # The field series may continue long after annihilation or loss of the
    # tracked branch. Preserve the observed interval, never extend the track.
    coverage = {}
    for case, tracked in ((source_case, result),
                          (reference_case, ref_result if reference_case == "W2" else None)):
        if tracked is None or case not in runs:
            continue
        clock = runs[case].times_s
        fields = [frame.time_s for frame in tracked.frame_summaries]
        complete = (len(fields) == len(clock) and all(t is not None for t in fields)
                    and np.array_equal(clock, np.asarray(fields, dtype=float)))
        coverage[case] = {"field_count": len(fields), "tracked_count": len(clock),
                          "first_time_s": float(clock[0]), "last_time_s": float(clock[-1]),
                          "covers_all_fields": bool(complete)}
    settings = params.get("waveguide_probes")
    source_sections = reference_sections = None
    warnings = [f"incomplete_texture_track_{case.lower()}" for case, info in coverage.items()
                if not info["covers_all_fields"]]
    if settings is not None:
        if not isinstance(settings, Mapping):
            raise ValueError("waveguide_probes must be an object")
        from .waveguide_sources import read_waveguide_sections
        source_sections = read_waveguide_sections(result.source, support, guide, settings)
        reference_sections = read_waveguide_sections(ref_stream.source, ref_support, guide, settings, reference=True)
        for case, sections in ((source_case, source_sections), (reference_case, reference_sections)):
            # Keep laboratory s fixed. The incident port changes when the antenna moves.
            upstream = (sections["right_branch_signals"][:, 0, 0] if source_case == "W5"
                        else sections["left_branch_signals"][:, -1, 0])
            if case in runs:
                run = runs[case]
                if (run.times_s[0] < sections["times_s"][0] or run.times_s[-1] > sections["times_s"][-1]):
                    raise ValueError("Track times fall outside the probe measurement clock")
                from dataclasses import replace
                runs[case] = replace(run, upstream_probe_signal=np.interp(run.times_s, sections["times_s"], upstream))
            else:
                runs[case] = WaveguideControlRun(case_id=case, times_s=sections["times_s"],
                                                upstream_probe_signal=upstream)
        if reference_case == "W1_trap" or (reference_case == "W1" and
            protocol.get("reference_has_matching_pinning_trap") is True):
            from dataclasses import replace
            runs["W1_trap"] = replace(runs[reference_case], case_id="W1_trap")
            if reference_case == "W1_trap":
                runs["W1"] = replace(runs[reference_case], case_id="W1")
    elif source_case == "W1" or reference_case in ("W1", "W1_trap", "W0"):
        warnings.append("waveguide_probes_required_for_incident_wave_calibration")
    if not runs:
        raise ValueError("Protocol contains no measured trajectories or probe sections")
    # Momentum-flux attribution requires a separate calibrated measurement.
    # A user flag alone cannot establish that force.
    # Additional controls are resolved and fingerprinted by the API, never read
    # from paths in user parameters. They supply the incident calibration for
    # moving-texture experiments without treating the moving port as incident.
    incident = spec.get("incident_sources")
    direction = -1 if source_case == "W5" else 1
    declared_direction = protocol.get("incident_drive_direction", direction)
    if isinstance(declared_direction, bool) or declared_direction != direction:
        raise ValueError("Incident drive direction must match the selected W4/W5 protocol")
    incident_provenance = None
    if incident is not None:
        if source_case not in ("W4", "W5") or not isinstance(incident, Mapping) or set(incident) != {"W1", "W0"}:
            raise ValueError("incident_sources requires W1 and W0 for W4/W5")
        if source_sections is None or reference_sections is None:
            raise ValueError("Incident controls require waveguide_probes")
        from .waveguide_sources import read_waveguide_sections
        from dataclasses import replace
        seen_sources = {result.source.source_id, ref_stream.source.source_id}
        incident_provenance = {}
        for case in ("W1", "W0"):
            control = incident[case]
            if (not isinstance(control, Mapping) or not isinstance(control.get("path"), str)
                or ".." in Path(control["path"]).parts or not control.get("fingerprint")):
                raise ValueError("Incident controls must be resolved and fingerprinted by the API")
            stream = open_texture_source(Path(control["path"]).resolve(),
                stage_id=control.get("stage_id"), dataset=control.get("dataset_id"), **dict(source_options))
            if stream.source.source_kind not in ("zarr", "zarr_zip") or stream.source.source_id in seen_sources:
                raise ValueError("Incident controls must be distinct Zarr field series")
            seen_sources.add(stream.source.source_id)
            eq_key = "incident_equilibrium_frame_index" if case == "W1" else "incident_baseline_equilibrium_frame_index"
            if eq_key not in settings:
                raise ValueError(f"{eq_key} must identify the measured control equilibrium")
            section_settings = {**settings, "reference_equilibrium_frame_index": settings[eq_key]}
            section = read_waveguide_sections(stream.source, stream.support, guide, section_settings, reference=True)
            if (section["geometry"] != source_sections["geometry"] or
                section["component"] != source_sections["component"] or section["basis"] != source_sections["basis"] or
                any(not np.array_equal(section[k], source_sections[k]) for k in ("times_s", "left_planes_m", "right_planes_m"))):
                raise ValueError("Incident controls must share the source clock, geometry and probe basis")
            port = (section["right_branch_signals"][:, 0, 0] if direction == -1
                    else section["left_branch_signals"][:, -1, 0])
            runs[case] = WaveguideControlRun(case_id=case, times_s=section["times_s"],
                                             upstream_probe_signal=port, drive_direction=direction)
            incident_provenance[case] = {"source_id": stream.source.source_id,
                "stage_id": stream.source.stage_id, "dataset_id": stream.source.dataset_id,
                "fingerprint": control["fingerprint"], "equilibrium_frame_index": settings[eq_key]}
        port_s = float(source_sections["right_planes_m"][0] if direction == -1
                       else source_sections["left_planes_m"][-1])
        declared_port = protocol.get("upstream_probe_s_m")
        if declared_port is not None and not math.isclose(float(declared_port), port_s, rel_tol=1e-9, abs_tol=1e-18):
            raise ValueError("upstream_probe_s_m does not match the selected incident port")
        core_s = float(src_proj.s_m[0])
        if "core_initial_s_m" in protocol and not math.isclose(float(protocol["core_initial_s_m"]), core_s,
                                                                rel_tol=1e-9, abs_tol=1e-18):
            raise ValueError("core_initial_s_m does not match the selected track")
        group_velocity = protocol.get("group_velocity_m_s")
        if group_velocity is not None and (not math.isfinite(float(group_velocity)) or
                                           float(group_velocity) * direction <= 0):
            raise ValueError("Group velocity must be finite and point from the incident port toward the core")
        upstream_probe = port_s
        warnings.append("incident_port_signal_not_directionally_separated")
    else:
        core_s = float(src_proj.s_m[0]) if source_case in ("W4", "W5") else float(protocol.get("core_initial_s_m", 0.0))
        upstream_probe = protocol.get("upstream_probe_s_m")
        group_velocity = protocol.get("group_velocity_m_s")
    aligned = align_waveguide_control_protocol(
        runs, core_initial_s_m=core_s, upstream_probe_s_m=upstream_probe,
        group_velocity_m_s=group_velocity, momentum_flux_balance_verified=False,
    )
    from dataclasses import asdict
    alignment = asdict(aligned)
    alignment["texture_track_coverage"] = coverage
    alignment["warnings"] = [*alignment["warnings"], *warnings]
    scattering = None
    scattering_options = params.get("scattering_from_probes")
    if scattering_options is not None:
        if not isinstance(scattering_options, Mapping):
            raise ValueError("scattering_from_probes must contain dispersion and calibration")
        allowed_options = {"branches", "target_frequencies_hz", "incident_branch", "left_reference_m",
                           "right_reference_m", "min_incident_amplitude", "max_condition_number",
                           "flux_normalized", "is_steady_state", "all_propagating_channels_collected",
                           "window", "dispersion_geometry"}
        if set(scattering_options) - allowed_options:
            raise ValueError("scattering_from_probes accepts only dispersion and calibration options")
        if source_case != "W3" or reference_case not in ("W1", "W1_trap"):
            raise ValueError("Stationary scattering requires W3 with a matched W1 reference")
        if source_sections is None or reference_sections is None:
            raise ValueError("Stationary scattering requires measured waveguide_probes")
        if (source_sections["geometry"] != reference_sections["geometry"] or
            not np.array_equal(source_sections["times_s"], reference_sections["times_s"])):
            raise ValueError("Scattering reference must share the measured grid and exact physical clock")
        if (reference_case == "W1" and protocol.get("has_pinning_trap", True) and
            protocol.get("reference_has_matching_pinning_trap") is not True):
            warnings.append("unmatched_w3_pinning_trap")
        def measurement(sections: Mapping[str, Any]) -> dict[str, Any]:
            return {k: sections[k] for k in ("times_s", "left_planes_m", "right_planes_m",
                                             "left_branch_signals", "right_branch_signals")}
        ref_measurement = {**measurement(reference_sections), **dict(scattering_options)}
        measurement_data = {**measurement(source_sections), **dict(scattering_options),
                            "empty_reference": ref_measurement}
        # A bent guide needs dispersion measured for that specific geometry.
        if not coverage["W3"]["covers_all_fields"]:
            warnings.append("stationary_scattering_requires_complete_w3_track")
        elif not hasattr(guide, "direction") and scattering_options.get("dispersion_geometry") != "this_waveguide":
            warnings.append("curved_guide_dispersion_not_qualified")
        elif (reference_case == "W1" and protocol.get("has_pinning_trap", True) and
              protocol.get("reference_has_matching_pinning_trap") is not True):
            warnings.append("matched_w1_trap_reference_required")
        else:
            if "branches" not in scattering_options or not scattering_options.get("target_frequencies_hz"):
                raise ValueError("Measured scattering requires branches and target_frequencies_hz")
            scattering = _scattering_analysis({"scattering": measurement_data})
    return {"control_alignment": alignment, "scattering": scattering, "warnings": warnings,
            "protocol_provenance": {
                "source_case": source_case, "reference_case": reference_case,
                "incident_sources": incident_provenance, "incident_drive_direction": direction,
                "incident_port": "right" if source_case == "W5" else "left",
                "incident_probe_s_m": (None if source_sections is None else float(
                    source_sections["right_planes_m"][0] if source_case == "W5"
                    else source_sections["left_planes_m"][-1])),
                "case_labels": "operator_declared", "source_id": result.source.source_id,
                "source_stage_id": result.source.stage_id, "source_dataset_id": result.source.dataset_id,
                "source_content_hash": result.source.content_hash,
                "reference_id": ref_stream.source.source_id, "reference_stage_id": ref_stream.source.stage_id,
                "reference_dataset_id": ref_stream.source.dataset_id,
                "reference_content_hash": ref_stream.source.content_hash,
                "source_probes": None if source_sections is None else {
                    k: source_sections[k] for k in ("geometry", "equilibrium_frame_index", "component", "basis")},
                "reference_probes": None if reference_sections is None else {
                    k: reference_sections[k] for k in ("geometry", "equilibrium_frame_index", "component", "basis")},
            }}


def _scattering_analysis(params: Mapping[str, Any]) -> dict[str, Any] | None:
    from .scattering import WaveguideBranchSpec, analyze_waveguide_scattering
    data = params.get("scattering")
    if data is None:
        return None
    if not isinstance(data, Mapping):
        raise ValueError("scattering must contain measured probe signals and dispersion")
    from dataclasses import asdict

    def analyze(measurement: Mapping[str, Any], reference: Any = None) -> Any:
        raw_branches = measurement["branches"]
        if raw_branches and isinstance(raw_branches[0], (list, tuple)):
            branches = [[WaveguideBranchSpec(**dict(b)) for b in row] for row in raw_branches]
        else:
            branches = [WaveguideBranchSpec(**dict(b)) for b in raw_branches]
        kwargs = {k: measurement[k] for k in (
            "left_reference_m", "right_reference_m", "target_frequencies_hz", "incident_branch",
            "min_incident_amplitude", "max_condition_number", "flux_normalized", "is_steady_state",
            "all_propagating_channels_collected", "window"
        ) if k in measurement}
        # Flux normalization requires explicit modal flux values in the branch data.
        kwargs.setdefault("flux_normalized", False)
        kwargs.setdefault("all_propagating_channels_collected", False)
        kwargs.setdefault("is_steady_state", False)
        return analyze_waveguide_scattering(
            left_planes_m=measurement["left_planes_m"], left_branch_signals=measurement["left_branch_signals"],
            right_planes_m=measurement["right_planes_m"], right_branch_signals=measurement["right_branch_signals"],
            times_s=measurement["times_s"], branches=branches, empty_reference=reference, **kwargs,
        )

    reference_data = data.get("empty_reference")
    if reference_data is not None and not isinstance(reference_data, Mapping):
        raise ValueError("empty_reference must be a measured scattering data object")
    reference = analyze(reference_data) if reference_data is not None else None
    return asdict(analyze(data, reference))


def _moving_scattering_analysis(params: Mapping[str, Any]) -> dict[str, Any] | None:
    data = params.get("moving_scattering")
    if data is None:
        return None
    if not isinstance(data, Mapping):
        raise ValueError("moving_scattering must contain measured signals and trajectory")
    from dataclasses import asdict
    from .backaction import analyze_moving_texture_scattering
    return asdict(analyze_moving_texture_scattering(**dict(data)))


def _complex_array(data: Mapping[str, Any], name: str) -> np.ndarray:
    if not isinstance(data, Mapping) or "real" not in data or "imag" not in data:
        raise ValueError(f"{name} requires real and imag arrays")
    real, imag = np.asarray(data["real"], dtype=np.float64), np.asarray(data["imag"], dtype=np.float64)
    if real.shape != imag.shape or not np.all(np.isfinite(real)) or not np.all(np.isfinite(imag)):
        raise ValueError(f"{name} real and imag must have matching shapes and finite values")
    return real + 1j * imag


def _driven_mode_analysis(params: Mapping[str, Any], classification: dict[str, Any] | None,
                          phasor: str) -> dict[str, Any]:
    from dataclasses import asdict
    from fullmag.analysis.textures_driven import (
        LinearDriveResponseSlice, compute_circular_dichroism_spectrum,
        compute_rf_selection_and_modal_diagnostics,
    )
    out: dict[str, Any] = {}
    response = params.get("driven_response")
    if response is not None:
        if not isinstance(response, Mapping):
            raise ValueError("driven_response must be an object")
        if "susceptibility_tensor" in response:
            cd = compute_circular_dichroism_spectrum(
                frequencies_hz=response["frequencies_hz"],
                susceptibility_tensor=_complex_array(response["susceptibility_tensor"], "susceptibility_tensor"),
                phasor_convention=phasor)
        else:
            def drive_slice(raw: Mapping[str, Any]) -> LinearDriveResponseSlice:
                return LinearDriveResponseSlice(
                    frequencies_hz=raw["frequencies_hz"],
                    excitation_field_a_per_m=tuple(raw["excitation_field_a_per_m"]),
                    mean_magnetization_complex=_complex_array(raw["mean_magnetization_complex"], "mean_magnetization_complex"),
                    equilibrium_id=raw.get("equilibrium_id"), equilibrium_sha256=raw.get("equilibrium_sha256"),
                    equilibrium_m0=np.asarray(raw["equilibrium_m0"], dtype=float) if raw.get("equilibrium_m0") is not None else None,
                    phasor_convention=raw.get("phasor_convention", phasor),
                    normalization=raw.get("normalization", "dimensionless_unit_m"))
            dx, dy = drive_slice(response["drive_x"]), drive_slice(response["drive_y"])
            if dx.phasor_convention != phasor or dy.phasor_convention != phasor:
                raise ValueError("Paired drive phasor convention must match the request")
            cd = compute_circular_dichroism_spectrum(drive_x=dx, drive_y=dy, phasor_convention=phasor)
        out["circular_dichroism"] = asdict(cd)
        if classification is not None and np.any(cd.valid_mask):
            idx = int(np.nanargmax(np.abs(cd.d_cd)))
            classification["circular_dichroism"] = {"frequencies_block_id": None,
                "peak_d_cd": float(cd.d_cd[idx]), "peak_frequency_hz": float(cd.frequencies_hz[idx])}
    diagnostics = params.get("rf_diagnostics")
    if diagnostics is not None:
        if classification is None:
            raise ValueError("RF diagnostics require classified spatial modes and equilibrium")
        if not isinstance(diagnostics, Mapping):
            raise ValueError("rf_diagnostics must map mode_id to measured parameters")
        modes = {str(m["mode_id"]): m for m in params["modes"]}
        out["rf_diagnostics"] = {}
        for mode_id, settings in diagnostics.items():
            if mode_id not in modes or not isinstance(settings, Mapping):
                raise ValueError(f"Unknown RF diagnostic mode {mode_id!r}")
            mode = modes[mode_id]
            kwargs = {k: settings[k] for k in ("alpha", "imaginary_frequency_hz", "q_top", "modal_energy_scale_j")
                      if k in settings}
            if "weights" in settings:
                kwargs["weights"] = np.asarray(settings["weights"], dtype=np.float64)
            if "antenna_profile" in settings:
                kwargs["antenna_profile"] = _complex_array(settings["antenna_profile"], "antenna_profile")
            diag = compute_rf_selection_and_modal_diagnostics(_complex_array(mode, "mode"),
                frequency_hz=float(mode["frequency_hz"]), equilibrium_m0=np.asarray(params["equilibrium"], dtype=np.float64),
                phasor_convention=phasor, **kwargs)
            out["rf_diagnostics"][mode_id] = asdict(diag)
    return out


def _driven_frc_analysis(params: Mapping[str, Any], result: TextureResultV1) -> dict[str, Any] | None:
    data = params.get("driven_frc")
    if data is None:
        return None
    if not isinstance(data, Mapping):
        raise ValueError("driven_frc must contain a measured continuation curve")
    from dataclasses import asdict
    from fullmag.analysis.nonlinear_spectroscopy import (
        analyze_driven_frc_backbone, FloquetPointOverlay, FloquetStabilityOverlay,
    )
    from fullmag.analysis.parametric_stability import validate_floquet_stability_data, _digest
    if data.get("floquet_path") is not None:
        raise ValueError("Floquet paths are not accepted; supply the validated artifact data")
    if data.get("floquet_overlay") is not None:
        raise ValueError("Uncertified Floquet overlay points are not accepted; supply floquet_artifact and orbit_identity")
    overlay = None
    raw = data.get("floquet_artifact")
    if raw is not None:
        orbit = data.get("orbit_identity")
        if (not isinstance(raw, Mapping) or set(raw) != {"manifest", "spectra"}
                or not isinstance(orbit, Mapping) or set(orbit) != {"source_orbit_manifest_sha256", "points"}):
            raise ValueError("Floquet artifact requires manifest, spectra and orbit_identity")
        manifest, spectra = raw["manifest"], raw["spectra"]
        if not isinstance(manifest, dict) or not isinstance(spectra, list) or not spectra:
            raise ValueError("Floquet artifact requires a manifest and nonempty spectra")
        if (not result.source.stage_id or not result.source.manifest_meta.get("physics_sha256")
                or manifest.get("source_orbit_stage_id") != result.source.stage_id
                or manifest.get("source_physics_sha256") != result.source.manifest_meta["physics_sha256"]):
            raise ValueError("Floquet artifact does not match source stage and physics provenance")
        if manifest.get("source_orbit_kind") != "driven_frc":
            raise ValueError("Driven-FRC stability requires a driven_frc orbit artifact")
        orbit_digest = _digest(orbit["source_orbit_manifest_sha256"])
        if _digest(manifest["source_orbit_manifest_sha256"]) != orbit_digest:
            raise ValueError("Floquet source orbit manifest revision differs")
        frequencies = np.asarray(data["frequencies_hz"], dtype=np.float64)
        points = orbit["points"]
        if (frequencies.ndim != 1 or not np.all(np.isfinite(frequencies)) or np.any(frequencies <= 0)
                or not isinstance(points, list) or not points):
            raise ValueError("Orbit identity requires positive frequencies and point certificates")
        identities = {}
        for point in points:
            if not isinstance(point, Mapping) or set(point) != {
                    "point_index", "frequency_hz", "point_certificate_sha256", "phase_samples_sha256"}:
                raise ValueError("Invalid orbit point identity")
            i = point["point_index"]
            f = point["frequency_hz"]
            if (type(i) is not int or i < 0 or i >= len(frequencies) or i in identities
                    or isinstance(f, bool) or not isinstance(f, (int, float)) or not math.isfinite(f)
                    or not math.isclose(f, float(frequencies[i]), rel_tol=1e-8, abs_tol=1e-3)):
                raise ValueError("Orbit point identity differs from continuation frequency")
            identities[i] = (_digest(point["point_certificate_sha256"]), _digest(point["phase_samples_sha256"]))
        sectors, crossings = validate_floquet_stability_data(manifest, spectra)
        # A scalar driven-FRC overlay describes the uniform perturbation only.
        if set(sectors) != {(0.0, 0.0, 0.0)}:
            raise ValueError("Driven-FRC overlay requires the single Q=0 sector")
        samples = sectors[(0.0, 0.0, 0.0)]
        if samples.keys() != identities.keys():
            raise ValueError("Floquet spectra and orbit point identities differ")
        overlay_points = []
        for i, sample in sorted(samples.items()):
            if (identities[i] != (sample.point_certificate_sha256, sample.phase_samples_sha256)
                    or not math.isclose(sample.pump_angular_frequency_rad_s / (2 * math.pi),
                                        float(frequencies[i]), rel_tol=1e-8, abs_tol=1e-3)):
                raise ValueError("Floquet point certificate, phase samples or period differs from orbit")
            stability = {"negative": "stable", "positive": "unstable",
                         "near_neutral": "unresolved_within_band"}[sample.leading_exponent_sign]
            overlay_points.append(FloquetPointOverlay(i, float(frequencies[i]), sample.max_growth_per_s,
                                                     sample.growth_sign_resolution_per_s, stability))
        overlay = FloquetStabilityOverlay(result.source.stage_id, manifest["source_physics_sha256"],
                                         tuple(overlay_points), crossings)
    curve = analyze_driven_frc_backbone(frequencies_hz=data["frequencies_hz"], power_p=data["power_p"],
                                       power_definition=data["power_definition"], floquet_overlay=overlay)
    out = asdict(curve)
    out["floquet_provenance"] = None if overlay is None else {
        "source_orbit_stage_id": overlay.source_orbit_stage_id,
        "source_physics_sha256": overlay.source_physics_sha256,
        "source_orbit_manifest_sha256": orbit_digest,
        "qualification": "spectral_certificates_validated_user_supplied_orbit_binding",
        "points": [asdict(point) for point in overlay.points],
        "crossings": [asdict(c) for c in overlay.crossings],
    }
    return out


def _hilbert_analysis(params: Mapping[str, Any], ts: np.ndarray, signal: np.ndarray) -> dict[str, Any] | None:
    options = params.get("hilbert")
    if options is None:
        return None
    if not isinstance(options, Mapping):
        raise ValueError("hilbert must be an options object")
    from dataclasses import asdict
    from fullmag.analysis.nonlinear_spectroscopy import compute_hilbert_instantaneous_frequency
    kwargs = {k: options[k] for k in ("min_amplitude_rel", "edge_trim_fraction", "detrend_mean",
              "fit_slavin_tiberkevich", "power_scale", "power_definition") if k in options}
    return asdict(compute_hilbert_instantaneous_frequency(ts, signal, **kwargs))


def _recorded_mode_profile_blocks(output: dict[str, Any], classification: Any,
                                  phasor: str, projection: str, min_ring_coverage: float) -> None:
    """Publish the classifier's actual polar projection and coverage as bounded FMTB blocks."""
    def block(name: str, values: Any) -> None:
        arr = np.asarray(values, dtype=np.float64)
        output["raw_blocks"].append({"block_id": name, "kind": name, "units": "1",
                                     "shape": list(arr.shape), "values": arr.ravel().tolist()})

    available = [m for m in classification.modes if m.polar_map is not None and m.radial_profile is not None]
    if not available:
        return
    first = available[0].polar_map
    center = classification.texture_invariants.center_xy_m
    mask = np.asarray(first.coverage_mask, dtype=bool)
    nr, nphi = len(first.r_m), len(first.varphi_rad)
    block("mode_profile_coverage", mask)
    entries = []
    for index, mode in enumerate(available):
        polar, radial = mode.polar_map, mode.radial_profile
        if (not np.array_equal(polar.r_m, first.r_m) or not np.array_equal(polar.varphi_rad, first.varphi_rad)
                or not np.array_equal(polar.coverage_mask, mask)
                or not np.array_equal(radial.r_m, first.r_m)):
            raise ValueError("Mode profile axes or coverage differ")
        psi = np.asarray(polar.psi_complex)
        r_complex = np.asarray(radial.re) + 1j*np.asarray(radial.im)
        # The classifier computes canonical exp(+i omega t) projections.
        # Return the requested convention for playback and radial phase.
        if phasor == "exp_minus_i_omega_t":
            psi, r_complex = np.conj(psi), np.conj(r_complex)
        polar_id, radial_id = f"mode_profile_{index}_polar", f"mode_profile_{index}_radial"
        block(polar_id, np.stack((psi.real, psi.imag, polar.amplitude), axis=-1))
        block(radial_id, np.stack((r_complex.real, r_complex.imag), axis=-1))
        entries.append({"mode_id": mode.mode_id, "polar_block": polar_id, "radial_block": radial_id,
                        "radial_m": int(mode.m)})
    output["summary"]["mode_profiles"] = {
        "schema": "recorded_mode_profiles.v1", "center_xy_m": list(center),
        "r_m": first.r_m.tolist(), "phi_rad": first.varphi_rad.tolist(),
        "coverage_block": "mode_profile_coverage", "projection": projection,
        "phasor_convention": phasor, "modes": entries, "min_ring_coverage": min_ring_coverage,
        "polar_columns": ["psi_real", "psi_imag", "vector_amplitude"],
        "chirality_available": False,
    }


def _classify_modes(params: Mapping[str, Any], result: TextureResultV1, phasor: str, cache_key: str,
                    recorded: Any = None, profile_output: dict[str, Any] | None = None) -> dict[str, Any] | None:
    from fullmag.analysis.topological_modes import TopologicalModeConfig, TopologicalModeInput, classify_topological_modes
    if recorded is None and ("equilibrium" not in params or not params.get("modes")):
        return None
    raw_config = params.get("classifier_config") or {}
    if not isinstance(raw_config, Mapping):
        raise ValueError("classifier_config must be an object")
    settings = dict(raw_config)
    if "phasor_convention" in settings and settings["phasor_convention"] != phasor:
        raise ValueError("Classifier phasor convention must match the request")
    settings["phasor_convention"] = phasor
    center_mode = settings.get("center_mode", "auto_core")
    center = settings.get("center_xy_m")
    if center_mode == "auto_core":
        if center is not None:
            raise ValueError("Explicit center_xy_m requires center_mode=manual")
        if params.get("track_id") is not None:
            _, track = _selected_track(result, params)
            fid = params.get("frame_id") or track[-1].frame_id
            matched = [s for s in track if s.frame_id == fid and s.unwrapped_m is not None]
            if len(matched) != 1:
                raise ValueError("ERR_CODE:unknown_frame: selected track is absent in requested frame")
            center = matched[0].wrapped_m or matched[0].unwrapped_m
        elif result.track_ids():
            _, track = _selected_track(result, params)
            fid = params.get("frame_id") or track[-1].frame_id
            matched = [s for s in track if s.frame_id == fid and s.unwrapped_m is not None]
            if len(matched) != 1:
                raise ValueError("ERR_CODE:unknown_frame: selected track is absent in requested frame")
            center = matched[0].wrapped_m or matched[0].unwrapped_m
    settings["center_xy_m"] = center
    cfg = TopologicalModeConfig(**settings)
    if recorded is not None and any(recorded.provenance["periodic_axes"]):
        # The cylindrical interpolator does not wrap across periodic seams.
        if cfg.center_xy_m is None or cfg.r_max_m is None:
            raise ValueError("Periodic recorded modes require an explicit center and r_max_m inside the grid")
        cx, cy = cfg.center_xy_m
        margin = min(cx - recorded.x_coords_m[0], recorded.x_coords_m[-1] - cx,
                     cy - recorded.y_coords_m[0], recorded.y_coords_m[-1] - cy)
        if cfg.r_max_m > margin:
            raise ValueError("Periodic recorded mode annulus crosses the grid boundary")
    modes = []
    mode_ids = set()
    if recorded is not None:
        modes = recorded.modes
        equilibrium, x_coords, y_coords, mask = (recorded.equilibrium, recorded.x_coords_m,
                                                  recorded.y_coords_m, recorded.active_mask)
    else:
        for m in params["modes"]:
            source_kind = m.get("source_kind")
            if source_kind not in ("modal_eigen", "driven_response", "spatial_fft", "phase_reconstruction"):
                raise ValueError("Each mode requires an explicit valid source_kind")
            mode_id, frequency = str(m["mode_id"]), float(m["frequency_hz"])
            if not mode_id or mode_id in mode_ids or not math.isfinite(frequency) or frequency <= 0:
                raise ValueError("Mode IDs must be unique and frequencies finite and positive")
            mode_ids.add(mode_id)
            modes.append(TopologicalModeInput(mode_id=mode_id, frequency_hz=frequency,
                mode_field=_complex_array(m, "mode"), source_kind=source_kind))
        equilibrium = np.asarray(params["equilibrium"], dtype=np.float64)
        x_coords = np.asarray(params["x_coords_m"], dtype=np.float64)
        y_coords = np.asarray(params["y_coords_m"], dtype=np.float64)
        mask = np.asarray(params["active_mask"], dtype=bool) if params.get("active_mask") is not None else None
    # FMTB payloads are encoded by the API from JSON numerical blocks. Bound
    # their total size before constructing the polar arrays or serializing.
    if recorded is not None and cfg.include_profiles and len(modes) * cfg.n_r * cfg.n_phi > 262144:
        raise ValueError("ERR_CODE:mode_profile_limit: reduce mode count or polar sampling")
    cls = classify_topological_modes(modes, equilibrium=equilibrium, x_coords_m=x_coords,
                                     y_coords_m=y_coords, active_mask=mask, config=cfg)
    inv = cls.texture_invariants
    if profile_output is not None and recorded is not None and cfg.include_profiles:
        _recorded_mode_profile_blocks(profile_output, cls, phasor, cfg.projection, cfg.min_ring_coverage)
    return {
        "schema_version": "topological_modes.v1", "cache_key": cache_key, "phasor_convention": phasor,
        "texture_invariants": {"q": inv.Q, "trust": inv.trust, "polarity": inv.P, "circulation": inv.C,
                               "winding": inv.W, "helicity_rad": inv.helicity_rad, "texture_class": inv.texture_class,
                               "center_xy_m": inv.center_xy_m, "core_radius_m": inv.core_radius_m,
                               "core_local_energy_j": inv.core_local_energy_j, "multi_core_detected": inv.multi_core_detected},
        "modes": [{"mode_id": m.mode_id, "frequency_hz": m.frequency_hz, "source_kind": m.source_kind,
                   "n_r": m.n_r, "m": m.m,
                   "m_lab_plus": m.m_lab_plus, "m_lab_minus": m.m_lab_minus, "n_z": m.n_z,
                   "rotary_sense": m.rotary_sense, "purity": m.purity, "rotary_asymmetry": m.rotary_asymmetry,
                   "classification_confidence": m.classification_confidence, "classification_status": m.classification_status,
                   "core_localization_eta": m.core_localization_eta,
                   "top_harmonics": [{"m": h.m, "weight": h.weight} for h in m.top_harmonics],
                   "radial_nodes_m": m.radial_nodes_m} for m in cls.modes],
        "doublets": [{"n_r": d.n_r, "abs_m": d.abs_m, "mode_plus_id": d.mode_plus_id,
                      "mode_minus_id": d.mode_minus_id, "splitting_hz": d.splitting_hz}
                     for d in (() if recorded is not None else cls.doublets)],
        "circular_dichroism": None,
        "warnings": [*cls.warnings, *(["Recorded phase responses do not establish eigenmode splitting."]
                                    if recorded is not None else [])],
    }


def execute_texture_analysis_job(spec: Mapping[str, Any], *, binary_output_path: Path | None = None) -> dict[str, Any]:
    """Execute a source-bound texture analysis. Unsupported measurements fail explicitly."""
    op = str(spec.get("operation") or spec.get("job_kind") or "track")
    if op not in SUPPORTED_JOB_OPERATIONS:
        raise ValueError(f"Unsupported worker operation {op!r}")
    params = dict(spec.get("parameters") or {})
    cfg = TextureConfigV1.from_dict(spec.get("config") or params.get("config"))
    cache_key = str(spec.get("cache_key") or "")
    phasor = str(spec.get("phasor_convention") or params.get("phasor_convention") or "exp_plus_i_omega_t")
    if op == "export_pptx":
        from .report_job import export_texture_report
        return export_texture_report(spec)

    src_path_raw = spec.get("source_path")
    if src_path_raw is not None:
        if not isinstance(src_path_raw, str) or ".." in Path(src_path_raw).parts:
            raise ValueError(f"Invalid or unsafe source_path: {src_path_raw!r}")
        src_input: Any = Path(src_path_raw).resolve()
    elif spec.get("inline_payload") is not None:
        src_input = spec["inline_payload"]
    else:
        raise ValueError("Job request requires either source_path or inline_payload")
    out_path = spec.get("output_path")
    if out_path is not None and ".." in Path(str(out_path)).parts:
        raise ValueError("Unsafe output_path")

    source_kwargs, requested_support = _source_options(spec, src_input)
    stage_id = spec.get("stage_id")
    dataset_id = spec.get("dataset_id")

    if op == "detect":
        stream = open_texture_source(src_input, stage_id=stage_id, dataset=dataset_id, **source_kwargs)
        _validate_resolved_support(stream.support, requested_support, spec.get("object_id"))
        f_res = detect_textures(next(iter(stream)), config=cfg)
        fdm_support = stream.source.manifest_meta.get("fdm_support")
        detection_summary = f_res.to_summary_dict()
        if fdm_support is not None:
            detection_summary["fdm_support"] = fdm_support
        support_warnings = (["Native FDM support includes operator-declared ownership, mask or periodicity."]
                            if fdm_support and any(fdm_support.get(k) == "operator_declared"
                            for k in ("ownership", "mask", "periodicity")) else [])
        return _finish_job_payload({"ok": True, "op": "run_job", "job_kind": op, "operation": op,
                           "frame_summary": f_res.to_summary_dict(),
                           "detections": [d.to_dict(include_contours=True) for d in f_res.detections],
                           "detection_count": len(f_res.detections), "tracks": [], "samples": [],
                           "events": [], "raw_blocks": [], "summary": detection_summary, "warnings": support_warnings,
                           "planned_sample_count": 1, "recorded_sample_count": 1, "is_complete": True,
                           "gaps": [], "manifest": {"support": stream.support.to_dict(),
                                                    "source": stream.source.to_dict()}})

    # Legacy trajectory reports have no field support to reslice. The caller may
    # assign their object identity when importing, while the original file hash
    # and path remain in provenance.
    legacy = None
    if isinstance(src_input, Path) and src_input.suffix.lower() == ".json" and src_input.is_file():
        payload = json.loads(src_input.read_text(encoding="utf-8"))
        if payload.get("schema") == "fullmag.skyrmion.v1":
            from .sources import import_skyrmion_v1_report
            legacy = import_skyrmion_v1_report(src_input, object_id=spec.get("object_id") or "default")
    elif isinstance(src_input, Mapping) and src_input.get("schema") == "fullmag.skyrmion.v1":
        from .sources import import_skyrmion_v1_report
        legacy = import_skyrmion_v1_report(src_input, object_id=spec.get("object_id") or "default")
    if legacy is not None:
        tex_res = legacy
        if op == "track" and (out_path is not None or spec.get("persist")):
            if out_path is None:
                raise ValueError("Persisting a legacy trajectory requires output_path")
            from .storage import save_texture_result
            from .storage import load_texture_result
            saved_path = save_texture_result(tex_res, out_path)
            tex_res = load_texture_result(saved_path)
    elif op == "track" and (out_path is not None or spec.get("persist")):
        tex_res = track_textures(src_input, config=cfg, output_path=out_path, persist=True,
                                 chunk_size=int(spec.get("chunk_size", 32)), resume=bool(spec.get("resume", False)),
                                 stage_id=stage_id, dataset=dataset_id, **source_kwargs)
    else:
        tex_res = open_textures(src_input, stage_id=stage_id, dataset_id=dataset_id, config=cfg, **source_kwargs)

    _validate_resolved_support(tex_res.support, requested_support, spec.get("object_id"))
    overrides = params.get("overrides") or []
    if overrides:
        from .events import apply_event_assignment_override
        for override in overrides:
            tex_res = apply_event_assignment_override(tex_res, **dict(override))

    if any(f.time_kind == "assumed_1ps" for f in tex_res.frame_summaries) and op in (
        "track", "collective", "waveguide", "thiele_fit", "bicoherence_3ms"
    ):
        raise ValueError("ERR_CODE:assumed_time_forbidden: assumed_1ps cannot produce physical velocities or Hz spectra")

    base = _result_to_api_v2_job_payload(tex_res, operation=op, cache_key=cache_key)
    planned = tex_res.coverage.get("planned_sample_count", tex_res.coverage.get("planned_frames"))
    recorded = len(tex_res.frame_summaries)
    projection_gaps = base.pop("projection_gaps", [])
    source_gaps = []
    for gap in tex_res.gaps:
        seq = gap.get("sequence")
        if seq is not None:
            source_gaps.append({"first_missing_sequence": max(0, int(seq)), "last_missing_sequence": max(0, int(seq)),
                                "t_begin_s": gap.get("time_s"), "t_end_s": gap.get("time_s"),
                                "reason": ",".join(gap.get("reason_codes") or []) or "source_gap"})
        elif "first_missing_sequence" in gap and "last_missing_sequence" in gap:
            source_gaps.append(dict(gap))
        else:
            base["warnings"].append("Source gap has no sequence bounds; see manifest coverage.")
    base.update(ok=True, op="run_job", job_kind=op, operation=op,
                planned_sample_count=planned if planned is not None else (recorded if tex_res.complete else None),
                recorded_sample_count=recorded, is_complete=bool(tex_res.complete and not projection_gaps),
                gaps=[*source_gaps, *projection_gaps])
    if isinstance(src_input, Mapping) and src_input.get("study_result_identity") is not None:
        base["warnings"].append("Published Study result contains only the final state; trajectory history is unavailable.")
    if not tex_res.complete:
        base["warnings"].append("Analysis source is incomplete; derived results may cover only recorded samples.")
    if op == "track":
        from .texture_sweep import population_window_drift
        base["summary"]["population_window_drift"] = population_window_drift(tex_res)
        return _finish_job_payload(base)

    if op == "lattice":
        from .lattice import LatticeAnalysisConfig, analyze_lattice, compute_structure_factor
        frame_id = params.get("frame_id")
        if frame_id is None:
            if not tex_res.frame_summaries:
                raise ValueError("ERR_CODE:empty_source: no frames for lattice analysis")
            frame_id = tex_res.frame_summaries[0].frame_id
        if frame_id not in {f.frame_id for f in tex_res.frame_summaries}:
            raise ValueError(f"ERR_CODE:unknown_frame: {frame_id!r}")
        # A lattice result describes one frame, not the source's full trajectories.
        # Avoid serializing unrelated samples and events into the bounded worker response.
        # Track summaries retain the source count, while samples are not part of this static result.
        if len(base["tracks"]) > 10_000:
            raise ValueError("ERR_CODE:lattice_track_limit: at most 10000 source track summaries")
        base["samples"], base["events"] = [], []
        base["detection_count"] = len(tex_res.detections_for_frame(frame_id))
        # The existing radial correlation and neighbor algorithms use pairwise arrays.
        if len(tex_res.detections_for_frame(frame_id)) > 2000:
            raise ValueError("ERR_CODE:lattice_site_limit: at most 2000 sites per frame")
        k_vectors = params.get("k_vectors_rad_m")
        if k_vectors is not None:
            if not isinstance(k_vectors, (list, tuple)) or not 1 <= len(k_vectors) <= 1024:
                raise ValueError("ERR_CODE:lattice_k_limit: supply 1 to 1024 explicit k vectors")
            k_vectors = np.asarray(k_vectors, dtype=np.float64)
            if k_vectors.shape != (len(k_vectors), 2) or not np.all(np.isfinite(k_vectors)):
                raise ValueError("k_vectors_rad_m must contain finite (kx, ky) pairs")
        support = tex_res.support
        axes = tuple(support.periodic_axes)
        vectors = list(support.period_vectors_uv_m)
        grid_bounds = None
        if support.discretization == "fdm" and support.grid_shape_uv and support.cell_size_uv_m:
            origin = np.asarray(support.origin_m)
            u0 = float(np.dot(origin, support.u_axis))
            v0 = float(np.dot(origin, support.v_axis))
            nu, nv = support.grid_shape_uv
            du, dv = support.cell_size_uv_m
            grid_bounds = ((u0, u0 + nu * du), (v0, v0 + nv * dv))
        if any(axes):
            if support.roi_bounds_uv_m is not None:
                raise ValueError("ERR_CODE:lattice_period_roi: periodic lattice analysis with a cropped ROI is unsupported")
            if len(vectors) != 2 or any(axes[i] and vectors[i] is None for i in range(2)):
                raise ValueError("ERR_CODE:lattice_period_geometry: every periodic axis requires its source cell vector")
            for i in range(2):
                if vectors[i] is None:
                    if grid_bounds is None:
                        raise ValueError("ERR_CODE:lattice_period_geometry: the open-axis basis requires source grid geometry")
                    span = grid_bounds[i][1] - grid_bounds[i][0]
                    vectors[i] = (span, 0.0) if i == 0 else (0.0, span)
        bounds = None
        normalization = "site_bounding_box_estimate"
        if all(axes):
            normalization = "periodic_cell"
        elif support.roi_bounds_uv_m is not None:
            u0, u1, v0, v1 = support.roi_bounds_uv_m
            bounds = ((u0, u1), (v0, v1))
            normalization = "roi_rectangle"
        elif grid_bounds is not None:
            bounds = grid_bounds
            normalization = "fdm_grid_rectangle"
        if normalization in ("roi_rectangle", "fdm_grid_rectangle", "periodic_cell") and support.active_mask is not None and not np.all(support.active_mask):
            normalization += "_ignores_mask"
        # The radial clipping implementation assumes an axis-aligned open strip.
        # Oblique partial periodicity still supports the lattice graph, but not g(r).
        oblique_strip = False
        if sum(axes) == 1:
            i = 0 if axes[0] else 1
            v = np.asarray(vectors[i], dtype=np.float64)
            oblique_strip = abs(float(v[1-i])) > 1e-9 * float(np.linalg.norm(v))
            if oblique_strip:
                normalization = "unsupported_oblique_periodic_strip"
        cfg = LatticeAnalysisConfig(periodic_axes=axes, period_vectors_m=vectors if any(axes) else None, bounds_m=bounds)
        lat = analyze_lattice(tex_res, frame_id=frame_id, config=cfg)
        if k_vectors is not None and lat.site_count * len(k_vectors) > 2_000_000:
            raise ValueError("ERR_CODE:lattice_k_limit: N sites times Nk must not exceed 2000000")
        # Coordinates and coordination remain available to the bounded PPTX summary.
        summary = {"operation": op, "frame_id": frame_id, "site_count": lat.site_count,
                   "resolved_symmetry": lat.resolved_symmetry, "mean_psi6_abs": lat.psi6_mean_of_modulus,
                   "global_psi6_abs": lat.psi6_modulus_of_mean, "mean_psi4_abs": lat.psi4_mean_of_modulus,
                   "global_psi4_abs": lat.psi4_modulus_of_mean,
                   "bulk_defect_count": len(lat.bulk_disclinations),
                   "dislocation_57_count": len(lat.dislocation_pairs_5_7),
                   "site_ids": lat.site_ids, "positions_m": lat.positions_m,
                   "coordination_numbers": lat.coordination_numbers, "is_boundary": lat.is_boundary,
                   "lattice_constant_median_m": lat.lattice_constant_median_m,
                   "lattice_blocks_schema": "lattice_arrays.v1", "lattice_pair_normalization": normalization,
                   "lattice_unavailable": {}}
        if lat.resolved_symmetry == "chain":
            for metric in ("mean_psi4_abs", "global_psi4_abs", "mean_psi6_abs", "global_psi6_abs"):
                summary[metric] = None
            summary["lattice_unavailable"]["bond_order"] = "Two-dimensional bond order is unavailable for a chain."
        def add_block(name: str, values: Any, unit: str) -> None:
            arr = np.asarray(values, dtype=np.float64)
            if arr.size:
                base["raw_blocks"].append({"block_id": name, "kind": name, "units": unit,
                                           "shape": list(arr.shape), "values": arr.ravel().tolist()})
        if lat.resolved_symmetry != "chain":
            for name, psi in (("lattice_psi4", lat.psi4_local), ("lattice_psi6", lat.psi6_local)):
                add_block(name, np.column_stack((psi.real, psi.imag)), "1")
        edges = [(b.source_index, b.target_index, *b.displacement_m, b.distance_m, *b.image_shift)
                 for row in lat.neighbors for b in row]
        if len(edges) > 16 * lat.site_count:
            raise ValueError("ERR_CODE:lattice_edge_limit: first-shell graph exceeds 16 bonds per site")
        add_block("lattice_edges", np.asarray(edges).reshape((-1, 7)), "index,index,m,m,m,index,index")
        offsets, vertices = [0], []
        for polygon in lat.voronoi_polygons_m:
            if polygon is not None:
                vertices.extend(polygon.tolist())
            offsets.append(len(vertices))
        if len(vertices) > 32 * lat.site_count:
            raise ValueError("ERR_CODE:lattice_polygon_limit: more than 32 vertices per site")
        add_block("lattice_voronoi_offsets", offsets, "index")
        add_block("lattice_voronoi_vertices_m", np.asarray(vertices).reshape((-1, 2)), "m")
        if not vertices:
            summary["lattice_unavailable"]["voronoi"] = "No bounded Voronoi polygons are available."
        if oblique_strip:
            summary["lattice_unavailable"]["pair_correlation"] = "Radial clipping for an oblique periodic strip is unsupported."
        elif lat.pair_correlation is not None and lat.site_count >= 2:
            add_block("lattice_pair_r_m", lat.pair_correlation.r_centers_m, "m")
            g = np.where(lat.pair_correlation.mean_available_ring_area_m2 > 0.0, lat.pair_correlation.g_r, np.nan)
            add_block("lattice_pair_g", g, "1")
        else:
            summary["lattice_unavailable"]["pair_correlation"] = "Two-dimensional pair correlation requires a non-collinear sample."
        if k_vectors is not None and lat.site_count:
            # Limit temporary phase arrays while preserving the explicit requested k grid.
            sk = np.concatenate([compute_structure_factor(lat.positions_m, k_vectors_rad_m=k_vectors[i:i+64]).s_k
                                 for i in range(0, len(k_vectors), 64)])
            add_block("lattice_k_rad_m", k_vectors, "rad/m")
            add_block("lattice_structure_s", sk, "1")
        else:
            summary["lattice_unavailable"]["structure_factor"] = "Supply explicit k_vectors_rad_m and at least one site."
        base["summary"] = summary
        return _finish_job_payload(base)

    if op == "collective":
        from .collective import CollectiveSpectrumConfig, analyze_collective_modes, decompose_population_motion
        if not tex_res.frame_summaries or any(f.time_kind != "physical_s" or f.time_s is None
                or not math.isfinite(f.time_s) for f in tex_res.frame_summaries):
            raise ValueError("ERR_CODE:physical_time_required: collective motion requires physical timestamps")
        frame_times = {f.frame_id: f.time_s for f in tex_res.frame_summaries}
        if any(s.time_s is None or s.time_s != frame_times.get(s.frame_id) for s in tex_res.tracks):
            raise ValueError("ERR_CODE:physical_time_required: track times must match the frame clock")
        msd_options = params.get("msd_analysis")
        if msd_options is not None and not isinstance(msd_options, Mapping):
            raise ValueError("msd_analysis must be an object")
        msd_method = (msd_options or {}).get("removal_method")
        if msd_method is not None and "removal_method" in params and msd_method != params["removal_method"]:
            raise ValueError("Conflicting collective and MSD removal methods")
        removal_method = msd_method if msd_method is not None else params.get("removal_method", "drift")
        dec = decompose_population_motion(tex_res, method=removal_method)
        summary = {"operation": op, "removal_method": removal_method, "frame_count": len(dec.times_s), "common_track_count": dec.common_id_count,
                   "times_s": dec.times_s, "track_ids": dec.track_ids, "drift_m": dec.drift_m,
                   "comoving_positions_m": dec.comoving_positions_m,
                   "residual_displacements_m": dec.residual_displacements_m}
        measured_dm = None
        if params.get("delta_m") is not None and params.get("k_vectors_rad_m") is None:
            raise ValueError("Explicit delta_m requires k_vectors_rad_m for the spatial spectrum")
        dm_options = params.get("delta_m_measurement")
        if dm_options is not None:
            if params.get("delta_m") is not None:
                raise ValueError("Select measured delta m or explicit delta_m, not both")
            if not isinstance(dm_options, Mapping):
                raise ValueError("delta_m_measurement must be an object")
            from .measured_delta_m import measure_delta_m
            field_stream = open_texture_source(src_input, stage_id=stage_id, dataset=dataset_id, **source_kwargs)
            ref_stream = None
            if dm_options.get("baseline") == "reference":
                ref_path = spec.get("reference_path")
                if not isinstance(ref_path, str) or ".." in Path(ref_path).parts:
                    raise ValueError("delta m requires an authorized reference source")
                ref_stream = open_texture_source(Path(ref_path).resolve(), stage_id=spec.get("reference_stage_id"),
                                                 dataset=spec.get("reference_dataset_id"), **source_kwargs)
            measured_dm, dm_meta = measure_delta_m(field_stream, tex_res, dm_options, reference_stream=ref_stream)
            if not np.array_equal(dec.times_s, np.asarray([f.time_s for f in tex_res.frame_summaries])):
                raise ValueError("delta m requires tracks on every measured frame")
            summary["delta_m_measurement"] = dm_meta
            from .collective import _make_temporal_window
            nt = len(dec.times_s)
            window = _make_temporal_window("hann", nt)
            dm_fft = np.fft.ifft((measured_dm - np.mean(measured_dm, axis=0, keepdims=True))
                                 * window[:, None, None], axis=0)
            local_power = np.sum(np.abs(dm_fft)**2, axis=-1).T
            for name, arr, unit in (
                ("delta_m_measured_components", measured_dm, "1"),
                ("delta_m_local_power", local_power, "1"),
            ):
                base["raw_blocks"].append({"block_id": name, "kind": name, "units": unit,
                                           "shape": list(arr.shape), "values": arr.ravel().tolist()})
            summary["delta_m_measurement"]["frequencies_hz"] = np.fft.fftfreq(
                nt, d=float(dec.times_s[1] - dec.times_s[0]))
        if params.get("k_vectors_rad_m") is not None:
            raw_k = params["k_vectors_rad_m"]
            if not isinstance(raw_k, (list, tuple)) or not 1 <= len(raw_k) <= 1024:
                raise ValueError("Collective spectra require 1 to 1024 explicit wave vectors")
            k = np.asarray(raw_k, dtype=np.float64)
            if k.shape != (len(raw_k), 2) or not np.all(np.isfinite(k)):
                raise ValueError("k_vectors_rad_m must contain finite (kx, ky) pairs")
            nt = len(dec.times_s)
            if nt * len(k) > 250_000 or nt * len(k) * max(1, len(dec.track_ids)) > 50_000_000:
                raise ValueError("ERR_CODE:collective_spectrum_limit: select fewer wave vectors or a shorter window")
            primitive = params.get("crystal_primitive_vectors_m")
            periods = tex_res.support.period_vectors_uv_m
            if tex_res.support.discretization == "fdm" and tex_res.support.grid_shape_uv and tex_res.support.cell_size_uv_m:
                nu, nv = tex_res.support.grid_shape_uv
                du, dv = tex_res.support.cell_size_uv_m
                periods = (periods[0] or (nu * du, 0.0), periods[1] or (0.0, nv * dv))
            spectrum = analyze_collective_modes(tex_res, k_vectors_rad_m=k,
                delta_m=np.asarray(params["delta_m"], dtype=np.float64) if params.get("delta_m") is not None else None,
                config=CollectiveSpectrumConfig(removal_method=removal_method,
                    periodic_axes=tex_res.support.periodic_axes, period_vectors_m=periods,
                    crystal_primitive_vectors_m=primitive))
            summary.update(frequencies_hz=spectrum.frequencies_hz, k_vectors_rad_m=spectrum.k_vectors_rad_m,
                           spectrum_kind=spectrum.spectrum_kind,
                           collective_spectrum={"frequencies_hz": spectrum.frequencies_hz,
                               "k_vectors_rad_m": spectrum.k_vectors_rad_m, "kind": spectrum.spectrum_kind,
                               "delta_m_provenance": ("source_field" if measured_dm is not None else
                                   "operator_supplied_unverified" if params.get("delta_m") is not None else "unavailable"),
                               "crystal_qualification": spectrum.metadata["crystal_qualification"]})
            for name in ("density_power", "longitudinal_power", "transverse_power", "radius_power", "delta_m_power"):
                arr = getattr(spectrum, name)
                if arr is not None:
                    base["raw_blocks"].append({"block_id": name, "kind": name,
                                               "units": "m^2" if name in ("longitudinal_power", "transverse_power", "radius_power") else "1",
                                               "shape": list(arr.shape), "values": arr.ravel().tolist()})
            if measured_dm is not None and dm_options["region"]["kind"] == "cores":
                ids = dm_options["region"]["track_ids"]
                centers = np.array([next(s.wrapped_m for s in tex_res.get_track(tid)
                                         if s.frame_id == tex_res.frame_summaries[0].frame_id) for tid in ids])
                spatial = np.exp(-1j * (k @ centers.T)) / math.sqrt(len(ids))
                projected = np.einsum("kn,fnc->kfc", spatial, dm_fft)
                power = np.sum(np.abs(projected)**2, axis=-1)
                base["raw_blocks"].append({"block_id": "delta_m_power", "kind": "delta_m_power", "units": "1",
                                           "shape": list(power.shape), "values": power.ravel().tolist()})
            if params.get("delta_m") is not None:
                summary["delta_m_source"] = "operator_supplied_array_unverified"
            if params.get("peak") is not None:
                from .collective import reconstruct_collective_mode_at_peak
                peak_opts = dict(params["peak"])
                if measured_dm is not None and peak_opts.get("channel") == "delta_m":
                    if dm_options["region"]["kind"] != "cores" or set(peak_opts) - {"channel", "k_index", "frequency_index"}:
                        raise ValueError("Measured delta m peak reconstruction requires core regions and peak indices")
                    ik, jf = peak_opts.get("k_index"), peak_opts.get("frequency_index")
                    if (type(ik) is not int or type(jf) is not int or not 0 <= ik < len(k)
                            or not 0 <= jf < len(spectrum.frequencies_hz)):
                        raise ValueError("Invalid measured delta m peak indices")
                    phasors = dm_fft[jf] * (2 if spectrum.frequencies_hz[jf] != 0 else 1)
                    summary["peak"] = {"track_ids": dm_options["region"]["track_ids"],
                        "amplitudes": np.abs(phasors), "phases_rad": np.angle(phasors), "phasors": phasors}
                else:
                    peak = reconstruct_collective_mode_at_peak(spectrum, **peak_opts)
                    summary["peak"] = {"track_ids": peak.track_ids, "amplitudes": peak.amplitudes,
                                       "phases_rad": peak.phases_rad, "phasors": peak.phasors}
        base["summary"] = summary
        from .domain_diagnostics import population_diagnostics
        population_diagnostics(base, tex_res, params)
        return _finish_job_payload(base)

    if op == "waveguide":
        from .transport import analyze_skyrmion_hall_angle_v1, project_trajectory_to_waveguide
        guide = _waveguide_from_parameters(params)
        protocol = params.get("protocol") or {}
        if not isinstance(protocol, Mapping):
            raise ValueError("protocol must identify source_case and reference_case")
        no_core = protocol.get("source_case") in ("W0", "W1")
        tid, track, proj, hall = None, [], None, None
        if not no_core:
            tid, track = _selected_track(tex_res, params)
            from dataclasses import replace
            proj = project_trajectory_to_waveguide(replace(tex_res, tracks=tuple(track)), guide, track_id=tid)
            hall = _selected_hall(tex_res, track)
        summary = {"operation": op, "selected_track_id": tid,
                   "times_s": None if proj is None else proj.times_s,
                   "s_m": None if proj is None else proj.s_m, "u_m": None if proj is None else proj.u_m,
                   "velocity_s_m_s": None if proj is None else proj.ds_dt_m_s,
                   "velocity_tangent_m_s": None if proj is None else proj.v_tangent_m_s,
                   "velocity_u_m_s": None if proj is None else proj.v_normal_m_s,
                   "radii_m": [s.radius_m for s in track], "charges_q": [s.q_local for s in track],
                   "curvature_per_m": None if proj is None else proj.curvature_per_m,
                   "edge_clearance_m": None if proj is None else proj.center_edge_clearance_m,
                   "contour_edge_clearance_m": None if proj is None else proj.contour_edge_clearance_m,
                   "projection_ambiguous": None if proj is None else proj.projection_ambiguous,
                   "hall_qualified": False if hall is None else hall.reason_code is None,
                   "hall_reason_code": "no_texture" if hall is None else (hall.reason_code or "ok"),
                   "hall_angle_rad": None if hall is None else hall.angle_rad,
                   "hall_angle_deg": None if hall is None else hall.angle_deg,
                   "control_alignment": _control_analysis(params), "scattering": _scattering_analysis(params),
                   "moving_scattering": _moving_scattering_analysis(params)}
        measured = _protocol_from_sources(spec, params, tex_res, guide, track, source_kwargs, cfg)
        if measured is not None:
            if any(params.get(k) is not None for k in ("controls", "scattering", "moving_scattering")):
                raise ValueError("Select measured protocol sources or explicit measurements, not both")
            summary.update(measured)
        if params.get("waveguide_map") is not None:
            if binary_output_path is None:
                raise ValueError("waveguide_map requires an explicit binary_output_path")
            from .waveguide_map import write_waveguide_map
            stream = open_texture_source(src_input, stage_id=stage_id, dataset=dataset_id, **source_kwargs)
            if stream.support.space_fingerprint() != tex_res.support.space_fingerprint():
                raise ValueError("Waveguide map and texture analysis have different physical support")
            map_meta, map_blocks = write_waveguide_map(
                stream, guide, params["waveguide_map"], binary_output_path)
            summary["waveguide_map"] = map_meta
            base["raw_blocks"].extend(map_blocks)
        base["summary"] = summary
        return _finish_job_payload(base)

    if op == "classify_modes":
        from .domain_diagnostics import branch_diagnostics
        branch_diagnostics(base, spec, params, phasor)
        recorded = None
        mode_params = dict(params)
        if params.get("recorded_modes") is not None:
            from .recorded_fdm_modes import reconstruct_recorded_fdm_modes
            if any(params.get(k) is not None for k in ("modes", "equilibrium", "x_coords_m", "y_coords_m",
                                                        "active_mask", "rf_diagnostics")):
                raise ValueError("recorded_modes cannot be combined with manual fields or RF diagnostics")
            if not isinstance(src_input, Path) or tex_res.source.source_kind == "saved_study":
                raise ValueError("ERR_CODE:recorded_modes_unavailable: a full native field history is required")
            mode_stream = open_texture_source(src_input, stage_id=stage_id, dataset=dataset_id, **source_kwargs)
            recorded = reconstruct_recorded_fdm_modes(params["recorded_modes"], tex_res, mode_stream,
                                                       phasor_convention=phasor)
            if mode_params.get("frame_id") not in (None, recorded.equilibrium_frame_id):
                raise ValueError("Selected frame_id must match the recorded equilibrium frame")
            if (mode_params.get("classifier_config") or {}).get("center_mode", "auto_core") == "auto_core":
                _, selected = _selected_track(tex_res, mode_params)
                if not any(s.frame_id == recorded.equilibrium_frame_id for s in selected):
                    raise ValueError("Selected track is absent in the recorded equilibrium frame")
                mode_params["frame_id"] = recorded.equilibrium_frame_id
            base["summary"]["recorded_modes"] = recorded.provenance
        classification = _classify_modes(mode_params, tex_res, phasor, cache_key, recorded=recorded,
                                         profile_output=base if recorded is not None else None)
        if classification is None and params.get("branch_tracking") is None:
            base["warnings"].append("insufficient_reference: complex spatial modes and equilibrium are required")
        else:
            base["mode_classification"] = classification
        # Retain the original direct tensor form as well as paired measured drives.
        if params.get("susceptibility_tensor") is not None:
            if params.get("driven_response") is not None:
                raise ValueError("Select susceptibility_tensor or driven_response, not both")
            mode_params["driven_response"] = {"frequencies_hz": params["frequencies_hz"],
                                               "susceptibility_tensor": params["susceptibility_tensor"]}
        base["summary"].update(_driven_mode_analysis(mode_params, classification, phasor))
        return _finish_job_payload(base)

    if op in ("thiele_fit", "bicoherence_3ms"):
        if op == "bicoherence_3ms" and params.get("driven_frc") is not None:
            frc_result = _driven_frc_analysis(params, tex_res)
            base["summary"]["floquet_overlay"] = frc_result.pop("floquet_provenance")
            base["summary"]["driven_frc"] = frc_result
        if op == "bicoherence_3ms" and params.get("core_energy_polarity") is not None and params["core_energy_polarity"] is not False:
            from .domain_diagnostics import core_energy_diagnostics
            core_tid, core_track = _selected_track(tex_res, params)
            core_energy_diagnostics(base, spec, params, tex_res, core_track, core_tid)
            base["summary"]["selected_track_id"] = core_tid
        if op == "bicoherence_3ms" and params.get("compute_bicoherence") is False and params.get("hilbert") is None:
            if params.get("driven_frc") is None and "core_energy_polarity" not in base["summary"]:
                raise ValueError("Select at least one of bicoherence, hilbert, driven_frc or core_energy_polarity")
            return _finish_job_payload(base)
        tid, track = _selected_track(tex_res, params)
        if any(s.time_s is None or s.unwrapped_m is None for s in track):
            raise ValueError("ERR_CODE:incomplete_track: physical positions and times required")
        ts = np.asarray([s.time_s for s in track], dtype=np.float64)
        xy = np.asarray([s.unwrapped_m for s in track], dtype=np.float64)
        if op == "thiele_fit":
            from fullmag.analysis.thiele import ThieleFitConfig, fit_thiele_trajectory
            from fullmag.analysis.nonlinear_spectroscopy import resample_to_uniform_grid, validate_uniform_time_axis
            fit_warnings = []
            try:
                validate_uniform_time_axis(ts)
            except ValueError:
                if not params.get("allow_resample", True):
                    raise
                resampled = resample_to_uniform_grid(ts, xy)
                ts, xy = resampled.timestamps_s, resampled.values
                fit_warnings.append("Trajectory resampled to uniform time grid for Thiele differentiation.")
            fit_cfg = ThieleFitConfig(**dict(params.get("fit_config") or {}))
            fit_inputs = dict(params.get("fit_inputs") or {})
            allowed = {"external_force_n", "spin_drift_velocity_m_s", "known_gyrocoupling_z",
                       "ms_a_per_m", "thickness_m", "q_top", "gamma_0"}
            if set(fit_inputs) - allowed:
                raise ValueError(f"Unknown Thiele fit inputs: {sorted(set(fit_inputs) - allowed)}")
            for key in ("external_force_n", "spin_drift_velocity_m_s"):
                if key in fit_inputs:
                    value = np.asarray(fit_inputs[key], dtype=float)
                    if value.shape not in ((2,), (len(track), 2)) or not np.all(np.isfinite(value)):
                        raise ValueError(f"{key} must be a finite vector or match the selected track")
                    if key == "external_force_n" and value.shape == (2,):
                        value = np.broadcast_to(value, (len(track), 2)).copy()
                    if value.ndim == 2 and fit_warnings:
                        raw_times = np.asarray([s.time_s for s in track], dtype=float)
                        value = np.column_stack([np.interp(ts, raw_times, value[:, j]) for j in range(2)])
                    fit_inputs[key] = value
            q_values = [s.q_local for s in track]
            if all(q is not None and math.isfinite(q) for q in q_values):
                q_trace = np.asarray(q_values, dtype=float)
                if fit_warnings:
                    q_trace = np.interp(ts, np.asarray([s.time_s for s in track], dtype=float), q_trace)
                fit_inputs["q_trace"] = q_trace
            else:
                fit_warnings.append("Topological charge is unavailable for part of the track.")
            if any(s.quality != "ok" for s in track):
                raise ValueError("Thiele fit requires an unambiguous, valid track segment")
            # Events without identity cannot safely be excluded. Events involving only
            # other tracks must not invalidate this track's fit.
            selected_events = []
            for event in tex_res.events:
                ids = set(event.before_ids) | set(event.after_ids)
                if ids and tid not in ids:
                    continue
                selected_events.append({"kind": event.kind,
                                        "t_begin_s": event.t_begin_s if event.t_begin_s is not None else float(ts[0]),
                                        "t_end_s": event.t_end_s if event.t_end_s is not None else float(ts[-1])})
            fit = fit_thiele_trajectory(ts, xy, config=fit_cfg, events=selected_events, **fit_inputs)
            from .transport import analyze_skyrmion_hall_angle_v1
            hall = _selected_hall(tex_res, track)
            hall_qualified = hall.reason_code is None and hall.angle_rad is not None
            ratio_values = {k: v for k, v in fit.identifiable_ratios.items() if math.isfinite(v)}
            error_values = {k: v for k, v in fit.std_errors.items() if math.isfinite(v)}
            if len(error_values) != len(fit.std_errors):
                fit_warnings.append("Some parameter standard errors are unavailable.")
            base["thiele_fit"] = {"schema_version": "thiele_fit.v1", "gyromagnetic_z": fit.gyromagnetic_z,
                "mass_kg": fit.mass_kg, "dissipation_tensor_2x2": fit.dissipation_tensor_2x2,
                "spring_tensor_2x2": fit.spring_tensor_2x2, "skyrmion_hall_angle_rad": hall.angle_rad if hall_qualified else None,
                "identifiable_ratios": ratio_values, "std_errors": error_values,
                "r_squared": fit.r_squared, "residual_rms_n": fit.residual_rms_n, "fit_regime": fit.fit_regime,
                "hall_angle_qualified": hall_qualified, "identifiable": fit.identifiable,
                "absolute_scale_identifiable": fit.absolute_scale_identifiable,
                "condition_number": fit.condition_number, "confidence_intervals_95": fit.confidence_intervals_95,
                "warnings": [*fit_warnings, *fit.warnings]}
        else:
            from fullmag.analysis.nonlinear_spectroscopy import BicoherenceConfig, compute_three_magnon_bicoherence
            axis = params.get("coordinate", "x")
            if axis not in ("x", "y"):
                raise ValueError("coordinate must be x or y")
            recorded_3ms = recorded_readout = None
            if params.get("recorded_3ms") is not None and params.get("recorded_readout") is not None:
                raise ValueError("recorded_3ms and recorded_readout cannot be combined")
            recorded_kind = next((k for k in ("recorded_3ms", "recorded_readout")
                                  if params.get(k) is not None), None)
            if recorded_kind is not None:
                if params.get("compute_bicoherence") is False:
                    raise ValueError(f"{recorded_kind} requires bicoherence analysis")
                forbidden = ("signal", "drive_signal", "drive_evidence", "drive_frequencies_hz",
                             "mode_evidence", "mode_m_by_frequency_hz", "axisymmetric_symmetry_verified")
                if any(params.get(k) is not None for k in forbidden):
                    raise ValueError(f"{recorded_kind} cannot be combined with caller-supplied evidence")
                if not isinstance(src_input, Path):
                    raise ValueError(f"ERR_CODE:{recorded_kind}_unavailable: a native Zarr history is required")
                from .recorded_3ms import recorded_3ms_evidence, recorded_readout_evidence
                stream = open_texture_source(src_input, stage_id=stage_id, dataset=dataset_id, **source_kwargs)
                if recorded_kind == "recorded_3ms":
                    recorded_3ms = recorded_3ms_evidence(params[recorded_kind], tex_res, stream, track)
                else:
                    recorded_readout = recorded_readout_evidence(params[recorded_kind], tex_res, stream, track)
            recorded = recorded_3ms if recorded_3ms is not None else recorded_readout
            signal_kind = (recorded_kind if recorded_kind is not None else
                           "supplied_signal" if params.get("signal") is not None else f"track_{axis}")
            supplied = params.get("signal")
            signal = (recorded.signal if recorded is not None else np.asarray(
                supplied if supplied is not None else xy[:, 0 if axis == "x" else 1], dtype=np.float64))
            if signal.shape != ts.shape:
                raise ValueError("signal must match selected track times")
            drive = recorded.drive if recorded is not None else params.get("drive_signal")
            if drive is not None:
                drive = np.asarray(drive, dtype=np.float64)
                if drive.shape != ts.shape:
                    raise ValueError("drive_signal must match selected track times")
            if params.get("compute_bicoherence") is not False:
                overlap = float(params.get("overlap_fraction", 0.5))
                if not math.isfinite(overlap) or not 0 <= overlap <= 0.75:
                    raise ValueError("overlap_fraction must lie in [0, 0.75]")
                segment = params.get("segment_samples", 32)
                if isinstance(segment, bool) or not isinstance(segment, int) or segment < 32:
                    raise ValueError("segment_samples must be an integer >= 32")
                minimum = segment + 3 * max(1, round(segment * (1 - overlap)))
                if len(ts) < minimum:
                    raise ValueError(f"ERR_CODE:insufficient_sampling: 3MS requires at least {minimum} samples")
            bic_warnings = []
            from fullmag.analysis.nonlinear_spectroscopy import resample_to_uniform_grid, validate_uniform_time_axis
            try:
                validate_uniform_time_axis(ts)
            except ValueError:
                if params.get("mode_evidence") is not None or recorded is not None:
                    raise ValueError("Spatial mode evidence requires the original uniform time axis")
                if not params.get("allow_resample", True):
                    raise
                values = np.column_stack((signal, drive)) if drive is not None else signal
                resampled = resample_to_uniform_grid(ts, values)
                ts = resampled.timestamps_s
                if drive is not None:
                    signal, drive = resampled.values[:, 0], resampled.values[:, 1]
                else:
                    signal = resampled.values
                bic_warnings.append("Signal resampled to uniform time grid; bandwidth is limited by the largest source gap.")
            base["warnings"].extend(bic_warnings)
            hilbert_result = _hilbert_analysis(params, ts, signal)
            if hilbert_result is not None:
                base["summary"]["hilbert"] = hilbert_result
            if params.get("compute_bicoherence") is False:
                base["summary"]["selected_track_id"] = tid
                return _finish_job_payload(base)
            mode_map = params.get("mode_m_by_frequency_hz")
            if mode_map is not None:
                mode_map = {float(k): int(v) for k, v in mode_map.items()}
            cfg_b = {k: params[k] for k in ("segment_samples", "overlap_fraction", "surrogate_trials", "window", "rng_seed") if k in params}
            if "segment_samples" not in cfg_b:
                overlap = float(cfg_b.get("overlap_fraction", 0.5))
                max_seg = int(len(ts) / (1 + 3 * (1 - overlap)))
                cfg_b["segment_samples"] = min(256, max_seg - max_seg % 2)
            cfg_b["min_segments"] = 4
            if cfg_b["segment_samples"] < 32:
                raise ValueError("ERR_CODE:insufficient_sampling: 3MS requires at least four Welch segments of >= 32 samples")
            bic = compute_three_magnon_bicoherence(ts, signal, config=BicoherenceConfig(**cfg_b),
                drive_signal=drive, drive_frequencies_hz=params.get("drive_frequencies_hz"),
                mode_m_by_frequency_hz=mode_map,
                axisymmetric_symmetry_verified=(True if recorded_3ms is not None else
                                                params.get("axisymmetric_symmetry_verified", False)),
                mode_evidence=(recorded_3ms.modes if recorded_3ms is not None else params.get("mode_evidence")),
                drive_evidence=(recorded.drive_evidence if recorded is not None else params.get("drive_evidence")))
            # A sampled mask and reference field cannot establish Hamiltonian
            # symmetry. Keep even source-bound screens conditional.
            evidence = dict(bic.provenance)
            evidence["signal_kind"] = signal_kind
            evidence["source_binding_verified"] = recorded is not None
            evidence["operator_drive_screen_passed"] = evidence["drive_qualified"]
            if recorded is not None:
                evidence["recorded_source"] = recorded.provenance
            if recorded_3ms is not None:
                evidence["sampled_axisymmetry_screen_passed"] = True
            evidence["axisymmetric_symmetry_verified"] = False
            if recorded is None:
                evidence["drive_qualified"] = False
            evidence["candidate_qualifications"] = [
                {**q, "conditional_criteria_satisfied": q["confirmed_3ms"],
                 "confirmed_3ms": False,
                 "spatial_rule_satisfied": None if recorded is not None else q["spatial_rule_satisfied"],
                 "drive_qualified": q["drive_qualified"] if recorded is not None else False}
                for q in evidence["candidate_qualifications"]
            ]
            if any(c.confirmed_3ms for c in bic.detected_channels):
                bic_warnings.append("Physical symmetry is not independently verified; 3MS remains a conditional candidate.")
            base["summary"]["bicoherence_evidence"] = evidence
            nf = len(bic.f_axis_hz)
            base["raw_blocks"].extend([
                {"block_id": "bicoherence_f_axis_hz", "kind": "frequency_axis_hz", "units": "Hz",
                 "shape": [nf], "values": bic.f_axis_hz.tolist()},
                {"block_id": "bicoherence_sq_matrix", "kind": "bicoherence_sq", "units": "1",
                 "shape": [nf, nf], "values": bic.bicoherence_sq.ravel().tolist()},
            ])
            base["bicoherence_3ms"] = {"schema_version": "bicoherence_3ms.v1", "frequency_count": nf,
                "f_min_hz": bic.f_axis_hz[0], "f_max_hz": bic.f_axis_hz[-1],
                "f_axis_block_id": "bicoherence_f_axis_hz", "bicoherence_sq_block_id": "bicoherence_sq_matrix",
                "segment_count": bic.segment_count, "significance_threshold_95": bic.significance_threshold_95,
                "detected_channels": [{"f_pump_hz": c.f_pump_hz, "f_1_hz": c.f_1_hz, "f_2_hz": c.f_2_hz,
                    "b2_peak": c.b2_peak, "m_pump": c.m_pump, "m_1": c.m_1, "m_2": c.m_2,
                    "selection_rule_residual_hz": c.selection_rule_residual_hz,
                     "angular_momentum_conserved": c.angular_momentum_conserved,
                    "channel_kind": "phase_coupled_candidate" if c.confirmed_3ms else c.channel_kind,
                    "confirmed_3ms": False} for c in bic.detected_channels], "warnings": bic_warnings}
        base["summary"]["selected_track_id"] = tid
        return _finish_job_payload(base)
    raise AssertionError(f"Unhandled operation {op}")


def run_texture_worker_stdio(
    stdin: BinaryIO | None = None,
    stdout: BinaryIO | None = None,
) -> int:
    """Run persistent JSON-header + binary-frame worker loop over ``stdin`` / ``stdout``."""
    in_buf: BinaryIO = stdin if stdin is not None else sys.stdin.buffer
    out_buf: BinaryIO = stdout if stdout is not None else sys.stdout.buffer

    active_source: TextureSourceV1 | None = None
    active_support: TextureSupportV1 | None = None
    active_config: TextureConfigV1 | None = None
    active_tracker: TextureTracker | None = None
    active_state: TextureTrackerState | None = None

    while True:
        raw_line = in_buf.readline()
        if not raw_line:
            return 0
        stripped = raw_line.strip()
        if not stripped:
            continue

        try:
            header = json.loads(stripped.decode("utf-8"))
            if not isinstance(header, Mapping):
                raise ValueError("Request header must be a JSON object")
            payload_bytes = int(header.get("payload_bytes") or 0)
            if payload_bytes < 0:
                raise ValueError("payload_bytes must be non-negative")
            raw_payload = _read_exact_bytes(in_buf, payload_bytes) if payload_bytes > 0 else b""
            expected_sha = header.get("payload_sha256")
            if expected_sha is not None:
                actual_sha = hashlib.sha256(raw_payload).hexdigest()
                if actual_sha != str(expected_sha):
                    raise ValueError(
                        f"Binary payload SHA-256 mismatch (expected {expected_sha}, got {actual_sha})"
                    )
        except EOFError as exc:
            _write_response(
                out_buf,
                {"ok": False, "error_code": "unexpected_eof", "message": str(exc)},
            )
            return 2
        except Exception as exc:
            _write_response(
                out_buf,
                {"ok": False, "error_code": "protocol_error", "message": str(exc)},
            )
            continue

        op = header.get("op")
        try:
            if op == "ping":
                _write_response(
                    out_buf,
                    {"ok": True, "op": "pong", "schema": WORKER_SCHEMA_V1},
                )
                continue

            if op == "shutdown":
                _write_response(out_buf, {"ok": True, "op": "shutdown"})
                return 0

            if op == "init":
                active_config = TextureConfigV1.from_dict(header.get("config"))
                raw_src = header.get("source") or {"source_id": "src_live_worker", "source_kind": "live_session"}
                active_source = TextureSourceV1.from_dict(raw_src)
                raw_sup = dict(header.get("support") or {"support_id": "sup_live_worker"})
                if raw_payload and header.get("payload_kind") == "active_mask_u8":
                    mask_shape = tuple(int(x) for x in header["mask_shape"])
                    raw_sup["active_mask"] = (
                        np.frombuffer(raw_payload, dtype=np.uint8).reshape(mask_shape).astype(bool)
                    )
                active_support = TextureSupportV1.from_dict(raw_sup)
                ana_id = str(
                    header.get("analysis_id")
                    or deterministic_id(
                        "ana",
                        active_source.source_id,
                        active_support.support_id,
                        active_config.config_hash(),
                    )
                )
                active_tracker = TextureTracker(config=active_config, analysis_id=ana_id)
                if header.get("resume_state") is not None:
                    active_state = TextureTrackerState.from_dict(header["resume_state"])
                else:
                    active_state = active_tracker.initial_state(analysis_id=ana_id)

                _write_response(
                    out_buf,
                    {
                        "ok": True,
                        "op": "init",
                        "schema": WORKER_SCHEMA_V1,
                        "analysis_id": ana_id,
                        "requested_device": active_config.requested_device,
                        "resolved_device": active_config.resolved_device,
                        "ownership_epoch": active_source.ownership_epoch,
                    },
                )
                continue

            if op == "get_state":
                if active_state is None:
                    raise ValueError("Worker is not initialized; send 'init' first")
                _write_response(
                    out_buf,
                    {
                        "ok": True,
                        "op": "get_state",
                        "analysis_id": active_state.analysis_id,
                        "tracker_state": active_state.to_dict(),
                    },
                )
                continue

            if op == "step_frame":
                if (
                    active_tracker is None
                    or active_state is None
                    or active_support is None
                    or active_source is None
                ):
                    raise ValueError("Worker is not initialized; send 'init' before 'step_frame'")

                req_epoch = header.get("ownership_epoch")
                if (
                    active_source.ownership_epoch is not None
                    and req_epoch is not None
                    and int(req_epoch) != active_source.ownership_epoch
                ):
                    raise PermissionError(
                        f"Ownership epoch lost ({req_epoch} != {active_source.ownership_epoch}); refusing stale frame"
                    )
                req_ana = header.get("analysis_id")
                if req_ana is not None and str(req_ana) != active_state.analysis_id:
                    raise PermissionError(
                        f"analysis_id mismatch ({req_ana!r} != {active_state.analysis_id!r})"
                    )

                seq = int(header["sequence"])
                src_step = int(header["source_step"]) if header.get("source_step") is not None else seq
                src_time = float(header["source_time_s"]) if header.get("source_time_s") is not None else None
                t_kind = header.get("time_kind", "physical_s")
                f_quality = header.get("quality", "ok")
                f_codes = tuple(header.get("reason_codes") or ())
                energy_val = float(header["energy_J"]) if header.get("energy_J") is not None else None

                if payload_bytes == 0 and f_quality == "missing_frame":
                    mag_arr = None
                else:
                    dtype = np.dtype(str(header.get("dtype", "<f8")))
                    shape = tuple(int(x) for x in header["shape"])
                    expected_nbytes = int(np.prod(shape)) * dtype.itemsize
                    if len(raw_payload) != expected_nbytes:
                        raise ValueError(
                            f"Frame binary size {len(raw_payload)} does not match shape {shape} * {dtype} ({expected_nbytes} bytes)"
                        )
                    mag_arr = np.frombuffer(raw_payload, dtype=dtype).reshape(shape).astype(np.float64, copy=False)

                frm = TextureFrameV1.build(
                    sequence=seq,
                    magnetization=mag_arr,
                    support=active_support,
                    source_id=active_source.source_id,
                    source_step=src_step,
                    source_time_s=src_time,
                    time_kind=t_kind,
                    field_revision=header.get("field_revision"),
                    mesh_revision=header.get("mesh_revision"),
                    energy_J=energy_val,
                    quality=f_quality,
                    reason_codes=f_codes,
                )

                mode = header.get("mode", "track")
                if mode == "detect":
                    f_res = detect_textures(frm, config=active_config)
                    _write_response(
                        out_buf,
                        {
                            "ok": True,
                            "op": "step_frame",
                            "mode": "detect",
                            "frame_summary": f_res.to_summary_dict(),
                            "detections": [
                                d.to_dict(include_contours=bool(header.get("include_contours", False)))
                                for d in f_res.detections
                            ],
                        },
                    )
                    continue

                step_out = active_tracker.step(frm, active_state)
                active_state = step_out.next_state
                bin_out = (
                    _pack_binary_overlay_samples(step_out.tracks)
                    if bool(header.get("return_binary", False))
                    else b""
                )
                _write_response(
                    out_buf,
                    {
                        "ok": True,
                        "op": "step_frame",
                        "analysis_id": active_state.analysis_id,
                        "frame_summary": step_out.frame_result.to_summary_dict(),
                        "detections": [
                            d.to_dict(include_contours=bool(header.get("include_contours", False)))
                            for d in step_out.detections
                        ],
                        "tracks": [t.to_dict() for t in step_out.tracks],
                        "events": [e.to_dict() for e in step_out.events],
                        "binary_codec": "track_overlay_f64x8_le_v1" if bin_out else None,
                    },
                    binary_payload=bin_out,
                )
                continue

            if op == "run_job" or op in SUPPORTED_JOB_OPERATIONS:
                spec = dict(header)
                if op in SUPPORTED_JOB_OPERATIONS and "operation" not in spec and "job_kind" not in spec:
                    spec["operation"] = op
                job_res = execute_texture_analysis_job(spec)
                _write_response(out_buf, job_res)
                continue

            raise ValueError(f"Unknown worker operation: {op!r}")

        except PermissionError as exc:
            _write_response(
                out_buf,
                {"ok": False, "op": op, "error_code": "ownership_mismatch", "message": str(exc)},
            )
        except Exception as exc:
            _write_response(
                out_buf,
                {"ok": False, "op": op, "error_code": "execution_error", "message": str(exc)},
            )


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        prog="python -m fullmag.analysis.textures.worker",
        description="Persistent stdio worker or API v2 job runner for Magnetic Textures v1.",
    )
    parser.add_argument(
        "--stdio",
        action="store_true",
        help="Run persistent JSON-header + binary-frame worker loop over stdin/stdout (default).",
    )
    parser.add_argument(
        "--job-json",
        "--job-spec",
        dest="job_json",
        type=Path,
        default=None,
        help="Execute a single JSON job specification file.",
    )
    parser.add_argument(
        "--output-json",
        "--output",
        dest="output_json",
        type=Path,
        default=None,
        help="Optional output JSON file path when running with --job-json / --job-spec.",
    )
    args = parser.parse_args(argv)

    if args.job_json is not None:
        spec = json.loads(args.job_json.read_text(encoding="utf-8"))
        try:
            result = execute_texture_analysis_job(spec)
        except Exception as exc:
            msg = str(exc)
            sys.stderr.write(msg + "\n")
            return 3 if "ERR_CODE:assumed_time_forbidden" in msg else 2
        if args.output_json is not None:
            args.output_json.write_text(json.dumps(result, allow_nan=False), encoding="utf-8")
        else:
            print(json.dumps(result, allow_nan=False))
        return 0 if result.get("ok", True) else 2

    return run_texture_worker_stdio()


if __name__ == "__main__":
    raise SystemExit(main())
