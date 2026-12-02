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

    import re
    from pathlib import Path as _Path

    def _strip_cpp_comments_and_disabled(source: str) -> str:
        comment_or_str = re.compile(
            r'"(?:\\.|[^"\\])*"|\'(?:\\.|[^\'\\])*\'|/\*.*?\*/|//[^\n]*',
            re.DOTALL,
        )
        no_comments = comment_or_str.sub(
            lambda m: re.sub(r"[^\n]", " ", m.group(0)) if m.group(0).startswith("/") else m.group(0),
            source,
        )
        # Stack items: [parent_active, branch_active, is_if0]
        stack: list[list[bool]] = []
        kept_lines: list[str] = []
        for line in no_comments.splitlines(keepends=True):
            stripped = line.lstrip()
            if stripped.startswith("#"):
                directive = re.match(r"#\s*([a-zA-Z_]\w*)(.*)", stripped)
                if directive:
                    kw, rest = directive.group(1), directive.group(2)
                    cur_active = all(item[1] for item in stack)
                    if kw == "if":
                        is_if0 = bool(re.match(r"^\s*\(?\s*0\s*\)?\s*$", rest.strip()))
                        stack.append([cur_active, False if is_if0 else cur_active, is_if0])
                        continue
                    if kw in ("ifdef", "ifndef"):
                        stack.append([cur_active, cur_active, False])
                        continue
                    if kw == "else" and stack:
                        if stack[-1][2]:
                            stack[-1][1] = stack[-1][0]
                        continue
                    if kw == "elif" and stack:
                        if stack[-1][2]:
                            rest_stripped = rest.strip()
                            is_elif0 = bool(re.match(r"^\(?\s*0\s*\)?$", rest_stripped))
                            stack[-1][1] = False if is_elif0 else stack[-1][0]
                        continue
                    if kw == "endif" and stack:
                        stack.pop()
                        continue
            if all(item[1] for item in stack):
                kept_lines.append(line)
        return "".join(kept_lines)

    _repo_root = _Path(__file__).resolve().parents[1]
    fdm_policy_clean = _strip_cpp_comments_and_disabled(
        (_repo_root / "backends/fdm/include/cuda_wait_mode_policy.hpp").read_text(encoding="utf-8")
    )
    fdm_header_clean = _strip_cpp_comments_and_disabled(fdm_header)
    fem_header_clean = _strip_cpp_comments_and_disabled(fem_header)
    fdm_native_clean = _strip_cpp_comments_and_disabled(fdm_native)
    fem_api_clean = _strip_cpp_comments_and_disabled(fem_api)
    fem_native_clean = _strip_cpp_comments_and_disabled(fem_native)
    rust_native_src = (_repo_root / "crates/fullmag-runner/src/fdm/gpu/cuda/native.rs").read_text(encoding="utf-8")
    fdm_cmake_src = (_repo_root / "backends/fdm/CMakeLists.txt").read_text(encoding="utf-8")
    cpp_test_src = (_repo_root / "backends/fdm/tests/cuda_wait_mode_policy_contract.cpp").read_text(encoding="utf-8")

    getter = "backend_get_cuda_wait_mode_provenance_v1"
    for source in (fdm_header_clean, fem_header_clean, fdm_native_clean, fem_api_clean):
        assert getter in source, f"missing native wait-mode getter in source using {getter}"
    for source in (fdm_native_clean, fem_native_clean):
        assert "cudaGetDeviceFlags" in source
        assert "cudaDeviceScheduleMask" in source
        assert "cudaSetDeviceFlags" in source
        assert "FULLMAG_CUDA_WAIT_MODE_RESOLUTION_CUDA_DEFAULT" in source
        assert not re.search(
            r"\bflags\s*&\s*~\s*(?:static_cast\s*<\s*unsigned\s+int\s*>\s*\(\s*)?cudaDeviceScheduleMask",
            source,
        ), "must mask only writable non-schedule flags instead of ~cudaDeviceScheduleMask (strips cudaDeviceMapHost)"
        assert re.search(
            r"kWritableNonScheduleFlags\s*=\s*static_cast\s*<\s*unsigned\s+int\s*>\s*\(\s*cudaDeviceLmemResizeToMax\s*\)",
            source,
        ), "must define kWritableNonScheduleFlags explicitly via cudaDeviceLmemResizeToMax"
        assert "cudaDeviceMapHost" not in source, "read-only cudaDeviceMapHost must not be passed to cudaSetDeviceFlags"

    def _extract_brace_block(source: str, sig_pattern: str) -> str:
        match = re.search(sig_pattern, source, re.DOTALL)
        assert match, f"missing signature matching {sig_pattern}"
        open_idx = source.find("{", match.start())
        assert open_idx != -1, f"missing opening brace for {sig_pattern}"
        depth = 0
        for idx in range(open_idx, len(source)):
            ch = source[idx]
            if ch == "{":
                depth += 1
            elif ch == "}":
                depth -= 1
                if depth == 0:
                    return source[open_idx : idx + 1]
        raise AssertionError(f"unbalanced braces for {sig_pattern}")

    select_body = _extract_brace_block(
        fdm_native_clean,
        r"bool\s+select_cuda_device_if_requested\s*\([^)]*\)\s*\{",
    )
    assert re.search(r"\bcudaGetDevice\s*\(\s*&\s*\w+\s*\)", select_body) and re.search(
        r"\bcudaSetDevice\s*\(\s*\w+\s*\)",
        select_body,
    ), "FDM select_cuda_device_if_requested must bind active CUDA device even without env override"
    assert not re.search(
        r"if\s*\(\s*!\s*selected\.has_value\(\s*\)\s*\)\s*\{\s*return\s+true\s*;",
        select_body,
    ), "FDM select_cuda_device_if_requested must not return early without binding device"
    assert re.search(
        r"\bresolve_and_apply_cuda_wait_mode\s*\(",
        fdm_native_clean,
    ), "FDM apply_cuda_wait_mode_if_requested must delegate to resolve_and_apply_cuda_wait_mode"
    assert "compute_cuda_set_device_flags" in fdm_policy_clean

    select_matches = list(re.finditer(r"\bselect_cuda_device_if_requested\s*\(\s*\*\s*ctx\s*\)", fdm_native_clean))
    apply_matches = list(re.finditer(r"\bapply_cuda_wait_mode_if_requested\s*\(\s*\*\s*ctx\s*\)", fdm_native_clean))
    assert select_matches and apply_matches and select_matches[0].start() < apply_matches[0].start()
    assert len(select_matches) == len(apply_matches) >= 3, (
        "every FDM CUDA backend constructor must apply CUDA wait-mode provenance"
    )
    elastic_body = _extract_brace_block(
        fdm_native_clean,
        r"int\s+fullmag_fdm_context_create_elastic_only_v1\s*\([^)]*\)\s*\{",
    )
    assert re.search(
        r"if\s*\(\s*!\s*select_cuda_device_if_requested\s*\(\s*\*\s*ctx\s*\)\s*\|\|\s*!\s*apply_cuda_wait_mode_if_requested\s*\(\s*\*\s*ctx\s*\)\s*\)",
        elastic_body,
    ), "elastic-only FDM CUDA constructor must apply CUDA wait-mode provenance"
    assert re.search(
        r"g_thread_last_create_error\s*=\s*ctx->last_error.*?delete\s+ctx\s*;",
        elastic_body,
        re.DOTALL,
    ), "elastic-only constructor must preserve create error across delete ctx"
    last_error_body = _extract_brace_block(
        fdm_native_clean,
        r"fullmag_fdm_backend_last_error\s*\([^)]*\)\s*\{",
    )
    assert re.search(
        r"if\s*\(\s*!\s*handle\s*\).*?g_thread_last_create_error",
        last_error_body,
        re.DOTALL,
    ), "fullmag_fdm_backend_last_error(nullptr) must surface thread-local create error"
    assert re.search(
        r"create_elastic_only.*?fullmag_fdm_backend_last_error\s*\(\s*std::ptr::null_mut\(\s*\)\s*\)",
        rust_native_src,
        re.DOTALL,
    ), "Rust create_elastic_only must query fullmag_fdm_backend_last_error on null handle failure"
    assert re.search(
        r"add_executable\s*\(\s*cuda_wait_mode_policy_contract\s+tests/cuda_wait_mode_policy_contract\.cpp\s*\)",
        fdm_cmake_src,
    ) and "fdm_cuda_wait_mode_policy_contract" in fdm_cmake_src
    assert "resolve_and_apply_cuda_wait_mode" in cpp_test_src
    assert "test_concurrent_thread_local_error_isolation" in cpp_test_src
    assert fem_native_clean.index("cudaSetDevice(selected_device)") < fem_native_clean.index(
        "apply_cuda_wait_mode_if_requested(", fem_native_clean.index("cudaSetDevice(selected_device)")
    )
    assert "ctx.cuda_wait_mode_provenance_valid = true;" in fdm_native_clean
    assert "ctx.mfem_context.cuda_wait_mode_provenance_valid = true;" in fem_native_clean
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
