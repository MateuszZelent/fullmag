---
title: Backend
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-backend-root)=
# Backend

To understand a result, start with the physical quantity and the numerical
method used to calculate it.

- {doc}`../physics/index` gives the equations, signs and SI units.
- {doc}`../numerical-methods/meshing/index` explains how geometry becomes
  a grid or a finite-element mesh.
- {doc}`../numerical-methods/index` covers integration, relaxation,
  magnetostatics and spectral calculations.
- {doc}`../architecture/index` follows a model from Python or Control Room
  to a solver and saved results.

For an example, follow the {doc}`FEM eigensolve tutorial <../tutorials/eigensolve>`.
For timings and memory use, see {ref}`numerical-methods-performance`.

```{toctree}
:maxdepth: 4

../architecture/index
../physics/index
../numerical-methods/meshing/index
../numerical-methods/index
```
