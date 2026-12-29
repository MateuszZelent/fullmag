"""Parameter sweeps across several live groups (ADR 0068 F6, spec §8)."""
from __future__ import annotations

import hashlib
import json
import math
import socket
import struct
import threading
import time
from pathlib import Path
from typing import Any, Optional
from urllib.parse import quote

import pytest

from live_api_fake import RecordedRequest, api_error
from live_session_fake import BASE, FakeLiveSession

import fullmag as fm
from fullmag.live.microlab_pool import ExecutionLaneViolationError
from fullmag.live.sweep import ArtifactIntegrityError, SweepError, SweepTarget


def _point(H: float) -> float:
    fm.engine("fdm")
    fm.cell(5e-9, 5e-9, 10e-9)
    layer = fm.geometry(fm.Box(100e-9, 50e-9, 10e-9), name="layer")
    layer.Ms, layer.Aex, layer.alpha = 800e3, 13e-12, 0.5
    layer.m = fm.texture.uniform(1, 0, 0)
    fm.b_ext(H, 0, 0)
    fm.relax(dt=1e-13, max_steps=100)
    return H * 2


def _free_port_url() -> str:
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        return f"http://127.0.0.1:{probe.getsockname()[1]}"


def test_sweep_spreads_points_over_groups_in_order(monkeypatch) -> None:
    monkeypatch.delenv("FULLMAG_URL", raising=False)
    with FakeLiveSession() as first, FakeLiveSession() as second:
        results = fm.sweep(_point, groups=[first.url, second.url], H=[0.01, 0.02, 0.03, 0.04])
        assert [result.value for result in results] == [0.02, 0.04, 0.06, 0.08]
        assert [result.point for result in results] == [{"H": h} for h in (0.01, 0.02, 0.03, 0.04)]
        relaxes = len(first.command_bodies("relax")) + len(second.command_bodies("relax"))
        assert relaxes == 4
        assert {result.group for result in results} <= {first.url, second.url}
        # Every point starts from a reset world: its first transaction replaces the scene.
        replaces = [
            t for fake in (first, second) for t in fake.transactions
            if t["kind"] == "replace_scene" and "magnetization_apply" not in t
        ]
        assert len(replaces) == 4


def test_sweep_reports_failed_points(monkeypatch) -> None:
    monkeypatch.delenv("FULLMAG_URL", raising=False)

    def flaky(H: float) -> float:
        if H > 0.015:
            raise ValueError("boom")
        return _point(H)

    with FakeLiveSession() as only:
        with pytest.raises(SweepError) as caught:
            fm.sweep(flaky, groups=[only.url], H=[0.01, 0.02])
        assert [result.ok for result in caught.value.results] == [True, False]
        results = fm.sweep(flaky, groups=[only.url], H=[0.01, 0.02], raise_on_error=False)
        assert isinstance(results[1].error, ValueError)


def test_sweep_survives_an_unreachable_group(monkeypatch) -> None:
    monkeypatch.delenv("FULLMAG_URL", raising=False)
    with FakeLiveSession() as good:
        results = fm.sweep(_point, groups=[_free_port_url(), good.url], H=[0.01, 0.02])
        assert all(result.group == good.url for result in results)


def test_sweep_validates_arguments() -> None:
    with pytest.raises(ValueError, match="equal length"):
        fm.sweep(_point, groups=["http://127.0.0.1:1"], H=[1, 2], T=[1])
    with pytest.raises(ValueError, match="distinct"):
        fm.sweep(_point, groups=["http://127.0.0.1:1", "http://127.0.0.1:1"], H=[1])


