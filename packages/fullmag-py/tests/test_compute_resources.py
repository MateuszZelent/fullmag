from __future__ import annotations

import json
from pathlib import Path

import fullmag as fm
import fullmag.world as flat_world
import pytest
from fullmag.runtime.loader import load_problem_from_script
from fullmag.runtime.scene_document import (
    build_builder_from_scene_document,
    build_scene_document_from_builder,
    builder_overrides_from_scene_document,
)
from fullmag.runtime.scene_document_ir import scene_document_to_problem_ir
from fullmag.runtime.script_builder import (
    export_builder_draft,
    render_loaded_problem_as_script,
    render_scene_document_as_script,
)


@pytest.fixture(autouse=True)
def _reset_world() -> None:
    fm.reset()
    yield
    fm.reset()


def _resources_ir_from_study_source(tmp_path: Path, body: str) -> dict[str, object]:
    source = tmp_path / "compute_resources_study.py"
    source.write_text(
        "import fullmag as fm\n"
        "study = fm.study('compute-resources-contract')\n"
        + body
        + "\nbody = study.geometry(fm.Box(size=(20e-9, 10e-9, 5e-9)), name='film')\n"
        + "body.Ms = 800e3\n"
        + "body.Aex = 13e-12\n"
        + "body.m = fm.texture.uniform(1, 0, 0)\n",
        encoding="utf-8",
    )
    loaded = load_problem_from_script(source, lightweight_assets=True)
    ir = loaded.problem.to_ir(include_geometry_assets=False)
    metadata = ir["problem_meta"]["runtime_metadata"]
    return metadata["compute_resources"]


@pytest.mark.parametrize("backend", ["fdm", "fem"])
@pytest.mark.parametrize("ranks", [4, 5, 6])
def test_cpu_rank_topology_round_trip(tmp_path: Path, backend: str, ranks: int) -> None:
    # The IR also preserves requests that the v1 scheduler cannot place evenly.
    requested = fm.ComputeResources(
        target=fm.ComputeTarget(kind="pool", id="cpu-test"),
        cpu=fm.CpuResources(threads=8),
        parallelism=fm.DistributedResources(
            ranks=ranks, ranks_per_node=2, threads_per_rank=8,
        ),
    )
    expected = requested.to_ir()
    body = (
        "study.device('cpu', precision='double')\n"
        "study.mode('strict')\n"
        f"study.resources(fm.ComputeResources.from_ir({expected!r}))"
    )
    assert _resources_ir_from_study_source(tmp_path, body) == expected
    loaded = load_problem_from_script(tmp_path / "compute_resources_study.py", lightweight_assets=True)
    scene = build_scene_document_from_builder(export_builder_draft(loaded))
    ir = scene_document_to_problem_ir(
        scene,
        requested_backend=backend,
        requested_device="cpu",
        requested_precision="double",
        requested_mode="strict",
        source_root=tmp_path,
    )
    assert ir["problem_meta"]["runtime_metadata"]["compute_resources"] == expected
    exported = tmp_path / "cpu_mpi_export.py"
    exported.write_text(render_scene_document_as_script(scene), encoding="utf-8")
    restored = load_problem_from_script(exported, lightweight_assets=True)
    assert export_builder_draft(restored)["compute_resources"] == expected


@pytest.mark.parametrize("backend", ["fdm", "fem"])
def test_remote_engine_mpi_preserves_non_box_study(tmp_path: Path, backend: str) -> None:
    engine = fm.remote_engine(
        device="cpu", partition="standard", num_cpus=6, memory_gb=24,
        cpu_mpi={"nodes": 5, "ranks_per_node": 1, "fabric": "infiniband_required"},
    )
    resources = engine.cpu_mpi_resources(pool_id="test-pool")
    assert resources.parallelism == fm.DistributedResources(
        ranks=5, ranks_per_node=1, threads_per_rank=6)
    assert resources.ram.reservation_bytes == 120 * 1024**3
    script = tmp_path / "cylinder.py"
    script.write_text(
        "import fullmag as fm\n"
        "study = fm.study('non-box')\n"
        "study.device('cpu', precision='double')\n"
        f"study.resources(fm.ComputeResources.from_ir({resources.to_ir()!r}))\n"
        "film = study.geometry(fm.Cylinder(radius=50e-9, height=4e-9), 'film')\n"
        "film.Ms = 800e3\nfilm.Aex = 13e-12\nfilm.m = fm.texture.uniform(1, 0, 0)\n",
        encoding="utf-8",
    )
    loaded = load_problem_from_script(script, lightweight_assets=True)
    scene = build_scene_document_from_builder(export_builder_draft(loaded))
    result = scene_document_to_problem_ir(
        scene, requested_backend=backend, requested_device="cpu",
        requested_precision="double", requested_mode="strict", source_root=tmp_path)
    assert result["problem_meta"]["runtime_metadata"]["compute_resources"] == resources.to_ir()
    rendered = tmp_path / "restored.py"
    rendered.write_text(render_scene_document_as_script(scene), encoding="utf-8")
    restored = export_builder_draft(load_problem_from_script(rendered, lightweight_assets=True))
    assert restored["compute_resources"] == resources.to_ir()
    assert "cylinder" in rendered.read_text().lower()


