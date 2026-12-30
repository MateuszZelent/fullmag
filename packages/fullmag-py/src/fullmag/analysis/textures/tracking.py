"""Causal multi-object magnetic texture tracker with velocity gating, Murty ambiguity margin, PBC unwrapping, and event journal."""

from __future__ import annotations

from collections import deque
from dataclasses import dataclass, field, replace
import math
from typing import Any, Mapping, Sequence

import numpy as np

from .detectors import _detect_textures, _FdmGeometryCache
from .events import (
    classify_unmatched_appearances,
    distance_to_material_edge_m,
    distance_to_roi_edge_m,
    make_texture_event,
)
from .models import (
    QualityCode,
    TextureClass,
    TextureConfigV1,
    TextureDetectionV1,
    TextureEventV1,
    TextureFrameResultV1,
    TextureFrameV1,
    TextureSupportV1,
    TextureTrackSampleV1,
    deterministic_id,
    merge_reason_codes,
    primary_quality,
)
from .periodic import PeriodicDisplacementResult, PeriodicDomain2D


def _require_scipy_linear_sum_assignment() -> Any:
    try:
        from scipy.optimize import linear_sum_assignment
    except ModuleNotFoundError as exc:
        raise ModuleNotFoundError(
            "Multi-object magnetic texture tracking requires SciPy; "
            "install optional dependency group 'fullmag[textures]' (scipy>=1.10,<2)."
        ) from exc
    if linear_sum_assignment is None:
        raise ModuleNotFoundError(
            "Multi-object magnetic texture tracking requires scipy.optimize.linear_sum_assignment."
        )
    return linear_sum_assignment


@dataclass(frozen=True)
class ActiveTrackRecord:
    """Serializable per-track state maintained causally between frames."""

    track_id: str
    segment_id: str
    segment_index: int
    object_id: str
    texture_class: TextureClass
    last_sequence: int
    last_time_s: float | None
    last_sample_id: str
    last_detection_id: str
    last_wrapped_m: tuple[float, float]
    last_unwrapped_m: tuple[float, float]
    image_shift: tuple[int, int]
    last_velocity_m_s: tuple[float, float] | None
    last_q_local: float | None
    last_polarity: int | None
    last_winding: int | None
    last_circulation: int | None
    last_helicity_rad: float | None
    last_radius_m: float | None
    last_area_m2: float | None
    last_reason_codes: tuple[QualityCode, ...] = ()
    missed_frames: int = 0

    def to_dict(self) -> dict[str, Any]:
        return {
            "track_id": self.track_id,
            "segment_id": self.segment_id,
            "segment_index": self.segment_index,
            "object_id": self.object_id,
            "texture_class": self.texture_class,
            "last_sequence": self.last_sequence,
            "last_time_s": self.last_time_s,
            "last_sample_id": self.last_sample_id,
            "last_detection_id": self.last_detection_id,
            "last_wrapped_m": list(self.last_wrapped_m),
            "last_unwrapped_m": list(self.last_unwrapped_m),
            "image_shift": list(self.image_shift),
            "last_velocity_m_s": list(self.last_velocity_m_s) if self.last_velocity_m_s is not None else None,
            "last_q_local": self.last_q_local,
            "last_polarity": self.last_polarity,
            "last_winding": self.last_winding,
            "last_circulation": self.last_circulation,
            "last_helicity_rad": self.last_helicity_rad,
            "last_radius_m": self.last_radius_m,
            "last_area_m2": self.last_area_m2,
            "last_reason_codes": list(self.last_reason_codes),
            "missed_frames": self.missed_frames,
        }

    @classmethod
    def from_dict(cls, data: Mapping[str, Any]) -> "ActiveTrackRecord":
        return cls(
            track_id=str(data["track_id"]),
            segment_id=str(data["segment_id"]),
            segment_index=int(data["segment_index"]),
            object_id=str(data["object_id"]),
            texture_class=data["texture_class"],
            last_sequence=int(data["last_sequence"]),
            last_time_s=float(data["last_time_s"]) if data.get("last_time_s") is not None else None,
            last_sample_id=str(data["last_sample_id"]),
            last_detection_id=str(data["last_detection_id"]),
            last_wrapped_m=(float(data["last_wrapped_m"][0]), float(data["last_wrapped_m"][1])),
            last_unwrapped_m=(float(data["last_unwrapped_m"][0]), float(data["last_unwrapped_m"][1])),
            image_shift=(int(data["image_shift"][0]), int(data["image_shift"][1])),
            last_velocity_m_s=(
                (float(data["last_velocity_m_s"][0]), float(data["last_velocity_m_s"][1]))
                if data.get("last_velocity_m_s") is not None
                else None
            ),
            last_q_local=float(data["last_q_local"]) if data.get("last_q_local") is not None else None,
            last_polarity=int(data["last_polarity"]) if data.get("last_polarity") is not None else None,
            last_winding=int(data["last_winding"]) if data.get("last_winding") is not None else None,
            last_circulation=int(data["last_circulation"]) if data.get("last_circulation") is not None else None,
            last_helicity_rad=float(data["last_helicity_rad"]) if data.get("last_helicity_rad") is not None else None,
            last_radius_m=float(data["last_radius_m"]) if data.get("last_radius_m") is not None else None,
            last_area_m2=float(data["last_area_m2"]) if data.get("last_area_m2") is not None else None,
            last_reason_codes=tuple(data.get("last_reason_codes") or ()),
            missed_frames=int(data.get("missed_frames", 0)),
        )