class StagingWorkerSession(FakeLiveSession):
    """Fake worker session supporting per-worker Bearer auth, file upload/download, and provenance."""

    def __init__(
        self,
        *,
        expected_token: Optional[str] = None,
        session_id: str = "s1",
        resolved_device: Optional[str] = "gpu",
        fallback_used: bool = False,
        corrupt_upload_sha256: bool = False,
        command_failure_reason: Optional[str] = None,
    ) -> None:
        super().__init__()
        self.expected_token = expected_token
        self.session_id = session_id
        self.resolved_device = resolved_device
        self.fallback_used = fallback_used
        self.corrupt_upload_sha256 = corrupt_upload_sha256
        self.command_failure_reason = command_failure_reason
        self.transient_503_remaining = 0
        self.files: dict[str, bytes] = {}
        self.upload_requests: list[tuple[str, str, list[str]]] = []
        self._file_lock = threading.Lock()
        self._install_routes()

    def _install_routes(self) -> None:
        self.api.route(
            "GET",
            f"{BASE}/status",
            lambda _r: (
                200,
                {
                    "session": {
                        "session_id": self.session_id,
                        "session_epoch": f"{self.session_id}@1",
                        "request_scope_epoch": "fake:1",
                        "backend": "fem",
                        "device": self.resolved_device,
                        "precision": "double",
                    },
                    "execution": {
                        "requested": {"backend": "fem", "device": "auto", "precision": "double"},
                        "resolved": {
                            "backend": "fem",
                            "device": self.resolved_device,
                            "precision": "double",
                        },
                    },
                },
                {},
            ),
        )
        self.api.route(
            "GET",
            f"{BASE}/simulation/runs/current",
            lambda _r: (
                200,
                {
                    "run_id": f"run-{len(self.commands)}",
                    "requested_execution": {
                        "backend": "fem",
                        "device": "auto",
                        "precision": "double",
                    },
                    "resolved_execution": {
                        "backend": "fem",
                        "device": self.resolved_device,
                        "precision": "double",
                        "fallback_used": self.fallback_used,
                    },
                },
                {},
            ),
        )
        self.api.route("POST", f"{BASE}/files/upload", self._upload)
        self.api.route("GET", f"{BASE}/files", self._list_files)
        self.api.route("GET", f"{BASE}/files/download", self._download_file)

        original = dict(self.api.routes)
        for (method, path), handler in original.items():
            def guarded(req: RecordedRequest, _h=handler):
                if self.transient_503_remaining > 0:
                    self.transient_503_remaining -= 1
                    return api_error(503, "service_unavailable", "worker tunnel temporarily unavailable")
                if self.expected_token is not None:
                    if req.headers.get("authorization") != f"Bearer {self.expected_token}":
                        return api_error(401, "unauthorized", "invalid bearer token")
                return _h(req)

            self.api.route(method, path, guarded)

    def _current(self, _request: RecordedRequest):
        if not self.session_exists:
            return api_error(404, "not_found", "no current session")
        return 200, {"session_id": self.session_id, "status": self.session_status}, {}

    def _transaction(self, request: RecordedRequest):
        expected_scope = (
            f"session={quote(self.session_id, safe='-_.!~*()')}&"
            f"epoch={quote(f'{self.session_id}@1', safe='-_.!~*()')}&"
            "request_scope_epoch=fake%3A1"
        )
        normalized_headers = dict(request.headers)
        if normalized_headers.get("x-fullmag-session-scope") == expected_scope:
            normalized_headers["x-fullmag-session-scope"] = (
                "session=s1&epoch=s1%401&request_scope_epoch=fake%3A1"
            )
        patched = RecordedRequest(
            method=request.method,
            path=request.path,
            query=request.query,
            headers=normalized_headers,
            body=request.body,
            connection_id=request.connection_id,
        )
        return super()._transaction(patched)

    def _command(self, request: RecordedRequest):
        if self.command_failure_reason is not None:
            body = request.json()
            command_id = f"c{next(self._ids)}"
            detail = {
                "command_id": command_id,
                "seq": len(self.commands) + 1,
                "kind": body["kind"],
                "created_at_unix_ms": 0,
                "status": "failed",
                "completion_status": "failed",
                "failure_reason": self.command_failure_reason,
                "error": self.command_failure_reason,
                "request": body,
            }
            self.commands[command_id] = detail
            self.api.route(
                "GET",
                f"{BASE}/simulation/commands/{command_id}",
                lambda _r, d=detail: (200, d, {}),
            )
            return 200, {"accepted": True, "command_id": command_id}, {}

        # Synthesize eigenmode artifacts on solve so collection tests verify download end-to-end.
        b_ext_val = 0.0
        for tx in reversed(self.transactions):
            scene = tx.get("scene") or tx.get("merge_patch") or {}
            if isinstance(scene, dict) and "b_ext" in scene:
                b_ext_val = scene["b_ext"][0] if isinstance(scene["b_ext"], list) else 0.0
                break
        with self._file_lock:
            self.files["eigen/spectrum.json"] = json.dumps(
                {"frequencies_ghz": [9.42, 11.85], "b_ext_x": b_ext_val}
            ).encode("utf-8")
            self.files["eigen/mode_0.bin"] = b"\x01\x02\x03\x04FMVP"
        return super()._command(request)

    def _upload(self, request: RecordedRequest):
        content_type = request.headers.get("content-type", "")
        boundary = ""
        for segment in content_type.split(";"):
            segment = segment.strip()
            if segment.startswith("boundary="):
                boundary = segment.split("=", 1)[1].strip('"')
        assert boundary, "missing multipart boundary"
        raw_parts = request.body.split(f"--{boundary}".encode("ascii"))
        target_dir = ""
        conflict_policy = "fail"
        seen_file = False
        uploaded = []
        filenames: list[str] = []
        for raw_part in raw_parts[1:]:
            if raw_part.startswith(b"--"):
                break
            part = raw_part.lstrip(b"\r\n")
            if part.endswith(b"\r\n"):
                part = part[:-2]
            header_blob, body = part.split(b"\r\n\r\n", 1)
            header_text = header_blob.decode("utf-8")
            if 'name="target_dir"' in header_text:
                assert not seen_file, "target_dir must come before file parts"
                target_dir = body.decode("utf-8").strip("/")
            elif 'name="conflict_policy"' in header_text:
                assert not seen_file, "conflict_policy must come before file parts"
                conflict_policy = body.decode("utf-8")
            elif 'name="file"' in header_text:
                seen_file = True
                start = header_text.index('filename="') + len('filename="')
                end = header_text.index('"', start)
                filename = header_text[start:end]
                filenames.append(filename)
                rel = f"{target_dir}/{filename}" if target_dir else filename
                with self._file_lock:
                    self.files[rel] = body
                digest = (
                    "0" * 64
                    if self.corrupt_upload_sha256
                    else hashlib.sha256(body).hexdigest()
                )
                uploaded.append(
                    {
                        "relative_path": rel,
                        "absolute_path": f"/tmp/{self.session_id}/{rel}",
                        "name": filename,
                        "size_bytes": len(body),
                        "sha256": digest,
                    }
                )
        with self._file_lock:
            self.upload_requests.append((target_dir, conflict_policy, filenames))
        return (
            201,
            {
                "session_id": self.session_id,
                "session_dir": f"/tmp/{self.session_id}",
                "uploaded": uploaded,
                "session_files_revision": len(self.upload_requests),
            },
            {},
        )

    def _list_files(self, request: RecordedRequest):
        prefix = request.query.get("path", "").strip("/")
        entries = []
        seen_dirs: set[str] = set()
        with self._file_lock:
            snapshot = dict(self.files)
        for rel_path, content in sorted(snapshot.items()):
            if prefix:
                if not rel_path.startswith(f"{prefix}/"):
                    continue
                rem = rel_path[len(prefix) + 1 :]
            else:
                rem = rel_path
            if "/" in rem:
                top = rem.split("/", 1)[0]
                dir_rel = f"{prefix}/{top}" if prefix else top
                if dir_rel not in seen_dirs:
                    seen_dirs.add(dir_rel)
                    entries.append(
                        {"name": top, "relative_path": dir_rel, "kind": "dir", "size_bytes": 0}
                    )
            else:
                entries.append(
                    {
                        "name": rem,
                        "relative_path": rel_path,
                        "kind": "other",
                        "size_bytes": len(content),
                    }
                )
        return 200, {"entries": entries}, {}

    def _download_file(self, request: RecordedRequest):
        rel = request.query.get("path", "").strip("/")
        with self._file_lock:
            data = self.files.get(rel)
        if data is None:
            return api_error(404, "not_found", f"missing session file {rel!r}")
        return 200, data, {"Content-Type": "application/octet-stream"}


