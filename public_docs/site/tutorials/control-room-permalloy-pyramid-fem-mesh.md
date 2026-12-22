---
title: Compare FEM Meshes of a Permalloy Pyramid in Control Room
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-tutorials-control-room-permalloy-pyramid-fem-mesh)=
# Compare FEM Meshes of a Permalloy Pyramid in Control Room

Mesh a square-based permalloy (Py) pyramid twice. Keep the shape and airbox fixed and change the maximum tetrahedral element size. The example pyramid has an **80 × 80 nm** base and a **60 nm** height.

## 1. Import the pyramid and assign Py

1. Save {download}`permalloy-pyramid.stl <../_static/examples/tutorials/permalloy-pyramid.stl>`.
2. Create a **FEM simulation** with **CPU** and **Double (f64)**. Open **Home → Import**, choose the STL file, select **Nanometres (nm)** for **Coordinate length unit**, and keep **Positive scale multiplier** at **1**. Choose **Import surface**.
3. Open the pyramid's **Material** node. Assign permalloy with **800 kA/m** saturation magnetization, **13 pJ/m** exchange stiffness, and **0.02** Gilbert damping. See {doc}`control-room-fem-relaxation` for the matching Inspector fields.

```{figure} /_static/images/tutorials/control-room-permalloy-pyramid/01-surface.png
:alt: Perspective view of the downloadable STL with an 80 nm square base and an apex 60 nm high
:width: 70%

The six triangles in the STL define the closed pyramid surface.
```

## 2. Build the first shared-domain mesh

1. In **Airbox**, enable **Author explicit exterior padding** and enter **20 nm** on X, Y, and Z. Choose **Apply**.
2. Open **Mesh**. Enter **3 nm** for **Global min element size** and **12 nm** for **Global max element size**. Choose **Apply**.
3. Choose **Mesh → Build All**, then **Accept & Build**. Wait for **Mesh Build Complete**. Review the quality summary and close the dialog. Record **Elements** in the **Mesh** Inspector.

```{figure} /_static/images/tutorials/control-room-permalloy-pyramid/02-coarse.png
:alt: The Mesh Inspector beside the pyramid showing FEM elements at a 12 nm maximum size
:class: fm-ui-figure
:width: 100%

The Mesh Inspector reports the published coarse element count and maximum element size.
```

## 3. Reduce the maximum size and rebuild

1. Change **Global max element size** to **6 nm** and keep the minimum and airbox padding fixed. Choose **Apply**.
2. Build the shared-domain mesh again. Compare the **Elements** count and the quality summary with the first build.

```{figure} /_static/images/tutorials/control-room-permalloy-pyramid/03-fine.png
:alt: The Mesh Inspector beside the pyramid showing the higher element count at a 6 nm maximum size
:class: fm-ui-figure
:width: 100%

Reducing the maximum element size increases the element count for the unchanged geometry and airbox.
```

| Shared-domain setting | Coarse mesh | Fine mesh |
| --- | ---: | ---: |
| Exterior padding on each axis | 20 nm | 20 nm |
| Global min element size | 3 nm | 3 nm |
| Global max element size | 12 nm | 6 nm |
| Elements in this run | 37,343 | 62,667 |

The counts include the pyramid and the surrounding airbox. They can vary
between builds. Record the element type and count for each mesh. To check
convergence, run the same study on both meshes and compare a physical
quantity such as the relaxed exchange energy. See
{doc}`/numerical-methods/meshing/refinement`. For a full multi-axis FEM GPU
hysteresis study on a $200 \times 200 \times 50\ \mathrm{nm}$ Permalloy
pyramid—including `HysteresisSupervisor`, Voronoi grains, a corner
`NucleationSpot`, and `SlonczewskiSTT` spin injection—continue to
{doc}`control-room-pyramid-hysteresis`.
