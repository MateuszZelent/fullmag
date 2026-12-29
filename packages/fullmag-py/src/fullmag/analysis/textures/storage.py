"""Incremental, crash-safe Zarr persistence for ``fullmag.magnetic_textures.v1`` (``<stem>.textures.zarr``)."""

from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import shutil
from uuid import uuid4
from typing import Any, Mapping, Sequence

import numpy as np

from .models import (
    ALGORITHM_VERSION_V1,
    TEXTURE_SCHEMA_V1,
    TextureConfigV1,
    TextureDetectionV1,
    TextureEventV1,
    TextureFrameResultV1,
    TextureResultV1,
    TextureSourceV1,
    TextureSupportV1,
    TextureTrackSampleV1,
    canonical_sha256,
)
from .tracking import TextureTrackerState


def _require_zarr() -> Any:
    try:
        import zarr
    except ImportError as exc:
        raise ImportError(
            "Texture Zarr persistence requires zarr (`pip install fullmag[textures]`)."
        ) from exc
    return zarr


def _validate_safe_path(path: str | Path, *, role: str) -> Path:
    raw = Path(path)
    if ".." in raw.parts:
        raise ValueError(f"Refusing path traversal ('..') in {role} path: {path!r}")
    return raw.resolve()


def resolve_textures_output_path(
    source_path: str | Path | None,
    output_path: str | Path | None = None,
) -> Path:
    """Resolve sibling ``<stem>.textures.zarr`` output store while strictly protecting the source archive."""
    src_resolved = _validate_safe_path(source_path, role="source") if source_path is not None else None

    if output_path is not None:
        out_resolved = _validate_safe_path(output_path, role="output")
    else:
        if src_resolved is None:
            raise ValueError("Either source_path or output_path must be provided for persistence")
        name = src_resolved.name
        for suffix in (".zarr.zip", ".zarr", ".hdf5", ".h5", ".skyrmion.json", ".json", ".zip"):
            if name.lower().endswith(suffix):
                stem = name[: -len(suffix)]
                break
        else:
            stem = src_resolved.stem
        out_resolved = (src_resolved.parent / f"{stem}.textures.zarr").resolve()

    if src_resolved is not None:
        if (out_resolved == src_resolved or src_resolved in out_resolved.parents
                or out_resolved in src_resolved.parents):
            raise ValueError(
                f"Refusing to write texture analysis inside source archive {src_resolved}"
            )
    return out_resolved


def _sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def _pack_contours(
    detections: Sequence[TextureDetectionV1],
    attr_name: str,
) -> tuple[np.ndarray, np.ndarray]:
    offsets = [0]
    chunks: list[np.ndarray] = []
    total = 0
    for det in detections:
        arr = getattr(det, attr_name)
        if arr is not None and len(arr) > 0:
            pts = np.asarray(arr, dtype=np.float64).reshape((-1, 2))
            chunks.append(pts)
            total += len(pts)
        offsets.append(total)
    pts_all = np.vstack(chunks) if chunks else np.empty((0, 2), dtype=np.float64)
    return np.asarray(offsets, dtype=np.int64), pts_all


def _write_bytes_dataset(group: Any, name: str, raw: bytes) -> str:
    digest = _sha256_bytes(raw)
    arr = np.frombuffer(raw, dtype=np.uint8)
    if name in group:
        del group[name]
    ds = group.create_dataset(name, data=arr, dtype="|u1", overwrite=True)
    ds.attrs["sha256"] = digest
    ds.attrs["byte_length"] = len(raw)
    return digest


def _read_verified_bytes_dataset(group: Any, name: str, *, label: str) -> bytes:
    if name not in group:
        raise ValueError(f"Missing required block '{name}' in {label}")
    ds = group[name]
    raw = np.asarray(ds[...], dtype=np.uint8).tobytes()
    expected_len = ds.attrs.get("byte_length")
    if expected_len is not None and len(raw) != int(expected_len):
        raise ValueError(
            f"Corrupted texture block '{name}' in {label}: expected {expected_len} bytes, got {len(raw)}"
        )
    expected_sha = ds.attrs.get("sha256")
    if not isinstance(expected_sha, str) or _sha256_bytes(raw) != expected_sha:
        raise ValueError(
            f"Corrupted texture block '{name}' in {label}: SHA-256 checksum mismatch"
        )
    return raw