def test_sweep_per_worker_bearer_tokens_and_dynamic_work_stealing(monkeypatch) -> None:
    monkeypatch.delenv("FULLMAG_URL", raising=False)
    with (
        StagingWorkerSession(expected_token="tok-alpha", session_id="s-alpha") as slow_worker,
        StagingWorkerSession(expected_token="tok-beta", session_id="s-beta") as fast_worker,
    ):
        fast_solved = 0
        fast_lock = threading.Lock()
        fast_ahead = threading.Event()

        def variable_speed_point(H: float) -> float:
            nonlocal fast_solved
            session = fm.live.require_session("sweep-test")
            if session.client.url == slow_worker.url:
                # Hold slow worker deterministically until fast worker steals multiple points.
                fast_ahead.wait(timeout=5.0)
            out = _point(H)
            if session.client.url == fast_worker.url:
                with fast_lock:
                    fast_solved += 1
                    if fast_solved >= 5:
                        fast_ahead.set()
            return out

        fields = [0.01 * i for i in range(1, 9)]
        targets = [
            SweepTarget(url=slow_worker.url, token="tok-alpha", worker_id="ml-alpha"),
            (fast_worker.url, "tok-beta", "ml-beta"),
        ]
        results = fm.sweep(variable_speed_point, groups=targets, H=fields)
        assert [r.value for r in results] == [h * 2 for h in fields]
        assert {r.worker_id for r in results} == {"ml-alpha", "ml-beta"}
        fast_count = sum(1 for r in results if r.worker_id == "ml-beta")
        slow_count = sum(1 for r in results if r.worker_id == "ml-alpha")
        # Dynamic work-stealing: faster worker pulls strictly more points than slow worker.
        assert fast_count >= 5
        assert fast_count > slow_count

        # Verify wrong per-worker Bearer token is rejected fail-closed.
        with pytest.raises(RuntimeError, match="401"):
            fm.sweep(
                _point,
                groups=[SweepTarget(url=fast_worker.url, token="wrong-token", worker_id="ml-bad")],
                H=[0.01],
                connect_retry_s=0.2,
            )


