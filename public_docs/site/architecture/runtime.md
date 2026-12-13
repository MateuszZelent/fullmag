---
title: Runtime and provenance
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
source_of_truth: docs/specs/runtime-distribution-and-managed-backends-v1.md
---

(public-docs-architecture-runtime)=
# Runtime and provenance

Each development checkout runs two Docker Compose services. The backend
builds the solver when needed and serves the API. The frontend serves
Control Room. Sessions and results live under `FULLMAG_PROJECT_STORAGE_ROOT`.
Build files stay in Docker volumes and BuildKit.

## How updates reach the browser

1. Control Room or a {doc}`live Python session <../getting-started/interactive-python>`
   sends a model change with the scene revision it edited.
2. The API checks that revision. If another client already changed the scene,
   reload its changes before applying the edit.
3. WebSocket events tell clients which resources changed. Clients request
   the data they need over HTTP.

Small requests and status records use JSON. Large arrays use binary formats.
For example, `FMVP` carries field samples, `FMMT` carries mesh topology and
`FMTB` carries table rows. The browser can reuse the mesh while the
magnetization changes at each time step.

## Before and after a run

A prepared field preview lets you check the initial texture and material
regions before computing. The CUDA backend checks memory for FFT workspaces
or sparse factors where the selected solver requires them.

During a run, the output schedule controls which quantities are saved.
A scalar trace and a sequence of vector fields have different storage costs.
For large Zarr results the writer batches metadata updates and computes
file checksums in chunks. See {doc}`provenance` for the information to
keep with an exported result.

## Source-code index

| Repository path | Stable symbol | Responsibility |
|---|---|---|
| `crates/fullmag-cli/src/main.rs` | `main` | launcher entry point and script-mode dispatch |
| `packages/fullmag-py/src/fullmag/runtime/loader.py` | `LoadedStage` | stage capture lowering and launcher metadata |
| `crates/fullmag-ir/src/plan.rs` | `ExecutionPlanIR` | resolved plan and provenance representation |
| `backends/fdm/gpu/cuda/runtime/context.cu` | `context_preflight_single_grid_workspace`, `context_preflight_multilayer_workspace_v2` | exact cuFFT and multilayer GPU memory preflight |
| `backends/fem/gpu/cuda/demag_poisson/cudss_direct_solver.cpp` | `check_demag_cudss_factor_fits` | FEM GPU `cuDSS` factor budget preflight |
| `crates/fullmag-runner/src/artifact_pipeline.rs` | `ZarrFieldMetadataBatch` | batched Zarr field metadata persistence |
| `crates/fullmag-workspace-inspect/src/manifest.rs` | `hash_regular_file_snapshot` | streaming run metadata attestation for large results |
