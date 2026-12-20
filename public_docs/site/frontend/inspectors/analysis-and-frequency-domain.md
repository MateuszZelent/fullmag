---
title: Planar Monitors, Dispersion & Frequency-Domain Inspectors
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-frontend-inspectors-analysis-and-frequency-domain)=
# Planar Monitors, Dispersion & Frequency-Domain Inspectors

A planar monitor defines where to sample a field. Select a saved result
to explore the data collected by a study. Changing the plot or the phase
of a mode leaves the stored result unchanged.

```{image} /_static/images/ui/inspector-planar-monitor-and-frequency.png
:alt: Planar Monitor inspector configuring Mid-Plane RF Monitor (planar_mon_core), 3D and 2D view toggle, nm length unit, and Domain target kind
:align: center
:width: 100%
```

## Place a monitor

1. Choose **View → Monitor**. Pick a face or move the plane in the 3D view.
2. Set its centre, normal, extent and sampling grid. Check that the plane
   intersects the region you want to measure.
3. Apply the draft. Select the monitor again to change its sampling or
   choose layers for the {doc}`2D field map <../visualization/planar-2d-and-monitors>`.

## Inspect an eigenmode

In **Results**, open the eigenmode spectrum in **Analyze → Eigensolve**.
For a path through reciprocal space, select a wave vector first. Select a
mode to inspect the available fields in 2D or 3D. You can also compare two
modes and inspect overlap and stiffness diagnostics when available.

**Analyze → Dispersion** shows how frequency varies with wave vector. A
modal plot follows calculated branches. A Fourier map $S(k,f)$ shows the
response at wavevector $k$ and frequency $f$ in a time-domain run. Its
visible peaks also depend on how the source excites the sample.

```{image} /_static/images/ui/charts-dispersion-and-fmr-spectrum.png
:alt: Spin-wave dispersion Modal fn(k) plot showing bv_bulk, de_surface, and pssw_1 branches versus path_s in Mrad/m
:align: center
:width: 100%
```

## Inspect a driven resonance

Open the FMR sweep and select a frequency or peak. Read the amplitude,
phase, absorbed power density and linewidth where available. To see which
part of the magnet responds, open the field for that frequency.

## View a complex field

Choose **Chart**, **3D field** or **Chart + 3D**. Magnitude shows where
the mode is strongest. Switch to a real or imaginary component to see its
sign. Use the phase slider or playback to follow one cycle from $0$ to
$2\pi$. The playback speed controls the animation.

```{image} /_static/images/ui/viewport-3d-eigenmode-spatial-profile.png
:alt: 3D spatial eigenmode profile rendered in the viewport via ModeVisualizationInspectorPanel
:align: center
:width: 100%
```

To calculate modes, follow the {doc}`/tutorials/eigensolve` tutorial.
Use Python for finite-amplitude orbits, Floquet stability and dispersive
eigenproblems. These stages have no dedicated Control Room editors.

## Source-code index

| Responsibility | Repository path | Stable symbol |
|---|---|---|
| Planar monitor draft creation | `apps/control-room/src/modules/inspector/inspectors/definitions/PlanarMonitorDraftSpec.tsx` | `PlanarMonitorDraftTemplatePanel` |
| Committed monitor editor | `apps/control-room/src/modules/inspector/inspectors/definitions/PlanarMonitorSpec.tsx` | `PlanarMonitorTemplatePanel` |
| Eigenmode dispersion summary inspector | `apps/control-room/src/modules/inspector/panels/frequency-domain/EigenDispersionInspectorPanel.tsx` | `EigenDispersionInspectorPanel` |
| FMR frequency sweep inspector | `apps/control-room/src/modules/inspector/panels/frequency-domain/FmrResponseSweepInspectorPanel.tsx` | `FmrResponseSweepInspectorPanel` |
| FMR resonance peak inspector | `apps/control-room/src/modules/inspector/panels/frequency-domain/FmrPeakInspector.tsx` | `FmrPeakInspector` |
| 3D eigenmode & response phase controls | `apps/control-room/src/modules/inspector/panels/ModeVisualizationInspectorPanel.tsx` | `ModeVisualizationInspectorPanel` |
| Materialized datasets & field inspection | `apps/control-room/src/modules/inspector/inspectors/results/playback/MaterializedDatasetAndFieldSpecs.tsx` | `MaterializedDatasetTemplateInspectorPanel`, `FieldQuantityTemplateInspectorPanel` |
| Saved results browser & playback | `apps/control-room/src/modules/results-navigator/SavedResultsBrowser.tsx` | `SavedResultsBrowser` |