def test_sweep_stages_shared_once_and_point_zarr_dirs_with_sha256_verification(
    monkeypatch, tmp_path: Path
) -> None:
    monkeypatch.delenv("FULLMAG_URL", raising=False)
    mesh_file = tmp_path / "nanodisk.msh"
    mesh_bytes = b"$MeshFormat\n4.1 0 8\n$EndMeshFormat\n"
    mesh_file.write_bytes(mesh_bytes)

    zarr_dirs: list[Path] = []
    for idx in range(4):
        zdir = tmp_path / f"relaxed_{idx}.zarr"
        (zdir / "m").mkdir(parents=True)
        (zdir / ".zgroup").write_text('{"zarr_format": 2}', encoding="utf-8")
        (zdir / "m" / ".zarray").write_text('{"shape": [10, 3]}', encoding="utf-8")
        (zdir / "m" / "0.0").write_bytes(f"EQUILIBRIUM-{idx}".encode("utf-8"))
        zarr_dirs.append(zdir)

    with (
        StagingWorkerSession(expected_token="tok-1", session_id="s-1") as w1,
        StagingWorkerSession(expected_token="tok-2", session_id="s-2") as w2,
    ):
        results = fm.sweep(
            _point,
            groups=[
                SweepTarget(url=w1.url, token="tok-1", worker_id="w1"),
                SweepTarget(url=w2.url, token="tok-2", worker_id="w2"),
            ],
            H=[0.01, 0.02, 0.03, 0.04],
            shared_files={"geometry/nanodisk.msh": mesh_file},
            point_files=lambda idx, pt: {
                "equilibrium.zarr": zarr_dirs[idx],
                "field_point.json": json.dumps(dict(pt)).encode("utf-8"),
            },
        )
        assert all(r.ok for r in results)
        # Shared mesh must be uploaded AT MOST ONCE per active worker (<= 2 times total across 4 points).
        mesh_uploads = sum(
            1
            for worker in (w1, w2)
            for target_dir, _policy, names in worker.upload_requests
            if target_dir == "geometry" and "nanodisk.msh" in names
        )
        assert 1 <= mesh_uploads <= 2
        # Verify relaxed Zarr tree and JSON metadata arrived on the workers with exact bytes.
        for worker in (w1, w2):
            if worker.commands:
                assert worker.files["geometry/nanodisk.msh"] == mesh_bytes
                assert "equilibrium.zarr/.zgroup" in worker.files
                assert "equilibrium.zarr/m/0.0" in worker.files
                assert "field_point.json" in worker.files

    # Corrupted SHA-256 receipt from server MUST fail closed immediately with ArtifactIntegrityError.
    with StagingWorkerSession(
        expected_token="tok-bad",
        corrupt_upload_sha256=True,
    ) as corrupted:
        with pytest.raises(SweepError) as caught:
            fm.sweep(
                _point,
                groups=[SweepTarget(url=corrupted.url, token="tok-bad", worker_id="w-bad")],
                H=[0.01],
                shared_files={"geometry/nanodisk.msh": mesh_file},
                max_retries=2,
            )
        assert isinstance(caught.value.results[0].error, ArtifactIntegrityError)
        assert caught.value.results[0].attempts == 1


