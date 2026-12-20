---
title: Meshing UI
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-frontend-meshing-root)=
# Meshing UI

Select **Mesh** for model-wide settings. For FEM, you can refine an object,
a region or the surrounding air. For FDM, set the regular grid spacing.

| Selection | What you can do |
|---|---|
| **Discretization & Mesh** | Set FEM defaults or define and build the FDM grid. |
| **Object → Mesh** | Set local FEM element sizes, order and thin-film layers. |
| **Airbox** | Set the domain size and, for FEM, the exterior mesh. |
| **Region → Mesh** | Refine part of an object in FEM. |
| **FDM grid**, layer or cell | Inspect the cells, masks and material regions. |
| **Quality** and **Builds** | Check what the mesher produced and which revision it used. |

```{image} /_static/images/ui/viewport-3d-fem-mesh-airbox.png
:alt: 3D Viewport rendering FEM object geometry framed inside the exterior airbox wireframe with orientation cube and HSL legend
:align: center
:width: 100%
```

```{image} /_static/images/ui/inspector-fem-mesh-and-airbox.png
:alt: Airbox Mesh Overview inspector showing readiness badges, topology revision match, carrier part_airbox, element size targets, and growth rate
:align: center
:width: 100%
```

```{toctree}
:maxdepth: 2

object-mesh
airbox-mesh
region-mesh
fdm-grid-view
build-lifecycle
quality-and-reports
python-round-trip
```