class IncrementalTextureStore:
    """Chunked incremental writer with checkpointing and atomic completion."""

    def __init__(
        self,
        output_path: str | Path,
        *,
        analysis_id: str,
        source: TextureSourceV1,
        support: TextureSupportV1,
        config: TextureConfigV1,
        provenance: Mapping[str, Any] | None = None,
        source_path_to_protect: str | Path | None = None,
        resume: bool = False,
    ) -> None:
        self.final_path = resolve_textures_output_path(source_path_to_protect, output_path)
        self.analysis_id = analysis_id
        self.source = source
        self.support = support
        self.config = config
        self.provenance = dict(provenance or {})

        # Never replace an unrelated file or directory, even with an explicit output path.
        has_existing_complete = False
        if self.final_path.exists():
            if not self.final_path.is_dir():
                raise ValueError(f"Refusing to replace non-result path {self.final_path}")
            try:
                existing_grp = _require_zarr().open_group(str(self.final_path), mode="r")
                if existing_grp.attrs.get("schema") != TEXTURE_SCHEMA_V1:
                    raise ValueError("not a magnetic texture result")
                has_existing_complete = bool(existing_grp.attrs.get("complete") is True)
            except Exception as exc:
                raise ValueError(f"Refusing to replace non-result directory {self.final_path}") from exc

        self.frame_summaries: list[TextureFrameResultV1] = []
        self.detections: list[TextureDetectionV1] = []
        self.tracks: list[TextureTrackSampleV1] = []
        self.events: list[TextureEventV1] = []
        self.gaps: list[dict[str, Any]] = []
        self.resumed_state: TextureTrackerState | None = None

        self._work_path = self.final_path.parent / f".{self.final_path.name}.staging.{uuid4().hex}"
        self._using_staging = True
        if resume:
            if not self.final_path.exists() or has_existing_complete:
                raise ValueError("Resume requires an existing incomplete texture result")
            # Resume into a private copy so a crash cannot damage the published checkpoint.
            shutil.copytree(self.final_path, self._work_path)
            try:
                self._load_checkpoint()
            except Exception:
                self.abort_staging()
                raise
        else:
            self._init_store()

    def _init_store(self) -> None:
        root = _require_zarr().open_group(str(self._work_path), mode="w")
        root.attrs.update(
            {
                "schema": TEXTURE_SCHEMA_V1,
                "algorithm_version": ALGORITHM_VERSION_V1,
                "analysis_id": self.analysis_id,
                "complete": False,
                "committed_frames": 0,
                "source": self.source.to_dict(),
                "support": self.support.to_dict(include_geometry=False),
                "config": self.config.to_dict(),
                "provenance": self.provenance,
            }
        )
        topo = root.create_group("topology")
        topo.attrs["space_fingerprint"] = self.support.space_fingerprint()
        if self.support.active_mask is not None:
            topo.create_dataset("active_mask", data=self.support.active_mask.astype(np.uint8))
        if self.support.vertices_uv_m is not None:
            topo.create_dataset("vertices_uv_m", data=self.support.vertices_uv_m, dtype="<f8")
        if self.support.vertices_xyz_m is not None:
            topo.create_dataset("vertices_xyz_m", data=self.support.vertices_xyz_m, dtype="<f8")
        if self.support.triangles is not None:
            topo.create_dataset("triangles", data=self.support.triangles, dtype="<i8")

    def _load_checkpoint(self) -> None:
        root = _require_zarr().open_group(str(self._work_path), mode="r")
        if root.attrs.get("schema") != TEXTURE_SCHEMA_V1:
            raise ValueError(f"Invalid checkpoint store schema in {self._work_path}")
        if root.attrs.get("algorithm_version") != ALGORITHM_VERSION_V1:
            raise ValueError("Algorithm version changed; refusing stale checkpoint")
        if TextureConfigV1.from_dict(root.attrs.get("config")).config_hash() != self.config.config_hash():
            raise ValueError("Texture configuration changed; refusing stale checkpoint")
        stored_support = _read_store_records(root, store_path=self._work_path).support
        if stored_support.space_fingerprint() != self.support.space_fingerprint():
            raise ValueError("Texture support changed; refusing stale checkpoint")
        stored_src = TextureSourceV1.from_dict(root.attrs["source"])
        if (
            self.source.ownership_epoch is not None
            and stored_src.ownership_epoch is not None
            and self.source.ownership_epoch != stored_src.ownership_epoch
        ):
            raise ValueError(
                f"Ownership epoch changed ({stored_src.ownership_epoch} -> {self.source.ownership_epoch}); "
                "refusing to resume stale checkpoint."
            )
        if stored_src.source_id != self.source.source_id:
            raise ValueError(
                f"Source identity mismatch on resume ({stored_src.source_id} != {self.source.source_id})"
            )

        ckpt_grp = root["checkpoints"]
        ckpt_raw = _read_verified_bytes_dataset(ckpt_grp, "state_json", label=str(self._work_path))
        ckpt_obj = json.loads(ckpt_raw.decode("utf-8"))
        self.resumed_state = TextureTrackerState.from_dict(ckpt_obj["tracker_state"])
        # Preserve the identity of the in-progress analysis while accepting verified appended frames.
        self.analysis_id = self.resumed_state.analysis_id

        partial_res = _read_store_records(root, store_path=self._work_path)
        self.frame_summaries = list(partial_res.frame_summaries)
        self.detections = list(partial_res.detections)
        self.tracks = list(partial_res.tracks)
        self.events = list(partial_res.events)
        self.gaps = list(partial_res.gaps)

    def commit_chunk(
        self,
        *,
        frame_summaries: Sequence[TextureFrameResultV1],
        detections: Sequence[TextureDetectionV1],
        tracks: Sequence[TextureTrackSampleV1],
        events: Sequence[TextureEventV1],
        gaps: Sequence[Mapping[str, Any]],
        tracker_state: TextureTrackerState,
    ) -> None:
        """Persist an incremental chunk and update the verified checkpoint atomically."""
        self.frame_summaries.extend(frame_summaries)
        self.detections.extend(detections)
        self.tracks.extend(tracks)
        self.events.extend(events)
        self.gaps.extend(dict(g) for g in gaps)
        self._flush_tables(tracker_state=tracker_state, complete=False)

    def _publish_staging(self) -> None:
        """Publish the new directory, restoring the old result if the rename fails."""
        backup = self.final_path.parent / f".{self.final_path.name}.old.{uuid4().hex}"
        moved_old = False
        if self.final_path.exists():
            os.replace(self.final_path, backup)
            moved_old = True
        try:
            os.replace(self._work_path, self.final_path)
        except BaseException:
            if moved_old:
                # A failed restore leaves the backup intact for recovery.
                os.replace(backup, self.final_path)
            raise
        self._using_staging = False
        self._work_path = self.final_path
        if moved_old:
            shutil.rmtree(backup)

    def finalize(self, *, tracker_state: TextureTrackerState | None = None, complete: bool = True) -> TextureResultV1:
        """Write the final manifest and publish without losing the previous result on failure."""
        result = self._flush_tables(tracker_state=tracker_state, complete=complete)
        if self._using_staging:
            self._publish_staging()
        return result.with_store_path(self.final_path)

    def abort_staging(self) -> None:
        """Remove only this writer's private staging directory."""
        if self._using_staging and self._work_path.exists():
            shutil.rmtree(self._work_path, ignore_errors=True)

    def persist_checkpoint_for_resume(self) -> Path:
        """Publish an incomplete checkpoint without replacing a completed result."""
        if self._using_staging:
            if self.final_path.exists():
                existing = _require_zarr().open_group(str(self.final_path), mode="r")
                if existing.attrs.get("complete") is True:
                    self.abort_staging()
                    return self.final_path
            self._publish_staging()
        return self.final_path

    def _flush_tables(
        self,
        *,
        tracker_state: TextureTrackerState | None,
        complete: bool,
    ) -> TextureResultV1:
        root = _require_zarr().open_group(str(self._work_path), mode="a")

        # 1. Frames table
        f_grp = root.require_group("frames")
        n_f = len(self.frame_summaries)
        f_seq = np.array([f.sequence for f in self.frame_summaries], dtype=np.int64)
        f_time = np.array(
            [np.nan if f.time_s is None else f.time_s for f in self.frame_summaries],
            dtype=np.float64,
        )
        f_qtot = np.array(
            [np.nan if f.q_total is None else f.q_total for f in self.frame_summaries],
            dtype=np.float64,
        )
        f_grp.create_dataset("sequence", data=f_seq, dtype="<i8", overwrite=True)
        f_grp.create_dataset("time_s", data=f_time, dtype="<f8", overwrite=True)
        f_grp.create_dataset("q_total", data=f_qtot, dtype="<f8", overwrite=True)
        frames_bytes = json.dumps(
            [f.to_summary_dict() for f in self.frame_summaries],
            sort_keys=True,
            separators=(",", ":"),
            allow_nan=False,
        ).encode("utf-8")
        frames_sha = _write_bytes_dataset(f_grp, "records_json", frames_bytes)

        # 2. Detections table + offset-indexed contours
        d_grp = root.require_group("detections")
        c_off, c_pts = _pack_contours(self.detections, "contour_uv_m")
        ic_off, ic_pts = _pack_contours(self.detections, "inner_contour_uv_m")
        d_grp.create_dataset("contour_offsets", data=c_off, dtype="<i8", overwrite=True)
        d_grp.create_dataset("contour_points", data=c_pts, dtype="<f8", overwrite=True)
        d_grp.create_dataset("inner_contour_offsets", data=ic_off, dtype="<i8", overwrite=True)
        d_grp.create_dataset("inner_contour_points", data=ic_pts, dtype="<f8", overwrite=True)
        dets_bytes = json.dumps(
            [d.to_dict(include_contours=False) for d in self.detections],
            sort_keys=True,
            separators=(",", ":"),
            allow_nan=False,
        ).encode("utf-8")
        dets_sha = _write_bytes_dataset(d_grp, "records_json", dets_bytes)

        # 3. Tracks table + range index
        t_grp = root.require_group("tracks")
        t_wrapped = np.array(
            [s.wrapped_m if s.wrapped_m is not None else (np.nan, np.nan) for s in self.tracks],
            dtype=np.float64,
        ).reshape((-1, 2))
        t_unwrapped = np.array(
            [s.unwrapped_m if s.unwrapped_m is not None else (np.nan, np.nan) for s in self.tracks],
            dtype=np.float64,
        ).reshape((-1, 2))
        t_vel = np.array(
            [s.velocity_m_s if s.velocity_m_s is not None else (np.nan, np.nan) for s in self.tracks],
            dtype=np.float64,
        ).reshape((-1, 2))
        t_shift = np.array([s.image_shift for s in self.tracks], dtype=np.int64).reshape((-1, 2))
        t_grp.create_dataset("wrapped_uv_m", data=t_wrapped, dtype="<f8", overwrite=True)
        t_grp.create_dataset("unwrapped_uv_m", data=t_unwrapped, dtype="<f8", overwrite=True)
        t_grp.create_dataset("velocity_uv_m_s", data=t_vel, dtype="<f8", overwrite=True)
        t_grp.create_dataset("image_shift", data=t_shift, dtype="<i8", overwrite=True)

        track_index: dict[str, dict[str, Any]] = {}
        for row_idx, smp in enumerate(self.tracks):
            entry = track_index.setdefault(
                smp.track_id,
                {"rows": [], "seq_min": smp.sequence, "seq_max": smp.sequence, "t_min_s": smp.time_s, "t_max_s": smp.time_s},
            )
            entry["rows"].append(row_idx)
            entry["seq_max"] = smp.sequence
            if smp.time_s is not None:
                entry["t_min_s"] = smp.time_s if entry["t_min_s"] is None else min(entry["t_min_s"], smp.time_s)
                entry["t_max_s"] = smp.time_s if entry["t_max_s"] is None else max(entry["t_max_s"], smp.time_s)
        _write_bytes_dataset(
            t_grp,
            "index_json",
            json.dumps(track_index, separators=(",", ":"), allow_nan=False).encode("utf-8"),
        )
        tracks_bytes = json.dumps(
            [s.to_dict() for s in self.tracks],
            sort_keys=True,
            separators=(",", ":"),
            allow_nan=False,
        ).encode("utf-8")
        tracks_sha = _write_bytes_dataset(t_grp, "records_json", tracks_bytes)

        # 4. Events table
        e_grp = root.require_group("events")
        events_bytes = json.dumps(
            [e.to_dict() for e in self.events],
            sort_keys=True,
            separators=(",", ":"),
            allow_nan=False,
        ).encode("utf-8")
        events_sha = _write_bytes_dataset(e_grp, "records_json", events_bytes)

        # 5. Checkpoint state
        if tracker_state is not None:
            ckpt_grp = root.require_group("checkpoints")
            ckpt_bytes = json.dumps(
                {
                    "committed_frames": n_f,
                    "last_sequence": tracker_state.last_sequence,
                    "tracker_state": tracker_state.to_dict(),
                },
                separators=(",", ":"),
                allow_nan=False,
            ).encode("utf-8")
            _write_bytes_dataset(ckpt_grp, "state_json", ckpt_bytes)

        valid_times = [f.time_s for f in self.frame_summaries if f.time_s is not None]
        coverage = {
            "total_frames": n_f,
            "valid_frames": sum(1 for f in self.frame_summaries if f.scene_class != "invalid"),
            "gap_count": len(self.gaps),
            "track_count": len(track_index),
            "detection_count": len(self.detections),
            "event_count": len(self.events),
            "t_min_s": min(valid_times) if valid_times else None,
            "t_max_s": max(valid_times) if valid_times else None,
        }
        data_hashes = {
            "frames_sha256": frames_sha,
            "detections_sha256": dets_sha,
            "tracks_sha256": tracks_sha,
            "events_sha256": events_sha,
        }
        manifest_sha = canonical_sha256(
            TEXTURE_SCHEMA_V1,
            ALGORITHM_VERSION_V1,
            self.analysis_id,
            self.source.to_dict(),
            self.support.to_dict(include_geometry=False),
            self.config.to_dict(),
            data_hashes,
            coverage,
            complete,
        )
        root.attrs.update(
            {
                "schema": TEXTURE_SCHEMA_V1,
                "algorithm_version": ALGORITHM_VERSION_V1,
                "analysis_id": self.analysis_id,
                "complete": bool(complete),
                "committed_frames": n_f,
                "manifest_sha256": manifest_sha,
                "source": self.source.to_dict(),
                "support": self.support.to_dict(include_geometry=False),
                "config": self.config.to_dict(),
                "provenance": self.provenance,
                "coverage": coverage,
                "gaps": self.gaps,
                "data_hashes": data_hashes,
            }
        )

        return TextureResultV1(
            schema=TEXTURE_SCHEMA_V1,
            algorithm_version=ALGORITHM_VERSION_V1,
            analysis_id=self.analysis_id,
            source=self.source,
            support=self.support,
            config=self.config,
            provenance=self.provenance,
            frame_summaries=tuple(self.frame_summaries),
            detections=tuple(self.detections),
            tracks=tuple(self.tracks),
            events=tuple(self.events),
            gaps=tuple(self.gaps),
            coverage=coverage,
            data_hashes=data_hashes,
            complete=complete,
            store_path=self._work_path,
        )


