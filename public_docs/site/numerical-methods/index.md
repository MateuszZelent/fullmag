---
title: Numerical Methods
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-numerical-methods-root)=
# Numerical methods

Choose a method by the quantity you want to compute. Each page describes the calculation, its Python settings and the supported solver and device combinations. FDM uses a Cartesian grid. FEM represents the domain with finite elements.

| Method | Use it to |
| --- | --- |
| {doc}`time-integration/index` | Evolve a magnetic state in time. |
| {doc}`relaxation/index` | Find a static magnetic equilibrium. |
| {doc}`demag-solvers/index` | Compute the demagnetizing field. |
| {doc}`eigensolvers/index` | Find linear modes or finite-amplitude periodic modes and test their stability. |
| {doc}`frequency-domain/index` | Compute driven linear response, nonlinear response, or magnetoelastic eigenfrequencies. |
| {doc}`interpolation-and-state-transfer/index` | Move a state between FEM and FDM discretizations. |
| {ref}`numerical-methods-performance` | Review performance and device-specific implementations. |
| {doc}`meshing/index` | Choose and inspect spatial meshes. |

For coupled magnetization and elasticity, see {doc}`/physics/interactions/magnetoelastic/index`.

```{toctree}
:maxdepth: 2

time-integration/index
relaxation/index
demag-solvers/index
eigensolvers/index
frequency-domain/index
interpolation-and-state-transfer/index
performance/index
meshing/index
```
