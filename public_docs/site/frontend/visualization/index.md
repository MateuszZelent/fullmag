---
title: Frontend Visualization
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-frontend-visualization-root)=
# Frontend Visualization

Choose a view according to the question you want to answer.

- **3D View** shows the shape, mesh and field directions. A surface can hide
  inverted elements or missing regions. Check the
  {doc}`mesh report <../meshing/quality-and-reports>` before solving.
- **Field Map** shows a section through the sample. Use it to compare
  layers, read the field at a point or measure a line profile.
- **Charts** track energy and magnetization as the calculation runs.
  **Analyze Studio** opens saved tables, spectra and trajectories. The available
  views depend on which data the study saved.

```{image} /_static/images/ui/viewport-3d-interactive.png
:alt: Control Room 3D WebGL Viewport showing geometry, vector glyphs, dimension frame, and colorbars
:align: center
:width: 100%
```

```{image} /_static/images/ui/planar-2d-field-map-overview.png
:alt: 2D Planar Field Map showing slice plane controls and synchronized vector/scalar overlays
:align: center
:width: 100%
```

```{image} /_static/images/ui/charts-live-time-series.png
:alt: Live Charts view plotting real-time magnetization and energy traces
:align: center
:width: 100%
```

```{toctree}
:maxdepth: 1

viewport-3d-and-studio
planar-2d-and-monitors
charts-and-playback
```