def test_sweep_downloads_eigenmode_outputs_and_preserves_auto_provenance(
    monkeypatch, tmp_path: Path
) -> None:
    monkeypatch.delenv("FULLMAG_URL", raising=False)
    out_dir = tmp_path / "collected"
    with StagingWorkerSession(expected_token="tok-out", resolved_device="gpu") as worker:
        results = fm.sweep(
            _point,
            groups=[SweepTarget(url=worker.url, token="tok-out", worker_id="w-out")],
            H=[0.05, 0.10],
            output_dir=out_dir,
            collect_files=["eigen"],
        )
        assert len(results) == 2
        for idx, res in enumerate(results):
            assert res.ok
            assert "eigen/spectrum.json" in res.downloaded_files
            assert "eigen/mode_0.bin" in res.downloaded_files
            local_spec = res.downloaded_files["eigen/spectrum.json"]
            assert local_spec == out_dir / f"point_{idx:04d}" / "eigen" / "spectrum.json"
            assert local_spec.read_text(encoding="utf-8")
            assert res.downloaded_files["eigen/mode_0.bin"].read_bytes() == b"\x01\x02\x03\x04FMVP"
            assert res.provenance is not None
            assert res.provenance["requested_execution"]["device"] == "auto"
            assert res.provenance["resolved_execution"]["device"] == "gpu"


def test_sweep_fails_closed_on_forced_gpu_to_cpu_lane_violation(monkeypatch) -> None:
    monkeypatch.delenv("FULLMAG_URL", raising=False)
    with StagingWorkerSession(expected_token="tok-cpu", resolved_device="cpu") as cpu_worker:
        with pytest.raises(SweepError) as caught:
            fm.sweep(
                _point,
                groups=[
                    SweepTarget(
                        url=cpu_worker.url,
                        token="tok-cpu",
                        worker_id="w-cpu",
                        requested_device="gpu",
                    )
                ],
                H=[0.01],
                device="gpu",
                max_retries=3,
            )
        err_result = caught.value.results[0]
        assert isinstance(err_result.error, ExecutionLaneViolationError)
        # Never retry a GPU->CPU lane violation!
        assert err_result.attempts == 1

    # Missing resolved_device or fallback_used=True on forced GPU MUST also fail closed.
    for worker_kwargs in (
        {"resolved_device": None, "fallback_used": False},
        {"resolved_device": "gpu", "fallback_used": True},
    ):
        with StagingWorkerSession(expected_token="tok-bad-gpu", **worker_kwargs) as bad_worker:
            with pytest.raises(SweepError) as caught_bad:
                fm.sweep(
                    _point,
                    groups=[
                        SweepTarget(
                            url=bad_worker.url,
                            token="tok-bad-gpu",
                            worker_id="w-bad-gpu",
                            requested_device="gpu",
                        )
                    ],
                    H=[0.01],
                    device="gpu",
                    max_retries=2,
                )
            assert isinstance(caught_bad.value.results[0].error, ExecutionLaneViolationError)
            assert caught_bad.value.results[0].attempts == 1


