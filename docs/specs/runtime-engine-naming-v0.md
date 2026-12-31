# Runtime engine naming v0

## Purpose

This note defines the canonical naming for resolved execution engines shown in:

- `resolve_runtime_engine()`,
- `resolve_session_runtime()`,
- `resolve_runtime_capabilities()`,
- session/runtime metadata,
- artifact provenance,
- diagnostic logs.

The goal is simple: a CPU/GPU choice must never be confused with a
reference-vs-production solver identity.

## Canonical ids

### FDM time-domain

| Engine id | Meaning | Status |
|---|---|---|
| `fdm_cpu_reference` | Rust CPU reference FDM runner | public-executable |
| `fdm_cuda` | native CUDA FDM runner | public-executable |

### FEM time-domain

| Engine id | Meaning | Status |
|---|---|---|
| `fem_cpu_native` | sole maintained MFEM/libCEED/hypre CPU runner | public-executable |
| `fem_native_gpu` | native MFEM/libCEED/CUDA GPU runner | public-executable |
| `fem_cpu_baseline_internal` | Rust FEM baseline helper | internal-reference only |

### FEM eigen

| Engine id | Meaning | Status |
|---|---|---|
| `fem_eigen_dense_debug` | dense CPU materialization for small matrices and parity tests | public-executable / transitional |
| `fem_eigen_floquet_dense_debug` | dense single-k or path Floquet reference path with periodic reduction | public-executable / transitional |
| `fem_eigen_matrix_free` | future production sparse/matrix-free eigensolver | planned |
| `fdm_eigen_fft_reference` | future FDM periodic/FFT eigen reference path | planned |
| `fem_eigen_cpu_baseline` | current compatibility alias for the dense CPU FEM eigen solver | compatibility alias |
| `fem_eigen_native_gpu` | current GPU FEM eigen solver | public-executable / transitional |

## Dispatch vocabulary

Inside the runner, FEM dispatch first resolves a **runtime lane**:

- `CpuNative`
- `NativeGpu`

For time-domain FEM, the CPU lane resolves to `fem_cpu_native`.
No alternate public CPU-native FEM engine is maintained alongside it.
For FEM eigen, the CPU lane resolves to `fem_eigen_cpu_baseline`.

That split is intentional:

- lane selection answers "CPU or GPU?",
- engine id answers "which concrete solver implementation actually ran?".

## Fallback policy

- `FULLMAG_FEM_EXECUTION=cpu` selects the CPU lane.
- `FULLMAG_FEM_EXECUTION=gpu` (or `cuda`, `all_in_gpu`) selects the GPU lane or fails. It never falls back to the CPU.
- The effective device request decides. An effective GPU request runs on the GPU or stops with an error, in every
  execution mode (ADR 0021).
- In `strict` mode the GPU request of a FEM script wins over the environment and the launcher.
- In `extended` and `hybrid` mode a live `FULLMAG_FEM_EXECUTION=cpu` or `auto` replaces that request, with a warning,
  unless the plan is bound to a device. A launcher that selects the CPU for a GPU script is an
  `execution_intent_conflict` error.
- `FULLMAG_FEM_EXECUTION` ignores case and surrounding spaces. An empty value counts as not set, and an unknown value
  is an error.
- A FEM plan that is bound to a device keeps it. This includes a frequency response with an explicit device. A later change of the environment does not move the run to another lane.
- Only `auto` may fall back from GPU to CPU. `FULLMAG_FEM_GPU_MIN_NODES` counts for `auto` only.
- A fallback from GPU to CPU must preserve:
  - requested device intent,
  - resolved engine id,
  - fallback reason.

## Non-negotiable rule

`resolved_engine_id` and `execution_provenance.execution_engine` must describe the
concrete executed solver, not an internal enum name or lane alias.