def test_compute_resources_default_payload_matches_canonical_wire_shape() -> None:
    assert fm.ComputeResources().to_ir() == {
        "schema_version": "compute_resources.v1",
        "target": {"kind": "local"},
        "cpu": {
            "threads": "auto",
            "affinity": "auto",
            "native_threads": "auto",
            "blas_threads": "auto",
        },
        "ram": {},
        "scratch": {},
        "parallelism": {"kind": "single_process"},
        "placement": "balanced",
    }


def test_compute_resources_wire_decoder_round_trips_canonical_fixture() -> None:
    fixture = Path(__file__).parent / "fixtures" / "compute_resources.v1.json"
    expected = json.loads(fixture.read_text(encoding="utf-8"))

    assert fm.ComputeResources.from_ir(expected).to_ir() == expected


@pytest.mark.parametrize("gpu_count", [2, 4])
def test_compute_resources_survives_builder_scene_ir_and_script_round_trip(
    tmp_path: Path, gpu_count: int,
) -> None:
    resources = fm.ComputeResources(
        target=fm.ComputeTarget(kind="pool", id="gpu-pool"),
        cpu=fm.CpuResources(threads=8, core_policy="physical_first"),
        gpu=fm.GpuResources(
            selector="allow_list",
            device_uuids=tuple(f"GPU-{i + 1}" for i in range(gpu_count)),
            devices_per_task=gpu_count,
            vram_per_device_bytes=2_147_483_648,
        ),
        ram=fm.MemoryReservation(reservation_bytes=8_589_934_592),
        parallelism=fm.DistributedResources(
            ranks=gpu_count, threads_per_rank=8, ranks_per_node=gpu_count, gpus_per_rank=1
        ),
        placement="throughput",
    )
    expected = resources.to_ir()
    source = tmp_path / "compute_resources_round_trip.py"
    source.write_text(
        "import fullmag as fm\n"
        "study = fm.study('compute-resources-round-trip')\n"
        f"study.resources(fm.ComputeResources.from_ir({expected!r}))\n"
        "body = study.geometry(fm.Box(size=(20e-9, 10e-9, 5e-9)), name='film')\n"
        "body.Ms = 800e3\n"
        "body.Aex = 13e-12\n"
        "body.m = fm.texture.uniform(1, 0, 0)\n",
        encoding="utf-8",
    )
    loaded = load_problem_from_script(source, lightweight_assets=True)

    builder = export_builder_draft(loaded)
    assert builder["compute_resources"] == expected
    scene = build_scene_document_from_builder(builder)
    assert scene["study"]["compute_resources"] == expected
    projected_builder = build_builder_from_scene_document(scene)
    assert projected_builder["compute_resources"] == expected
    assert builder_overrides_from_scene_document(scene)["compute_resources"] == expected

    with pytest.raises(ValueError, match="GPU resources contradict runtime_selection.device=cpu"):
        scene_document_to_problem_ir(
            scene,
            requested_backend="fdm",
            requested_device="cpu",
            requested_precision="double",
            requested_mode="strict",
            source_root=tmp_path,
        )

    # Keep the device unresolved while preserving the explicit distributed intent.
    scene_ir = scene_document_to_problem_ir(
        scene,
        requested_backend="fdm",
        requested_device="auto",
        requested_precision="double",
        requested_mode="strict",
        source_root=tmp_path,
    )
    assert scene_ir["problem_meta"]["runtime_metadata"]["compute_resources"] == expected

    for label, rendered in (
        ("loaded", render_loaded_problem_as_script(loaded)),
        ("scene", render_scene_document_as_script(scene)),
    ):
        assert "study.resources(fm.ComputeResources.from_ir(" in rendered
        rendered_path = tmp_path / f"compute_resources_{label}_rendered.py"
        rendered_path.write_text(rendered, encoding="utf-8")
        rendered_loaded = load_problem_from_script(
            rendered_path, lightweight_assets=True
        )
        assert (
            rendered_loaded.problem.runtime_metadata["compute_resources"]
            == expected
        )


