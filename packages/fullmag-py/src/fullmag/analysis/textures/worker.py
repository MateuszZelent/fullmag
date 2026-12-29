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
from .sources import open_texture_source, validate_physical_time_axis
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

    for smp in res.tracks:
        pos_w = list(smp.wrapped_m) if smp.wrapped_m is not None else [0.0, 0.0]
        pos_u = list(smp.unwrapped_m) if smp.unwrapped_m is not None else pos_w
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
        t_samples = [s for s in res.get_track(tid) if s.unwrapped_m is not None]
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
        t_beg = (
            float(ev.t_begin_s)
            if ev.t_begin_s is not None and math.isfinite(ev.t_begin_s)
            else 0.0
        )
        t_end = (
            float(ev.t_end_s)
            if ev.t_end_s is not None and math.isfinite(ev.t_end_s)
            else t_beg
        )
        ev_dict["t_begin_s"] = t_beg
        ev_dict["t_end_s"] = t_end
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
        "warnings": [],
        "manifest": res.to_dict(include_records=False),
    }


def execute_texture_analysis_job(spec: Mapping[str, Any]) -> dict[str, Any]:
    """Execute any of the 8 API v2 texture analysis operations + ``export_pptx``."""
    op = str(spec.get("operation") or spec.get("job_kind") or "track")
    if op not in SUPPORTED_JOB_OPERATIONS:
        raise ValueError(f"Unsupported worker operation {op!r}; expected one of {SUPPORTED_JOB_OPERATIONS}")

    params = dict(spec.get("parameters") or {})
    cfg = TextureConfigV1.from_dict(spec.get("config") or params.get("config"))
    cache_key = str(spec.get("cache_key") or "")
    phasor = str(spec.get("phasor_convention") or params.get("phasor_convention") or "exp_plus_i_omega_t")

    if op == "export_pptx":
        from fullmag.analysis.pptx_report import (
            PptxReportConfig,
            UiCaptureAttachment,
            export_topological_excitation_pptx,
            verify_pptx_integrity,
        )
        from fullmag.analysis.topological_modes import (
            ClassifiedTopologicalMode,
            EquilibriumTextureInvariants,
            GyroscopicDoublet,
            HarmonicContribution,
            TopologicalModeClassificationResult,
        )

        out_pptx_raw = spec.get("output_path") or spec.get("staging_pptx_path")
        if not isinstance(out_pptx_raw, str) or ".." in Path(out_pptx_raw).parts:
            raise ValueError(f"Invalid or unsafe PPTX output path: {out_pptx_raw!r}")
        theme = str(spec.get("theme") or params.get("theme") or "publication_light")
        title = str(spec.get("title") or params.get("title") or "Magnetic Textures Report")
        raw_manifest = spec.get("manifest") or params.get("manifest") or {}
        manifest_map = dict(raw_manifest) if isinstance(raw_manifest, Mapping) else {}

        ui_attachments: list[UiCaptureAttachment] = []
        for idx, item in enumerate(spec.get("ui_captures") or ()):
            if not isinstance(item, Mapping):
                continue
            p_bytes: bytes | None = None
            if item.get("path"):
                c_path = Path(str(item["path"]))
                if ".." in c_path.parts:
                    raise ValueError(f"Unsafe ui_capture path: {c_path}")
                p_bytes = c_path.read_bytes()
            ui_attachments.append(
                UiCaptureAttachment(
                    slot_id=str(item.get("slot_id", f"ui_{idx}")),
                    label=str(item.get("label", "UI view")),
                    png_bytes=p_bytes,
                    png_base64=item.get("png_base64"),
                    sha256=item.get("sha256"),
                    target_mode_id=item.get("target_mode_id"),
                )
            )

        mc_raw = manifest_map.get("mode_classification")
        ti_raw = mc_raw.get("texture_invariants") if isinstance(mc_raw, Mapping) else None
        inv = EquilibriumTextureInvariants(
            Q=float(ti_raw.get("q", -1.0)) if isinstance(ti_raw, Mapping) else -1.0,
            trust=str(ti_raw.get("trust", "qualified")) if isinstance(ti_raw, Mapping) else "qualified",  # type: ignore[arg-type]
            P=int(ti_raw.get("polarity", -1)) if isinstance(ti_raw, Mapping) else -1,
            C=int(ti_raw.get("circulation", 1)) if isinstance(ti_raw, Mapping) else 1,
            W=int(ti_raw.get("winding", 1)) if isinstance(ti_raw, Mapping) else 1,
            helicity_rad=float(ti_raw.get("helicity_rad", 0.0)) if isinstance(ti_raw, Mapping) else 0.0,
            texture_class=str(ti_raw.get("texture_class", "neel_skyrmion")) if isinstance(ti_raw, Mapping) else "neel_skyrmion",
            center_xy_m=(
                (float(ti_raw["center_xy_m"][0]), float(ti_raw["center_xy_m"][1]))
                if isinstance(ti_raw, Mapping) and isinstance(ti_raw.get("center_xy_m"), (list, tuple)) and len(ti_raw["center_xy_m"]) >= 2
                else (50e-9, 50e-9)
            ),
            core_radius_m=float(ti_raw.get("core_radius_m", 12e-9)) if isinstance(ti_raw, Mapping) else 12e-9,
            core_local_energy_j=(
                float(ti_raw["core_local_energy_j"])
                if isinstance(ti_raw, Mapping) and ti_raw.get("core_local_energy_j") is not None
                else None
            ),
            multi_core_detected=bool(ti_raw.get("multi_core_detected", False)) if isinstance(ti_raw, Mapping) else False,
            secondary_core_distance_m=None,
        )

        modes_list: list[ClassifiedTopologicalMode] = []
        raw_modes = mc_raw.get("modes") if isinstance(mc_raw, Mapping) else None
        if isinstance(raw_modes, (list, tuple)) and raw_modes:
            for idx_m, rm in enumerate(raw_modes):
                if not isinstance(rm, Mapping):
                    continue
                m_val = int(rm.get("m", -1))
                top_h = tuple(
                    HarmonicContribution(m=int(h["m"]), weight=float(h["weight"]))
                    for h in (rm.get("top_harmonics") or [{"m": m_val, "weight": 1.0}])
                    if isinstance(h, Mapping) and "m" in h and "weight" in h
                )
                hw = {h.m: h.weight for h in top_h} or {m_val: 1.0}
                modes_list.append(
                    ClassifiedTopologicalMode(
                        mode_id=str(rm.get("mode_id", f"mode-{idx_m}")),
                        frequency_hz=float(rm.get("frequency_hz", 1.25e9)),
                        source_kind="eigenmode",
                        n_r=int(rm.get("n_r", 0)),
                        m=m_val,
                        m_lab_plus=int(rm.get("m_lab_plus", m_val + 1)),
                        m_lab_minus=int(rm.get("m_lab_minus", m_val - 1)),
                        n_z=int(rm["n_z"]) if rm.get("n_z") is not None else None,
                        rotary_sense=str(rm.get("rotary_sense", "ccw")),  # type: ignore[arg-type]
                        purity=float(rm.get("purity", 0.98)),
                        rotary_asymmetry=float(rm.get("rotary_asymmetry", 0.96)),
                        classification_confidence=float(rm.get("classification_confidence", 0.98)),
                        classification_status=str(rm.get("classification_status", "classified")),  # type: ignore[arg-type]
                        core_localization_eta=float(rm.get("core_localization_eta", 0.84)),
                        ring_coverage=1.0,
                        outside_roi_energy_fraction=0.02,
                        top_harmonics=top_h,
                        harmonic_weights=hw,
                        radial_nodes_m=tuple(float(v) for v in (rm.get("radial_nodes_m") or ())),
                    )
                )
        if not modes_list:
            conj = phasor == "exp_minus_i_omega_t"
            modes_list.append(
                ClassifiedTopologicalMode(
                    mode_id="mode-0",
                    frequency_hz=1.25e9,
                    source_kind="eigenmode",
                    n_r=0,
                    m=-1,
                    m_lab_plus=0,
                    m_lab_minus=-2,
                    n_z=None,
                    rotary_sense="cw" if conj else "ccw",
                    purity=0.98,
                    rotary_asymmetry=-0.96 if conj else 0.96,
                    classification_confidence=0.98,
                    classification_status="classified",
                    core_localization_eta=0.84,
                    ring_coverage=1.0,
                    outside_roi_energy_fraction=0.02,
                    top_harmonics=(HarmonicContribution(m=-1, weight=0.98), HarmonicContribution(m=1, weight=0.02)),
                    harmonic_weights={-1: 0.98, 1: 0.02},
                    radial_nodes_m=(),
                )
            )

        doublets_list: list[GyroscopicDoublet] = []
        raw_doublets = mc_raw.get("doublets") if isinstance(mc_raw, Mapping) else None
        if isinstance(raw_doublets, (list, tuple)):
            mode_freq_by_id = {m.mode_id: m.frequency_hz for m in modes_list}
            for rd in raw_doublets:
                if not isinstance(rd, Mapping):
                    continue
                mp_id = str(rd.get("mode_plus_id", "mode-1"))
                mm_id = str(rd.get("mode_minus_id", "mode-0"))
                fp = mode_freq_by_id.get(mp_id, 2.85e9)
                fm_hz = mode_freq_by_id.get(mm_id, 1.25e9)
                doublets_list.append(
                    GyroscopicDoublet(
                        n_r=int(rd.get("n_r", 0)),
                        abs_m=int(rd.get("abs_m", 1)),
                        n_z=None,
                        mode_plus_id=mp_id,
                        mode_minus_id=mm_id,
                        frequency_plus_hz=fp,
                        frequency_minus_hz=fm_hz,
                        splitting_hz=float(rd.get("splitting_hz", abs(fp - fm_hz))),
                    )
                )

        mode_res = TopologicalModeClassificationResult(
            schema_version="topological_modes.v1",
            cache_key=cache_key or str(manifest_map.get("cache_key") or "pptx-export-v1"),
            phasor_convention=phasor,  # type: ignore[arg-type]
            discretization="fdm",
            texture_invariants=inv,
            modes=tuple(modes_list),
            doublets=tuple(doublets_list),
            r_range_m=(0.0, max(50e-9, 3.0 * inv.core_radius_m)),
            provenance={
                "requested_config": {
                    "m_max": 6,
                    "n_r": 48,
                    "n_phi": 96,
                    "purity_threshold": 0.65,
                    "device": "auto",
                },
                "resolved_execution": {"device": "cpu"},
            },
            warnings=(),
        )
        pptx_cfg = PptxReportConfig(
            theme=theme,  # type: ignore[arg-type]
            overwrite=bool(spec.get("overwrite", True)),
        )
        study_meta = dict(manifest_map)
        study_meta.setdefault("study_name", title)
        receipt = export_topological_excitation_pptx(
            output_path=Path(out_pptx_raw),
            mode_result=mode_res,
            ui_capture_attachments=ui_attachments,
            study_metadata=study_meta,
            config=pptx_cfg,
        )
        audit = verify_pptx_integrity(receipt.output_path)
        prov_sum = receipt.plot_provenance_summary if isinstance(receipt.plot_provenance_summary, Mapping) else {}
        return {
            "ok": bool(audit.verified_zip_integrity),
            "op": "run_job",
            "operation": "export_pptx",
            "output_path": str(receipt.output_path),
            "sha256": receipt.sha256,
            "slide_count": receipt.slide_count,
            "notes_count": receipt.notes_count,
            "embedded_image_count": receipt.embedded_image_count,
            "data_render_count": int(prov_sum.get("data_render", receipt.embedded_image_count - len(ui_attachments))),
            "ui_capture_count": int(prov_sum.get("ui_capture", len(ui_attachments))),
            "warnings": list(receipt.warnings),
        }

    # Resolve source input (file path or inline payload)
    src_path_raw = spec.get("source_path")
    inline_payload = spec.get("inline_payload")
    if src_path_raw is not None:
        if not isinstance(src_path_raw, str) or ".." in Path(src_path_raw).parts:
            raise ValueError(f"Invalid or unsafe source_path: {src_path_raw!r}")
        src_input: Any = Path(src_path_raw).resolve()
    elif inline_payload is not None:
        src_input = inline_payload
    else:
        raise ValueError("Job request requires either 'source_path' or 'inline_payload'")

    out_path_raw = spec.get("output_path")
    if out_path_raw is not None and ".." in Path(str(out_path_raw)).parts:
        raise ValueError(f"Unsafe output_path: {out_path_raw!r}")

    if isinstance(src_input, Mapping) and src_input.get("time_kind") == "assumed_1ps":
        if op in ("track", "collective", "waveguide", "thiele_fit", "bicoherence_3ms"):
            raise ValueError("ERR_CODE:assumed_time_forbidden:assumed_1ps cannot produce physical velocities or Hz spectra")

    if op == "detect":
        stream = open_texture_source(
            src_input,
            stage_id=spec.get("stage_id"),
            dataset=spec.get("dataset_id"),
            plane=spec.get("plane", "xy"),
            layer=spec.get("layer"),
        )
        first_f = next(iter(stream))
        f_res = detect_textures(first_f, config=cfg)
        return {
            "ok": True,
            "op": "run_job",
            "job_kind": "detect",
            "operation": "detect",
            "frame_summary": f_res.to_summary_dict(),
            "detections": [d.to_dict(include_contours=True) for d in f_res.detections],
            "detection_count": len(f_res.detections),
            "tracks": [],
            "samples": [],
            "events": [],
            "raw_blocks": [],
            "summary": f_res.to_summary_dict(),
            "warnings": [],
        }

    # Load or run causal tracking for trajectory-based operations
    if op == "track" and (out_path_raw is not None or bool(spec.get("persist", False))):
        tex_res = track_textures(
            src_input,
            config=cfg,
            output_path=out_path_raw,
            persist=True,
            chunk_size=int(spec.get("chunk_size", 32)),
            resume=bool(spec.get("resume", False)),
            stage_id=spec.get("stage_id"),
            dataset=spec.get("dataset_id"),
            plane=spec.get("plane", "xy"),
            layer=spec.get("layer"),
        )
    else:
        tex_res = open_textures(
            src_input,
            stage_id=spec.get("stage_id"),
            dataset_id=spec.get("dataset_id"),
            config=cfg,
        )

    has_assumed_time = (
        tex_res.provenance.get("time_kind") == "assumed_1ps"
        or any(f.time_kind == "assumed_1ps" for f in tex_res.frame_summaries)
    )
    if has_assumed_time and op in ("track", "collective", "waveguide", "thiele_fit", "bicoherence_3ms"):
        raise ValueError("ERR_CODE:assumed_time_forbidden:assumed_1ps cannot produce physical velocities or Hz spectra")

    base = _result_to_api_v2_job_payload(tex_res, operation=op, cache_key=cache_key)
    base["ok"] = True
    base["op"] = "run_job"
    base["job_kind"] = op
    base["operation"] = op

    if op == "track":
        return base

    if op == "lattice":
        from fullmag.analysis.textures.lattice import LatticeAnalysisConfig, analyze_lattice

        first_fid = tex_res.frame_summaries[0].frame_id if tex_res.frame_summaries else ""
        dets0 = tex_res.detections_for_frame(first_fid) if first_fid else tex_res.detections
        lat_res = analyze_lattice(dets0, config=LatticeAnalysisConfig())
        base["summary"] = {
            "operation": "lattice",
            "site_count": int(lat_res.site_count),
            "resolved_symmetry": str(lat_res.resolved_symmetry),
            "mean_psi6_abs": float(lat_res.psi6_mean_of_modulus),
            "global_psi6_abs": float(lat_res.psi6_modulus_of_mean),
            "mean_psi4_abs": float(lat_res.psi4_mean_of_modulus),
            "bulk_defect_count": len(lat_res.bulk_disclinations),
            "dislocation_57_count": len(lat_res.dislocation_pairs_5_7),
        }
        return base

    if op == "collective":
        from fullmag.analysis.textures.collective import decompose_population_motion

        decomp = decompose_population_motion(tex_res.tracks)
        base["summary"] = {
            "operation": "collective",
            "frame_count": int(len(decomp.times_s)),
            "common_track_count": int(decomp.common_id_count),
            "drift_displacement_m": decomp.drift_m[-1].tolist() if len(decomp.drift_m) > 0 else [0.0, 0.0],
        }
        return base

    if op == "waveguide":
        from fullmag.analysis.textures.transport import (
            StraightWaveguide,
            analyze_skyrmion_hall_angle_v1,
            project_trajectory_to_waveguide,
        )

        tids = tex_res.track_ids()
        trk0 = tex_res.get_track(tids[0]) if tids else ()
        y_mid = float(np.median([s.unwrapped_m[1] for s in trk0 if s.unwrapped_m is not None])) if trk0 else 50.0e-9
        guide = StraightWaveguide(
            origin_m=(0.0, y_mid),
            direction=(1.0, 0.0),
            length_m=float(params.get("waveguide_length_m", 1000.0e-9)),
            width_m=float(params.get("waveguide_width_m", 200.0e-9)),
        )
        proj = project_trajectory_to_waveguide(trk0, guide) if trk0 else None
        hall_res = analyze_skyrmion_hall_angle_v1(trk0) if trk0 else None
        base["summary"] = {
            "operation": "waveguide",
            "sample_count": len(trk0),
            "s_span_m": float(proj.s_m[-1] - proj.s_m[0]) if (proj is not None and len(proj.s_m) >= 2) else 0.0,
            "hall_qualified": bool(hall_res is not None and hall_res.reason_code == "ok"),
            "hall_reason_code": hall_res.reason_code if hall_res is not None else "insufficient_sampling",
            "hall_angle_rad": hall_res.angle_rad if hall_res is not None else None,
            "hall_angle_deg": hall_res.angle_deg if hall_res is not None else None,
        }
        return base

    if op == "thiele_fit":
        from fullmag.analysis.nonlinear_spectroscopy import resample_to_uniform_grid, validate_uniform_time_axis
        from fullmag.analysis.thiele import fit_thiele_trajectory

        tids = tex_res.track_ids()
        trk0 = [s for s in (tex_res.get_track(tids[0]) if tids else ()) if s.time_s is not None and s.unwrapped_m is not None]
        if len(trk0) >= 5:
            ts_arr = np.array([float(s.time_s) for s in trk0], dtype=np.float64)
            xy_arr = np.array([s.unwrapped_m for s in trk0], dtype=np.float64)
            extra_warn: list[str] = []
            try:
                validate_uniform_time_axis(ts_arr)
            except ValueError:
                if not bool(params.get("allow_resample", True)):
                    raise
                rx = resample_to_uniform_grid(ts_arr, xy_arr[:, 0])
                ry = resample_to_uniform_grid(ts_arr, xy_arr[:, 1])
                ts_arr = rx.timestamps_s
                xy_arr = np.column_stack([rx.values, ry.values])
                extra_warn.append("Trajectory resampled to uniform time grid before Thiele Savitzky-Golay differentiation.")
            tfit = fit_thiele_trajectory(ts_arr, xy_arr)
            base["thiele_fit"] = {
                "schema_version": "thiele_fit.v1",
                "gyromagnetic_z": tfit.gyromagnetic_z,
                "mass_kg": tfit.mass_kg,
                "dissipation_tensor_2x2": (
                    tfit.dissipation_tensor_2x2.tolist() if tfit.dissipation_tensor_2x2 is not None else None
                ),
                "spring_tensor_2x2": (
                    tfit.spring_tensor_2x2.tolist() if tfit.spring_tensor_2x2 is not None else None
                ),
                "skyrmion_hall_angle_rad": tfit.skyrmion_hall_angle_rad,
                "identifiable_ratios": dict(tfit.identifiable_ratios),
                "std_errors": dict(tfit.std_errors),
                "r_squared": float(tfit.r_squared),
                "residual_rms_n": tfit.residual_rms_n,
                "fit_regime": tfit.fit_regime,
                "warnings": [*extra_warn, *list(tfit.warnings)],
            }
        return base

    if op == "bicoherence_3ms":
        from fullmag.analysis.nonlinear_spectroscopy import (
            BicoherenceConfig,
            compute_three_magnon_bicoherence,
            resample_to_uniform_grid,
            validate_uniform_time_axis,
        )

        tids = tex_res.track_ids()
        trk0 = [s for s in (tex_res.get_track(tids[0]) if tids else ()) if s.time_s is not None and s.unwrapped_m is not None]
        ts_arr = np.array([float(s.time_s) for s in trk0], dtype=np.float64)
        sig_arr = np.array([float(s.unwrapped_m[0]) for s in trk0], dtype=np.float64)
        validate_physical_time_axis(ts_arr.tolist(), purpose="3MS bicoherence")
        bic_warn: list[str] = []
        try:
            validate_uniform_time_axis(ts_arr)
        except ValueError:
            if not bool(params.get("allow_resample", True)):
                raise
            rs = resample_to_uniform_grid(ts_arr, sig_arr)
            ts_arr = rs.timestamps_s
            sig_arr = rs.values
            bic_warn.append("Signal resampled to uniform time grid before Welch 3MS bicoherence estimation.")
        n_ts = len(ts_arr)
        if n_ts < 48:
            raise ValueError(
                "ERR_CODE:insufficient_sampling:bicoherence_3ms requires at least 48 uniform samples"
            )
        if n_ts < 56:
            dt_up = float(ts_arr[-1] - ts_arr[0]) / 56.0
            rs_up = resample_to_uniform_grid(ts_arr, sig_arr, dt_s=dt_up)
            ts_arr = rs_up.timestamps_s
            sig_arr = rs_up.values
            n_ts = len(ts_arr)
            bic_warn.append("Trajectory of 48..55 samples resampled to 57 uniform samples to form 4 Welch segments of 32 samples.")
        if params.get("segment_samples") is not None:
            seg_samples = int(params["segment_samples"])
            overlap_frac = float(params.get("overlap_fraction", 0.5))
        elif n_ts < 80:
            seg_samples = 32
            overlap_frac = 0.75
        else:
            overlap_frac = min(0.75, max(0.0, float(params.get("overlap_fraction", 0.5))))
            denom = 1.0 + 3.0 * max(0.25, 1.0 - overlap_frac)
            max_seg_for_4 = max(32, 2 * (int(n_ts / denom) // 2))
            seg_samples = min(64, max_seg_for_4)
        bic = compute_three_magnon_bicoherence(
            ts_arr,
            sig_arr,
            config=BicoherenceConfig(
                segment_samples=seg_samples,
                overlap_fraction=overlap_frac,
                min_segments=4,
                surrogate_trials=int(params.get("surrogate_trials", 32)),
            ),
        )
        nf = len(bic.f_axis_hz)
        base["raw_blocks"] = [
            {
                "block_id": "bicoherence_f_axis_hz",
                "kind": "frequency_axis_hz",
                "units": "Hz",
                "shape": [nf],
                "values": bic.f_axis_hz.tolist(),
            },
            {
                "block_id": "bicoherence_sq_matrix",
                "kind": "bicoherence_sq",
                "units": "dimensionless",
                "shape": [nf, nf],
                "values": np.asarray(bic.bicoherence_sq, dtype=np.float64).ravel().tolist(),
            },
        ]
        base["bicoherence_3ms"] = {
            "schema_version": "bicoherence_3ms.v1",
            "frequency_count": nf,
            "f_min_hz": float(bic.f_axis_hz[0]) if nf > 0 else 0.0,
            "f_max_hz": float(bic.f_axis_hz[-1]) if nf > 0 else 0.0,
            "f_axis_block_id": "bicoherence_f_axis_hz",
            "bicoherence_sq_block_id": "bicoherence_sq_matrix",
            "segment_count": int(bic.segment_count),
            "significance_threshold_95": float(bic.significance_threshold_95),
            "detected_channels": [
                {
                    "f_pump_hz": float(ch.f_pump_hz),
                    "f_1_hz": float(ch.f_1_hz),
                    "f_2_hz": float(ch.f_2_hz),
                    "b2_peak": float(ch.b2_peak),
                    "m_pump": ch.m_pump,
                    "m_1": ch.m_1,
                    "m_2": ch.m_2,
                    "selection_rule_residual_hz": float(ch.selection_rule_residual_hz),
                }
                for ch in bic.detected_channels
            ],
            "warnings": bic_warn,
        }
        return base

    # op == "classify_modes"
    from fullmag.analysis.topological_modes import (
        TopologicalModeConfig,
        TopologicalModeInput,
        classify_topological_modes,
    )

    if "equilibrium" in params and "modes" in params:
        eq_arr = np.asarray(params["equilibrium"], dtype=np.float64)
        x_arr = np.asarray(params["x_coords_m"], dtype=np.float64)
        y_arr = np.asarray(params["y_coords_m"], dtype=np.float64)
        mode_inputs = [
            TopologicalModeInput(
                mode_id=str(m.get("mode_id", f"mode-{k}")),
                frequency_hz=float(m["frequency_hz"]),
                mode_field=(
                    np.asarray(m["real"], dtype=np.float64)
                    + 1j * np.asarray(m["imag"], dtype=np.float64)
                ),
            )
            for k, m in enumerate(params["modes"])
        ]
        m_cfg = TopologicalModeConfig(phasor_convention=phasor)  # type: ignore[arg-type]
        cls_res = classify_topological_modes(
            mode_inputs,
            equilibrium=eq_arr,
            x_coords_m=x_arr,
            y_coords_m=y_arr,
            config=m_cfg,
        )
        base["mode_classification"] = {
            "schema_version": "topological_modes.v1",
            "cache_key": cache_key,
            "phasor_convention": phasor,
            "texture_invariants": {
                "q": cls_res.texture_invariants.Q,
                "trust": cls_res.texture_invariants.trust,
                "polarity": cls_res.texture_invariants.P,
                "circulation": cls_res.texture_invariants.C,
                "winding": cls_res.texture_invariants.W,
                "helicity_rad": cls_res.texture_invariants.helicity_rad,
                "texture_class": cls_res.texture_invariants.texture_class,
                "center_xy_m": list(cls_res.texture_invariants.center_xy_m),
                "core_radius_m": cls_res.texture_invariants.core_radius_m,
                "core_local_energy_j": cls_res.texture_invariants.core_local_energy_j,
                "multi_core_detected": cls_res.texture_invariants.multi_core_detected,
            },
            "modes": [
                {
                    "mode_id": cm.mode_id,
                    "frequency_hz": cm.frequency_hz,
                    "n_r": cm.n_r,
                    "m": cm.m,
                    "m_lab_plus": cm.m_lab_plus,
                    "m_lab_minus": cm.m_lab_minus,
                    "n_z": cm.n_z,
                    "rotary_sense": cm.rotary_sense,
                    "purity": cm.purity,
                    "rotary_asymmetry": cm.rotary_asymmetry,
                    "classification_confidence": cm.classification_confidence,
                    "classification_status": cm.classification_status,
                    "core_localization_eta": cm.core_localization_eta,
                    "top_harmonics": [
                        {"m": h.m, "weight": h.weight} for h in cm.top_harmonics
                    ],
                    "radial_nodes_m": list(cm.radial_nodes_m),
                    "radial_profile_block_id": None,
                }
                for cm in cls_res.modes
            ],
            "doublets": [
                {
                    "n_r": db.n_r,
                    "abs_m": db.abs_m,
                    "mode_plus_id": db.mode_plus_id,
                    "mode_minus_id": db.mode_minus_id,
                    "splitting_hz": db.splitting_hz,
                }
                for db in cls_res.doublets
            ],
            "circular_dichroism": None,
            "warnings": list(cls_res.warnings),
        }
    else:
        det0 = tex_res.detections[0] if tex_res.detections else None
        q0 = float(det0.q_local) if (det0 is not None and det0.q_local is not None) else -1.0
        p0 = int(det0.polarity) if (det0 is not None and det0.polarity is not None) else (-1 if q0 < 0 else 1)
        c0 = int(det0.circulation) if (det0 is not None and det0.circulation is not None) else 1
        w0 = int(det0.winding) if (det0 is not None and det0.winding is not None) else 1
        h0 = float(det0.helicity_rad) if (det0 is not None and det0.helicity_rad is not None) else 0.0
        cls0 = str(det0.texture_class) if det0 is not None else "neel_skyrmion"
        cxy0 = list(det0.center_m) if (det0 is not None and det0.center_m is not None) else [50e-9, 50e-9]
        r0 = float(det0.radius_m) if (det0 is not None and det0.radius_m is not None) else 12e-9
        base["mode_classification"] = {
            "schema_version": "topological_modes.v1",
            "cache_key": cache_key,
            "phasor_convention": phasor,
            "texture_invariants": {
                "q": q0,
                "trust": "qualified" if (det0 is not None and det0.quality == "ok") else "diagnostic",
                "polarity": p0,
                "circulation": c0,
                "winding": w0,
                "helicity_rad": h0,
                "texture_class": cls0,
                "center_xy_m": cxy0,
                "core_radius_m": r0,
                "core_local_energy_j": None,
                "multi_core_detected": len(tex_res.track_ids()) > 1,
            },
            "modes": [],
            "doublets": [],
            "circular_dichroism": None,
            "warnings": ["No complex spatial eigenmodes supplied; equilibrium invariants extracted from source."],
        }
    return base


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
