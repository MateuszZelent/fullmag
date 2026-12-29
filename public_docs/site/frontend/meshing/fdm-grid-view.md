---
title: FDM Grid Inspector
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-frontend-meshing-fdm-grid-view)=
# FDM Grid Inspector

In **Discretization & Mesh**, choose **Single 3D grid** or
**Multilayer Z-slices**. Set **Cell size Δ** in metres or enter the
number of cells along each axis under **Cell count N**.

Check the magnetic exchange length $l_{\mathrm{ex}}$, which compares
exchange and magnetostatic energy scales. If the largest cell dimension
exceeds it, the Inspector warns you. The quick fix
targets $\Delta x,\Delta y \le 0.8\,l_{\mathrm{ex}}$. Check the thickness
resolution separately. The optional **7-smooth FFT snap** adjusts
$N_x$ and $N_y$ for the demagnetizing-field FFT. A 7-smooth count factors into powers of 2, 3, 5 and 7.

Choose **Save & Build Grid**. If a grid already exists, confirm the
rebuild. Then select the grid, a layer or a cell to inspect the origin,
spacing, active mask, object and region membership, and grid fingerprint.
Return to **Discretization & Mesh** to change the spacing.

```{image} /_static/images/ui/viewport-3d-interactive.png
:alt: 3D Viewport rendering FDM structured grid cells, vector glyphs, and coordinate frame
:align: center
:width: 100%
```

## Source-code index

| Repository path | Stable symbol | Responsibility |
|---|---|---|
| `apps/control-room/src/modules/inspector/inspectors/mesh/MeshRootSpec.tsx` | `MeshRootInspectorSpecPanel` | Interactive FDM grid sizing, $l_{\mathrm{ex}}$ guard, 7-smooth FFT snap, and `grid.build-fdm` |
| `apps/control-room/src/modules/inspector/inspectors/mesh/fdm/FdmGridSpec.tsx` | `FdmGridInspectorSpecPanel` | Read-only realized structured-grid inspector |
| `apps/control-room/src/modules/inspector/inspectors/mesh/fdm/FdmGridLayerSpec.tsx` | `FdmGridLayerInspectorSpecPanel` | Read-only multilayer FDM grid-layer inspector |
| `apps/control-room/src/modules/inspector/inspectors/mesh/fdm/FdmCellSpec.tsx` | `FdmCellInspectorSpecPanel` | Read-only single FDM cell inspection |
| `apps/control-room/src/modules/inspector/panels/fdmMeshInspectorModel.ts` | `resolveFdmObjectMeshInspectorModel` | Grid identity and participation semantics |
