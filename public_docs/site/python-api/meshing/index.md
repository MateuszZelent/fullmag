---
title: Meshing
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-python-api-meshing-root)=
# Meshing

For {doc}`FDM <fdm/index>`, choose the cell spacing and layer layout.
For {doc}`FEM <fem/index>`, set study defaults, then refine individual
objects, regions or the surrounding air. Check the generated grid or
mesh before running the study.

See {doc}`../../numerical-methods/meshing/index` for the algorithms and
{doc}`../../frontend/meshing/index` for the equivalent browser controls.

```{image} /_static/images/ui/inspector-fem-mesh-and-airbox.png
:alt: Semantic Inspector panel for FEM object mesh sizing and airbox configuration
:width: 92%
```

```{toctree}
:maxdepth: 4

fdm/index
fem/index
```