@dataclass(frozen=True)
class TextureTrackerState:
    """Versioned, JSON-checkpointable causal tracking state."""

    analysis_id: str
    config: TextureConfigV1 = field(default_factory=TextureConfigV1)
    initialized: bool = False
    last_sequence: int | None = None
    last_time_s: float | None = None
    last_q_total: float | None = None
    last_space_fingerprint: str | None = None
    next_track_ordinal: int = 0
    active_tracks: tuple[ActiveTrackRecord, ...] = ()
    recent_pair_events: tuple[dict[str, Any], ...] = ()

    def to_dict(self) -> dict[str, Any]:
        return {
            "analysis_id": self.analysis_id,
            "config": self.config.to_dict(),
            "initialized": self.initialized,
            "last_sequence": self.last_sequence,
            "last_time_s": self.last_time_s,
            "last_q_total": self.last_q_total,
            "last_space_fingerprint": self.last_space_fingerprint,
            "next_track_ordinal": self.next_track_ordinal,
            "active_tracks": [t.to_dict() for t in self.active_tracks],
            "recent_pair_events": [dict(e) for e in self.recent_pair_events],
        }

    @classmethod
    def from_dict(cls, data: Mapping[str, Any]) -> "TextureTrackerState":
        return cls(
            analysis_id=str(data["analysis_id"]),
            config=TextureConfigV1.from_dict(data.get("config")),
            initialized=bool(data.get("initialized", False)),
            last_sequence=int(data["last_sequence"]) if data.get("last_sequence") is not None else None,
            last_time_s=float(data["last_time_s"]) if data.get("last_time_s") is not None else None,
            last_q_total=float(data["last_q_total"]) if data.get("last_q_total") is not None else None,
            last_space_fingerprint=data.get("last_space_fingerprint"),
            next_track_ordinal=int(data.get("next_track_ordinal", 0)),
            active_tracks=tuple(
                ActiveTrackRecord.from_dict(item) for item in (data.get("active_tracks") or ())
            ),
            recent_pair_events=tuple(dict(item) for item in (data.get("recent_pair_events") or ())),
        )


@dataclass(frozen=True)
class TextureStepOutputV1:
    """Single-step output of ``TextureTracker.step``."""

    frame_result: TextureFrameResultV1
    detections: tuple[TextureDetectionV1, ...]
    tracks: tuple[TextureTrackSampleV1, ...]
    events: tuple[TextureEventV1, ...]
    next_state: TextureTrackerState


def _canonical_detection_key(det: TextureDetectionV1) -> tuple[str, float, float, str, float]:
    pt = det.center_m or det.contour_center_m or (0.0, 0.0)
    return (
        det.object_id,
        round(pt[0], 15),
        round(pt[1], 15),
        det.texture_class,
        round(det.q_local or 0.0, 12),
    )