def test_sweep_retries_transient_503_with_refresh_but_fails_closed_on_physics_errors(
    monkeypatch, tmp_path: Path
) -> None:
    monkeypatch.delenv("FULLMAG_URL", raising=False)
    mesh_file = tmp_path / "disk.msh"
    mesh_file.write_bytes(b"MESH")

    # 1. Transient 503 + session restart + tunnel token refresh -> succeeds on retry and re-stages shared_files.
    with StagingWorkerSession(expected_token="tok-v1", session_id="s-before") as transient_worker:
        refresh_calls = 0

        def refresh_target() -> SweepTarget:
            nonlocal refresh_calls
            refresh_calls += 1
            transient_worker.expected_token = "tok-v2"
            transient_worker.session_id = "s-after-restart"
            transient_worker.files.clear()
            return SweepTarget(
                url=transient_worker.url,
                token="tok-v2",
                worker_id="w-transient",
                refresh=refresh_target,
            )

        invocations = 0

        def point_triggering_503(H: float) -> float:
            nonlocal invocations
            invocations += 1
            if invocations == 1:
                transient_worker.transient_503_remaining = 2
            return _point(H)

        results = fm.sweep(
            point_triggering_503,
            groups=[
                SweepTarget(
                    url=transient_worker.url,
                    token="tok-v1",
                    worker_id="w-transient",
                    refresh=refresh_target,
                )
            ],
            H=[0.02],
            shared_files={"disk.msh": mesh_file},
            max_retries=2,
            retry_backoff_s=0.01,
        )
        assert results[0].ok
        assert results[0].attempts == 2
        assert refresh_calls == 1
        # Shared mesh was re-uploaded because session_id changed after restart!
        assert transient_worker.files.get("disk.msh") == b"MESH"

    # 2. Deterministic scientific/physics errors MUST fail closed on attempt 1 with ZERO retries!
    for reason in (
        "RelaxHandoffBudgetExhausted: relax_stage_handoff_completion_not_accepted",
        "OUT_OF_MEMORY: CUDA allocation of 24 GiB failed",
    ):
        refresh_count = 0

        def should_not_refresh() -> SweepTarget:
            nonlocal refresh_count
            refresh_count += 1
            raise AssertionError("deterministic physics failure must not trigger tunnel refresh")

        with StagingWorkerSession(
            expected_token="tok-phys",
            command_failure_reason=reason,
        ) as phys_worker:
            with pytest.raises(SweepError) as caught:
                fm.sweep(
                    _point,
                    groups=[
                        SweepTarget(
                            url=phys_worker.url,
                            token="tok-phys",
                            worker_id="w-phys",
                            refresh=should_not_refresh,
                        )
                    ],
                    H=[0.01],
                    max_retries=3,
                    retry_backoff_s=0.01,
                )
            assert caught.value.results[0].attempts == 1
            assert refresh_count == 0


