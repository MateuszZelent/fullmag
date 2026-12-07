---
title: Standard Problem Tests
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-validation-standard-problems-root)=
# Standard Problem Tests

Community micromagnetic benchmarks comparing FullMag's **FDM** and **FEM** solvers against
published reference corpora (NIST µMAG reference trajectories, OOMMF, MuMax3, and external
frequency-domain solvers).

## Published standard problem studies

| Benchmark | Physical system & test focus | Verified lanes & key metrics | Reference page |
|---|---|---|---|
| **µMAG Standard Problem #4** *(Comparative Study)* | $500 \times 125 \times 3\;\mathrm{nm}$ Permalloy nanostrip: zero-field S-state relaxation followed by Field 1 (`(-24.6, +4.3, 0) mT`) and Field 2 (`(-35.5, -6.3, 0) mT`) dynamic reversal (`0 -> 1.0 ns`, FP64 Strict) | **FDM GPU (`2.5 nm` Newell FFT)** & **FEM GPU (`3 nm` / `2 nm` `all_tet` $P_2$ `cuDSS`)** vs. NIST OOMMF (`1 nm`), Albuquerque (`2`–`4 nm`), and MuMax3: Field 1 $\Delta t_0(\mathrm{FEM}-\mathrm{FDM}) = -0.32\;\mathrm{ps}$, spatial Pearson $r \ge 0.99984$, $17\times$ energy / $15\times$ timing reduction from $P_1 \to P_2$ | {doc}`../mumag-sp4-fem-fdm-study` |
| **µMAG Standard Problems Overview (SP4, SP5 & COMSOL)** | Suite-level contract and acceptance gates for SP4 (strict FEM & FDM), bounded SP5 vortex motion under Zhang–Li STT, and COMSOL-aligned nonzero-$k$ spin-wave dispersion | Managed gates (`just verify-fem-standard-problem-4`, bounded SP5 FDM CPU/CUDA FP64 fixed-step `converged_demag`, COMSOL dispersion harness) and canonical stage-first Python templates | {doc}`../mumag-standard-problems` |

## Planned standard problem expansions

This section is structured to host dedicated comparative articles as additional community
benchmarks reach full four-lane qualification:

- **µMAG Standard Problem #3** *(planned)* — single-domain vs. vortex energy crossover cube size
  $L_c / \ell_{\mathrm{ex}}$ comparing FDM Newell FFT against FEM tetrahedral/prismatic $P_2$.
- **µMAG Standard Problem #5** *(bounded FDM qualified; dedicated comparative report planned)* —
  current-driven vortex-core translation under Zhang–Li adiabatic/non-adiabatic spin-transfer
  torque across FDM and FEM GPU lanes.
- **Standard Problem for Spin Waves & DMI** *(planned)* — interfacial DMI skyrmion relaxation and
  non-reciprocal spin-wave frequency shift benchmarks (see also {doc}`../exchange-spin-waves/index`
  and {doc}`../anisotropy-interactions/index`).

```{toctree}
:maxdepth: 1

../mumag-standard-problems
../mumag-sp4-fem-fdm-study
```
