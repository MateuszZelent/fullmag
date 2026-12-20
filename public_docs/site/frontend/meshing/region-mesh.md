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
select its **Mesh** panel and enable the local override. Set the maximum
and minimum element size, transition distance and element order.
Choose **Apply** to save or **Revert** to discard the draft.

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
