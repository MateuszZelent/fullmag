"""Chunked causal streaming pipeline, multi-stage handoff, and public ``open_textures`` / ``track_textures`` entrypoints."""

from __future__ import annotations

from collections.abc import Iterable, Iterator, Mapping, Sequence
from itertools import chain
import json
from pathlib import Path
from typing import Any

import numpy as np
from numpy.typing import NDArray

from .detectors import detect_textures
from .models import (
    ALGORITHM_VERSION_V1,
    SKYRMION_SCHEMA_V1,
    TEXTURE_SCHEMA_V1,
    TextureConfigV1,
    TextureDetectionV1,
    TextureEventV1,
    TextureFrameResultV1,
    TextureFrameV1,
    TextureResultV1,
    TextureSourceV1,
    TextureSupportV1,
    TextureTrackSampleV1,
    canonical_sha256,
    deterministic_id,
)
from .sources import (
    TextureFrameStream,
    execution_provenance_from_meta,
    import_skyrmion_v1_report,
    open_texture_frames_from_zarr,
    open_texture_source,
)
from .storage import (
    IncrementalTextureStore,
    texture_frame_input_fingerprint,
    load_texture_result,
    resolve_textures_output_path,
)
from .tracking import TextureTracker, TextureTrackerState


def _chunked_iterator(
    frames: Iterable[TextureFrameV1],
    chunk_size: int,
) -> Iterator[list[TextureFrameV1]]:
    if chunk_size <= 0:
        raise ValueError("chunk_size must be a positive integer")
    batch: list[TextureFrameV1] = []
    for frm in frames:
        batch.append(frm)
        if len(batch) >= chunk_size:
            yield batch
            batch = []
    if batch:
        yield batch


