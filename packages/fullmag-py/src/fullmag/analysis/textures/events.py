"""Topological and trajectory identity event classification and non-destructive override journal."""

from __future__ import annotations

from dataclasses import replace
import math
from typing import Any, Mapping, Sequence

import numpy as np

from .models import (
    QualityCode,
    TextureDetectionV1,
    TextureEventKind,
    TextureEventStatus,
    TextureEventV1,
    TextureResultV1,
    TextureSupportV1,
    deterministic_id,
    merge_reason_codes,
)
from .periodic import PeriodicDomain2D


def distance_to_roi_edge_m(
    uv_m: tuple[float, float],
    roi_bounds_uv_m: tuple[float, float, float, float] | None,
) -> float | None:
    """Return signed distance inside ``(u_min, u_max, v_min, v_max)`` (<= 0 means at/outside ROI edge)."""
    if roi_bounds_uv_m is None:
        return None
    u_min, u_max, v_min, v_max = roi_bounds_uv_m
    u, v = uv_m
    return float(min(u - u_min, u_max - u, v - v_min, v_max - v))


def distance_to_material_edge_m(
    uv_m: tuple[float, float],
    support: TextureSupportV1,
) -> float:
    """Estimate Euclidean distance from ``uv_m`` to the non-periodic physical material boundary."""
    p_u, p_v = support.periodic_axes
    if p_u and p_v and support.active_mask is None:
        return float("inf")

    if (
        support.discretization == "fdm"
        and support.grid_shape_uv is not None
        and support.cell_size_uv_m is not None
    ):
        nu, nv = support.grid_shape_uv
        du, dv = support.cell_size_uv_m
        pdom = PeriodicDomain2D.from_support(support)
        u0, v0 = pdom.origin_uv_m
        u_max = u0 + nu * du
        v_max = v0 + nv * dv
        u, v = uv_m

        dists: list[float] = []
        if not p_u:
            dists.extend((abs(u - u0), abs(u_max - u)))
        if not p_v:
            dists.extend((abs(v - v0), abs(v_max - v)))

        if support.active_mask is not None:
            mask = np.asarray(support.active_mask, dtype=bool)
            if not np.all(mask):
                # Distance to nearest inactive cell center minus 0.5*h
                inact_j, inact_i = np.nonzero(~mask)
                inact_u = u0 + (inact_i.astype(np.float64) + 0.5) * du
                inact_v = v0 + (inact_j.astype(np.float64) + 0.5) * dv
                inact_pts = np.column_stack((inact_u, inact_v))
                if pdom.is_periodic:
                    inact_pts = pdom.unwrap_points_around_reference(inact_pts, uv_m)
                d_inact = float(np.min(np.hypot(inact_pts[:, 0] - u, inact_pts[:, 1] - v)))
                dists.append(max(0.0, d_inact - 0.5 * math.hypot(du, dv)))

        return min(dists) if dists else float("inf")

    if support.vertices_uv_m is not None and support.triangles is not None:
        verts = support.vertices_uv_m
        tris = support.triangles
        # Find boundary edges (incidence == 1)
        edge_counts: dict[tuple[int, int], int] = {}
        for a, b, c in tris:
            ia, ib, ic = int(a), int(b), int(c)
            for p, q in ((ia, ib), (ib, ic), (ic, ia)):
                key = (p, q) if p < q else (q, p)
                edge_counts[key] = edge_counts.get(key, 0) + 1
        b_keys = [k for k, cnt in edge_counts.items() if cnt == 1]
        if not b_keys:
            return float("inf")
        px, py = uv_m
        min_d = float("inf")
        for p, q in b_keys:
            ax, ay = float(verts[p, 0]), float(verts[p, 1])
            bx, by = float(verts[q, 0]), float(verts[q, 1])
            vx, vy = bx - ax, by - ay
            len2 = vx * vx + vy * vy
            if len2 <= 1.0e-36:
                d = math.hypot(px - ax, py - ay)
            else:
                t = max(0.0, min(1.0, ((px - ax) * vx + (py - ay) * vy) / len2))
                d = math.hypot(px - (ax + t * vx), py - (ay + t * vy))
            if d < min_d:
                min_d = d
        return min_d

    return float("inf")