class TextureTracker:
    """Causal multi-object tracker using spatial/velocity gating and Murty 2nd-best assignment margin."""

    def __init__(
        self,
        *,
        config: TextureConfigV1 | None = None,
        analysis_id: str = "ana_default",
    ) -> None:
        self.config = config if config is not None else TextureConfigV1()
        self.analysis_id = analysis_id
        self._geometry = _FdmGeometryCache()

    def initial_state(self, *, analysis_id: str | None = None) -> TextureTrackerState:
        return TextureTrackerState(
            analysis_id=analysis_id or self.analysis_id,
            config=self.config,
        )

    def step(
        self,
        frame: TextureFrameV1,
        state: TextureTrackerState | None = None,
    ) -> TextureStepOutputV1:
        """Detect textures in ``frame`` and link causally against ``state``."""
        curr_state = state if state is not None else self.initial_state()
        if self.config.require_physical_time_for_velocity and frame.time_kind == "assumed_1ps":
            raise ValueError(
                "Cannot compute physical trajectory velocities from synthetic 'assumed_1ps' timestamps"
            )
        frame_result = _detect_textures(frame, config=curr_state.config, geometry=self._geometry)
        return self.step_detections(
            frame_result,
            curr_state,
            support=frame.support,
            space_fingerprint=frame.space_fingerprint or frame.support.space_fingerprint(),
        )

    def step_detections(
        self,
        frame_result: TextureFrameResultV1,
        state: TextureTrackerState | None = None,
        *,
        support: TextureSupportV1,
        space_fingerprint: str | None = None,
    ) -> TextureStepOutputV1:
        """Link pre-computed ``frame_result.detections`` causally (100% invariant to input permutation)."""
        linear_sum_assignment = _require_scipy_linear_sum_assignment()
        curr_state = state if state is not None else self.initial_state()
        cfg = curr_state.config
        ana_id = curr_state.analysis_id
        seq = int(frame_result.sequence)
        t_curr = frame_result.time_s

        if cfg.require_physical_time_for_velocity and frame_result.time_kind == "assumed_1ps":
            raise ValueError(
                "Cannot compute physical trajectory velocities from synthetic 'assumed_1ps' timestamps"
            )
        if frame_result.time_kind == "physical_s":
            if t_curr is None or not math.isfinite(t_curr):
                raise ValueError(f"Frame {seq} declares physical_s but has invalid time_s={t_curr!r}")
            if curr_state.last_time_s is not None and t_curr <= curr_state.last_time_s:
                raise ValueError(
                    f"Frame time_s must be strictly increasing ({t_curr} <= {curr_state.last_time_s})"
                )
        if curr_state.last_sequence is not None and seq <= curr_state.last_sequence:
            raise ValueError(
                f"Frame sequence must be strictly increasing ({seq} <= {curr_state.last_sequence})"
            )

        pdom = PeriodicDomain2D.from_support(support)
        h = support.characteristic_cell_size_m
        sp_fp = space_fingerprint if space_fingerprint is not None else support.space_fingerprint()
        space_changed = (
            curr_state.last_space_fingerprint is not None
            and curr_state.last_space_fingerprint != sp_fp
        )
        seq_gap = (
            (seq - curr_state.last_sequence - 1)
            if curr_state.last_sequence is not None
            else 0
        )

        # Canonicalize detection ordering so input permutations never affect IDs or assignments!
        sorted_all_dets = tuple(sorted(frame_result.detections, key=_canonical_detection_key))
        canon_frame_result = replace(frame_result, detections=sorted_all_dets)

        # Handle invalid / missing / purely under-resolved frame
        frame_unusable = (
            canon_frame_result.scene_class == "invalid"
            or "missing_frame" in canon_frame_result.reason_codes
            or "not_identifiable" in canon_frame_result.reason_codes
            or (
                "under_resolved" in canon_frame_result.reason_codes
                and all(d.center_m is None for d in sorted_all_dets)
            )
        )
        if frame_unusable:
            events_bad: list[TextureEventV1] = []
            surviving_bad: list[ActiveTrackRecord] = []
            bad_code: QualityCode = (
                "missing_frame"
                if "missing_frame" in canon_frame_result.reason_codes
                else (
                    "under_resolved"
                    if "under_resolved" in canon_frame_result.reason_codes
                    else "not_identifiable"
                )
            )
            for trk in curr_state.active_tracks:
                new_missed = trk.missed_frames + 1 + max(0, seq_gap)
                if new_missed > cfg.max_gap_frames:
                    events_bad.append(
                        make_texture_event(
                            analysis_id=ana_id,
                            kind="lost",
                            status="unresolved",
                            t_begin_s=trk.last_time_s,
                            t_end_s=t_curr,
                            frame_begin_seq=trk.last_sequence,
                            frame_end_seq=seq,
                            object_id=trk.object_id,
                            before_ids=(trk.track_id,),
                            position_uv_m=trk.last_wrapped_m,
                            reason_codes=(bad_code,),
                            details={"missed_frames": new_missed},
                        )
                    )
                else:
                    surviving_bad.append(
                        replace(trk, missed_frames=new_missed, last_velocity_m_s=None)
                    )
            next_st = replace(
                curr_state,
                initialized=True,
                last_sequence=seq,
                last_time_s=t_curr if t_curr is not None else curr_state.last_time_s,
                last_space_fingerprint=sp_fp,
                active_tracks=tuple(surviving_bad),
            )
            return TextureStepOutputV1(
                frame_result=canon_frame_result,
                detections=sorted_all_dets,
                tracks=(),
                events=tuple(events_bad),
                next_state=next_st,
            )

        # Filter identifiable core detections inside ROI
        roi = support.roi_bounds_uv_m
        identifiable_dets: list[TextureDetectionV1] = []
        for det in sorted_all_dets:
            if det.center_m is None or "under_resolved" in det.reason_codes:
                continue
            wrapped_c, _ = pdom.wrap_point(det.center_m)
            if roi is not None:
                d_roi = distance_to_roi_edge_m(wrapped_c, roi)
                if d_roi is not None and d_roi < 0.0:
                    continue
            if wrapped_c != det.center_m:
                det = replace(det, center_m=wrapped_c)
            identifiable_dets.append(det)

        identifiable_dets.sort(key=_canonical_detection_key)

        # First valid frame initializes tracks without emitting spurious "birth" events
        active_tracks_in = list(curr_state.active_tracks)
        if seq_gap > 0:
            # Implicit missing frames between last_sequence and seq
            aged_tracks: list[ActiveTrackRecord] = []
            gap_events: list[TextureEventV1] = []
            for trk in active_tracks_in:
                nm = trk.missed_frames + seq_gap
                if nm > cfg.max_gap_frames:
                    gap_events.append(
                        make_texture_event(
                            analysis_id=ana_id,
                            kind="lost",
                            status="unresolved",
                            t_begin_s=trk.last_time_s,
                            t_end_s=t_curr,
                            frame_begin_seq=trk.last_sequence,
                            frame_end_seq=seq,
                            object_id=trk.object_id,
                            before_ids=(trk.track_id,),
                            position_uv_m=trk.last_wrapped_m,
                            reason_codes=("missing_frame",),
                            details={"sequence_gap": seq_gap},
                        )
                    )
                else:
                    aged_tracks.append(
                        replace(trk, missed_frames=nm, last_velocity_m_s=None)
                    )
            active_tracks_in = aged_tracks
        else:
            gap_events = []

        active_tracks_in.sort(
            key=lambda t: (t.object_id, round(t.last_wrapped_m[0], 15), round(t.last_wrapped_m[1], 15), t.track_id)
        )

        n_trk = len(active_tracks_in)
        n_det = len(identifiable_dets)
        next_ord = curr_state.next_track_ordinal
        step_events: list[TextureEventV1] = list(gap_events)
        step_samples: list[TextureTrackSampleV1] = []
        next_active_tracks: list[ActiveTrackRecord] = []

        if not curr_state.initialized or n_trk == 0:
            # Retire any remaining tracks if n_trk > 0 doesn't apply; birth all identifiable_dets
            birthed_pairs: list[tuple[str, TextureDetectionV1]] = []
            for det in identifiable_dets:
                assert det.center_m is not None
                tid = deterministic_id("trk", ana_id, seq, next_ord, det.object_id)
                next_ord += 1
                sid = deterministic_id("seg", tid, 0)
                smp = TextureTrackSampleV1(
                    analysis_id=ana_id,
                    track_id=tid,
                    segment_id=sid,
                    frame_id=canon_frame_result.frame_id,
                    sequence=seq,
                    time_s=t_curr,
                    object_id=det.object_id,
                    detection_id=det.detection_id,
                    texture_class=det.texture_class,
                    wrapped_m=det.center_m,
                    unwrapped_m=det.center_m,
                    image_shift=(0, 0),
                    velocity_m_s=None,
                    q_local=det.q_local,
                    polarity=det.polarity,
                    winding=det.winding,
                    circulation=det.circulation,
                    helicity_rad=det.helicity_rad,
                    radius_m=det.radius_m,
                    energy_J=canon_frame_result.energy_J,
                    association_cost=0.0,
                    alternative_cost=None,
                    ambiguity_margin=None,
                    predecessor_sample_id=None,
                    predecessor_detection_id=None,
                    center_covariance_m2=det.center_covariance_m2,
                    quality=det.quality,
                    reason_codes=det.reason_codes,
                )
                step_samples.append(smp)
                next_active_tracks.append(
                    ActiveTrackRecord(
                        track_id=tid,
                        segment_id=sid,
                        segment_index=0,
                        object_id=det.object_id,
                        texture_class=det.texture_class,
                        last_sequence=seq,
                        last_time_s=t_curr,
                        last_sample_id=smp.sample_id,
                        last_detection_id=det.detection_id,
                        last_wrapped_m=det.center_m,
                        last_unwrapped_m=det.center_m,
                        image_shift=(0, 0),
                        last_velocity_m_s=None,
                        last_q_local=det.q_local,
                        last_polarity=det.polarity,
                        last_winding=det.winding,
                        last_circulation=det.circulation,
                        last_helicity_rad=det.helicity_rad,
                        last_radius_m=det.radius_m,
                        last_area_m2=det.area_m2,
                        last_reason_codes=det.reason_codes,
                        missed_frames=0,
                    )
                )
                birthed_pairs.append((tid, det))

            if curr_state.initialized and birthed_pairs:
                pair_r = max(8.0 * h, 4.0 * max((d.radius_m or (3.0 * h)) for _, d in birthed_pairs))
                step_events.extend(
                    classify_unmatched_appearances(
                        analysis_id=ana_id,
                        sequence=seq,
                        prev_time_s=curr_state.last_time_s,
                        curr_time_s=t_curr,
                        new_tracks_and_detections=birthed_pairs,
                        pdom=pdom,
                        pair_distance_max_m=pair_r,
                    )
                )

            recent_pairs = [
                e.to_dict()
                for e in step_events
                if e.kind in ("pair_creation", "pair_annihilation")
            ]
            next_st = TextureTrackerState(
                analysis_id=ana_id,
                config=cfg,
                initialized=True,
                last_sequence=seq,
                last_time_s=t_curr,
                last_q_total=canon_frame_result.q_total,
                last_space_fingerprint=sp_fp,
                next_track_ordinal=next_ord,
                active_tracks=tuple(next_active_tracks),
                recent_pair_events=tuple(
                    [e for e in curr_state.recent_pair_events if seq - int(e["frame_end_seq"]) <= 3]
                    + recent_pairs
                ),
            )
            return TextureStepOutputV1(
                frame_result=canon_frame_result,
                detections=sorted_all_dets,
                tracks=tuple(step_samples),
                events=tuple(step_events),
                next_state=next_st,
            )

        # Build gated bipartite edges between active_tracks_in (0..n_trk-1) and identifiable_dets (0..n_det-1)
        allowed_edges: dict[tuple[int, int], tuple[float, PeriodicDisplacementResult, bool]] = {}
        half_period_tracks: set[int] = set()
        trk_adj: list[list[int]] = [[] for _ in range(n_trk)]
        det_adj: list[list[int]] = [[] for _ in range(n_det)]

        # For a nonperiodic plane, a coordinate outside both the position and
        # prediction gates proves that this pair cannot be an edge. Use an
        # upper bound on the pair's radius so the exact gate below remains
        # authoritative. Periodic pairs must still check half-period ambiguity.
        use_bounds = (not pdom.is_periodic and n_trk * n_det >= 64
                      and all(d.radius_m is None or math.isfinite(d.radius_m)
                              for d in identifiable_dets))
        max_det_radius = (max((d.radius_m or 0.0 for d in identifiable_dets), default=0.0)
                          if use_bounds else 0.0)

        for i, trk in enumerate(active_tracks_in):
            dt_i = (
                (t_curr - trk.last_time_s)
                if (
                    canon_frame_result.time_kind == "physical_s"
                    and t_curr is not None
                    and trk.last_time_s is not None
                )
                else None
            )
            bound = None
            if use_bounds and (trk.last_radius_m is None or math.isfinite(trk.last_radius_m)):
                radius_bound = max(trk.last_radius_m or 0.0, max_det_radius, 4.0 * h)
                if dt_i is not None and dt_i > 0.0:
                    gate_bound = (cfg.max_jump_m if cfg.max_jump_m is not None
                                  else max(cfg.max_speed_m_s * dt_i, 4.0 * radius_bound))
                    if trk.last_velocity_m_s is not None and trk.missed_frames == 0 and not space_changed:
                        pred_x = trk.last_velocity_m_s[0] * dt_i
                        pred_y = trk.last_velocity_m_s[1] * dt_i
                    else:
                        pred_x, pred_y = 0.0, 0.0
                else:
                    gate_bound = cfg.max_jump_m if cfg.max_jump_m is not None else 5.0 * radius_bound
                    pred_x, pred_y = 0.0, 0.0
                bound = (gate_bound, pred_x, pred_y)

            for j, det in enumerate(identifiable_dets):
                assert det.center_m is not None
                if det.object_id != trk.object_id:
                    continue
                if bound is not None:
                    gate_bound, pred_x, pred_y = bound
                    dx = det.center_m[0] - trk.last_wrapped_m[0]
                    dy = det.center_m[1] - trk.last_wrapped_m[1]
                    if ((abs(dx) > gate_bound or abs(dy) > gate_bound)
                            and (abs(dx - pred_x) > gate_bound or abs(dy - pred_y) > gate_bound)):
                        continue

                disp = pdom.minimum_image_displacement(trk.last_wrapped_m, det.center_m)
                if disp.is_half_period_ambiguous:
                    half_period_tracks.add(i)
                    continue

                # Winding sign invariance: vortex (W=+1) does not link to antivortex (W=-1)
                if (
                    trk.last_winding is not None
                    and det.winding is not None
                    and trk.last_winding != det.winding
                ):
                    continue

                r_scale = max(trk.last_radius_m or 0.0, det.radius_m or 0.0, 4.0 * h)
                if dt_i is not None and dt_i > 0.0:
                    if trk.last_velocity_m_s is not None and trk.missed_frames == 0 and not space_changed:
                        pred_dx = trk.last_velocity_m_s[0] * dt_i
                        pred_dy = trk.last_velocity_m_s[1] * dt_i
                    else:
                        pred_dx, pred_dy = 0.0, 0.0
                    d_kin = math.hypot(disp.delta_uv_m[0] - pred_dx, disp.delta_uv_m[1] - pred_dy)
                    gate_m = (
                        cfg.max_jump_m
                        if cfg.max_jump_m is not None
                        else max(cfg.max_speed_m_s * dt_i, 4.0 * r_scale)
                    )
                else:
                    d_kin = disp.distance_m
                    gate_m = cfg.max_jump_m if cfg.max_jump_m is not None else 5.0 * r_scale

                if disp.distance_m > gate_m and d_kin > gate_m:
                    continue

                pol_flipped = (
                    trk.last_polarity in (-1, 1)
                    and det.polarity in (-1, 1)
                    and det.polarity == -trk.last_polarity
                )
                if pol_flipped:
                    if not cfg.allow_polarity_switch or disp.distance_m > max(3.0 * r_scale, 5.0 * h):
                        continue

                c_pos = 0.35 * (d_kin / max(gate_m, 1.0e-15)) + 0.50 * (
                    d_kin / (d_kin + 2.0 * r_scale)
                )
                c_rad = 0.08 * (
                    abs((det.radius_m or r_scale) - (trk.last_radius_m or r_scale))
                    / max(r_scale, 1.0e-15)
                )
                c_pol = 0.22 if pol_flipped else 0.0
                c_q = (
                    0.0
                    if pol_flipped
                    else 0.10 * min(1.0, abs((det.q_local or 0.0) - (trk.last_q_local or 0.0)))
                )
                c_cls = 0.0 if det.texture_class == trk.texture_class else 0.08
                cost_ij = c_pos + c_rad + c_pol + c_q + c_cls
                if cost_ij >= 1.0:
                    continue

                allowed_edges[(i, j)] = (cost_ij, disp, pol_flipped)
                trk_adj[i].append(j)
                det_adj[j].append(i)

        # Decompose bipartite graph into connected components and solve optimal assignment + Murty 2nd-best margin!
        visited_t = [False] * n_trk
        visited_d = [False] * n_det
        matched_pairs: dict[int, tuple[int, float, float, float]] = {}  # trk_i -> (det_j, cost, alt_cost, margin)
        matched_dets: set[int] = set()
        ambiguous_tracks: set[int] = set()
        ambiguous_dets: set[int] = set()

        for seed_t in range(n_trk):
            if visited_t[seed_t] or not trk_adj[seed_t]:
                continue
            comp_t: list[int] = []
            comp_d: list[int] = []
            qt = deque([("t", seed_t)])
            visited_t[seed_t] = True
            while qt:
                kind_node, idx_node = qt.popleft()
                if kind_node == "t":
                    comp_t.append(idx_node)
                    for nb_d in trk_adj[idx_node]:
                        if not visited_d[nb_d]:
                            visited_d[nb_d] = True
                            qt.append(("d", nb_d))
                else:
                    comp_d.append(idx_node)
                    for nb_t in det_adj[idx_node]:
                        if not visited_t[nb_t]:
                            visited_t[nb_t] = True
                            qt.append(("t", nb_t))

            comp_t.sort()
            comp_d.sort()
            nt_c = len(comp_t)
            nd_c = len(comp_d)
            big = 1.0e9
            mat = np.full((nt_c + nd_c, nd_c + nt_c), big, dtype=np.float64)
            for li in range(nt_c):
                mat[li, nd_c + li] = 1.0
            for lj in range(nd_c):
                mat[nt_c + lj, lj] = 1.0
            mat[nt_c:, nd_c:] = 0.0

            for li, gi in enumerate(comp_t):
                for lj, gj in enumerate(comp_d):
                    edge = allowed_edges.get((gi, gj))
                    if edge is not None:
                        mat[li, lj] = edge[0]

            r_opt, c_opt = linear_sum_assignment(mat)
            best_total = float(np.sum(mat[r_opt, c_opt]))

            for li, lj in zip(r_opt, c_opt):
                if li < nt_c and lj < nd_c and mat[li, lj] < 1.0:
                    gi = comp_t[li]
                    gj = comp_d[lj]
                    # Compute exact Murty 2nd-best margin by forbidding edge (li, lj)
                    mat_alt = mat.copy()
                    mat_alt[li, lj] = big
                    r_alt, c_alt = linear_sum_assignment(mat_alt)
                    alt_total = float(np.sum(mat_alt[r_alt, c_alt]))
                    margin = max(0.0, alt_total - best_total)
                    c_val = float(mat[li, lj])
                    alt_cost = c_val + margin

                    if margin < cfg.ambiguity_margin_min:
                        ambiguous_tracks.add(gi)
                        ambiguous_dets.add(gj)
                    else:
                        matched_pairs[gi] = (gj, c_val, alt_cost, margin)
                        matched_dets.add(gj)

        # Process matched tracks -> emit samples, update unwrapped coordinates & causal velocity, check polarity_switch
        recent_pairs_pool = list(curr_state.recent_pair_events)
        for gi, (gj, c_val, alt_cost, margin) in sorted(matched_pairs.items()):
            trk = active_tracks_in[gi]
            det = identifiable_dets[gj]
            assert det.center_m is not None
            _edge_cost, disp, pol_flipped = allowed_edges[(gi, gj)]

            new_shift = (
                trk.image_shift[0] + disp.delta_image_shift[0],
                trk.image_shift[1] + disp.delta_image_shift[1],
            )
            new_unwrapped = pdom.unwrap_from_shift(det.center_m, new_shift)

            had_gap = (trk.missed_frames > 0) or (seq != trk.last_sequence + 1) or space_changed
            if had_gap:
                new_seg_idx = trk.segment_index + 1
                new_seg_id = deterministic_id("seg", trk.track_id, new_seg_idx)
                vel: tuple[float, float] | None = None
                pred_smp_id: str | None = None
                pred_det_id: str | None = None
            else:
                new_seg_idx = trk.segment_index
                new_seg_id = trk.segment_id
                pred_smp_id = trk.last_sample_id
                pred_det_id = trk.last_detection_id
                if (
                    canon_frame_result.time_kind == "physical_s"
                    and t_curr is not None
                    and trk.last_time_s is not None
                ):
                    dt = t_curr - trk.last_time_s
                    vx = (new_unwrapped[0] - trk.last_unwrapped_m[0]) / dt
                    vy = (new_unwrapped[1] - trk.last_unwrapped_m[1]) / dt
                    vel = (float(vx), float(vy))
                else:
                    vel = None

            if pol_flipped:
                # Corroborate with recent V-AV pair events if present near core
                ev_refs = [trk.last_detection_id, det.detection_id]
                vav_corroborated = False
                for pe in recent_pairs_pool:
                    pe_pos = pe.get("position_uv_m")
                    if pe_pos is not None:
                        d_pe = pdom.minimum_image_displacement(det.center_m, pe_pos)
                        if d_pe.distance_m <= max(10.0 * h, 5.0 * (det.radius_m or 3.0 * h)):
                            ev_refs.append(str(pe["event_id"]))
                            vav_corroborated = True
                step_events.append(
                    make_texture_event(
                        analysis_id=ana_id,
                        kind="polarity_switch",
                        status="confirmed" if vav_corroborated else "candidate",
                        t_begin_s=trk.last_time_s,
                        t_end_s=t_curr,
                        frame_begin_seq=trk.last_sequence,
                        frame_end_seq=seq,
                        object_id=det.object_id,
                        before_ids=(trk.track_id,),
                        after_ids=(trk.track_id,),
                        position_uv_m=det.center_m,
                        evidence_refs=ev_refs,
                        confidence=0.95 if vav_corroborated else 0.80,
                        details={
                            "polarity_before": trk.last_polarity,
                            "polarity_after": det.polarity,
                        },
                    )
                )

            smp = TextureTrackSampleV1(
                analysis_id=ana_id,
                track_id=trk.track_id,
                segment_id=new_seg_id,
                frame_id=canon_frame_result.frame_id,
                sequence=seq,
                time_s=t_curr,
                object_id=det.object_id,
                detection_id=det.detection_id,
                texture_class=det.texture_class,
                wrapped_m=det.center_m,
                unwrapped_m=new_unwrapped,
                image_shift=new_shift,
                velocity_m_s=vel,
                q_local=det.q_local,
                polarity=det.polarity,
                winding=det.winding,
                circulation=det.circulation,
                helicity_rad=det.helicity_rad,
                radius_m=det.radius_m,
                energy_J=canon_frame_result.energy_J,
                association_cost=c_val,
                alternative_cost=alt_cost,
                ambiguity_margin=margin,
                predecessor_sample_id=pred_smp_id,
                predecessor_detection_id=pred_det_id,
                center_covariance_m2=det.center_covariance_m2,
                quality=det.quality,
                reason_codes=det.reason_codes,
            )
            step_samples.append(smp)
            next_active_tracks.append(
                ActiveTrackRecord(
                    track_id=trk.track_id,
                    segment_id=new_seg_id,
                    segment_index=new_seg_idx,
                    object_id=det.object_id,
                    texture_class=det.texture_class,
                    last_sequence=seq,
                    last_time_s=t_curr,
                    last_sample_id=smp.sample_id,
                    last_detection_id=det.detection_id,
                    last_wrapped_m=det.center_m,
                    last_unwrapped_m=new_unwrapped,
                    image_shift=new_shift,
                    last_velocity_m_s=vel,
                    last_q_local=det.q_local,
                    last_polarity=det.polarity,
                    last_winding=det.winding,
                    last_circulation=det.circulation,
                    last_helicity_rad=det.helicity_rad,
                    last_radius_m=det.radius_m,
                    last_area_m2=det.area_m2,
                    last_reason_codes=det.reason_codes,
                    missed_frames=0,
                )
            )

        # Classify unmatched tracks: ambiguity ties, merged_detection, pair_annihilation, exit_roi, edge_escape, annihilation_candidate, gap/lost
        unmatched_trk_indices = [i for i in range(n_trk) if i not in matched_pairs]
        handled_unmatched: set[int] = set()

        # 1. Ambiguous tie or half-period PBC ambiguity -> check symmetric 2-to-1 merger first, else break segment!
        merged_ambig_dets: dict[int, tuple[list[int], str]] = {}
        for gj in sorted(ambiguous_dets):
            det_m = identifiable_dets[gj]
            if det_m.center_m is None:
                continue
            cand_ambig_trks = [
                gi
                for gi in unmatched_trk_indices
                if (gi, gj) in allowed_edges
                and active_tracks_in[gi].object_id == det_m.object_id
            ]
            if len(cand_ambig_trks) >= 2:
                area_sum_prev = sum(active_tracks_in[gi].last_area_m2 or 0.0 for gi in cand_ambig_trks)
                q_sum_prev = sum(active_tracks_in[gi].last_q_local or 0.0 for gi in cand_ambig_trks)
                area_merged = (
                    det_m.area_m2 is not None
                    and area_sum_prev > 0.0
                    and det_m.area_m2 >= 0.70 * area_sum_prev
                )
                q_merged = (
                    det_m.q_local is not None
                    and abs(det_m.q_local - q_sum_prev) <= 0.35
                )
                if "ambiguous" in det_m.reason_codes or area_merged or q_merged:
                    new_merged_tid = deterministic_id("trk", ana_id, seq, next_ord, det_m.object_id)
                    next_ord += 1
                    merged_ambig_dets[gj] = (cand_ambig_trks, new_merged_tid)
                    for gi in cand_ambig_trks:
                        handled_unmatched.add(gi)
                    t_prev_m = active_tracks_in[cand_ambig_trks[0]].last_time_s
                    seq_prev_m = active_tracks_in[cand_ambig_trks[0]].last_sequence
                    step_events.append(
                        make_texture_event(
                            analysis_id=ana_id,
                            kind="merged_detection",
                            status="candidate",
                            t_begin_s=t_prev_m,
                            t_end_s=t_curr,
                            frame_begin_seq=seq_prev_m,
                            frame_end_seq=seq,
                            object_id=det_m.object_id,
                            before_ids=tuple(sorted(active_tracks_in[gi].track_id for gi in cand_ambig_trks)),
                            after_ids=(new_merged_tid,),
                            position_uv_m=det_m.center_m,
                            evidence_refs=(det_m.detection_id,),
                            reason_codes=("ambiguous",),
                        )
                    )

        for gi in unmatched_trk_indices:
            if gi in handled_unmatched:
                continue
            if gi in ambiguous_tracks or gi in half_period_tracks:
                handled_unmatched.add(gi)
                trk = active_tracks_in[gi]
                cause = "half_period_pbc_jump" if gi in half_period_tracks else "assignment_cost_tie"
                step_events.append(
                    make_texture_event(
                        analysis_id=ana_id,
                        kind="lost",
                        status="unresolved",
                        t_begin_s=trk.last_time_s,
                        t_end_s=t_curr,
                        frame_begin_seq=trk.last_sequence,
                        frame_end_seq=seq,
                        object_id=trk.object_id,
                        before_ids=(trk.track_id,),
                        position_uv_m=trk.last_wrapped_m,
                        reason_codes=("ambiguous",),
                        confidence=0.0,
                        details={"cause": cause},
                    )
                )

        # 2. Merged detection: an unmatched track was very close to a matched track whose current detection absorbed both!
        for gi in unmatched_trk_indices:
            if gi in handled_unmatched:
                continue
            trk_u = active_tracks_in[gi]
            for gm, (gjm, _c, _ac, _mg) in matched_pairs.items():
                trk_m = active_tracks_in[gm]
                det_m = identifiable_dets[gjm]
                if trk_m.object_id != trk_u.object_id or det_m.center_m is None:
                    continue
                r_ref = max(trk_u.last_radius_m or 0.0, trk_m.last_radius_m or 0.0, 3.0 * h)
                d_to_merged = pdom.minimum_image_displacement(trk_u.last_wrapped_m, det_m.center_m)
                area_grew = (
                    det_m.area_m2 is not None
                    and trk_m.last_area_m2 is not None
                    and det_m.area_m2 >= 1.35 * trk_m.last_area_m2
                )
                charge_summed = (
                    det_m.q_local is not None
                    and trk_m.last_q_local is not None
                    and trk_u.last_q_local is not None
                    and abs(det_m.q_local - (trk_m.last_q_local + trk_u.last_q_local)) <= 0.35
                    and abs(trk_u.last_q_local) >= 0.25
                )
                if d_to_merged.distance_m <= 3.0 * r_ref and (
                    "ambiguous" in det_m.reason_codes or area_grew or charge_summed
                ):
                    handled_unmatched.add(gi)
                    step_events.append(
                        make_texture_event(
                            analysis_id=ana_id,
                            kind="merged_detection",
                            status="candidate",
                            t_begin_s=trk_u.last_time_s,
                            t_end_s=t_curr,
                            frame_begin_seq=trk_u.last_sequence,
                            frame_end_seq=seq,
                            object_id=trk_u.object_id,
                            before_ids=tuple(sorted((trk_m.track_id, trk_u.track_id))),
                            after_ids=(trk_m.track_id,),
                            position_uv_m=det_m.center_m,
                            evidence_refs=(det_m.detection_id,),
                            reason_codes=("ambiguous",),
                        )
                    )
                    break

        # 3. Pair annihilation: two opposite-winding or opposite-charge unmatched tracks close together disappear in bulk!
        rem_unmatched = [i for i in unmatched_trk_indices if i not in handled_unmatched]
        ann_candidates: list[tuple[float, int, int]] = []
        for idx_a in range(len(rem_unmatched)):
            ia = rem_unmatched[idx_a]
            ta = active_tracks_in[ia]
            for idx_b in range(idx_a + 1, len(rem_unmatched)):
                ib = rem_unmatched[idx_b]
                tb = active_tracks_in[ib]
                if ta.object_id != tb.object_id:
                    continue
                opp_w = (
                    ta.last_winding is not None
                    and tb.last_winding is not None
                    and ta.last_winding == -tb.last_winding
                    and ta.last_winding != 0
                )
                opp_q = (
                    ta.last_q_local is not None
                    and tb.last_q_local is not None
                    and ta.last_q_local * tb.last_q_local < 0.0
                    and abs(ta.last_q_local + tb.last_q_local) <= 0.35
                )
                if not (opp_w or opp_q):
                    continue
                disp_ab = pdom.minimum_image_displacement(ta.last_wrapped_m, tb.last_wrapped_m)
                r_pair = max(8.0 * h, 5.0 * max(ta.last_radius_m or 0.0, tb.last_radius_m or 0.0, 2.0 * h))
                if not disp_ab.is_half_period_ambiguous and disp_ab.distance_m <= r_pair:
                    ann_candidates.append((disp_ab.distance_m, ia, ib))

        ann_candidates.sort(key=lambda item: item[0])
        for dist_ab, ia, ib in ann_candidates:
            if ia in handled_unmatched or ib in handled_unmatched:
                continue
            handled_unmatched.add(ia)
            handled_unmatched.add(ib)
            ta, tb = active_tracks_in[ia], active_tracks_in[ib]
            disp_ab = pdom.minimum_image_displacement(ta.last_wrapped_m, tb.last_wrapped_m)
            mid_uv, _ = pdom.wrap_point(
                (
                    ta.last_wrapped_m[0] + 0.5 * disp_ab.delta_uv_m[0],
                    ta.last_wrapped_m[1] + 0.5 * disp_ab.delta_uv_m[1],
                )
            )
            ev_pa = make_texture_event(
                analysis_id=ana_id,
                kind="pair_annihilation",
                status="confirmed",
                t_begin_s=ta.last_time_s,
                t_end_s=t_curr,
                frame_begin_seq=ta.last_sequence,
                frame_end_seq=seq,
                object_id=ta.object_id,
                before_ids=tuple(sorted((ta.track_id, tb.track_id))),
                position_uv_m=mid_uv,
                evidence_refs=(ta.last_detection_id, tb.last_detection_id),
                confidence=0.95,
                details={"pair_separation_m": dist_ab},
            )
            step_events.append(ev_pa)
            recent_pairs_pool.append(ev_pa.to_dict())

        # 4. Remaining individual disappearances: exit_roi vs edge_escape vs annihilation_candidate vs gap/lost
        q_drop = (
            abs((canon_frame_result.q_total or 0.0) - (curr_state.last_q_total or 0.0))
            if (canon_frame_result.q_total is not None and curr_state.last_q_total is not None)
            else 0.0
        )

        for gi in unmatched_trk_indices:
            if gi in handled_unmatched:
                continue
            trk = active_tracks_in[gi]
            r_char = max(trk.last_radius_m or 0.0, 2.5 * h)
            dt_pred = (
                (t_curr - trk.last_time_s)
                if (t_curr is not None and trk.last_time_s is not None and t_curr > trk.last_time_s)
                else 0.0
            )
            if trk.last_velocity_m_s is not None and dt_pred > 0.0:
                pred_raw = (
                    trk.last_wrapped_m[0] + trk.last_velocity_m_s[0] * dt_pred,
                    trk.last_wrapped_m[1] + trk.last_velocity_m_s[1] * dt_pred,
                )
                pred_uv = pdom.wrap_point(pred_raw)[0] if pdom.is_periodic else pred_raw
            else:
                pred_uv = trk.last_wrapped_m

            # Check ROI exit first (inside material, leaving observation ROI)
            if roi is not None:
                d_roi_pred = distance_to_roi_edge_m(pred_uv, roi)
                d_roi_prev = distance_to_roi_edge_m(trk.last_wrapped_m, roi)
                d_mat_prev = distance_to_material_edge_m(trk.last_wrapped_m, support)
                if (
                    d_roi_pred is not None
                    and d_roi_prev is not None
                    and min(d_roi_pred, d_roi_prev) <= max(2.0 * r_char, 3.0 * h)
                    and d_mat_prev > d_roi_prev + h
                ):
                    step_events.append(
                        make_texture_event(
                            analysis_id=ana_id,
                            kind="exit_roi",
                            status="confirmed",
                            t_begin_s=trk.last_time_s,
                            t_end_s=t_curr,
                            frame_begin_seq=trk.last_sequence,
                            frame_end_seq=seq,
                            object_id=trk.object_id,
                            before_ids=(trk.track_id,),
                            position_uv_m=trk.last_wrapped_m,
                            evidence_refs=(trk.last_detection_id,),
                        )
                    )
                    continue

            # Check physical sample / material boundary escape
            d_mat_pred = distance_to_material_edge_m(pred_uv, support)
            d_mat_prev = distance_to_material_edge_m(trk.last_wrapped_m, support)
            edge_margin = max(cfg.edge_margin_cells * h, 1.6 * r_char)
            if "edge_clipped" in trk.last_reason_codes or min(d_mat_pred, d_mat_prev) <= edge_margin:
                step_events.append(
                    make_texture_event(
                        analysis_id=ana_id,
                        kind="edge_escape",
                        status="confirmed",
                        t_begin_s=trk.last_time_s,
                        t_end_s=t_curr,
                        frame_begin_seq=trk.last_sequence,
                        frame_end_seq=seq,
                        object_id=trk.object_id,
                        before_ids=(trk.track_id,),
                        position_uv_m=trk.last_wrapped_m,
                        evidence_refs=(trk.last_detection_id,),
                        reason_codes=("edge_clipped",),
                    )
                )
                continue

            # Bulk annihilation candidate: clean interior frame where a charged core vanished far from edges
            has_nearby_det = any(
                d.center_m is not None
                and d.object_id == trk.object_id
                and pdom.minimum_image_displacement(trk.last_wrapped_m, d.center_m).distance_m <= 4.0 * r_char
                for d in identifiable_dets
            )
            if (
                canon_frame_result.quality == "ok"
                and trk.missed_frames == 0
                and abs(trk.last_q_local or 0.0) >= 0.35
                and not has_nearby_det
                and (q_drop >= 0.35 or len(identifiable_dets) < n_trk)
            ):
                step_events.append(
                    make_texture_event(
                        analysis_id=ana_id,
                        kind="annihilation_candidate",
                        status="candidate",
                        t_begin_s=trk.last_time_s,
                        t_end_s=t_curr,
                        frame_begin_seq=trk.last_sequence,
                        frame_end_seq=seq,
                        object_id=trk.object_id,
                        before_ids=(trk.track_id,),
                        position_uv_m=trk.last_wrapped_m,
                        evidence_refs=(trk.last_detection_id,),
                        details={"q_drop": q_drop},
                    )
                )
                continue

            # Temporary detection dropout vs terminal lost
            new_missed = trk.missed_frames + 1
            if new_missed > cfg.max_gap_frames:
                step_events.append(
                    make_texture_event(
                        analysis_id=ana_id,
                        kind="lost",
                        status="unresolved",
                        t_begin_s=trk.last_time_s,
                        t_end_s=t_curr,
                        frame_begin_seq=trk.last_sequence,
                        frame_end_seq=seq,
                        object_id=trk.object_id,
                        before_ids=(trk.track_id,),
                        position_uv_m=trk.last_wrapped_m,
                    )
                )
            else:
                next_active_tracks.append(
                    replace(trk, missed_frames=new_missed, last_velocity_m_s=None)
                )

        # Birth new tracks for unmatched detections (including ambiguous_dets with ambiguous reason code)
        unmatched_det_indices = [j for j in range(n_det) if j not in matched_dets]
        birthed_regular: list[tuple[str, TextureDetectionV1]] = []
        for gj in unmatched_det_indices:
            det = identifiable_dets[gj]
            assert det.center_m is not None
            if gj in merged_ambig_dets:
                tid = merged_ambig_dets[gj][1]
            else:
                tid = deterministic_id("trk", ana_id, seq, next_ord, det.object_id)
                next_ord += 1
            sid = deterministic_id("seg", tid, 0)
            is_ambig_birth = gj in ambiguous_dets
            codes_b = merge_reason_codes(det.reason_codes, "ambiguous" if is_ambig_birth else None)
            qual_b = primary_quality(codes_b, default=det.quality)

            smp = TextureTrackSampleV1(
                analysis_id=ana_id,
                track_id=tid,
                segment_id=sid,
                frame_id=canon_frame_result.frame_id,
                sequence=seq,
                time_s=t_curr,
                object_id=det.object_id,
                detection_id=det.detection_id,
                texture_class=det.texture_class,
                wrapped_m=det.center_m,
                unwrapped_m=det.center_m,
                image_shift=(0, 0),
                velocity_m_s=None,
                q_local=det.q_local,
                polarity=det.polarity,
                winding=det.winding,
                circulation=det.circulation,
                helicity_rad=det.helicity_rad,
                radius_m=det.radius_m,
                energy_J=canon_frame_result.energy_J,
                association_cost=0.0 if not is_ambig_birth else None,
                alternative_cost=None,
                ambiguity_margin=0.0 if is_ambig_birth else None,
                predecessor_sample_id=None,
                predecessor_detection_id=None,
                center_covariance_m2=det.center_covariance_m2,
                quality=qual_b,
                reason_codes=codes_b,
            )
            step_samples.append(smp)
            next_active_tracks.append(
                ActiveTrackRecord(
                    track_id=tid,
                    segment_id=sid,
                    segment_index=0,
                    object_id=det.object_id,
                    texture_class=det.texture_class,
                    last_sequence=seq,
                    last_time_s=t_curr,
                    last_sample_id=smp.sample_id,
                    last_detection_id=det.detection_id,
                    last_wrapped_m=det.center_m,
                    last_unwrapped_m=det.center_m,
                    image_shift=(0, 0),
                    last_velocity_m_s=None,
                    last_q_local=det.q_local,
                    last_polarity=det.polarity,
                    last_winding=det.winding,
                    last_circulation=det.circulation,
                    last_helicity_rad=det.helicity_rad,
                    last_radius_m=det.radius_m,
                    last_area_m2=det.area_m2,
                    last_reason_codes=codes_b,
                    missed_frames=0,
                )
            )
            if not is_ambig_birth:
                birthed_regular.append((tid, det))

        if birthed_regular:
            pair_r = max(8.0 * h, 4.5 * max((d.radius_m or (3.0 * h)) for _, d in birthed_regular))
            new_app_events = classify_unmatched_appearances(
                analysis_id=ana_id,
                sequence=seq,
                prev_time_s=curr_state.last_time_s,
                curr_time_s=t_curr,
                new_tracks_and_detections=birthed_regular,
                pdom=pdom,
                pair_distance_max_m=pair_r,
            )
            step_events.extend(new_app_events)
            for ev in new_app_events:
                if ev.kind == "pair_creation":
                    recent_pairs_pool.append(ev.to_dict())

        step_samples.sort(key=lambda s: s.track_id)
        next_active_tracks.sort(key=lambda t: t.track_id)
        trimmed_recent_pairs = tuple(
            e for e in recent_pairs_pool if seq - int(e["frame_end_seq"]) <= 3
        )

        next_st = TextureTrackerState(
            analysis_id=ana_id,
            config=cfg,
            initialized=True,
            last_sequence=seq,
            last_time_s=t_curr,
            last_q_total=canon_frame_result.q_total,
            last_space_fingerprint=sp_fp,
            next_track_ordinal=next_ord,
            active_tracks=tuple(next_active_tracks),
            recent_pair_events=trimmed_recent_pairs,
        )
        return TextureStepOutputV1(
            frame_result=canon_frame_result,
            detections=sorted_all_dets,
            tracks=tuple(step_samples),
            events=tuple(step_events),
            next_state=next_st,
        )
