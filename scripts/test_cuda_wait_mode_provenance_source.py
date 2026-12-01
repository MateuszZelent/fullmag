#!/usr/bin/env python3
"""Guard CUDA wait-mode provenance wiring without compiling or accessing a GPU."""

from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


def _read(path: str) -> str:
    return (ROOT / path).read_text(encoding="utf-8")


def main() -> int:
    shared_header = _read("native/include/fullmag_cuda_wait_mode.h")
    fdm_header = _read("native/include/fullmag_fdm.h")
    fem_header = _read("native/include/fullmag_fem.h")
    fdm_native = _read("backends/fdm/api/c_api.cpp")
    fem_native = _read("backends/fem/cpu/mfem/runtime/mfem_context.cpp")
    fem_api = _read("backends/fem/src/api.cpp")
    fdm_runner = _read("crates/fullmag-runner/src/fdm/gpu/cuda/native/residency.rs")
    fdm_device = _read("crates/fullmag-runner/src/fdm/gpu/cuda/native/device.rs")
    fem_runner = _read("crates/fullmag-runner/src/native_fem.rs")
    fem_finalize = _read("crates/fullmag-runner/src/fem/relax/finalize.rs")
    fdm_ffi = _read("crates/fullmag-fdm-sys/src/lib.rs")
    fem_ffi = _read("crates/fullmag-fem-sys/src/lib.rs")
    model = _read("crates/fullmag-runner/src/types.rs")
    docs = _read("docs/performance/cuda-wait-mode.md")

    for request in ("DEFAULT", "SPIN", "YIELD", "BLOCKING"):
        assert f"FULLMAG_CUDA_WAIT_MODE_REQUEST_{request}" in shared_header
    for resolution in ("CUDA_DEFAULT", "REQUESTED"):
        assert f"FULLMAG_CUDA_WAIT_MODE_RESOLUTION_{resolution}" in shared_header

    getter = "backend_get_cuda_wait_mode_provenance_v1"
    for source in (fdm_header, fem_header, fdm_native, fem_api):
        assert getter in source, f"missing native wait-mode getter in source using {getter}"
    for source in (fdm_native, fem_native):
        assert "cudaGetDeviceFlags" in source
        assert "cudaDeviceScheduleMask" in source
        assert "FULLMAG_CUDA_WAIT_MODE_RESOLUTION_CUDA_DEFAULT" in source
    assert fdm_native.index("select_cuda_device_if_requested(*ctx)") < fdm_native.index(
        "apply_cuda_wait_mode_if_requested(*ctx)"
    )
    assert (
        fdm_native.count("select_cuda_device_if_requested(*ctx)")
        == fdm_native.count("apply_cuda_wait_mode_if_requested(*ctx)")
        >= 3
    ), "every FDM CUDA backend constructor must apply CUDA wait-mode provenance"
    assert (
        "if (!select_cuda_device_if_requested(*ctx) || !apply_cuda_wait_mode_if_requested(*ctx))"
        in fdm_native.split("fullmag_fdm_context_create_elastic_only_v1", 1)[1]
    ), "elastic-only FDM CUDA constructor must apply CUDA wait-mode provenance"
    assert fem_native.index("cudaSetDevice(selected_device)") < fem_native.index(
        "apply_cuda_wait_mode_if_requested(", fem_native.index("cudaSetDevice(selected_device)")
    )
    assert "ctx.cuda_wait_mode_provenance_valid = true;" in fdm_native
    assert "ctx.mfem_context.cuda_wait_mode_provenance_valid = true;" in fem_native
    assert "cuda_wait_mode_provenance" in fdm_runner
    assert "cuda_wait_mode_provenance" in fdm_device
    assert "cuda_wait_mode_provenance" in fem_runner
    assert "cuda_wait_mode_provenance" in fem_finalize
    assert "receipt.accounting.cuda_wait_mode = Some(cuda_wait_mode);" in fem_finalize
    assert "from_native_codes" in model
    for source in (fdm_ffi, fem_ffi):
        assert "pub struct fullmag_cuda_wait_mode_provenance_v1" in source
        assert getter in source

    assert "pub struct CudaWaitModeProvenance" in model
    assert "pub cuda_wait_mode: Option<CudaWaitModeProvenance>" in model
    for field in ("requested_mode", "effective_mode", "resolution", "schedule_flags"):
        assert f"pub {field}:" in model, f"missing serialized provenance field {field}"
        assert f"`{field}`" in docs, f"documentation omits provenance field {field}"
    assert "cuda_default" in docs
    assert "fem_gpu_minimizer_execution_receipt.accounting.cuda_wait_mode" in docs
    assert "never kept silently" in docs.lower()
    print("PASS: CUDA wait-mode provenance source contract")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