def open_multistage_zarr_frames(
    study_root: str | Path,
    *,
    stage_ids: Sequence[str] | None = None,
    plane: str = "xy",
    layer: int | None = None,
    object_id: str | None = None,
    periodic_axes: tuple[bool, bool] | None = None,
    **source_options: Any,
) -> TextureFrameStream:
    """Stream frames across completed stages of a Fullmag ``main.zarr/stages/*`` study directory.

    Enforces single-run ownership, completed stage manifests, consistent grid fingerprint,
    and deduplicates an identical switch-off handoff frame between consecutive stages.
    """
    root_path = Path(study_root).resolve()
    main_zarr = root_path / "main.zarr" if (root_path / "main.zarr").is_dir() else root_path
    manifests = sorted(main_zarr.glob("stages/*/manifest.json"))
    if not manifests:
        # Also search nested run folder if caller passed parent directory
        manifests = sorted(root_path.glob("**/main.zarr/stages/*/manifest.json"))
    if not manifests:
        raise ValueError(f"No stage manifests found under {root_path}")

    owners: set[Path] = set()
    selected_stages: list[tuple[str, Path]] = []
    seen_stage_ids: set[str] = set()

    for mpath in manifests:
        manifest = json.loads(mpath.read_text(encoding="utf-8"))
        sid = str(manifest.get("stage_id", mpath.parent.name))
        if stage_ids is not None and sid not in stage_ids:
            continue
        if manifest.get("complete") is not True:
            raise ValueError(f"Stage {sid!r} at {mpath.parent} is incomplete")
        if sid in seen_stage_ids:
            raise ValueError(f"Duplicate stage {sid!r} found under {root_path}")
        seen_stage_ids.add(sid)
        run_folder = mpath.parents[3]
        owner = run_folder.parent if run_folder.name.startswith("script-execution-") else run_folder
        owners.add(owner)
        selected_stages.append((sid, mpath.parent))

    if len(owners) > 1:
        raise ValueError("Refusing to splice stages belonging to different runs")
    if stage_ids is not None:
        order_map = {sid: idx for idx, sid in enumerate(stage_ids)}
        selected_stages.sort(key=lambda item: order_map[item[0]])
        if len(selected_stages) != len(stage_ids):
            missing = [s for s in stage_ids if s not in seen_stage_ids]
            raise ValueError(f"Missing requested stages: {missing}")

    if not selected_stages:
        raise ValueError("A study requires at least one selected stage")

    def open_stage(sid: str, directory: Path) -> TextureFrameStream:
        # Keep the canonical store and dataset address for paired measurements.
        # Older studies only created Zarr groups inside individual stages.
        store = directory.parents[1]
        grouped = any((store / key).is_file() for key in (".zgroup", "zarr.json"))
        return open_texture_frames_from_zarr(
            store if grouped else directory,
            dataset=f"stages/{directory.name}/fields/m" if grouped else "fields/m",
            stage_id=sid, plane=plane, layer=layer, object_id=object_id,
            periodic_axes=periodic_axes, **source_options,
        )

    stage_streams = [open_stage(sid, directory) for sid, directory in selected_stages]
    if len(stage_streams) == 1:
        return stage_streams[0]
    base_sup = stage_streams[0].support
    base_fp = base_sup.space_fingerprint()
    for s_idx, st_stream in enumerate(stage_streams[1:], start=1):
        if st_stream.support.space_fingerprint() != base_fp:
            raise ValueError(
                f"Grid/support changed between stage {selected_stages[0][0]!r} and {selected_stages[s_idx][0]!r}"
            )

    comb_hash = canonical_sha256([s.source.content_hash for s in stage_streams])
    comb_src = TextureSourceV1.create_standalone(
        source_kind="zarr",
        label=root_path.name,
        content_hash=comb_hash,
        stage_id="+".join(sid for sid, _ in selected_stages),
        dataset_id="stages/*/fields/m",
        run_id=stage_streams[0].source.run_id or str(next(iter(owners)).name),
        path=str(root_path),
        manifest_meta={
            "stages": [sid for sid, _ in selected_stages],
            "sources": [stream.source.to_dict() for stream in stage_streams],
        },
    )

    def _iter() -> Iterator[TextureFrameV1]:
        seq_global = 0
        last_elapsed: float | None = None
        last_mag: NDArray[np.float64] | None = None
        origin_t0: float | None = None

        for st_idx, st_stream in enumerate(stage_streams):
            st_frames = iter(st_stream)
            first = next(st_frames, None)
            if first is None:
                continue
            first_t = first.source_time_s
            if st_idx == 0 and first_t is not None:
                origin_t0 = first_t
            # Handle stage clock reset to 0.0 on subsequent stages
            time_offset = 0.0
            if (
                st_idx > 0
                and first_t is not None
                and last_elapsed is not None
                and abs(first_t) <= 1.0e-18
                and last_elapsed > 0.0
            ):
                time_offset = last_elapsed
            elif origin_t0 is not None and first_t is not None and st_idx == 0:
                time_offset = -origin_t0
            elif origin_t0 is not None and first_t is not None and first_t >= (last_elapsed or 0.0) + origin_t0 - 1.0e-18:
                time_offset = -origin_t0

            for local_i, frm in enumerate(chain((first,), st_frames)):
                elapsed = (
                    float(frm.source_time_s + time_offset)
                    if frm.source_time_s is not None
                    else None
                )
                if st_idx > 0 and local_i == 0 and last_elapsed is not None and elapsed is not None:
                    if abs(elapsed - last_elapsed) <= 1.0e-18:
                        if (
                            last_mag is None
                            or frm.magnetization is None
                            or not np.allclose(frm.magnetization, last_mag, rtol=0.0, atol=1.0e-6)
                        ):
                            raise ValueError(
                                f"Discontinuous magnetization at stage boundary handoff t={elapsed} s"
                            )
                        continue
                    if elapsed < last_elapsed:
                        raise ValueError(
                            f"Non-monotonic time across stage boundary ({elapsed} < {last_elapsed})"
                        )

                out_f = TextureFrameV1.build(
                    sequence=seq_global,
                    magnetization=frm.magnetization,
                    support=base_sup,
                    source_id=comb_src.source_id,
                    source_step=frm.source_step,
                    source_time_s=elapsed,
                    time_kind=frm.time_kind,
                    storage_index=frm.storage_index,
                    energy_J=frm.energy_J,
                    quality=frm.quality,
                    reason_codes=frm.reason_codes,
                )
                seq_global += 1
                last_elapsed = elapsed
                last_mag = None if frm.magnetization is None else frm.magnetization.copy()
                yield out_f

    return TextureFrameStream(
        source=comb_src,
        support=base_sup,
        frame_count=None,
        _factory=_iter,
    )