def _read_store_records(root: Any, *, store_path: Path) -> TextureResultV1:
    label = str(store_path)
    if root.attrs.get("schema") != TEXTURE_SCHEMA_V1:
        raise ValueError(
            f"Expected schema {TEXTURE_SCHEMA_V1!r} in {label}, got {root.attrs.get('schema')!r}"
        )

    f_grp = root["frames"]
    d_grp = root["detections"]
    t_grp = root["tracks"]
    e_grp = root["events"]

    frames_raw = _read_verified_bytes_dataset(f_grp, "records_json", label=label)
    dets_raw = _read_verified_bytes_dataset(d_grp, "records_json", label=label)
    tracks_raw = _read_verified_bytes_dataset(t_grp, "records_json", label=label)
    events_raw = _read_verified_bytes_dataset(e_grp, "records_json", label=label)

    data_hashes = dict(root.attrs.get("data_hashes") or {})
    for key, actual_raw in (
        ("frames_sha256", frames_raw),
        ("detections_sha256", dets_raw),
        ("tracks_sha256", tracks_raw),
        ("events_sha256", events_raw),
    ):
        expected = data_hashes.get(key)
        if expected is not None and _sha256_bytes(actual_raw) != expected:
            raise ValueError(f"Manifest hash mismatch for '{key}' in {label}")

    c_off = np.asarray(d_grp["contour_offsets"][...], dtype=np.int64)
    c_pts = np.asarray(d_grp["contour_points"][...], dtype=np.float64)
    ic_off = np.asarray(d_grp["inner_contour_offsets"][...], dtype=np.int64)
    ic_pts = np.asarray(d_grp["inner_contour_points"][...], dtype=np.float64)

    det_dicts = json.loads(dets_raw.decode("utf-8"))
    if len(c_off) != len(det_dicts) + 1 or len(ic_off) != len(det_dicts) + 1:
        raise ValueError(f"Corrupted contour offset index in {label}")

    detections: list[TextureDetectionV1] = []
    for i, dd in enumerate(det_dicts):
        s0, s1 = int(c_off[i]), int(c_off[i + 1])
        is0, is1 = int(ic_off[i]), int(ic_off[i + 1])
        dd_full = dict(dd)
        dd_full["contour_uv_m"] = c_pts[s0:s1] if s1 > s0 else None
        dd_full["inner_contour_uv_m"] = ic_pts[is0:is1] if is1 > is0 else None
        detections.append(TextureDetectionV1.from_dict(dd_full))

    sup_dict = dict(root.attrs["support"])
    if "topology" in root:
        topo = root["topology"]
        if "active_mask" in topo:
            sup_dict["active_mask"] = np.asarray(topo["active_mask"][...], dtype=bool)
        if "vertices_uv_m" in topo:
            sup_dict["vertices_uv_m"] = np.asarray(topo["vertices_uv_m"][...], dtype=np.float64)
        if "vertices_xyz_m" in topo:
            sup_dict["vertices_xyz_m"] = np.asarray(topo["vertices_xyz_m"][...], dtype=np.float64)
        if "triangles" in topo:
            sup_dict["triangles"] = np.asarray(topo["triangles"][...], dtype=np.int64)

    frame_summaries = tuple(
        TextureFrameResultV1.summary_from_dict(item)
        for item in json.loads(frames_raw.decode("utf-8"))
    )
    tracks = tuple(
        TextureTrackSampleV1.from_dict(item)
        for item in json.loads(tracks_raw.decode("utf-8"))
    )
    events = tuple(
        TextureEventV1.from_dict(item)
        for item in json.loads(events_raw.decode("utf-8"))
    )

    return TextureResultV1(
        schema=TEXTURE_SCHEMA_V1,
        algorithm_version=str(root.attrs.get("algorithm_version", ALGORITHM_VERSION_V1)),
        analysis_id=str(root.attrs["analysis_id"]),
        source=TextureSourceV1.from_dict(root.attrs["source"]),
        support=TextureSupportV1.from_dict(sup_dict),
        config=TextureConfigV1.from_dict(root.attrs.get("config")),
        provenance=dict(root.attrs.get("provenance") or {}),
        frame_summaries=frame_summaries,
        detections=tuple(detections),
        tracks=tracks,
        events=events,
        gaps=tuple(dict(g) for g in (root.attrs.get("gaps") or ())),
        coverage=dict(root.attrs.get("coverage") or {}),
        data_hashes=data_hashes,
        complete=bool(root.attrs.get("complete", False)),
        store_path=store_path,
    )