def make_texture_event(
    *,
    analysis_id: str,
    kind: TextureEventKind,
    status: TextureEventStatus,
    t_begin_s: float | None,
    t_end_s: float | None,
    frame_begin_seq: int,
    frame_end_seq: int,
    object_id: str = "default",
    before_ids: Sequence[str] = (),
    after_ids: Sequence[str] = (),
    position_uv_m: tuple[float, float] | None = None,
    evidence_refs: Sequence[str] = (),
    confidence: float = 1.0,
    reason_codes: Sequence[QualityCode] = (),
    details: Mapping[str, Any] | None = None,
) -> TextureEventV1:
    """Create a deterministically identified ``TextureEventV1``."""
    b_tuple = tuple(str(x) for x in before_ids)
    a_tuple = tuple(str(x) for x in after_ids)
    ev_id = deterministic_id(
        "evt",
        analysis_id,
        kind,
        frame_begin_seq,
        frame_end_seq,
        object_id,
        b_tuple,
        a_tuple,
        position_uv_m,
    )
    return TextureEventV1(
        event_id=ev_id,
        kind=kind,
        status=status,
        t_begin_s=t_begin_s,
        t_end_s=t_end_s,
        frame_begin_seq=frame_begin_seq,
        frame_end_seq=frame_end_seq,
        object_id=object_id,
        before_ids=b_tuple,
        after_ids=a_tuple,
        position_uv_m=position_uv_m,
        evidence_refs=tuple(str(x) for x in evidence_refs),
        confidence=float(confidence),
        reason_codes=merge_reason_codes(reason_codes),
        details=dict(details or {}),
    )


def classify_unmatched_appearances(
    *,
    analysis_id: str,
    sequence: int,
    prev_time_s: float | None,
    curr_time_s: float | None,
    new_tracks_and_detections: Sequence[tuple[str, TextureDetectionV1]],
    pdom: PeriodicDomain2D,
    pair_distance_max_m: float,
) -> list[TextureEventV1]:
    """Classify newly appeared tracks on ``sequence >= 1`` into ``pair_creation`` vs ``birth``."""
    if sequence <= 0 or not new_tracks_and_detections:
        return []

    events: list[TextureEventV1] = []
    paired: set[int] = set()
    n = len(new_tracks_and_detections)

    # Search opposite-winding / opposite-charge close pairs for pair_creation (e.g. V-AV pair!)
    cand_pairs: list[tuple[float, int, int]] = []
    for i in range(n):
        _tid_i, det_i = new_tracks_and_detections[i]
        if det_i.center_m is None:
            continue
        for j in range(i + 1, n):
            _tid_j, det_j = new_tracks_and_detections[j]
            if det_j.center_m is None or det_i.object_id != det_j.object_id:
                continue
            opp_winding = (
                det_i.winding is not None
                and det_j.winding is not None
                and det_i.winding == -det_j.winding
                and det_i.winding != 0
            )
            opp_charge = (
                det_i.q_local is not None
                and det_j.q_local is not None
                and det_i.q_local * det_j.q_local < 0.0
                and abs(det_i.q_local + det_j.q_local) <= 0.35
            )
            if not (opp_winding or opp_charge):
                continue
            disp = pdom.minimum_image_displacement(det_i.center_m, det_j.center_m)
            if not disp.is_half_period_ambiguous and disp.distance_m <= pair_distance_max_m:
                cand_pairs.append((disp.distance_m, i, j))

    cand_pairs.sort(key=lambda item: item[0])
    for dist_m, i, j in cand_pairs:
        if i in paired or j in paired:
            continue
        paired.add(i)
        paired.add(j)
        tid_i, det_i = new_tracks_and_detections[i]
        tid_j, det_j = new_tracks_and_detections[j]
        assert det_i.center_m is not None and det_j.center_m is not None
        disp = pdom.minimum_image_displacement(det_i.center_m, det_j.center_m)
        mid_uv, _ = pdom.wrap_point(
            (det_i.center_m[0] + 0.5 * disp.delta_uv_m[0], det_i.center_m[1] + 0.5 * disp.delta_uv_m[1])
        )
        both_signs_confirmed = (
            det_i.winding is not None
            and det_j.winding is not None
            and det_i.winding == -det_j.winding
            and det_i.q_local is not None
            and det_j.q_local is not None
            and abs(det_i.q_local + det_j.q_local) <= 0.30
        )
        events.append(
            make_texture_event(
                analysis_id=analysis_id,
                kind="pair_creation",
                status="confirmed" if both_signs_confirmed else "candidate",
                t_begin_s=prev_time_s if prev_time_s is not None else curr_time_s,
                t_end_s=curr_time_s,
                frame_begin_seq=max(0, sequence - 1),
                frame_end_seq=sequence,
                object_id=det_i.object_id,
                after_ids=(tid_i, tid_j),
                position_uv_m=mid_uv,
                evidence_refs=(det_i.detection_id, det_j.detection_id),
                confidence=0.95 if both_signs_confirmed else 0.75,
                details={
                    "pair_separation_m": dist_m,
                    "q_sum": (det_i.q_local or 0.0) + (det_j.q_local or 0.0),
                },
            )
        )

    for idx, (tid, det) in enumerate(new_tracks_and_detections):
        if idx in paired:
            continue
        events.append(
            make_texture_event(
                analysis_id=analysis_id,
                kind="birth",
                status="confirmed" if det.quality == "ok" else "candidate",
                t_begin_s=prev_time_s if prev_time_s is not None else curr_time_s,
                t_end_s=curr_time_s,
                frame_begin_seq=max(0, sequence - 1),
                frame_end_seq=sequence,
                object_id=det.object_id,
                after_ids=(tid,),
                position_uv_m=det.center_m,
                evidence_refs=(det.detection_id,),
                confidence=det.confidence,
                reason_codes=det.reason_codes,
            )
        )
    return events