def track_textures(
    frames_or_source: TextureFrameStream | Iterable[TextureFrameV1] | NDArray[Any] | str | Path,
    *,
    config: TextureConfigV1 | Mapping[str, Any] | None = None,
    state: TextureTrackerState | None = None,
    source: TextureSourceV1 | None = None,
    support: TextureSupportV1 | None = None,
    chunk_size: int = 32,
    output_path: str | Path | None = None,
    persist: bool = False,
    resume: bool = False,
    interrupt_after_frames: int | None = None,
    save_checkpoint_on_interrupt: bool = True,
    **source_kwargs: Any,
) -> TextureResultV1:
    """Run causal chunked texture detection & tracking, optionally persisting ``<stem>.textures.zarr``.

    Causal results are strictly invariant to ``chunk_size``.
    """
    cfg = (
        config
        if isinstance(config, TextureConfigV1)
        else TextureConfigV1.from_dict(config)
    )

    if isinstance(frames_or_source, TextureFrameStream):
        stream_iter: Iterable[TextureFrameV1] = frames_or_source
        resolved_source = source or frames_or_source.source
        resolved_support = support or frames_or_source.support
    elif isinstance(frames_or_source, (str, Path, np.ndarray)):
        opened = open_texture_source(frames_or_source, **source_kwargs)
        stream_iter = opened
        resolved_source = source or opened.source
        resolved_support = support or opened.support
    else:
        stream_iter = frames_or_source
        resolved_source = source
        resolved_support = support

    # Peek first frame if source/support were not explicitly attached to a raw generator
    iterator = iter(stream_iter)
    first_frame: TextureFrameV1 | None = None
    if resolved_support is None or resolved_source is None:
        try:
            first_frame = next(iterator)
        except StopIteration:
            resolved_source = resolved_source or TextureSourceV1(source_id="src_empty")
            resolved_support = resolved_support or TextureSupportV1(support_id="sup_empty")
        else:
            resolved_support = resolved_support or first_frame.support
            resolved_source = resolved_source or TextureSourceV1(
                source_id=first_frame.source_id or "src_stream"
            )

    def _full_frames() -> Iterator[TextureFrameV1]:
        if first_frame is not None:
            yield first_frame
        yield from iterator

    assert resolved_source is not None and resolved_support is not None
    ana_id = (
        state.analysis_id
        if state is not None
        else deterministic_id(
            "ana",
            resolved_source.source_id,
            resolved_source.content_hash,
            resolved_support.space_fingerprint(),
            cfg.config_hash(),
            ALGORITHM_VERSION_V1,
        )
    )
    provenance: dict[str, Any] = {
        "requested_analysis_device": cfg.requested_device,
        "resolved_analysis_device": cfg.resolved_device,
        "algorithm_version": ALGORITHM_VERSION_V1,
        "discretization": resolved_support.discretization,
        "method_id": resolved_support.method_id,
        "ownership_epoch": resolved_source.ownership_epoch,
        **execution_provenance_from_meta(resolved_source.manifest_meta),
    }

    target_out: Path | None = None
    if output_path is not None or persist:
        target_out = resolve_textures_output_path(resolved_source.path, output_path)

    writer: IncrementalTextureStore | None = None
    if target_out is not None:
        writer = IncrementalTextureStore(
            target_out,
            analysis_id=ana_id,
            source=resolved_source,
            support=resolved_support,
            config=cfg,
            provenance=provenance,
            source_path_to_protect=resolved_source.path,
            resume=resume,
        )
        # The writer retains verified source-location history when a portable input moves.
        resolved_source = writer.source

    tracker = TextureTracker(config=cfg, analysis_id=ana_id)
    curr_state = (
        writer.resumed_state
        if (writer is not None and writer.resumed_state is not None)
        else (state if state is not None else tracker.initial_state(analysis_id=ana_id))
    )
    skip_up_to_seq = curr_state.last_sequence if (resume and writer is not None and writer.resumed_state is not None) else None

    mem_summaries: list[TextureFrameResultV1] = list(writer.frame_summaries) if writer is not None else []
    mem_detections: list[TextureDetectionV1] = list(writer.detections) if writer is not None else []
    mem_tracks: list[TextureTrackSampleV1] = list(writer.tracks) if writer is not None else []
    mem_events: list[TextureEventV1] = list(writer.events) if writer is not None else []
    mem_gaps: list[dict[str, Any]] = list(writer.gaps) if writer is not None else []

    committed_ids = {f.sequence: f.frame_id for f in mem_summaries} if skip_up_to_seq is not None else {}
    seen_committed: set[int] = set()
    processed_new = 0
    try:
        for chunk in _chunked_iterator(_full_frames(), chunk_size):
            c_summaries: list[TextureFrameResultV1] = []
            c_dets: list[TextureDetectionV1] = []
            c_tracks: list[TextureTrackSampleV1] = []
            c_events: list[TextureEventV1] = []
            c_gaps: list[dict[str, Any]] = []
            c_input_hashes: dict[str, str] = {}

            interrupted = False
            for frm in chunk:
                if skip_up_to_seq is not None and frm.sequence <= skip_up_to_seq:
                    if (committed_ids.get(frm.sequence) != frm.frame_id
                            or writer is None
                            or writer.frame_input_hashes.get(str(frm.sequence)) != texture_frame_input_fingerprint(frm)):
                        raise ValueError(f"Source frame {frm.sequence} changed; refusing stale checkpoint")
                    seen_committed.add(frm.sequence)
                    continue
                if (
                    resolved_source.ownership_epoch is not None
                    and frm.source_id
                    and frm.source_id != resolved_source.source_id
                ):
                    raise ValueError(
                        f"Frame source_id changed mid-stream ({frm.source_id!r} != {resolved_source.source_id!r})"
                    )
                if writer is not None:
                    c_input_hashes[str(frm.sequence)] = texture_frame_input_fingerprint(frm)
                step_out = tracker.step(frm, curr_state)
                curr_state = step_out.next_state
                c_summaries.append(step_out.frame_result)
                c_dets.extend(step_out.detections)
                c_tracks.extend(step_out.tracks)
                c_events.extend(step_out.events)
                if step_out.frame_result.scene_class == "invalid" or "missing_frame" in step_out.frame_result.reason_codes:
                    c_gaps.append(
                        {
                            "sequence": frm.sequence,
                            "time_s": frm.source_time_s,
                            "reason_codes": list(step_out.frame_result.reason_codes),
                        }
                    )
                processed_new += 1
                if interrupt_after_frames is not None and processed_new >= interrupt_after_frames:
                    interrupted = True
                    break

            if c_summaries:
                mem_summaries.extend(c_summaries)
                mem_detections.extend(c_dets)
                mem_tracks.extend(c_tracks)
                mem_events.extend(c_events)
                mem_gaps.extend(c_gaps)
                if writer is not None:
                    writer.commit_chunk(
                        frame_summaries=c_summaries,
                        detections=c_dets,
                        tracks=c_tracks,
                        events=c_events,
                        gaps=c_gaps,
                        tracker_state=curr_state,
                        frame_input_hashes=c_input_hashes,
                    )

            if interrupted:
                if writer is not None and save_checkpoint_on_interrupt:
                    ckpt_path = writer.persist_checkpoint_for_resume()
                    raise RuntimeError(
                        f"Texture tracking interrupted after {processed_new} frames; checkpoint saved at {ckpt_path}"
                    )
                raise RuntimeError(f"Texture tracking interrupted after {processed_new} frames")

        if skip_up_to_seq is not None and seen_committed != set(committed_ids):
            raise ValueError("Source no longer contains all committed checkpoint frames")
        if writer is not None:
            return writer.finalize(tracker_state=curr_state)
    except Exception:
        if writer is not None and interrupt_after_frames is None:
            writer.abort_staging()
        raise

    valid_times = [f.time_s for f in mem_summaries if f.time_s is not None]
    t_ids = {s.track_id for s in mem_tracks}
    coverage = {
        "total_frames": len(mem_summaries),
        "valid_frames": sum(1 for f in mem_summaries if f.scene_class != "invalid"),
        "gap_count": len(mem_gaps),
        "track_count": len(t_ids),
        "detection_count": len(mem_detections),
        "event_count": len(mem_events),
        "t_min_s": min(valid_times) if valid_times else None,
        "t_max_s": max(valid_times) if valid_times else None,
    }
    def _records_sha(items: list[dict[str, Any]]) -> str:
        import hashlib

        raw = json.dumps(items, sort_keys=True, separators=(",", ":"), allow_nan=False).encode("utf-8")
        return hashlib.sha256(raw).hexdigest()

    data_hashes = {
        "frames_sha256": _records_sha([f.to_summary_dict() for f in mem_summaries]),
        "detections_sha256": _records_sha([d.to_dict(include_contours=False) for d in mem_detections]),
        "tracks_sha256": _records_sha([t.to_dict() for t in mem_tracks]),
        "events_sha256": _records_sha([e.to_dict() for e in mem_events]),
    }

    return TextureResultV1(
        schema=TEXTURE_SCHEMA_V1,
        algorithm_version=ALGORITHM_VERSION_V1,
        analysis_id=ana_id,
        source=resolved_source,
        support=resolved_support,
        config=cfg,
        provenance=provenance,
        frame_summaries=tuple(mem_summaries),
        detections=tuple(mem_detections),
        tracks=tuple(mem_tracks),
        events=tuple(mem_events),
        gaps=tuple(mem_gaps),
        coverage=coverage,
        data_hashes=data_hashes,
        complete=True,
    )


