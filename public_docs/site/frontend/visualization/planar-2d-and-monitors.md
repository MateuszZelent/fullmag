---
title: 2D Planar Field Map, Layers & Section Tools
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-frontend-visualization-planar-2d-and-monitors)=
# 2D Planar Field Map, Layers & Section Tools

Open **Field Map** and select a planar monitor or an **XY**, **XZ** or
**YZ** slice. Pick the quantity, component and position of the cut.
To reuse a plane across views, {doc}`create a monitor <../inspectors/analysis-and-frequency-domain>`.

```{image} /_static/images/ui/planar-2d-field-map-overview.png
:alt: 2D Planar Field Map showing slice plane controls, toolbar, vector field overlay, color legend, and live coordinate readout
:align: center
:width: 100%
```

## Inspect a point or line

| Tool | Use |
|---|---|
| **Navigate**, **Zoom to box**, **Fit view** | Move around the slice, zoom into a region or return to the whole sample. |
| **Crop** | Limit the visible part of the slice. |
| **Inspect node** | Read the coordinates, field value and units at a sample point. |
| **Line profile** | Draw a cut and drag its ends to plot a quantity against distance. |
| **Measure** | Read the distance between two points. |

**Vectors** and **Field lines** show direction in the plane. **Contours**
connect points with the same scalar value. Turn on **Sample points** or
**Mesh** to see how densely the field was sampled.

```{image} /_static/images/ui/planar-2d-streamlines-and-contours.png
:alt: 2D Planar Field Map with magnetic streamlines, scalar contours, and HSL direction legend enabled
:align: center
:width: 100%
```

```{image} /_static/images/ui/planar-2d-line-profile-and-measure.png
:alt: 2D Planar Field Map displaying interactive Line Profile graph and point-to-point distance measurement
:align: center
:width: 100%
```

## Compare slices and snapshots

Enable **Slice panels** to compare cuts at different depths. In the
Inspector, change the layer order to keep the features of interest
visible. For a hysteresis run, use the snapshot controls to step through
the saved fields and check the bias field for each frame.

```{image} /_static/images/ui/planar-2d-multislice-and-layers.png
:alt: 2D Planar Field Map showing tiled multislice grid panels and ordered multi-layer overlay list
:align: center
:width: 100%
```

Choose **Export PNG** for an image or **Export data (CSV)** for the values
on the selected slice. Record the slice position and units when comparing
the CSV with another cut.

## Source-code index

| Responsibility | Repository path | Stable symbol |
|---|---|---|
| 2D planar field map module & data plan | `apps/control-room/src/modules/field-map/FieldMapModule.tsx` | `FieldMapModule` |
| Section, tool, navigation & mask toolbar | `apps/control-room/src/modules/field-map/components/PlanarToolbar.tsx` | `PlanarToolbar` |
| Multi-layer stack & keyboard reordering | `apps/control-room/src/modules/inspector/visualization/PlanarFieldLayerList.tsx` | `PlanarFieldLayerList` |
| Multi-slice panel layout | `apps/control-room/src/modules/field-map/components/PlanarMultisliceGrid.tsx` | `PlanarMultisliceGrid` |
| Hysteresis snapshot stepper & replay | `apps/control-room/src/modules/field-map/components/PlanarSnapshotNavigator.tsx` | `PlanarSnapshotNavigator` |
| Scalar & HSL direction legends | `apps/control-room/src/modules/field-map/components/PlanarColorLegend.tsx` | `PlanarColorLegend` |
| Line-profile chart & CSV export | `apps/control-room/src/modules/field-map/components/PlanarProfileChart.tsx` | `PlanarProfileChart` |
