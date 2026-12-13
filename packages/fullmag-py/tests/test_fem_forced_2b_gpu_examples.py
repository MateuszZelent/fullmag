from __future__ import annotations

import ast
import copy
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]


def _stage_irs(path: Path, expected_device: str) -> list[dict]:
    import fullmag as fm

    loaded = fm.load_problem_from_script(path, lightweight_assets=True)
    result = []
    for stage in loaded.stages:
        ir = stage.to_ir(
            requested_backend="fem",
            execution_mode="strict",
            execution_precision="double",
            include_geometry_assets=False,
            script_source=loaded.script_source,
        )
        selection = ir["problem_meta"]["runtime_metadata"]["runtime_selection"]
        assert selection["backend"] == "fem"
        assert selection["device"] == expected_device
        assert selection["execution_precision"] == "double"
        assert selection["execution_mode"] == "strict"
        selection["device"] = "same-physical-study"
        # These fields intentionally differ between separately sourced CPU/GPU
        # scripts; they describe provenance and runtime, not the physical IR.
        metadata = ir["problem_meta"]
        metadata.pop("script_source", None)
        metadata.pop("source_hash", None)
        metadata.pop("runtime_metadata", None)
        result.append(ir)
    return result


def _assert_same_problem(cpu_path: Path, gpu_path: Path) -> None:
    cpu = _stage_irs(cpu_path, "cpu")
    gpu = _stage_irs(gpu_path, "gpu")
    assert len(cpu) == len(gpu)
    for cpu_ir, gpu_ir in zip(cpu, gpu, strict=True):
        assert cpu_ir == gpu_ir


def test_2b_gpu_examples_are_self_contained_and_match_real_cpu_problem_ir() -> None:
    pairs = (
        (
            REPO_ROOT / "examples/fem_floquet_frc_stability.py",
            REPO_ROOT / "examples/fem_floquet_frc_stability_gpu.py",
        ),
        (
            REPO_ROOT / "examples/validation/fem_forced_2b_periodic_q.py",
            REPO_ROOT / "examples/validation/fem_forced_2b_periodic_q_gpu.py",
        ),
        (
            REPO_ROOT / "examples/validation/fem_forced_2b_bloch_demag.py",
            REPO_ROOT / "examples/validation/fem_forced_2b_bloch_demag_gpu.py",
        ),
    )
    for cpu_path, gpu_path in pairs:
        tree = ast.parse(gpu_path.read_text(encoding="utf-8"), filename=str(gpu_path))
        imported = {
            alias.name.split(".")[0]
            for node in ast.walk(tree)
            if isinstance(node, ast.Import)
            for alias in node.names
        }
        imported.update(
            node.module.split(".")[0]
            for node in ast.walk(tree)
            if isinstance(node, ast.ImportFrom) and node.module
        )
        assert "runpy" not in imported
        _assert_same_problem(cpu_path, gpu_path)
