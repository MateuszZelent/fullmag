"""Incremental, crash-safe Zarr persistence for ``fullmag.magnetic_textures.v1`` (``<stem>.textures.zarr``)."""

from __future__ import annotations

import ctypes
import errno
import hashlib
import json
import os
from pathlib import Path
import shutil
import stat
import sys
import tempfile
import warnings
import zipfile
from contextlib import contextmanager
from dataclasses import replace
from uuid import uuid4
from typing import Any, Mapping, Sequence

import numpy as np

from .models import (
    ALGORITHM_VERSION_V1,
    TEXTURE_SCHEMA_V1,
    TextureConfigV1,
    TextureDetectionV1,
    TextureEventV1,
    TextureFrameV1,
    TextureFrameResultV1,
    TextureResultV1,
    TextureSourceV1,
    TextureSupportV1,
    TextureTrackSampleV1,
    array_sha256,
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
        if Path(output_path).is_symlink():
            raise ValueError(f"Refusing symbolic link output path: {output_path}")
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
        candidate = src_resolved.parent / f"{stem}.textures.zarr"
        if candidate.is_symlink():
            raise ValueError(f"Refusing symbolic link output path: {candidate}")
        out_resolved = candidate.resolve()

    if src_resolved is not None:
        if (out_resolved == src_resolved or src_resolved in out_resolved.parents
                or out_resolved in src_resolved.parents):
            raise ValueError(
                f"Refusing to write texture analysis inside source archive {src_resolved}"
            )
    return out_resolved


_DirectoryIdentity = tuple[int, int]


def _directory_identity(info: os.stat_result) -> _DirectoryIdentity:
    if not stat.S_ISDIR(info.st_mode):
        raise ValueError("Expected a directory without a symbolic link")
    return (info.st_dev, info.st_ino)


def _path_identity(path: Path) -> _DirectoryIdentity | None:
    try:
        return _directory_identity(path.lstat())
    except FileNotFoundError:
        return None


def _entry_identity(parent_fd: int | None, path: Path) -> _DirectoryIdentity | None:
    try:
        info = (os.stat(path.name, dir_fd=parent_fd, follow_symlinks=False)
                if parent_fd is not None else path.lstat())
        return (info.st_dev, info.st_ino)
    except FileNotFoundError:
        return None


@contextmanager
def _owned_parent(path: Path, expected: _DirectoryIdentity):
    """Anchor operations to the directory originally selected by the writer."""
    if os.name == "posix" and hasattr(os, "O_DIRECTORY") and hasattr(os, "O_NOFOLLOW"):
        fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        try:
            if _directory_identity(os.fstat(fd)) != expected:
                raise ValueError("Texture output parent changed during analysis")
            yield fd
        finally:
            os.close(fd)
    else:
        if _path_identity(path) != expected:
            raise ValueError("Texture output parent changed during analysis")
        yield None


def _rename_atomic(parent_fd: int | None, source: Path, destination: Path, *, exchange: bool) -> None:
    """Never emulate exchange with a sequence of renames."""
    if sys.platform.startswith("linux") and parent_fd is not None:
        libc = ctypes.CDLL(None, use_errno=True)
        rename = getattr(libc, "renameat2", None)
        if rename is None:
            raise OSError(errno.ENOTSUP, "Atomic directory publication requires renameat2")
        rename.argtypes = [ctypes.c_int, ctypes.c_char_p, ctypes.c_int, ctypes.c_char_p, ctypes.c_uint]
        rename.restype = ctypes.c_int
        # Linux RENAME_EXCHANGE and RENAME_NOREPLACE.
        flags = 2 if exchange else 1
        if rename(parent_fd, os.fsencode(source.name), parent_fd, os.fsencode(destination.name), flags):
            code = ctypes.get_errno()
            raise OSError(code, f"Atomic texture publication failed: {os.strerror(code)}")
        return
    if os.name == "nt" and parent_fd is None and not exchange:
        # Windows rename fails if the destination already exists.
        os.rename(source, destination)
        return
    raise OSError(errno.ENOTSUP, "Atomic texture directory exchange is unavailable on this platform")


def _remove_directory_contents(fd: int) -> None:
    """Remove entries through an opened directory, never following links."""
    for name in os.listdir(fd):
        try:
            info = os.stat(name, dir_fd=fd, follow_symlinks=False)
        except FileNotFoundError:
            continue
        if stat.S_ISDIR(info.st_mode):
            child = os.open(name, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=fd)
            try:
                if _directory_identity(os.fstat(child)) != _directory_identity(info):
                    raise ValueError("Texture directory changed during cleanup")
                _remove_directory_contents(child)
                current = os.stat(name, dir_fd=fd, follow_symlinks=False)
                if _directory_identity(current) != _directory_identity(info):
                    raise ValueError("Texture directory changed during cleanup")
                os.rmdir(name, dir_fd=fd)
            finally:
                os.close(child)
        else:
            os.unlink(name, dir_fd=fd)


def _remove_owned_directory(parent_fd: int | None, path: Path, expected: _DirectoryIdentity) -> None:
    """Preserve any unexpected directory and leave it available for inspection."""
    try:
        if parent_fd is None or not hasattr(os, "O_NOFOLLOW"):
            raise OSError(errno.ENOTSUP, "Safe directory cleanup is unavailable")
        fd = os.open(path.name, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=parent_fd)
        try:
            if _directory_identity(os.fstat(fd)) != expected:
                raise ValueError("Texture directory changed before cleanup")
            _remove_directory_contents(fd)
            if _entry_identity(parent_fd, path) != expected:
                raise ValueError("Texture directory changed during cleanup")
            os.rmdir(path.name, dir_fd=parent_fd)
        finally:
            os.close(fd)
    except FileNotFoundError:
        return
    except (OSError, ValueError) as exc:
        warnings.warn(f"Preserving texture directory {path}: {exc}", RuntimeWarning, stacklevel=2)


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


def _topology_sha256(arrays: Mapping[str, Any]) -> str:
    """Hash optional topology blocks with their canonical storage dtypes."""
    dtypes = {"active_mask": np.bool_, "vertices_uv_m": np.float64,
              "vertices_xyz_m": np.float64, "triangles": np.int64}
    return canonical_sha256({
        name: array_sha256(np.asarray(arrays[name], dtype=dtype))
        if arrays.get(name) is not None else None
        for name, dtype in dtypes.items()
    })


def _contours_sha256(c_off: Any, c_pts: Any, ic_off: Any, ic_pts: Any) -> str:
    return canonical_sha256(
        array_sha256(np.asarray(c_off, dtype=np.int64)),
        array_sha256(np.asarray(c_pts, dtype=np.float64)),
        array_sha256(np.asarray(ic_off, dtype=np.int64)),
        array_sha256(np.asarray(ic_pts, dtype=np.float64)),
    )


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


def texture_frame_input_fingerprint(frame: TextureFrameV1) -> str:
    """Bind every input used by the detector to a resumable checkpoint."""
    values_hash = (None if frame.magnetization is None else
                   array_sha256(np.asarray(frame.magnetization, dtype=np.float64)))
    xyz_hash = (None if frame.support.vertices_xyz_m is None else
                array_sha256(np.asarray(frame.support.vertices_xyz_m, dtype=np.float64)))
    return canonical_sha256(
        "texture-frame-input.v1", frame.frame_id, frame.sequence, frame.source_id,
        frame.source_step, frame.source_time_s, frame.time_kind, frame.field_revision,
        frame.mesh_revision, frame.storage_index, frame.units, frame.quality,
        frame.reason_codes, frame.energy_J, values_hash, frame.support.space_fingerprint(),
        frame.support.to_dict(include_geometry=False), xyz_hash,
    )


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

        # Capture the identity before reading the result, and check it again
        # before publication. Concurrent writers must not replace each other.
        self.final_path.parent.mkdir(parents=True, exist_ok=True)
        self._parent_identity = _directory_identity(self.final_path.parent.lstat())
        self._final_identity = _path_identity(self.final_path)
        self._existing_analysis_id = None
        has_existing_complete = False
        if self._final_identity is not None:
            if not self.final_path.is_dir():
                raise ValueError(f"Refusing to replace non-result path {self.final_path}")
            try:
                existing_grp = _require_zarr().open_group(str(self.final_path), mode="r")
                if existing_grp.attrs.get("schema") != TEXTURE_SCHEMA_V1:
                    raise ValueError("not a magnetic texture result")
                has_existing_complete = bool(existing_grp.attrs.get("complete") is True)
                self._existing_analysis_id = existing_grp.attrs.get("analysis_id")
                if _path_identity(self.final_path) != self._final_identity:
                    raise ValueError("Texture result changed while opening")
            except Exception as exc:
                raise ValueError(f"Refusing to replace non-result directory {self.final_path}") from exc

        self.frame_summaries: list[TextureFrameResultV1] = []
        self.detections: list[TextureDetectionV1] = []
        self.tracks: list[TextureTrackSampleV1] = []
        self.events: list[TextureEventV1] = []
        self.gaps: list[dict[str, Any]] = []
        self.resumed_state: TextureTrackerState | None = None
        self.frame_input_hashes: dict[str, str] = {}

        self._work_path = self.final_path.parent / f".{self.final_path.name}.staging.{uuid4().hex}"
        self._using_staging = True
        if resume and (self._final_identity is None or has_existing_complete):
            raise ValueError("Resume requires an existing incomplete texture result")
        with _owned_parent(self.final_path.parent, self._parent_identity) as parent_fd:
            if parent_fd is None:
                self._work_path.mkdir(mode=0o700)
            else:
                os.mkdir(self._work_path.name, mode=0o700, dir_fd=parent_fd)
            self._work_identity = _entry_identity(parent_fd, self._work_path)
        assert self._work_identity is not None
        try:
            if resume:
                # A crash while copying or writing cannot damage the published checkpoint.
                shutil.copytree(self.final_path, self._work_path, dirs_exist_ok=True, symlinks=True)
                for root, dirs, files in os.walk(self._work_path, followlinks=False):
                    if any((Path(root) / name).is_symlink() for name in dirs + files):
                        raise ValueError("Refusing symbolic links in a texture checkpoint")
                self._load_checkpoint()
            else:
                self._init_store()
        except BaseException:
            self.abort_staging()
            raise

    def _init_store(self) -> None:
        root = _require_zarr().open_group(str(self._work_path), mode="a")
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

        portable_version = self.source.manifest_meta.get("portable_identity_version")
        stored_version = stored_src.manifest_meta.get("portable_identity_version")
        if portable_version is None and stored_version is None:
            identity_fields = ("source_kind", "run_id", "case_id", "stage_id", "task_id", "attempt_id",
                               "ownership_epoch", "session_generation", "dataset_id", "dataset_revision")
            if any(getattr(self.source, field) != getattr(stored_src, field) for field in identity_fields):
                raise ValueError("Source identity changed; refusing stale checkpoint")
            for key in ("source_execution_provenance", "physics_sha256"):
                if self.source.manifest_meta.get(key) != stored_src.manifest_meta.get(key):
                    raise ValueError("Source execution provenance changed; refusing stale checkpoint")

        if portable_version is not None or stored_version is not None:
            if portable_version != "zarr-content.v1" or stored_version != portable_version:
                raise ValueError("Portable source identity version changed; refusing stale checkpoint")
            if self.source.source_kind not in ("zarr", "zarr_zip"):
                raise ValueError("Portable identity requires an archived Zarr source")
            # An ID alone is insufficient if a caller supplied a modified source record.
            fields = ("source_id", "source_kind", "run_id", "case_id", "stage_id", "task_id",
                      "attempt_id", "ownership_epoch", "session_generation", "dataset_id",
                      "dataset_revision", "content_hash")
            if any(getattr(self.source, field) != getattr(stored_src, field) for field in fields):
                raise ValueError("Portable source identity changed; refusing stale checkpoint")
            current_meta = dict(self.source.manifest_meta)
            previous_meta = dict(stored_src.manifest_meta)
            locations = previous_meta.pop("portable_locations", [])
            current_meta.pop("portable_locations", None)
            if current_meta != previous_meta:
                raise ValueError("Portable source provenance changed; refusing stale checkpoint")
            # Keep the original location and record subsequent verified relocations.
            paths = list(dict.fromkeys(p for p in [*locations, stored_src.path, self.source.path] if p))
            self.source = replace(self.source, path=stored_src.path,
                                  manifest_meta={**current_meta, "portable_locations": paths})

        ckpt_grp = root["checkpoints"]
        ckpt_raw = _read_verified_bytes_dataset(ckpt_grp, "state_json", label=str(self._work_path))
        ckpt_obj = json.loads(ckpt_raw.decode("utf-8"))
        self.resumed_state = TextureTrackerState.from_dict(ckpt_obj["tracker_state"])
        # Preserve the identity of the in-progress analysis while accepting verified appended frames.
        self.analysis_id = self.resumed_state.analysis_id

        partial_res = _read_store_records(root, store_path=self._work_path)
        hashes = ckpt_obj.get("frame_input_hashes")
        expected_keys = {str(f.sequence) for f in partial_res.frame_summaries}
        if (not isinstance(hashes, dict) or set(hashes) != expected_keys
                or any(not isinstance(v, str) or len(v) != 64
                       or any(c not in "0123456789abcdef" for c in v) for v in hashes.values())):
            raise ValueError("Checkpoint lacks verified frame inputs; refusing stale checkpoint")
        self.frame_input_hashes = dict(hashes)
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
        frame_input_hashes: Mapping[str, str],
    ) -> None:
        """Persist an incremental chunk and update the verified checkpoint atomically."""
        if set(frame_input_hashes) != {str(f.sequence) for f in frame_summaries}:
            raise ValueError("Checkpoint input hashes do not match the committed frames")
        self.frame_input_hashes.update(frame_input_hashes)
        self.frame_summaries.extend(frame_summaries)
        self.detections.extend(detections)
        self.tracks.extend(tracks)
        self.events.extend(events)
        self.gaps.extend(dict(g) for g in gaps)
        self._flush_tables(tracker_state=tracker_state, complete=False)

    def _publish_staging(self) -> None:
        """Atomically publish or leave both directories intact on failure."""
        with _owned_parent(self.final_path.parent, self._parent_identity) as parent_fd:
            if _entry_identity(parent_fd, self._work_path) != self._work_identity:
                raise ValueError("Texture staging directory changed before publication")
            if _entry_identity(parent_fd, self.final_path) != self._final_identity:
                raise ValueError("Texture output directory changed before publication")
            if self._final_identity is not None:
                existing = _require_zarr().open_group(str(self.final_path), mode="r")
                if (existing.attrs.get("schema") != TEXTURE_SCHEMA_V1
                        or existing.attrs.get("analysis_id") != self._existing_analysis_id
                        or _entry_identity(parent_fd, self.final_path) != self._final_identity):
                    raise ValueError("Texture output ownership changed before publication")
            _rename_atomic(parent_fd, self._work_path, self.final_path,
                           exchange=self._final_identity is not None)
            # If a non-cooperating process replaced the destination between the
            # check and exchange, retain its directory and try to restore it.
            published = _entry_identity(parent_fd, self.final_path)
            displaced = _entry_identity(parent_fd, self._work_path)
            if published != self._work_identity or displaced != self._final_identity:
                if (self._final_identity is not None and published is not None and displaced is not None
                        and (published == self._work_identity or displaced == self._final_identity)
                        and _entry_identity(parent_fd, self.final_path) == published
                        and _entry_identity(parent_fd, self._work_path) == displaced):
                    _rename_atomic(parent_fd, self._work_path, self.final_path, exchange=True)
                raise ValueError("Texture output changed during atomic publication")
            old_path = self._work_path
            self._using_staging = False
            self._work_path = self.final_path
            if parent_fd is not None:
                os.fsync(parent_fd)
            if self._final_identity is not None:
                _remove_owned_directory(parent_fd, old_path, self._final_identity)

    def finalize(self, *, tracker_state: TextureTrackerState | None = None, complete: bool = True) -> TextureResultV1:
        """Write the final manifest and publish without losing the previous result on failure."""
        result = self._flush_tables(tracker_state=tracker_state, complete=complete)
        if self._using_staging:
            self._publish_staging()
        return result.with_store_path(self.final_path)

    def abort_staging(self) -> None:
        """Remove only the directory created by this writer."""
        if self._using_staging:
            try:
                with _owned_parent(self.final_path.parent, self._parent_identity) as parent_fd:
                    _remove_owned_directory(parent_fd, self._work_path, self._work_identity)
            except (OSError, ValueError) as exc:
                warnings.warn(f"Preserving texture staging directory {self._work_path}: {exc}",
                              RuntimeWarning, stacklevel=2)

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
                    "frame_input_hashes": self.frame_input_hashes,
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
        geometry_hashes = {
            "contours_sha256": _contours_sha256(c_off, c_pts, ic_off, ic_pts),
            "topology_sha256": _topology_sha256({
                "active_mask": self.support.active_mask,
                "vertices_uv_m": self.support.vertices_uv_m,
                "vertices_xyz_m": self.support.vertices_xyz_m,
                "triangles": self.support.triangles,
            }),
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
                "geometry_hashes": geometry_hashes,
                "manifest_extended_sha256": canonical_sha256(
                    manifest_sha, n_f, self.provenance, self.gaps, geometry_hashes
                ),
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

    manifest_sha = canonical_sha256(
        root.attrs.get("schema"), root.attrs.get("algorithm_version"),
        root.attrs.get("analysis_id"), root.attrs.get("source"),
        root.attrs.get("support"), root.attrs.get("config"), data_hashes,
        root.attrs.get("coverage"), root.attrs.get("complete"),
    )
    if root.attrs.get("manifest_sha256") != manifest_sha:
        raise ValueError(f"Manifest hash mismatch in {label}")
    extended_sha = root.attrs.get("manifest_extended_sha256")
    if extended_sha is None and root.attrs.get("geometry_hashes") is not None:
        raise ValueError(f"Missing extended manifest hash in {label}")
    if extended_sha is not None and extended_sha != canonical_sha256(
        manifest_sha, root.attrs.get("committed_frames"),
        root.attrs.get("provenance"), root.attrs.get("gaps"), root.attrs.get("geometry_hashes"),
    ):
        raise ValueError(f"Extended manifest hash mismatch in {label}")

    c_off = np.asarray(d_grp["contour_offsets"][...], dtype=np.int64)
    c_pts = np.asarray(d_grp["contour_points"][...], dtype=np.float64)
    ic_off = np.asarray(d_grp["inner_contour_offsets"][...], dtype=np.int64)
    ic_pts = np.asarray(d_grp["inner_contour_points"][...], dtype=np.float64)

    geometry_hashes = dict(root.attrs.get("geometry_hashes") or {})
    if ("contours_sha256" in geometry_hashes and
        geometry_hashes["contours_sha256"] != _contours_sha256(c_off, c_pts, ic_off, ic_pts)):
        raise ValueError(f"Contour hash mismatch in {label}")
    det_dicts = json.loads(dets_raw.decode("utf-8"))
    for offsets, points in ((c_off, c_pts), (ic_off, ic_pts)):
        if (offsets.ndim != 1 or len(offsets) != len(det_dicts) + 1
                or points.ndim != 2 or points.shape[1] != 2
                or offsets[0] != 0 or offsets[-1] != len(points)
                or np.any(np.diff(offsets) < 0)):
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

    if ("topology_sha256" in geometry_hashes and
        geometry_hashes["topology_sha256"] != _topology_sha256(sup_dict)):
        raise ValueError(f"Topology hash mismatch in {label}")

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
    if resolved.is_file() and resolved.name.lower().endswith(".zip"):
        from .sources import _open_zarr_root_and_closer

        root, close, _ = _open_zarr_root_and_closer(resolved)
        try:
            return _read_store_records(root, store_path=resolved)
        finally:
            close()
    root = _require_zarr().open_group(str(resolved), mode="r")
    return _read_store_records(root, store_path=resolved)


def export_texture_result_zip(
    source: str | Path, output_path: str | Path, *, overwrite: bool = False,
) -> Path:
    """Publish a verified, portable ZIP of a completed or checkpointed texture store."""
    raw_source, raw_output = Path(source), Path(output_path)
    if raw_source.is_symlink() or raw_output.is_symlink():
        raise ValueError("Texture ZIP source and output must not be symbolic links")
    source_path = _validate_safe_path(raw_source, role="source")
    destination = _validate_safe_path(raw_output, role="output")
    if not source_path.is_dir() or not destination.name.lower().endswith(".zip"):
        raise ValueError("Texture ZIP requires a result directory and a .zip output")
    if destination == source_path or source_path in destination.parents:
        raise ValueError("Texture ZIP output must be outside the source store")
    if destination.exists() and not overwrite:
        raise FileExistsError(destination)
    source_identity = _path_identity(source_path)
    original = load_texture_result(source_path).to_dict(include_records=False)
    destination.parent.mkdir(parents=True, exist_ok=True)
    fd, name = tempfile.mkstemp(prefix=".texture-export-", suffix=".zip", dir=destination.parent)
    os.close(fd)
    temporary = Path(name)
    try:
        with zipfile.ZipFile(temporary, "w", compression=zipfile.ZIP_STORED, allowZip64=True) as archive:
            for directory, dirs, files in os.walk(source_path, followlinks=False):
                dirs.sort()
                files.sort()
                parent = Path(directory)
                if any((parent / entry).is_symlink() for entry in dirs + files):
                    raise ValueError("Symbolic links are not allowed in texture ZIP exports")
                for entry in files:
                    member = parent / entry
                    fd = os.open(member, os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0))
                    with os.fdopen(fd, "rb") as stream:
                        if not stat.S_ISREG(os.fstat(stream.fileno()).st_mode):
                            raise ValueError("Texture ZIP members must be regular files")
                        with archive.open(member.relative_to(source_path).as_posix(), "w", force_zip64=True) as target:
                            shutil.copyfileobj(stream, target)
        archived = load_texture_result(temporary).to_dict(include_records=False)
        if _path_identity(source_path) != source_identity or archived != original:
            raise ValueError("Texture result changed during ZIP export")
        if overwrite:
            if destination.is_symlink():
                raise ValueError("Texture ZIP output became a symbolic link")
            os.replace(temporary, destination)
        else:
            os.link(temporary, destination)
        return destination
    finally:
        temporary.unlink(missing_ok=True)