def test_sweep_writes_parametric_zarr_preserving_descending_order_and_provenance(
    monkeypatch, tmp_path: Path
) -> None:
    monkeypatch.delenv("FULLMAG_URL", raising=False)
    zarr_dir = tmp_path / "bias_scan.zarr"
    descending_fields = [0.30, 0.20, 0.10]

    with StagingWorkerSession(expected_token="tok-zarr", resolved_device="gpu") as worker:
        results = fm.sweep(
            _point,
            groups=[SweepTarget(url=worker.url, token="tok-zarr", worker_id="w-zarr")],
            H=descending_fields,
            parametric_zarr=zarr_dir,
        )

    assert [r.value for r in results] == [0.60, 0.40, 0.20]

    root_meta = json.loads((zarr_dir / "zarr.json").read_text(encoding="utf-8"))
    assert root_meta["zarr_format"] == 3
    assert root_meta["node_type"] == "group"

    cube_meta = json.loads(
        (zarr_dir / "parametric_cube" / "zarr.json").read_text(encoding="utf-8")
    )
    assert cube_meta["zarr_format"] == 3
    assert cube_meta["node_type"] == "group"
    assert cube_meta["attributes"]["schema"] == "fullmag.parametric_cube.v1"
    assert cube_meta["attributes"]["status"] == "complete"
    assert cube_meta["attributes"]["failed_case_indices"] == []

    manifest = json.loads(
        (zarr_dir / "fullmag-study-manifest.v1.json").read_text(encoding="utf-8")
    )
    assert manifest["schema"] == "fullmag.study_manifest.v1"
    assert manifest["cube_schema"] == "fullmag.parametric_cube.v1"
    assert manifest["status"] == "complete"
    assert manifest["case_count"] == 3
    assert manifest["completed_cases"] == 3
    assert manifest["failed_cases"] == 0
    assert manifest["failed_case_indices"] == []
    assert manifest["axes"][0]["name"] == "H"
    assert manifest["axes"][0]["array_name"] == "axis_00_H"
    assert manifest["axes"][0]["ordering"] == "declared"
    assert manifest["axes"][0]["shape"] == [3]

    # Axis binary chunk MUST preserve exact declared descending order (NEVER sorted ascending!).
    axis_meta = json.loads(
        (zarr_dir / "parametric_cube" / "axes" / "axis_00_H" / "zarr.json").read_text(
            encoding="utf-8"
        )
    )
    assert axis_meta["zarr_format"] == 3
    assert axis_meta["node_type"] == "array"
    assert axis_meta["data_type"] == "float64"
    assert axis_meta["shape"] == [3]
    assert axis_meta["attributes"]["ordering"] == "declared"
    raw_axis = (zarr_dir / "parametric_cube" / "axes" / "axis_00_H" / "c" / "0").read_bytes()
    assert list(struct.unpack("<3d", raw_axis)) == pytest.approx(descending_fields)

    assert len(manifest["cases"]) == 3
    eq_scalar_names = (
        "e_total_j",
        "e_zeeman_j",
        "e_demag_j",
        "e_exchange_j",
        "e_anisotropy_j",
        "e_dmi_j",
        "max_torque_a_per_m",
    )
    for idx, slot in enumerate(manifest["cases"]):
        assert slot["case_index"] == idx
        assert slot["status"] == "completed"
        assert slot["requested_execution"]["device"] == "auto"
        assert slot["resolved_execution"]["device"] == "gpu"
        # Every completed slot MUST materialize m_avg and all 7 equilibrium scalar chunks
        # (filled with NaN when omitted) for Rust ParametricCubeWriter::load_snapshot() parity.
        m_avg_chunk = (
            zarr_dir / "parametric_cube" / "equilibrium_scalars" / "m_avg" / "c" / str(idx) / "0"
        )
        assert m_avg_chunk.is_file()
        m_avg_vals = struct.unpack("<3d", m_avg_chunk.read_bytes())
        assert all(math.isnan(v) for v in m_avg_vals)
        for scalar_name in eq_scalar_names:
            scalar_chunk = (
                zarr_dir / "parametric_cube" / "equilibrium_scalars" / scalar_name / "c" / str(idx)
            )
            assert scalar_chunk.is_file()
            (val,) = struct.unpack("<1d", scalar_chunk.read_bytes())
            assert math.isnan(val)

    # eigenmodes_dm metadata matches parametric_cube_writer.rs:2889-2911
    eigen_dm_meta = json.loads(
        (zarr_dir / "fields" / "eigenmodes_dm" / "zarr.json").read_text(encoding="utf-8")
    )
    assert eigen_dm_meta["fill_value"] == [0.0, 0.0]
    assert eigen_dm_meta["attributes"]["fullmag_chunk_key_format"] == "{case_index}.{k_index}.{mode_index}.0.0"
    assert eigen_dm_meta["attributes"]["complex_layout"] == "interleaved_re_im_f32_le"
    assert eigen_dm_meta["attributes"]["variable_node_count"] is False

    staging_dir = zarr_dir / ".staging"
    assert not staging_dir.exists() or not any(staging_dir.iterdir())

    # Re-running against an already-initialized parametric_zarr must fail closed.
    with StagingWorkerSession(expected_token="tok-zarr", resolved_device="gpu") as worker:
        with pytest.raises(FileExistsError):
            fm.sweep(
                _point,
                groups=[SweepTarget(url=worker.url, token="tok-zarr", worker_id="w-zarr")],
                H=descending_fields,
                parametric_zarr=zarr_dir,
            )


