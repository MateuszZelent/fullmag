---
title: Numerical Methods
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-numerical-methods-root)=
# Numerical methods

Choose the method that matches your question. These pages explain what each method computes, how to configure it in Python, and which execution lanes are supported.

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