def test_study_resources_lowers_full_request_to_problem_ir(tmp_path: Path) -> None:
    fixture = Path(__file__).parent / "fixtures" / "compute_resources.v1.json"
    expected = json.loads(fixture.read_text(encoding="utf-8"))
    actual = _resources_ir_from_study_source(
        tmp_path,
        """study.resources(fm.ComputeResources(
    target=fm.ComputeTarget(kind="pool", id="gpu-pool"),
    cpu=fm.CpuResources(
        threads=8,
        core_policy="physical_first",
        affinity="numa",
        numa_node=0,
        native_threads=4,
        blas_threads=2,
    ),
    gpu=fm.GpuResources(
        selector="allow_list",
        device_uuids=("GPU-1", "GPU-2"),
        devices_per_task=2,
        vram_per_device_bytes=2_147_483_648,
    ),
    ram=fm.MemoryReservation(reservation_bytes=8_589_934_592),
    parallelism=fm.DistributedResources(
        ranks=2, threads_per_rank=8, ranks_per_node=2, gpus_per_rank=1
    ),
    placement="throughput",
))""",
    )

    assert actual == expected


def test_study_resources_preserves_matching_legacy_thread_selection(
    tmp_path: Path,
) -> None:
    source = tmp_path / "compute_resources_legacy_threads.py"
    source.write_text(
        "import fullmag as fm\n"
        "study = fm.study('legacy-thread-compatibility')\n"
        "study.device('cpu')\n"
        "study.threads(4)\n"
        "study.resources(fm.ComputeResources(cpu=fm.CpuResources(threads=4)))\n"
        "body = study.geometry(fm.Box(size=(20e-9, 10e-9, 5e-9)), name='film')\n"
        "body.Ms = 800e3\n"
        "body.Aex = 13e-12\n"
        "body.m = fm.texture.uniform(1, 0, 0)\n",
        encoding="utf-8",
    )
    loaded = load_problem_from_script(source, lightweight_assets=True)
    ir = loaded.problem.to_ir(include_geometry_assets=False)
    metadata = ir["problem_meta"]["runtime_metadata"]

    assert metadata["compute_resources"]["cpu"]["threads"] == 4
    assert metadata["runtime_selection"]["device"] == "cpu"
    assert metadata["runtime_selection"]["cpu_threads"] == 4


@pytest.mark.parametrize(
    ("factory", "message"),
    [
        (lambda: fm.CpuResources(threads=True), "threads must be an integer"),
        (lambda: fm.CpuResources(threads=1.5), "threads must be an integer"),
        (lambda: fm.CpuResources(threads=0), "threads must be positive"),
        (lambda: fm.CpuResources(threads=1 << 32), "threads exceeds"),
        (lambda: fm.CpuResources(threads=4, native_threads=5), "native_threads exceeds"),
        (lambda: fm.CpuResources(threads=4, blas_threads=5), "blas_threads exceeds"),
        (lambda: fm.CpuResources(affinity="numa"), "numa_node is required"),
        (lambda: fm.CpuResources(affinity="compact", numa_node=0), "numa_node is required"),
        (lambda: fm.CpuResources(numa_node=True), "numa_node must be an integer"),
        (lambda: fm.GpuResources(devices_per_task=True), "devices_per_task must be an integer"),
        (lambda: fm.GpuResources(devices_per_task=1.5), "devices_per_task must be an integer"),
        (lambda: fm.GpuResources(device_uuids=("GPU-1", "GPU-1")), "must not contain duplicates"),
        (lambda: fm.GpuResources(device_uuids=(" ",)), "device_uuids entry must be a nonempty identifier"),
        (lambda: fm.GpuResources(device_uuids=("GPU-1",)), "selector conflicts"),
        (lambda: fm.GpuResources(selector="required", device_uuids=("GPU-1", "GPU-2")), "selector conflicts"),
        (lambda: fm.GpuResources(selector="required", device_uuids=("GPU-1",), devices_per_task=2), "selector conflicts"),
        (lambda: fm.GpuResources(selector="allow_list", device_uuids=("GPU-1",), devices_per_task=2), "selector conflicts"),
        (lambda: fm.GpuResources(vram_per_device_bytes=0), "vram_per_device_bytes must be positive"),
        (lambda: fm.MemoryReservation(reservation_bytes=False), "reservation_bytes must be an integer"),
        (lambda: fm.MemoryReservation(reservation_bytes=1 << 64), "reservation_bytes exceeds"),
        (lambda: fm.DistributedResources(ranks=0, threads_per_rank=1, ranks_per_node=1), "ranks must be positive"),
        (lambda: fm.DistributedResources(ranks=2, threads_per_rank=1, ranks_per_node=3), "ranks_per_node must not exceed"),
        (lambda: fm.ComputeTarget(kind="node", id=" "), "target.id must be a nonempty identifier"),
        (lambda: fm.ComputeTarget(kind="pool"), "target.id must be a string"),
        (lambda: fm.ComputeTarget(kind="local", id="node-a"), "only valid for node or pool"),
    ],
)
def test_compute_resources_rejects_invalid_values(factory, message: str) -> None:
    with pytest.raises((TypeError, ValueError), match=message):
        factory()