def test_sweep_parametric_zarr_writes_finite_scalars_and_caps_long_axis_names(
    monkeypatch, tmp_path: Path
) -> None:
    monkeypatch.delenv("FULLMAG_URL", raising=False)
    zarr_dir = tmp_path / "finite_scalars.zarr"
    long_axis = "B_" + ("x" * 160)

    def scalar_point(**kwargs: float) -> dict[str, Any]:
        val = next(iter(kwargs.values()))
        return {
            "m_avg": [1.0, 0.0, 0.0],
            "e_total_j": -1.5e-18 * val,
            "e_zeeman_j": -0.5e-18 * val,
        }

    with StagingWorkerSession(expected_token="tok-fin", resolved_device="gpu") as worker:
        fm.sweep(
            scalar_point,
            groups=[SweepTarget(url=worker.url, token="tok-fin", worker_id="w-fin")],
            points=[{long_axis: 0.25}, {long_axis: 0.10}],
            parametric_zarr=zarr_dir,
        )

    manifest = json.loads(
        (zarr_dir / "fullmag-study-manifest.v1.json").read_text(encoding="utf-8")
    )
    axis_name = manifest["axes"][0]["name"]
    assert len(axis_name) <= 128

    m0 = struct.unpack(
        "<3d",
        (zarr_dir / "parametric_cube" / "equilibrium_scalars" / "m_avg" / "c" / "0" / "0").read_bytes(),
    )
    assert list(m0) == pytest.approx([1.0, 0.0, 0.0])
    (e_tot0,) = struct.unpack(
        "<1d",
        (zarr_dir / "parametric_cube" / "equilibrium_scalars" / "e_total_j" / "c" / "0").read_bytes(),
    )
    assert e_tot0 == pytest.approx(-1.5e-18 * 0.25)
    # Omitted scalar e_dmi_j must still be materialized as NaN chunk.
    (e_dmi0,) = struct.unpack(
        "<1d",
        (zarr_dir / "parametric_cube" / "equilibrium_scalars" / "e_dmi_j" / "c" / "0").read_bytes(),
    )
    assert math.isnan(e_dmi0)


def test_sweep_writes_partial_and_failed_parametric_zarr_with_failed_case_indices(
    monkeypatch, tmp_path: Path
) -> None:
    monkeypatch.delenv("FULLMAG_URL", raising=False)
    partial_dir = tmp_path / "partial_scan.zarr"
    descending_fields = [0.40, 0.20, 0.00]

    def flaky_descending(H: float) -> float:
        if abs(H - 0.20) < 1e-9:
            raise ValueError("unstable switching point")
        return _point(H)

    with StagingWorkerSession(expected_token="tok-partial", resolved_device="gpu") as worker:
        results = fm.sweep(
            flaky_descending,
            groups=[SweepTarget(url=worker.url, token="tok-partial", worker_id="w-partial")],
            H=descending_fields,
            raise_on_error=False,
            parametric_zarr=partial_dir,
        )

    assert [r.ok for r in results] == [True, False, True]

    manifest = json.loads(
        (partial_dir / "fullmag-study-manifest.v1.json").read_text(encoding="utf-8")
    )
    assert manifest["status"] == "partial"
    assert manifest["case_count"] == 3
    assert manifest["completed_cases"] == 2
    assert manifest["failed_cases"] == 1
    assert manifest["failed_case_indices"] == [1]
    assert manifest["cases"][0]["status"] == "completed"
    assert manifest["cases"][1]["status"] == "failed"
    assert "unstable switching point" in manifest["cases"][1]["failure"]["message"]
    assert manifest["cases"][2]["status"] == "completed"

    cube_meta = json.loads(
        (partial_dir / "parametric_cube" / "zarr.json").read_text(encoding="utf-8")
    )
    assert cube_meta["attributes"]["status"] == "partial"
    assert cube_meta["attributes"]["failed_case_indices"] == [1]

    raw_axis = (partial_dir / "parametric_cube" / "axes" / "axis_00_H" / "c" / "0").read_bytes()
    assert list(struct.unpack("<3d", raw_axis)) == pytest.approx(descending_fields)

    # All-failed sweep -> status == "failed" and still persists before raising SweepError.
    failed_dir = tmp_path / "all_failed.zarr"

    def always_fail(H: float) -> float:
        raise RuntimeError(f"solver failed at H={H}")

    with StagingWorkerSession(expected_token="tok-fail", resolved_device="gpu") as worker:
        with pytest.raises(SweepError):
            fm.sweep(
                always_fail,
                groups=[SweepTarget(url=worker.url, token="tok-fail", worker_id="w-fail")],
                H=[0.50, 0.10],
                raise_on_error=True,
                parametric_zarr=failed_dir,
            )

    failed_manifest = json.loads(
        (failed_dir / "fullmag-study-manifest.v1.json").read_text(encoding="utf-8")
    )
    assert failed_manifest["status"] == "failed"
    assert failed_manifest["completed_cases"] == 0
    assert failed_manifest["failed_cases"] == 2
    assert failed_manifest["failed_case_indices"] == [0, 1]