def _normalize_inline_skyrmion_mapping(payload: Mapping[str, Any]) -> dict[str, Any]:
    """Normalize inline API v2 trajectory dicts (``schema`` or ``schema_version`` or ``samples``) to ``fullmag.skyrmion.v1``."""
    raw_samples = payload.get("samples")
    if not isinstance(raw_samples, list):
        raise ValueError("Inline trajectory payload requires a 'samples' list")
    if payload.get("time_kind") == "physical_time_s" and (
        not raw_samples or any(not isinstance(row, Mapping) or row.get("time_s") is None for row in raw_samples)
    ):
        raise ValueError("physical_time_s requires explicit time_s for every sample")
    norm_samples: list[dict[str, Any]] = []
    for idx, item in enumerate(raw_samples):
        if not isinstance(item, Mapping):
            raise ValueError(f"Inline trajectory sample {idx} must be a mapping")
        t_val = item.get("time_s", item.get("t_s"))
        if t_val is None:
            raise ValueError(f"Inline trajectory sample {idx} requires an explicit time_s")
        x_val = item.get("x_m", item.get("center_x_m"))
        y_val = item.get("y_m", item.get("center_y_m"))
        q_val = item.get("q", item.get("topological_charge"))
        status = item.get("status", "ok" if x_val is not None and y_val is not None else "invalid")
        if status not in ("ok", "topology_lost", "under_resolved", "invalid"):
            raise ValueError(f"Unknown inline trajectory status at sample {idx}: {status!r}")
        norm_samples.append(
            {
                "time_s": float(t_val),
                "q": float(q_val) if q_val is not None else None,
                "x_m": float(x_val) if x_val is not None else None,
                "y_m": float(y_val) if y_val is not None else None,
                "vx_m_s": float(item["vx_m_s"]) if item.get("vx_m_s") is not None else None,
                "vy_m_s": float(item["vy_m_s"]) if item.get("vy_m_s") is not None else None,
                "energy_J": float(item["energy_J"]) if item.get("energy_J") is not None else None,
                "status": status,
            }
        )
    raw_layer = payload.get("layer", 0)
    if isinstance(raw_layer, bool) or not isinstance(raw_layer, int) or raw_layer < 0:
        raise ValueError("Inline trajectory layer must be a non-negative integer")
    layer = raw_layer
    src_name = str(payload.get("source") or "inline_trajectory")
    return {
        "schema": SKYRMION_SCHEMA_V1,
        "source": src_name,
        "layer": layer,
        "time_kind": payload.get("time_kind", "physical_s"),
        "samples": norm_samples,
    }


