---
title: Validation
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-validation-root)=
# Validation

Validation is how FullMag separates executed numerical truth from source presence. A solver,
interaction, or execution lane is qualified only when an executed gate, a recorded artifact bound
to the active source revision and device identity, and an accepted tolerance all agree. Neither
source presence, nor compilation, nor skipped tests, nor superseded historical snapshots can promote
a lane.

## Validation categories

FullMag's validation suite is organized into four categorized tracks:

| Category | Scope & included pages |
|---|---|
| **{doc}`general/index`** | Cross-cutting verification rules, {doc}`analytical-cases`, {doc}`cpu-gpu-parity`, {doc}`fem-fdm-comparison`, and {doc}`qualification-status`. |
| **{doc}`standard-problems/index`** | Community micromagnetic benchmarks: {doc}`mumag-standard-problems` (SP4, SP5 & COMSOL overview) and the dedicated {doc}`mumag-sp4-fem-fdm-study`. |
| **{doc}`exchange-spin-waves/index`** | Heisenberg exchange operators, thin-film exchange parity, Kalinikos–Slavin waveguide dispersion, modal eigensolvers, COMSOL nonzero-$k$, and `G5`/`G6` magnon–polarons. |
| **{doc}`anisotropy-interactions/index`** | Uniaxial/cubic anisotropy (`G4`), interfacial/bulk/rotated DMI & Göbel bimeron, Aharoni/Osborn demag, STT/SOT/Oersted/M1 transport, thermal noise, and `G1`–`G13` multiphysics. |

## Evidence levels and status governance

Every validation page applies the same fail-closed evidence ladder:

- **qualified / production_executable** — an executed managed gate plus recorded source- and
  device-bound artifact passed its acceptance tolerance with zero silent fallback;
- **bounded / partial_production_executable** — executable and verified only for the explicitly
  documented workload tuple (for example, fixed-step FP64 SP5 `converged_demag` or bounded single-grid
  M1 charge), with wider scopes failing closed;
- **reference_executable / development_executable** — executable on the named reference or
  development lane (or backed by targeted A/B verification receipts), but not yet closed under a
  universal cross-lane release matrix;
- **source-backed / implemented / unvalidated** — API, IR, planner, or native contract tests exist
  in source, while full managed runtime or scientific convergence evidence remains open;
- **unsupported** — the lane rejects the workload before execution instead of silently substituting
  CPU execution, a looser tolerance, or a different physical model.

Do not promote a lane from the presence of source code, a compiled binary, a skipped test, or a
superseded historical snapshot.

## Related performance benchmarks

Hardware speedups, memory footprints, solver architectures (`cuFFT` D2Z/R2C, device-resident
`native_cuda_pgbb`, `cuDSS` direct Poisson/FEM-BEM/PBC/driven-response/modal solvers,
`bb_exchange_mass`, fused short-range CUDA kernels, and Wave 2 multiphysics sparse solvers) are
documented alongside their mathematical formulations in {ref}`numerical-methods-performance`.

```{toctree}
:maxdepth: 2

general/index
standard-problems/index
exchange-spin-waves/index
anisotropy-interactions/index
```
