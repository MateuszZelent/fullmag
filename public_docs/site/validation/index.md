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

## Validation tracks

FullMag organizes numerical verification into six complementary tracks:

| Track | Scope | Representative benchmarks and gates | Reference page |
|---|---|---|---|
| **Analytical cases** | Closed-form continuum and algebraic oracles independent of external micromagnetic codes | Aharoni (1998) exact rectangular prism demagnetization ($300\times 300\times 5\;\mathrm{nm}$ Permalloy), exchange sinusoidal Laplacian mode, uniformly magnetized sphere, Osborn ellipsoid demagnetization factors, macrospin LLG/STT/DMI/thermal contracts, modal Kittel and Kalinikos–Slavin dispersion ({doc}`../numerical-methods/eigensolvers/modal-validation`), bidirectional magnetoelastic and pure-phonon analytical gates (`G1`–`G8` and `elastic_only` Bulk/Lamb/Rayleigh/Love/Sezawa), and research-only quasistatic / full-wave FIT surface gap-port contracts | {doc}`analytical-cases` |
| **µMAG standard problems** | Community micromagnetic benchmarks and external-solver dispersion harnesses | NIST µMAG Standard Problem 4 (strict FEM and FDM relaxation and dynamic reversal — see also the dedicated comparative study {doc}`mumag-sp4-fem-fdm-study`), bounded µMAG Standard Problem 5 FDM CPU/CUDA FP64 fixed-step `converged_demag` qualification, and the COMSOL-aligned nonzero-$k$ spin-wave dispersion harness | {doc}`mumag-standard-problems` |
| **µMAG SP4 comparative study** | Publication-grade cross-solver analysis of µMAG Standard Problem 4 (Field 1 & Field 2) | Side-by-side FullMag FDM GPU (`2.5 nm` Newell FFT) vs. FEM GPU (`3 nm` & `2 nm` `all_tet` $P_2$ `cuDSS`) vs. NIST OOMMF (`1 nm`), Albuquerque (`2 nm`–`4 nm`), and MuMax3: S-state energetics, zero-crossing timing, 2D spatial snapshots, $P_1 \to P_2$ thin-film convergence, and RTX 4080 SUPER timings | {doc}`mumag-sp4-fem-fdm-study` |
| **CPU/GPU parity** | Same-discretization agreement and strict device residency across CPU and GPU lanes | RTX 4080 SUPER (SM 8.9) and RTX 5050 A/B parity campaigns covering FDM CUDA core (PR #561), FDM STT/SHE/M1 (PR #562), FEM GPU core demag and time-stepping (PR #550 / #564), FEM `pure_prism_p2` and unified CSR DMI (PR #577), FEM Wave 3 PGBB/kernels/driven response (PR #578), FEM Wave 2 multiphysics (PR #567), guarded GPU modal eigensolvers (PR #539 / #558), and bidirectional magnetoelasticity (`G8` FDM/FEM CPU/GPU parity $< 10^{-14}$) | {doc}`cpu-gpu-parity` |
| **FEM/FDM comparison** | Cross-discretization physics agreement and backend state transfer | $300\times 300\times 5\;\mathrm{nm}$ Permalloy thin-film cross-backend comparison (Aharoni, FullMag FDM GPU, MuMax3 3.12, FEM `tet P2`, `mixed prism P1`, and `pure_prism_p2`), 4-lane µMAG SP4 relaxation comparison, periodic airbox supercell consistency, YIG/GGG coupled magnetoelastic FDM$\leftrightarrow$FEM parity (`G8`: `3.69e-5`), and conservative FDM $\leftrightarrow$ FEM state transfer | {doc}`fem-fdm-comparison` |
| **Qualification governance** | Authoritative fail-closed 4-lane `(FDM CPU / FDM GPU / FEM CPU / FEM GPU)` support and release-readiness ledger | Capability matrix synchronization, universal relaxation gate (`FM-RELAX-017 QUALIFIED` 16/16), 4-lane magnetoelastic & pure-phonon qualification (`G1`–`G13`, 4-rank MPI `G8`, `elastic_only`), `frozen_spins.v1` **`QUALIFIED` (60/60)**, MTJ M3.1–M3.3, D-07 Phase E, canonical Oersted OE-F1/OE-F2, and explicit open gaps | {doc}`qualification-status` |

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
:maxdepth: 1

analytical-cases
mumag-standard-problems
mumag-sp4-fem-fdm-study
cpu-gpu-parity
fem-fdm-comparison
qualification-status
```