def test_compute_resources_rejects_distributed_shape_conflicts() -> None:
    with pytest.raises(ValueError, match="threads must equal distributed.threads_per_rank"):
        fm.ComputeResources(
            cpu=fm.CpuResources(threads=4),
            parallelism=fm.DistributedResources(
                ranks=2, threads_per_rank=8, ranks_per_node=2
            ),
        )

    with pytest.raises(ValueError, match="GPU rank budget conflicts"):
        fm.ComputeResources(
            gpu=fm.GpuResources(
                selector="allow_list", device_uuids=("GPU-1",), devices_per_task=1
            ),
            parallelism=fm.DistributedResources(
                ranks=2, threads_per_rank=8, ranks_per_node=2, gpus_per_rank=1
            ),
        )

    with pytest.raises(ValueError, match="multiple GPUs per task requires distributed"):
        fm.ComputeResources(
            gpu=fm.GpuResources(
                selector="allow_list", device_uuids=("GPU-1", "GPU-2"), devices_per_task=2
            )
        )


def test_study_resources_rejects_legacy_thread_conflicts_in_either_order() -> None:
    study = fm.study("thread-conflict")
    study.threads(4)
    with pytest.raises(ValueError, match="execution_intent_conflict.*cpu_threads"):
        study.resources(fm.ComputeResources())

    fm.reset()
    study = fm.study("reverse-thread-conflict")
    study.resources(fm.ComputeResources(cpu=fm.CpuResources(threads=4)))
    with pytest.raises(ValueError, match="execution_intent_conflict.*cpu_threads"):
        study.threads(8)


def test_study_resources_rejects_gpu_cpu_and_ordinal_uuid_conflicts() -> None:
    gpu_request = fm.ComputeResources(gpu=fm.GpuResources())
    study = fm.study("gpu-vs-cpu")
    study.device("cpu")
    with pytest.raises(ValueError, match="GPU resources contradict runtime_selection.device=cpu"):
        study.resources(gpu_request)

    fm.reset()
    study = fm.study("cpu-after-gpu")
    study.resources(gpu_request)
    with pytest.raises(ValueError, match="GPU resources contradict runtime_selection.device=cpu"):
        study.device("cpu")

    fm.reset()
    study = fm.study("uuid-and-ordinal")
    study.device("cuda:0")
    with pytest.raises(ValueError, match="GPU UUID selector and legacy ordinal"):
        study.resources(
            fm.ComputeResources(
                gpu=fm.GpuResources(selector="required", device_uuids=("GPU-1",))
            )
        )


def test_study_resources_rejects_explicit_legacy_gpu_count_mismatch() -> None:
    resources = fm.ComputeResources(
        gpu=fm.GpuResources(
            selector="allow_list", device_uuids=("GPU-1", "GPU-2"), devices_per_task=2
        ),
        parallelism=fm.DistributedResources(
            ranks=2, threads_per_rank=4, ranks_per_node=2, gpus_per_rank=1
        ),
    )
    study = fm.study("legacy-gpu-count")
    study.resources(resources)
    with pytest.raises(ValueError, match="runtime_selection.gpu_count"):
        study.device("gpu")


def test_flat_runtime_mutation_cannot_leave_compute_resource_conflict_unchecked() -> None:
    study = fm.study("flat-thread-conflict")
    study.resources(fm.ComputeResources())
    fm.threads(8)
    with pytest.raises(ValueError, match="execution_intent_conflict.*cpu_threads"):
        flat_world._build_problem()
