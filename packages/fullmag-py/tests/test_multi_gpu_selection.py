"""Tests for multi-GPU selection, discovery, smart scoring, and reservations (ADR 0090)."""

from __future__ import annotations

import json
import os
from pathlib import Path
from unittest.mock import patch

import pytest

import fullmag as fm
from fullmag import ComputeResources, GpuResources
from fullmag.gpu_selection import (
    GpuDeviceInfo,
    GpuReservationLease,
    check_arch_compatibility,
    list_gpus,
    normalize_gpu_uuid,
    recommend_gpu,
    reserve_gpu,
)

GPU0 = "GPU-612c7813-b39f-703a-ec5d-547d79d3fe9f"
GPU1 = "GPU-29800bbf-865d-2464-c143-8caef386f74a"
GPU2 = "GPU-51cf02ae-8254-00fd-d535-c0b492a42a1f"

MOCK_3GPU_NVIDIA_SMI = "\n".join(
    [
        f"0, {GPU0}, NVIDIA GeForce RTX 3080, 00000000:01:00.0, 8.6, 10240, 8192, 2048, 15, 10, 52",
        f"1, {GPU1}, NVIDIA GeForce RTX 2080 Ti, 00000000:02:00.0, 7.5, 11264, 10240, 1024, 5, 4, 41",
        f"2, {GPU2}, NVIDIA GeForce RTX 2080 Ti, 00000000:03:00.0, 7.5, 11264, 4096, 7168, 70, 60, 68",
    ]
)


def test_gpu_resources_defaults_omitted_for_digest_compatibility():
    default_gpu = GpuResources()
    ir = default_gpu.to_ir()
    assert "selection_policy" not in ir
    assert "allocation_mode" not in ir
    assert ir == {
        "selector": "any_compatible",
        "device_uuids": [],
        "devices_per_task": 1,
    }

    custom = GpuResources(
        selector="allow_list",
        device_uuids=(GPU0, GPU1),
        devices_per_task=1,
        vram_per_device_bytes=4 * 1024**3,
        selection_policy="most_free_vram",
        allocation_mode="session_reserved",
    )
    custom_ir = custom.to_ir()
    assert custom_ir["selection_policy"] == "most_free_vram"
    assert custom_ir["allocation_mode"] == "session_reserved"
    round_trip = ComputeResources.from_ir(ComputeResources(gpu=custom).to_ir())
    assert round_trip.gpu == custom


def test_arch_compatibility_exact_real_and_virtual_targets():
    ok_86, reason_86 = check_arch_compatibility(8, 6, ("86-real",))
    assert ok_86 and reason_86 is None
    ok_75, reason_75 = check_arch_compatibility(7, 5, ("86-real",))
    assert not ok_75 and "sm_75" in (reason_75 or "")
    ok_75_multi, _ = check_arch_compatibility(7, 5, ("75-real", "86-real"))
    assert ok_75_multi
    ok_virtual, _ = check_arch_compatibility(8, 6, ("75-virtual",))
    assert ok_virtual


def test_heterogeneous_3gpu_discovery_and_policies(tmp_path: Path):
    ledger = tmp_path / "gpu-reservations.v1.json"
    with (
        patch("fullmag.gpu_selection.subprocess.check_output", return_value=MOCK_3GPU_NVIDIA_SMI),
        patch("fullmag.gpu_selection.discover_cuda_device_uuids", return_value=[GPU0, GPU1, GPU2]),
        patch.dict(os.environ, {"FULLMAG_DEV_CUDA_ARCHITECTURES": "86-real"}, clear=False),
    ):
        gpus = list_gpus(reservations_path=ledger)
        assert len(gpus) == 3
        assert gpus[0].arch_compatible is True
        assert gpus[1].arch_compatible is False
        assert gpus[2].arch_compatible is False

        rec = recommend_gpu(policy="most_free_vram", reservations_path=ledger)
        assert rec.eligible is True
        assert rec.gpu_uuid == GPU0

        # Requesting an incompatible RTX 2080 Ti fails closed
        rec_bad = recommend_gpu(target=GPU1, reservations_path=ledger)
        assert rec_bad.eligible is False
        assert rec_bad.error_code == "gpu_arch_incompatible"

    # With both 75-real and 86-real compiled, policies distinguish RTX 2080 Ti vs RTX 3080
    with (
        patch("fullmag.gpu_selection.subprocess.check_output", return_value=MOCK_3GPU_NVIDIA_SMI),
        patch("fullmag.gpu_selection.discover_cuda_device_uuids", return_value=[GPU0, GPU1, GPU2]),
        patch.dict(os.environ, {"FULLMAG_DEV_CUDA_ARCHITECTURES": "75-real;86-real"}, clear=False),
    ):
        rec_vram = recommend_gpu(policy="most_free_vram", reservations_path=ledger)
        assert rec_vram.eligible and rec_vram.gpu_uuid == GPU1

        rec_util = recommend_gpu(policy="least_utilized", reservations_path=ledger)
        assert rec_util.eligible and rec_util.gpu_uuid == GPU1

        rec_cc = recommend_gpu(policy="highest_compute_capability", reservations_path=ledger)
        assert rec_cc.eligible and rec_cc.gpu_uuid == GPU0