def save_texture_result(
    result: TextureResultV1,
    output_path: str | Path,
    *,
    source_path_to_protect: str | Path | None = None,
) -> Path:
    """Atomically write a complete ``TextureResultV1`` to a ``<stem>.textures.zarr`` store."""
    writer = IncrementalTextureStore(
        output_path,
        analysis_id=result.analysis_id,
        source=result.source,
        support=result.support,
        config=result.config,
        provenance=result.provenance,
        source_path_to_protect=source_path_to_protect or result.source.path,
        resume=False,
    )
    try:
        writer.frame_summaries = list(result.frame_summaries)
        writer.detections = list(result.detections)
        writer.tracks = list(result.tracks)
        writer.events = list(result.events)
        writer.gaps = list(result.gaps)
        writer.finalize(complete=result.complete)
    except Exception:
        writer.abort_staging()
        raise
    return writer.final_path


def load_texture_result(path: str | Path) -> TextureResultV1:
    """Open and verify a persisted ``fullmag.magnetic_textures.v1`` Zarr store."""
    resolved = _validate_safe_path(path, role="result")
    if not resolved.exists():
        raise FileNotFoundError(f"Texture result store does not exist: {resolved}")
    root = _require_zarr().open_group(str(resolved), mode="r")
    return _read_store_records(root, store_path=resolved)
