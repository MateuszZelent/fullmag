---
title: 3D WebGL Viewport, Projections & Studio Rendering
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-frontend-visualization-viewport-3d-and-studio)=
# 3D WebGL Viewport, Projections & Studio Rendering

Select an object, the airbox or the whole scene. Use **View** for display
settings and **Results** to choose a field. In the 3D view, rotate the
sample to check the shape, or clip it to see inside.

```{image} /_static/images/ui/viewport-3d-interactive.png
:alt: Interactive 3D WebGL Viewport displaying vector glyphs, HSL surface field colors, dimension cage, and scalar colorbars
:align: center
:width: 100%
```

When an airbox makes the sample look small, select the object in the model
tree and click **Fit view to selection** in the Inspector. This centres the
camera on the selected bounds in perspective or orthographic view. Use
**Fit view** on the 3D toolbar to return to the whole scene. The Inspector
also fits the whole scene if the selection has no usable bounds. These
camera actions leave the mesh and the physical model unchanged.

## Inspect the mesh

For FDM, check the active cells and region boundaries. For FEM, **Wireframe
mesh** defaults to **Surface mesh**. Select **Full volume mesh** to see
interior edges. While the camera moves, the viewport may show a simpler
surface. The selected detail returns when the camera stops.

Show the airbox and periodic pairs to check where the outer boundary
falls. Check the {doc}`mesh report <../meshing/quality-and-reports>` for
element quality and topology.

```{image} /_static/images/ui/viewport-3d-fem-mesh-airbox.png
:alt: 3D WebGL Viewport rendering FEM object geometry enclosed by the exterior airbox wireframe
:align: center
:width: 100%
```

## Choose a quantity

- Use **HSL orientation** to encode vector direction by colour. Choose
  **X**, **Y**, **Z** or magnitude to read a scalar value against the colour scale.
- Select an available magnetic, magnetoelastic or mechanical field for the
  object. Use the same colour limits when comparing two results.
- Change the arrow density to reveal a texture. Clip along **XY**, **XZ**
  or **YZ** to inspect the field inside the sample.

```{image} /_static/images/ui/viewport-3d-surface-projections-clipping.png
:alt: 3D Viewport displaying FEM airbox geometry intersected by an active cross-section cut plane and sample markers
:align: center
:width: 100%
```

For an eigenmode, select a saved profile in **Analyze → Eigensolve**.
The magnitude shows nodes and antinodes. Rotate the phase to compare how
different parts of the sample move. See the
{doc}`mode controls <../inspectors/analysis-and-frequency-domain>`.

```{image} /_static/images/ui/viewport-3d-eigenmode-spatial-profile.png
:alt: 3D Viewport rendering spatial eigenmode amplitude/phase profile overlay
:align: center
:width: 100%
```

## Export a figure

In **View settings**, use **Scientific** lighting to keep field colours
independent of scene lighting. **Presentation** lighting adds shading to
show surface shape. Choose a lower quality profile if navigation is slow.

PNG export supports 1×, 2× and 4× scale. The image must fit within 8,192
pixels per side and 16 million pixels in total. The GPU can impose a
smaller limit. Reduce the scale if the export exceeds either limit.

```{image} /_static/images/ui/viewport-3d-studio-rendering.png
:alt: 3D Viewport in Presentation Studio HDRI rendering mode displaying a skyrmion disk on the nm coordinate grid, orientation cube, View settings HUD, and HSL color legend
:align: center
:width: 100%
```

## Source-code index

| Responsibility | Repository path | Stable symbol |
|---|---|---|
| 3D viewport module & layer orchestration | `apps/control-room/src/modules/viewport-3d/Viewport3DModule.tsx` | `Viewport3DModule` |
| Custom R3F canvas lifecycle & loss guard | `apps/control-room/src/modules/viewport-3d/Viewport3DCanvas.tsx` | `Viewport3DCanvas` |
| Quality profiles & MSAA/DPR mapping | `apps/control-room/src/modules/viewport-3d/viewport3dVisualProfile.ts` | `getViewport3DVisualProfile` |
| Synthesized studio HDRI & shadow/AO tiers | `apps/control-room/src/modules/viewport-3d/viewport3dPresentation.ts` | `createViewport3DStudioHdri` |
| PMREM studio environment loader | `apps/control-room/src/modules/viewport-3d/layers/Viewport3DStudioEnvironment.tsx` | `Viewport3DStudioEnvironment` |
| 3D View Settings modal dialog | `apps/control-room/src/modules/viewport-3d/components/Viewport3DSettingsDialog.tsx` | `Viewport3DSettingsDialog` |
| Role-aware quantity filtering & defaults | `apps/control-room/src/kernel/visualization/ObjectVisualizationController.ts` | `resolveObjectVisualizationQuantityCatalog` |
| Physics-group quantity taxonomy | `apps/control-room/src/kernel/api/quantityIds.ts` | `classifyQuantityPhysicsGroup`, `resolveDefaultQuantityForObjectRole` |
| Super-sampled transparent/view PNG capture | `apps/control-room/src/modules/viewport-3d/viewport3dImageExport.ts` | `captureViewport3DImage` |
