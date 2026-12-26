---
title: FEM Region Mesh Panel
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-frontend-meshing-region-mesh)=
# FEM Region Mesh Panel

To refine just part of an FEM object, save a region on that object,
select its **Mesh** panel and enable **Override regional FEM mesh
sizing**. Set the maximum and minimum element size, transition distance
and element order. Check **Interface realization** separately. Choose
**Apply** to save or **Revert** to discard the draft. **Apply & Build
Mesh** saves pending edits and starts the shared-domain build.

You can also select a saved box, sphere or cylinder region as the target
of a {doc}`local size rule <local-rules>` on its owner. This lets you
compare sizing changes while keeping the region definition fixed.

In the object frame, rigid geometry transforms move the center and
rotate the cylinder axis. The specified height limits the cylinder even
when the transition is zero. In the world frame the coordinates stay
fixed. For a regional box policy, keep the faces parallel to the world
axes after rotation. A scaled local frame or an oblique regional box
requires a new selection. Check the center and both end planes in
section after editing the geometry.

Build the mesh and check which elements belong to the region. The
transition to a coarser mesh can also refine neighbouring elements,
so inspect the surrounding mesh as well.
Check the {doc}`quality report <quality-and-reports>` to see how far the
refinement extends.

For FDM, this panel shows which grid cells belong to the region. Set
their spacing on the {doc}`study grid <fdm-grid-view>`.

## Source-code index

| Repository path | Stable symbol | Responsibility |
|---|---|---|
| `apps/control-room/src/modules/inspector/inspectors/objects/regions/RegionMeshSpec.tsx` | `ObjectRegionMeshInspectorPanel` | FEM editor and FDM membership-only branch |
