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

For a defect smaller than the object, open **Refinement & Fields → Local
size rules**. Follow {doc}`local-rules` to place a zone in 3D or
{doc}`woodpile` to select repeating crossings.

## Mesh settings

| UI group | Main keys |
|---|---|
| Policy ownership & presets | `calibrate_for`, `size_preset`, `size_factor` |
| Element size parameters | `maximum_element_size`, `minimum_element_size`, growth, curvature, narrow regions, `order`, `source` |
| Thin-film sweep strategy | `mesh_strategy`, layer count, source/destination selectors, topology, transition |
| Interface & transition refinement | interface size/thickness, transition distance and growth |
| Backend Gmsh & boundary-layer parameters | Gmsh algorithms, smoothing, optimizer, boundary layers, quality |
| Object Core Relaxation | object-local size-field relaxation from surfaces/edges to the core |
| Local size rules | named targets, sizes, transitions and per-crossing exceptions in `size_fields` |
| Manual Box Size Field | coordinates and inside/outside sizing of a manual Box |
| Edge & Corner Refinement | local edge/corner targets and ramps |
| Advanced policy JSON | complete canonical object-policy payload |
| Quality / History tabs | realized report, quality distributions, raw resources |

For a thin film, `swept_prism` uses first-order prisms with triangular
source faces, a fixed layer distribution and a `pyramid_to_tetrahedra`
transition. Choose one of the layer counts offered by the backend
(`mesh.exact_layer_count`). The `swept_hex` option is disabled.

The {doc}`boundary-layer settings <../../python-api/meshing/fem/ferromagnet/boundary-layers>`
under **Backend Gmsh & boundary-layer parameters** describe a 2D Gmsh field. For layers
across a 3D film, use **Thin-film sweep strategy**.

**Apply** saves the object policy. Under **Policy & Strategy**, choose
**Apply & Build Domain from Selection** to save pending changes and
rebuild the shared FEM mesh. See {doc}`build-lifecycle` for the scope of
the build and how to handle a revision conflict.

**Saved size fields** counts entries in the saved policy, including
disabled entries. The build summary counts the fields and hits reported
for this owner in the published generation. A single rule for two layers
of three rods can give nine hits. Excluding one crossing can leave eight
applied hits. If the report is unavailable or stale, rebuild and check
{doc}`quality-and-reports` before using the counts.

## Check an imported STL

Verify **STL scale** in nm per source unit before choosing a local size.
After building a closed volume, compare its extents, closed shells,
cavities and enclosed material volume with the intended object. A single
closed boundary defines a solid. The surface alone cannot establish
coating thickness. A surface-only preview needs a closed volume before
FEM meshing.

Imported triangles lack the rod and crossing IDs of a parametric
Woodpile. Use a manual box, sphere or point. A finer volume mesh cannot
recover a missing feature in the source surface.

## Source-code index

| Repository path | Stable symbol | Responsibility |
|---|---|---|
| `apps/control-room/src/modules/inspector/panels/mesh-details/ObjectMeshSpecPanel.tsx` | `ObjectMeshInspectorSpecPanel` | Object policy read/write and resource invalidation |
| `apps/control-room/src/modules/inspector/inspectors/mesh/MeshRootSpec.tsx` | `MeshRootInspectorSpecPanel` | Study-level FEM default sizing and shared-domain build triggers |
| `apps/control-room/src/modules/inspector/panels/ObjectMeshPolicyPanelModel.ts` | `buildObjectMeshPolicyReplaceRequest` | Canonical replacement payload |
| `apps/control-room/src/modules/inspector/panels/mesh-details/ImportedStlSummary.tsx` | `ImportedStlSummary` | Source scale, shells and enclosed volume |
