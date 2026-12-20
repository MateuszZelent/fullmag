---
title: Planner and Capabilities
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
source_of_truth: docs/specs/capability-matrix-v0.json
---

(public-docs-architecture-planner-and-capabilities)=
# Planner and capabilities

The planner checks the entire study. A device that can relax a film may
lack support for its next stage, even when the mesh stays the same.

## Read a planning decision

- **Requested settings** come from the script or Control Room. They include
  the engine, device, precision, interactions and solver policy.
- **Resolved settings** identify the chosen implementation. When you select
  `auto`, keep both the request and the decision with your results.
- **Rejection reasons** identify the incompatible options. A forced GPU
  request cannot switch to CPU. Use `strict` and explicit choices when you
  compare implementations. The request can still fail if the required solver is unavailable or
  cannot fit in device memory.

For example, the nonlinear orbit, Floquet stability and dispersive slab
stages require FEM CPU with double precision. A GPU result for a linear
eigenmode does not establish support for these stages. See
{doc}`../tutorials/eigensolve` and the {doc}`../validation/qualification-status`.

## What affects a GPU run?

| Check | How it affects the calculation |
|---|---|
| FDM FFT workspace | The CUDA backend queries the memory needed for the FFT plan. The grid and layer count affect the required space. |
| FEM direct solver | With `gpu_strategy="auto"`, an excessive factorization estimate can lead to iterative CG/AMG. Inspect `linear_solver_fallback_reason`. An explicit `"cudss"` request fails when the factor cannot fit. |
| FEM element types | A pure-prism mesh must pass a topology check. A mixed mesh can require different operators. |
| Relaxation | Check the selected minimizer and preconditioner. `study.fem_bb_preconditioner` controls exchange-mass preconditioning for FEM Barzilai–Borwein relaxation. |

See {ref}`numerical-methods-performance` for memory and timing measurements.

## Source-code index

| Repository path | Stable symbol | Responsibility |
|---|---|---|
| `packages/fullmag-py/src/fullmag/model/problem.py` | `Problem.to_ir` | Python validation and lowering |
| `packages/fullmag-py/src/fullmag/model/discretization.py` | `FemLinearSolverPolicy` | public FEM `gpu_strategy` (`auto` / `cg_amg` / `cudss`) policy |
| `packages/fullmag-py/src/fullmag/world.py` | `StudyBuilder.fem_bb_preconditioner` | public FEM GPU BB preconditioner policy |
| `crates/fullmag-plan/src/lib.rs` | `plan` | backend selection and rejected-combination reasons |
| `crates/fullmag-ir/src/plan.rs` | `ExecutionPlanIR` | resolved backend plan, output plan, and provenance |
| `backends/fem/gpu/cuda/demag_poisson/cudss_direct_solver.cpp` | `resolve_demag_gpu_solver_strategy` | three-state FEM GPU `cuDSS` vs. `CG`/`AMG` strategy resolution |
| `backends/fem/src/api.cpp` | `fullmag_fem_backend_create_v6` | versioned FEM C ABI carrying explicit linear-solver strategy |