def _validate_loaded_selection(result: TextureResultV1, stage_id: str | None,
                               dataset_id: str | None) -> TextureResultV1:
    """A persisted result is already scoped and cannot be silently reselected."""
    if stage_id is not None and result.source.stage_id != stage_id:
        raise ValueError(f"Result stage {result.source.stage_id!r} does not match {stage_id!r}")
    if dataset_id is not None and result.source.dataset_id != dataset_id:
        raise ValueError(f"Result dataset {result.source.dataset_id!r} does not match {dataset_id!r}")
    return result


def open_textures(
    source: str | Path | Mapping[str, Any] | NDArray[Any] | TextureFrameStream,
    *,
    stage_id: str | None = None,
    dataset_id: str | None = None,
    config: TextureConfigV1 | Mapping[str, Any] | None = None,
    **kwargs: Any,
) -> TextureResultV1:
    """Open an existing ``fullmag.magnetic_textures.v1`` / ``fullmag.skyrmion.v1`` artifact or analyze a run."""
    open_kwargs = dict(kwargs)
    if stage_id is not None:
        open_kwargs["stage_id"] = stage_id
    if dataset_id is not None:
        open_kwargs["dataset"] = dataset_id

    if isinstance(source, Mapping):
        if source.get("kind") in ("active_session_snapshot", "active_fem_snapshot"):
            snap_stream = open_texture_source(source, **open_kwargs)
            return track_textures(snap_stream, config=config)
        schema_tag = source.get("schema") or source.get("schema_version")
        if schema_tag == TEXTURE_SCHEMA_V1:
            norm_tex = dict(source)
            norm_tex.setdefault("schema", TEXTURE_SCHEMA_V1)
            return _validate_loaded_selection(TextureResultV1.from_dict(norm_tex), stage_id, dataset_id)
        if schema_tag == SKYRMION_SCHEMA_V1 or isinstance(source.get("samples"), list):
            if source.get("schema") == SKYRMION_SCHEMA_V1 and isinstance(source.get("source"), str) and isinstance(source.get("layer"), int):
                res = import_skyrmion_v1_report(source)
            else:
                res = import_skyrmion_v1_report(_normalize_inline_skyrmion_mapping(source))
            if source.get("time_kind") == "assumed_1ps":
                res.provenance["time_kind"] = "assumed_1ps"
            return _validate_loaded_selection(res, stage_id, dataset_id)
        raise ValueError(f"Unsupported mapping schema: {schema_tag!r}")

    if isinstance(source, (str, Path)):
        p = Path(source).resolve()
        if p.is_file() and p.name.lower().endswith(".json"):
            payload = json.loads(p.read_text(encoding="utf-8"))
            schema_tag = payload.get("schema") or payload.get("schema_version")
            if schema_tag == SKYRMION_SCHEMA_V1 and payload.get("schema") == SKYRMION_SCHEMA_V1:
                return _validate_loaded_selection(import_skyrmion_v1_report(p), stage_id, dataset_id)
            if schema_tag == SKYRMION_SCHEMA_V1 or isinstance(payload.get("samples"), list):
                res = import_skyrmion_v1_report(_normalize_inline_skyrmion_mapping(payload))
                if payload.get("time_kind") == "assumed_1ps":
                    res.provenance["time_kind"] = "assumed_1ps"
                return _validate_loaded_selection(res, stage_id, dataset_id)
            if schema_tag == TEXTURE_SCHEMA_V1:
                norm_tex = dict(payload)
                norm_tex.setdefault("schema", TEXTURE_SCHEMA_V1)
                return _validate_loaded_selection(TextureResultV1.from_dict(norm_tex), stage_id, dataset_id)
        if p.is_file() and p.name.lower().endswith(".zip"):
            from .sources import _open_zarr_root_and_closer

            grp, close, _ = _open_zarr_root_and_closer(p)
            try:
                is_result = grp.attrs.get("schema") == TEXTURE_SCHEMA_V1
            finally:
                close()
            if is_result:
                return _validate_loaded_selection(load_texture_result(p), stage_id, dataset_id)
        if p.is_dir():
            # Once identified as a result, propagate every integrity failure.
            if p.name.endswith(".textures.zarr") or (p / ".zgroup").is_file() or (p / "zarr.json").is_file():
                from .sources import _open_zarr_root_and_closer

                grp, close, _ = _open_zarr_root_and_closer(p)
                try:
                    def has_node(key: str) -> bool:
                        try:
                            grp[key]
                            return True
                        except KeyError:
                            return False
                    is_result = (grp.attrs.get("schema") == TEXTURE_SCHEMA_V1 or
                                 all(has_node(k) for k in ("frames", "detections", "tracks", "events")) or
                                 p.name.endswith(".textures.zarr"))
                finally:
                    close()
                if is_result:
                    return _validate_loaded_selection(load_texture_result(p), stage_id, dataset_id)
            # A study directory may contain the actual main.zarr store.
            main = p / "main.zarr" if (p / "main.zarr").is_dir() else p
            has_manifests = bool(list(main.glob("stages/*/manifest.json")))
            if has_manifests and dataset_id is None:
                selection = [stage_id] if stage_id is not None else None
                ms_stream = open_multistage_zarr_frames(main, stage_ids=selection, **kwargs)
                return track_textures(ms_stream, config=config)
            if main != p:
                return track_textures(main, config=config, **open_kwargs)

    return track_textures(source, config=config, **open_kwargs)  # type: ignore[arg-type]