def test_local_reservation_context_manager_and_conflict(tmp_path: Path):
    ledger = tmp_path / "gpu-reservations.v1.json"
    with (
        patch("fullmag.gpu_selection.subprocess.check_output", return_value=MOCK_3GPU_NVIDIA_SMI),
        patch("fullmag.gpu_selection.discover_cuda_device_uuids", return_value=[GPU0, GPU1, GPU2]),
        patch.dict(os.environ, {"FULLMAG_DEV_CUDA_ARCHITECTURES": "75-real;86-real"}, clear=False),
    ):
        with reserve_gpu(GPU0, label="test-run-A", reservations_path=ledger) as lease_a:
            assert isinstance(lease_a, GpuReservationLease)
            assert lease_a.gpu_uuid == GPU0
            assert lease_a.active

            # Trying to reserve the same GPU fails closed with conflict
            with pytest.raises(RuntimeError, match="gpu_reservation_conflict"):
                reserve_gpu(GPU0, label="test-run-B", reservations_path=ledger)

            # Auto-reserving skips GPU0 and grabs GPU1!
            with reserve_gpu("auto", policy="most_free_vram", label="test-run-B", reservations_path=ledger) as lease_b:
                assert lease_b.gpu_uuid == GPU1
                doc = json.loads(ledger.read_text(encoding="utf-8"))
                assert doc["schema_version"] == "fullmag.gpu_reservations.v1"
                assert len(doc["reservations"]) == 2

        # After exiting both contexts, ledger has 0 reservations
        doc_after = json.loads(ledger.read_text(encoding="utf-8"))
        assert doc_after["reservations"] == []


def test_study_gpu_dsl_lowers_to_canonical_compute_resources_and_rejects_cpu_conflict():
    fm.reset()
    try:
        study = fm.study("gpu-dsl-test").gpu(
            [GPU0, GPU1],
            policy="least_utilized",
            allocation="session_reserved",
            min_vram_gib=4.0,
        )
        assert study is not None
        meta = fm.world._state._extra_runtime_metadata["compute_resources"]
        assert meta["gpu"]["selector"] == "allow_list"
        assert meta["gpu"]["device_uuids"] == [GPU0, GPU1]
        assert meta["gpu"]["selection_policy"] == "least_utilized"
        assert meta["gpu"]["allocation_mode"] == "session_reserved"
        assert meta["gpu"]["vram_per_device_bytes"] == 4 * 1024**3
        assert fm.world._state._device == "gpu"

        # CPU + gpu() must raise conflict
        fm.reset()
        fm.device("cpu")
        with pytest.raises(ValueError, match="execution_intent_conflict"):
            fm.gpu("auto")
    finally:
        fm.reset()


def test_normalize_gpu_uuid_validation():
    assert normalize_gpu_uuid(GPU0.upper()) == GPU0
    with pytest.raises(ValueError, match="invalid physical GPU UUID"):
        normalize_gpu_uuid("not-a-uuid")


def test_connect_preserves_default_cpu_and_promotes_gpu_when_requested():
    from live_session_fake import FakeLiveSession

    with fm.ExecutionContext():
        with FakeLiveSession(session_exists=False) as fake:
            fm.connect(fake.url, backend="fem", events=False)
            created = fake.api.find("POST", "/v2/sessions")[0].json()
            assert created["backend"] == "fem"
            assert created["device"] == "cpu"
            assert "gpu_selection" not in created
            fm.disconnect()

        with FakeLiveSession(session_exists=False) as fake:
            fm.connect(
                fake.url,
                backend="fdm",
                gpu="auto",
                gpu_allocation="session_reserved",
                events=False,
            )
            created = fake.api.find("POST", "/v2/sessions")[0].json()
            assert created["backend"] == "fdm"
            assert created["device"] == "gpu"
            assert created["gpu_selection"]["allocation_mode"] == "session_reserved"
            fm.disconnect()
