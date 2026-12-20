---
title: Canonical semantic model
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
source_of_truth: docs/specs/problem-ir-v0.md
---

(public-docs-architecture-semantic-model)=
# Canonical semantic model

`ProblemIR` is FullMag's common intermediate representation of the physical
model and requested calculation. `ExecutionPlanIR` records how the planner
intends to run it. The {doc}`run record <provenance>` identifies the
implementation actually used.

## Core semantic entities

| Concept | Public meaning | Canonical IR owner |
|---|---|---|
| `ProblemIR` | Lowered physical problem: universe, geometry/CSG/Array 3D bodies, regions, materials, spatial parameter fields, textures, interactions, antennas, transport, constraints, discretization hints, and study stages | `crates/fullmag-ir/src/lib.rs` |
| Study and stages | Each calculation has its own `StudyIR`. A sequence can relax a film, find its modes or calculate a driven response. | `crates/fullmag-ir/src/study.rs` |
| `ExecutionPlanIR` | Planner-resolved execution plan carrying `CommonPlanMeta`, `ProvenancePlanIR`, and backend-specific `FdmPlanIR` or `FemPlanIR` (plus `AntennaFieldSolvePlanIR`, `ResolvedFrozenSpinsPlanIR`, `FemEigenPlanIR`, `FemFrequencyResponsePlanIR`) | `crates/fullmag-ir/src/plan.rs` |
| Topology & mesh certificates | Immutable structural certificates tying a realized mesh to solver capabilities (for example `pure_prism` topology verification via `validate_pure_prism_topology_certificate_against_mesh` and `FdmGridCertificateIR`) | `crates/fullmag-ir/src/mixed_certificate.rs`, `plan.rs` |
| `Session` & `Run` | User-visible execution context and individual revision-fenced execution attempt | `crates/fullmag-session/`, `crates/fullmag-api/` |
| `Field` & `Observable` | Spatial vector/scalar quantities (`m`, `H_eff`, `H_demag`, `V_electric`, `J_charge`, `spin_potential`, mode profiles) and scalar/spectral observables exposed via binary codecs and Zarr | `crates/fullmag-quantities/` |
| `Artifact` | Reproducible output bundle (Zarr group, tables, snapshots, checkpoints, streaming attestation manifest) carrying full provenance | `crates/fullmag-runner/`, `crates/fullmag-workspace-inspect/` |

## Follow a spectral request

`StudyBuilder.to_ir(stage_index=...)` lets you inspect a particular stage.
Omit the index to inspect the last one. Look at `study.kind` in the resulting
document.

| Python call on `study.stages` | `study.kind` | What distinguishes it |
|---|---|---|
| `add_eigenmodes` | `eigenmodes` | Equilibrium, operator, target and wave-vector samples |
| `add_frequency_response` | `frequency_response` | Drive and frequencies in Hz |
| `add_nonlinear_dispersion` | `nonlinear_dispersion` | `regime="conservative_nnm"` for free motion |
| `add_nonlinear_frequency_response` | `nonlinear_dispersion` | `regime="driven_frc"` for a driven periodic orbit |
| `add_floquet_stability` | `floquet_stability` | `orbit_stage_id` identifies a previous orbit |
| `add_dispersive_nep` | `dispersive_nep` | Frequency range and provider for the elastic response |

The two nonlinear orbit calls share a `kind`. Check `regime`, damping and
excitation to distinguish free precession from a driven periodic response.
See {doc}`../tutorials/eigensolve` for examples.

## Compare meshes and materials

Saturation magnetization stays in A/m and exchange stiffness in J/m when
you switch between FDM and FEM. The cell spacing or mesh size is a request.
For a convergence study, also record the grid shape or actual elements,
the treatment of the exterior field and the stopping tolerances.

See {doc}`../python-api/problem/index` for serialization and validation.

## Source-code index

| Repository path | Stable symbol | Responsibility |
|---|---|---|
| `packages/fullmag-py/src/fullmag/model/problem.py` | `Problem.to_ir` | Python-to-IR lowering and validation |
| `packages/fullmag-py/src/fullmag/world.py` | `StudyBuilder.to_ir`, `StudyStagesBuilder` | stage selection and construction |
| `crates/fullmag-ir/src/lib.rs` | `ProblemIR` | canonical problem data contract |
| `crates/fullmag-ir/src/plan.rs` | `ExecutionPlanIR`, `FdmPlanIR`, `FemPlanIR` | resolved backend plans, certificates, and provenance |
| `crates/fullmag-ir/src/study.rs` | `StudyIR`, `NonlinearOrbitRegimeIR`, `FrequencyResponseSolverPolicyIR` | study kinds, nonlinear regimes and solver policy |
| `crates/fullmag-ir/src/mixed_certificate.rs` | `validate_pure_prism_topology_certificate_against_mesh` | pure-prism topology certificate validation |
| `crates/fullmag-plan/src/lib.rs` | `plan` | validation and capability planning |
