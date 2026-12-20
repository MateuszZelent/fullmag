---
title: Provenance
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
source_of_truth: docs/specs/provenance-contract.md
---

(public-docs-architecture-provenance)=
# Provenance

When two runs give different results, first check whether they solved the
same problem. Keep the script and version, the mesh or grid, the initial
state, the solver settings, the device and the reason each stage stopped.
For an automatic choice, keep both the request and the resolved settings.

For eigenmodes, also check the equilibrium source, wave vector, boundary
conditions and requested frequency range. Compare the mode profiles and
residuals before pairing modes by their position in a sorted list.

## Recorded identities and solver receipts

| Record | Public meaning | Concrete IR / runtime realization |
|---|---|---|
| Requested vs. resolved backend, device & precision | What the script requested vs. what the planner and runtime executed | `CommonPlanMeta` (`requested_backend`, `resolved_backend`, `execution_mode`) + `apply_ir_runtime_device_override` |
| Physics graph & integrator resolution | Requested vs. resolved energy/torque modules and time-integrator contracts | `ProvenancePlanIR` (`PhysicsGraphRuntimeProvenanceIR`, `IntegratorResolutionProvenanceIR`) |
| FDM direct-minimizer realization | Identifies the single-grid CUDA minimizer | `cuda_fdm_direct_minimizer_realization` (`native_cuda_pgbb` or `native_cuda_nonlinear_cg`) |
| FDM M1 charge linear solver | Records default cooperative AMG-PCG vs. opt-in `cuDSS` direct Cholesky | `resolve_charge_linear_solver_realization` (`cg_device_amg_wcycle_v1` vs. `cudss_direct_cholesky_opt_in`) |
| FEM GPU demag linear solver & receipt bit | Records requested strategy (`auto`/`cg_amg`/`cudss`), resolved solver (`cudss_direct` vs. `hypre_krylov`), fallback reason, and operator receipt bit 12 (`FULLMAG_FEM_GPU_OPERATOR_DIRECT_SOLVE`, mutually exclusive with `PRECONDITIONER`) | `fullmag_fem_backend_get_gpu_demag_linear_solver_provenance_v1` |
| FEM modal & mixed/prism mesh provenance | Records modal shift-invert realization (`k0_augmented_exact_shift_mumps`, GPU `cuDSS` shifts), mixed/pure-prism topology certificates, and spatial material fields | `FemEigenExecutionResolutionIR`, `FemMixedTopologyProvenanceIR`, `MaterialFieldProvenanceIR` |
| Stage completion & artifact attestation | Why each stage stopped, revision keys for caching, and streaming file checksums for large result bundles | `ExecutionPlanIR`, `hash_regular_file_snapshot`, `ZarrFieldMetadataBatch` |

## Interpret automatic choices

A run can request `gpu_strategy="auto"` for the FEM demagnetizing field
and use iterative CG/AMG if a direct factorization would exceed GPU memory.
Look for `linear_solver_fallback_reason`. A forced `"cudss"` request
requires the direct solver.

In Control Room, the scene, mesh and field revisions identify the data
behind a preview. For a saved result, also check the run and stage.
See {doc}`../python-api/runtime/provenance` for Python access and
{doc}`../validation/index` for convergence and comparison tests.

## Source-code index

| Repository path | Stable symbol | Responsibility |
|---|---|---|
| `crates/fullmag-ir/src/plan.rs` | `CommonPlanMeta`, `ProvenancePlanIR`, `PhysicsGraphRuntimeProvenanceIR`, `IntegratorResolutionProvenanceIR`, `FemEigenExecutionResolutionIR`, `FemMixedTopologyProvenanceIR`, `MaterialFieldProvenanceIR` | requested/resolved backend, physics graph, modal, mesh, and material provenance |
| `crates/fullmag-runner/src/relaxation/provenance.rs` | `cuda_fdm_direct_minimizer_realization` | FDM CUDA minimizer selection |
| `crates/fullmag-runner/src/fdm/gpu/cuda/charge_transport.rs` | `resolve_charge_linear_solver_realization` | FDM M1 charge AMG-PCG vs. opt-in `cuDSS` provenance |
| `backends/fem/src/api.cpp` | `fullmag_fem_backend_get_gpu_demag_linear_solver_provenance_v1` | FEM GPU demag requested/resolved linear solver and fallback-reason query |
| `crates/fullmag-workspace-inspect/src/manifest.rs` | `hash_regular_file_snapshot` | streaming run metadata attestation for large results |
| `packages/fullmag-py/src/fullmag/runtime/loader.py` | `apply_ir_runtime_device_override` | records managed launcher device override separately in runtime metadata |
