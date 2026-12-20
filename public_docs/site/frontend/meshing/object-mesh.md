---
title: FEM Object Mesh Panel
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-frontend-meshing-object-mesh)=
# FEM Object Mesh Panel

Select an object's **Mesh** panel to override the study defaults.
For example, reduce the maximum element size in a thin magnetic layer
without changing the target size for other objects. Check the built mesh
to see how the mesher resolved the layer.

## Mesh settings

| UI group | Main keys |
|---|---|
| Mesh Size Presets | `calibrate_for`, `size_preset`, `size_factor` |
| Element Size Parameters | `maximum_element_size`, `minimum_element_size`, growth, curvature, narrow regions, `order`, `source` |
| Thin-Film Sweep Strategy | `mesh_strategy`, layer count, source/destination selectors, topology, transition |
| Interface and Transition Refinement | interface size/thickness, transition distance and growth |
| Backend Mesh Parameters | Gmsh algorithms, smoothing, optimizer, boundary layers, quality |
| Core Relaxation | object-local size-field relaxation from surfaces/edges to the core |
| Manual Size Field | explicit box size field |
| Edge and Corner Refinement | local edge/corner targets and ramps |
| Advanced JSON | complete canonical object-policy payload |
| Quality / History tabs | realized report, quality distributions, raw resources |

For a thin film, `swept_prism` uses first-order prisms with triangular
source faces, a fixed layer distribution and a `pyramid_to_tetrahedra`
transition. Choose one of the layer counts offered by the backend
(`mesh.exact_layer_count`). The `swept_hex` option is disabled.

The {doc}`boundary-layer settings <../../python-api/meshing/fem/ferromagnet/boundary-layers>`
under **Backend Mesh Parameters** describe a 2D Gmsh field. For layers
across a 3D film, use **Thin-Film Sweep Strategy**.

**Apply Object Policy** saves the changes and marks the previous mesh
as out of date. **Build Mesh** applies any pending changes first.

```{image} /_static/images/ui/inspector-fem-mesh-and-airbox.png
:alt: Airbox Mesh Overview inspector displaying FEM readiness badges, topology revision match, carrier part_airbox, and element size targets
:align: center
:width: 100%
```

```{image} /_static/images/ui/viewport-3d-fem-mesh-airbox.png
:alt: 3D Viewport rendering FEM object geometry enclosed by the exterior airbox wireframe
:align: center
:width: 100%
```

## Source-code index

| Repository path | Stable symbol | Responsibility |
|---|---|---|
| `apps/control-room/src/modules/inspector/panels/mesh-details/ObjectMeshSpecPanel.tsx` | `ObjectMeshInspectorSpecPanel` | Object policy read/write and resource invalidation |
| `apps/control-room/src/modules/inspector/inspectors/mesh/MeshRootSpec.tsx` | `MeshRootInspectorSpecPanel` | Study-level FEM default sizing and shared-domain build triggers |
| `apps/control-room/src/modules/inspector/panels/ObjectMeshPolicyPanelModel.ts` | `buildObjectMeshPolicyReplaceRequest` | Canonical replacement payload |
