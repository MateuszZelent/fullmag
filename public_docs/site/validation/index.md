---
title: Validation
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-validation-root)=
# Validation

Use these results to check a model against a formula, a reference
simulation or a run on another device. Match the geometry, material,
boundary conditions, mesh, precision and outputs to the reported test.

| What do you want to check? | Where to look |
|---|---|
| Agreement with a known solution | {doc}`analytical-cases` |
| CPU and GPU results for the same method | {doc}`cpu-gpu-parity` |
| Differences between a regular grid and a conforming mesh | {doc}`fem-fdm-comparison` |
| Switching times and magnetization maps | {doc}`mumag-sp4-fem-fdm-study` |
| Mode frequencies, dispersion and nonlinear orbits | {doc}`exchange-spin-waves/index` |
| Anisotropy, DMI, spin torque or magnetoelastic coupling | {doc}`anisotropy-interactions/index` |

## How to read a result

An executable solver can still need a convergence study for your sample.
A **qualified** result means the named test met its tolerances on the
recorded configuration. A **partial** result covers only the cases listed.
CPU/GPU agreement alone does not establish agreement with a physical
reference.
Use {doc}`qualification-status` to check which combinations were tested.
See {ref}`numerical-methods-performance` for timings and memory use.

```{toctree}
:maxdepth: 2

general/index
standard-problems/index
exchange-spin-waves/index
anisotropy-interactions/index
```
