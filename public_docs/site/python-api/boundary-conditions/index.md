---
title: Boundary Conditions
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
last_updated: 2026-11-26
reviewed_revision: 752450f8d259ab97c76c36fe666d5474b02abe9a
---

(public-docs-python-api-boundary-conditions-root)=
# Boundary Conditions

Choose the condition for the field you are modelling.

- **Repeated cells.** Use `study.pbc(...)` to select periodic axes.
  Check {doc}`periodic-boundary-conditions` for FDM images and FEM face pairs.
- **Travelling waves.** Use {doc}`floquet-boundary-conditions` to
  set the phase across paired faces. When including the demagnetizing
  field, check the magnetostatic condition separately.
- **Mechanical motion.** Use {doc}`mechanical-boundary-conditions` for
  clamping, displacement, traction and loads.
- **Open waveguides.** A graded damping layer can reduce reflections.
  See {doc}`../magnets-and-textures/ferromagnet` for the Python calls
  and {doc}`../../frontend/inspectors/absorbing-boundaries` for a strip example.

A spatial Floquet boundary sets the phase from cell to cell. For the stability of a time-periodic orbit, see {doc}`../studies/nonlinear-orbits` and {doc}`../../tutorials/eigensolve`.

```{toctree}
:maxdepth: 1

periodic-boundary-conditions
floquet-boundary-conditions
mechanical-boundary-conditions
```