def apply_event_assignment_override(
    result: TextureResultV1,
    *,
    from_track_id: str,
    to_track_id: str,
    from_sequence: int,
    reason: str,
    operator: str = "user",
) -> TextureResultV1:
    """Derive a relinked result without mutating detections or the original result.

    Overlapping tracks exchange their suffixes to keep assignments one-to-one.
    Disjoint fragments are joined to the requested target. Derived velocities
    and predecessor references are recalculated from the corrected tracks.
    """
    if not isinstance(reason, str) or not reason.strip():
        raise ValueError("reason must be a non-empty explanation string")
    if not isinstance(operator, str) or not operator.strip():
        raise ValueError("operator must be a non-empty string")
    if isinstance(from_sequence, bool) or not isinstance(from_sequence, int) or from_sequence < 0:
        raise ValueError("from_sequence must be a non-negative integer")
    if from_track_id == to_track_id:
        raise ValueError("Source and target track IDs must differ")
    source = [s for s in result.tracks if s.track_id == from_track_id]
    target = [s for s in result.tracks if s.track_id == to_track_id]
    if not source or not target:
        raise ValueError("Both source and target tracks must exist")
    if len({s.object_id for s in (*source, *target)}) != 1:
        raise ValueError("Cannot relink tracks belonging to different objects")
    if len({s.texture_class for s in (*source, *target)}) != 1:
        raise ValueError("Cannot relink different texture classes")
    source_suffix = [s for s in source if s.sequence >= from_sequence]
    target_suffix = [s for s in target if s.sequence >= from_sequence]
    if not source_suffix:
        raise ValueError(f"No samples found for track_id={from_track_id!r} at sequence >= {from_sequence}")
    overlap = {s.sequence for s in source_suffix} & {s.sequence for s in target_suffix}
    swap = bool(overlap)

    def remap(track_id: str, sequence: int) -> str:
        if sequence < from_sequence:
            return track_id
        if track_id == from_track_id:
            return to_track_id
        if swap and track_id == to_track_id:
            return from_track_id
        return track_id

    history = list(result.provenance.get("override_history") or [])
    history.append({
        "operator": operator.strip(),
        "from_track_id": from_track_id,
        "to_track_id": to_track_id,
        "from_sequence": from_sequence,
        "changed_samples": len(source_suffix) + (len(target_suffix) if swap else 0),
        "mode": "swap_suffixes" if swap else "join_fragments",
        "reason": reason.strip(),
        "parent_analysis_id": result.analysis_id,
    })
    new_ana_id = deterministic_id("ana", result.analysis_id, history)
    pdom = PeriodicDomain2D.from_support(result.support)
    physical = {(f.sequence, f.frame_id) for f in result.frame_summaries if f.time_kind == "physical_s"}
    previous = {}
    seen = set()
    updated_tracks = []
    for sample in sorted(result.tracks, key=lambda s: (s.sequence, s.track_id)):
        tid = remap(sample.track_id, sample.sequence)
        key = (tid, sample.sequence)
        if key in seen:
            raise ValueError(f"Override would assign track {tid!r} twice at sequence {sample.sequence}")
        seen.add(key)
        prev = previous.get(tid)
        at_cut = sample.sequence == from_sequence and sample.track_id in (from_track_id, to_track_id)
        can_link = (prev is not None and prev.sequence + 1 == sample.sequence
                    and prev.object_id == sample.object_id and prev.wrapped_m is not None
                    and sample.wrapped_m is not None
                    and (sample.predecessor_sample_id is not None or at_cut))
        ambiguous = False
        if can_link:
            displacement = pdom.minimum_image_displacement(prev.wrapped_m, sample.wrapped_m)
            ambiguous = displacement.is_half_period_ambiguous
            can_link = not ambiguous
        if can_link:
            shift = (prev.image_shift[0] + displacement.delta_image_shift[0],
                     prev.image_shift[1] + displacement.delta_image_shift[1])
            unwrapped = pdom.unwrap_from_shift(sample.wrapped_m, shift)
            dt = sample.time_s - prev.time_s if sample.time_s is not None and prev.time_s is not None else None
            velocity = (tuple((unwrapped[i] - prev.unwrapped_m[i]) / dt for i in range(2))
                        if dt is not None and dt > 0 and prev.unwrapped_m is not None
                        and (sample.sequence, sample.frame_id) in physical
                        and (prev.sequence, prev.frame_id) in physical else None)
            segment_id = prev.segment_id
            predecessor_sample_id, predecessor_detection_id = prev.sample_id, prev.detection_id
        else:
            shift = (0, 0)
            unwrapped = sample.wrapped_m
            velocity = None
            segment_id = deterministic_id("seg", new_ana_id, tid, sample.sequence)
            predecessor_sample_id, predecessor_detection_id = None, None
        changed = tid != sample.track_id
        updated = replace(
            sample, analysis_id=new_ana_id, track_id=tid, segment_id=segment_id,
            unwrapped_m=unwrapped, image_shift=shift, velocity_m_s=velocity,
            predecessor_sample_id=predecessor_sample_id, predecessor_detection_id=predecessor_detection_id,
            association_cost=None if changed else sample.association_cost,
            alternative_cost=None if changed else sample.alternative_cost,
            ambiguity_margin=None if changed else sample.ambiguity_margin,
            quality="ambiguous" if ambiguous else sample.quality,
            reason_codes=merge_reason_codes(sample.reason_codes, "ambiguous" if ambiguous else None),
        )
        updated_tracks.append(updated)
        previous[tid] = updated

    # Event classifications are retained as evidence, with affected ones marked
    # unresolved until a new classification is performed on the corrected tracks.
    event_ids = {e.event_id: deterministic_id("evt", new_ana_id, e.event_id) for e in result.events}
    updated_events = []
    for event in result.events:
        before = tuple(remap(t, event.frame_begin_seq) for t in event.before_ids)
        after = tuple(remap(t, event.frame_end_seq) for t in event.after_ids)
        affected = (before != event.before_ids or after != event.after_ids
                    or (event.frame_begin_seq < from_sequence <= event.frame_end_seq
                        and bool(set((*event.before_ids, *event.after_ids)) & {from_track_id, to_track_id})))
        updated_events.append(replace(
            event, event_id=event_ids[event.event_id], before_ids=before, after_ids=after,
            evidence_refs=tuple(event_ids.get(ref, ref) for ref in event.evidence_refs),
            status="unresolved" if affected else event.status,
            details={**event.details, "source_event_id": event.event_id,
                     **({"assignment_override": True} if affected else {})},
        ))
    return replace(
        result, analysis_id=new_ana_id, tracks=tuple(updated_tracks), events=tuple(updated_events),
        provenance={**result.provenance, "override_history": history},
    )
