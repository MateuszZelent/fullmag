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
3. In Command Search, choose **Build Shared-Domain Mesh**, then **Accept & Build**. Wait for **Mesh Build Complete**. Record the number under **Elements**, then close the dialog.

## 3. Reduce the maximum size and rebuild

1. Change **Global max element size** to **6 nm** and keep the minimum and airbox padding fixed. Choose **Apply**.
2. Build the shared-domain mesh again. Compare the **Elements** count and the quality summary with the first build.

| Shared-domain setting | Coarse mesh | Fine mesh |
| --- | ---: | ---: |
| Exterior padding on each axis | 20 nm | 20 nm |
| Global min element size | 3 nm | 3 nm |
| Global max element size | 12 nm | 6 nm |
| Elements in the completed build | Record from first build | Record from rebuild |

Use the same element type for both builds and record the element count before rebuilding. This comparison measures the change in discretization. To check convergence, also compare a physical observable across the meshes, such as the relaxed exchange energy for a fixed study. See {doc}`/numerical-methods/meshing/refinement`.
