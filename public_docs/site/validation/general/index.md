---
title: General
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-validation-general-root)=
# General

Cross-cutting validation pages that govern FullMag across all interactions, solvers, and hardware
lanes: closed-form analytical oracles, same-discretization CPU/GPU parity, cross-backend FEM vs.
FDM convergence, and the fail-closed four-lane qualification ledger.

## General validation pages

| Page | Primary question answered | Scope |
|---|---|---|
| {doc}`../analytical-cases` | Do discrete operators match exact closed-form continuum oracles? | Aharoni prism demagnetization, sinusoidal exchange Laplacian, uniform sphere, Osborn ellipsoids, macrospin LLG/STT/DMI/thermal contracts, Kittel & Kalinikos–Slavin modal oracles, magnetoelastic (`G1`–`G8`) & pure-phonon (`elastic_only`) benchmarks |
| {doc}`../cpu-gpu-parity` | Do CUDA GPU lanes reproduce CPU/baseline oracles with zero silent fallback? | RTX 4080 SUPER & RTX 5050 A/B parity campaigns across FDM CUDA core, STT/SHE/M1 transport, FEM `cuDSS`/`hypre_krylov`/FEM-BEM/PBC, `pure_prism_p2`, unified CSR DMI, Wave 2/3 multiphysics, and guarded GPU residency counters |
| {doc}`../fem-fdm-comparison` | Do FEM and FDM converge to the same physical state on shared continuum problems? | $300 \times 300 \times 5\;\mathrm{nm}$ Permalloy thin-film relaxation (`pure_prism_p2` vs. FDM & MuMax3), four-lane µMAG SP4 relaxation, periodic airbox supercells, YIG/GGG coupled magnetoelastic parity, and conservative state transfer |
| {doc}`../qualification-status` | Which capabilities are production-qualified vs. bounded or fail-closed across all four lanes? | Authoritative `(FDM CPU / FDM GPU / FEM CPU / FEM GPU)` release-readiness matrix covering relaxation (`FM-RELAX-017`), dynamics, interactions, magnetoelastic/piezoelectric (`G1`–`G13`), `frozen_spins.v1`, MTJ M3, and open gaps |

## Evidence governance

All pages in this section obey FullMag's fail-closed promotion rule: only executed runtime gates
with recorded source-revision and device-bound artifacts can promote a lane. Compilation, unit
contracts, skipped tests, and superseded historical snapshots never elevate a qualification status.

```{toctree}
:maxdepth: 1

../analytical-cases
../cpu-gpu-parity
../fem-fdm-comparison
../qualification-status
```
