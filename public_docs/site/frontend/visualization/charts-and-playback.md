---
title: Live Charts, Hysteresis, Spectral Plots & Playback
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-frontend-visualization-charts-and-playback)=
# Live Charts, Hysteresis, Spectral Plots & Playback

To follow a running simulation, open the live chart and select
**Magnetization**, **Energy**, **Convergence** or **Custom**. Choose the
horizontal axis and sample window. Pause **Follow** to zoom in while the
simulation continues. A long trace may show fewer points than the original
table. Check the sample window before exporting the visible values to CSV.

```{image} /_static/images/ui/charts-live-time-series.png
:alt: Live Charts view plotting magnetization components and energy time-series with preset selector, window controls, and CSV export
:align: center
:width: 100%
```

## Replay a hysteresis loop

Select a field step on the ascending or descending branch of $M(B)$.
If a snapshot was saved at that step, inspect the magnetization in 2D
or 3D. At the same applied field, the two branches can show different
domain patterns. When the online `HysteresisSupervisor` is enabled, the chart
overlays decision-log markers (`saddle_escaped`, `saddle_not_escaped`,
`rollback_and_shrink`, `minimum_certified`) synchronized with the right-hand
**Hysteresis Supervisor** panel (including non-conservative STT/SOT preflight
advisories) and multi-run **Pinned Compare Matrix** overlays; see
{doc}`/tutorials/control-room-pbc-hysteresis-supervisor` for a 2D-PBC thin-film
walkthrough and {doc}`/tutorials/control-room-pyramid-hysteresis` for a 3D FEM
GPU multi-axis, Voronoi-grain, `NucleationSpot`, and `SlonczewskiSTT`
comparison.

```{image} /_static/images/ui/charts-hysteresis-loop-playback.png
:alt: Hysteresis loop chart linked with snapshot selection for synchronized 2D/3D spatial replay
:align: center
:width: 100%
```

## Choose an analysis

Open a result from **Results**, or use
{doc}`Home → Analyze Studio <../control-room/start-screen>` for saved data.
The available tools depend on the source and the quantities it contains.

| Tool | When to use it |
|---|---|
| **Runs & Sweeps** | Select a run or pin a source for comparison. Check the parameter that changes between runs. |
| **Time & Tables** | Plot a scalar such as mean magnetization or energy against time. |
| **Hysteresis** | Compare branches and revisit a saved field step. |
| **Eigensolve** | Inspect the frequencies of linear modes and any saved mode profiles. This requires an `eigen_spectrum` from the active study or a saved run. |
| **Dispersion** | Follow a mode along a wave-vector path or take a cut through a Fourier map $S(k,f)$. |
| **FMR & Resonance** | Inspect a spectrum, fit peaks or compare the response across a field sweep. |
| **Postprocess** | Choose a time window and transform for a trajectory, or apply a recipe to a folder of runs. |

## Optional analysis panels

Use **+** on the analysis sidebar to show or hide optional panels.
These previews list compatible data and link to the tools that prepare it.

- **Transmission S₂₁(f)** links to **Postprocess** for spectra from two ports.
- **Magnon Optics / Ray Tracing** opens the **2D IFC** view in **Dispersion**
  for contours of constant frequency.
- **Nonlinear STO** links to **Postprocess** for a spectrogram or a vortex
  core trajectory. To solve for a periodic orbit from the model, use the
  {doc}`Python stages </tutorials/eigensolve>`.

## Read a spectrum

For a time trace, check the sampling interval and duration. They set the
Nyquist frequency and frequency spacing. In $S(k,f)$, $k$ is wavevector
and $f$ is frequency. Compare the response with the source spectrum
$H(k,f)$ to see which wavevectors the drive reached.

For a linear eigensolve, start with the frequencies and residuals. You need
a saved mode vector to see the spatial profile. An external trajectory
alone cannot supply the eigenvectors. See {doc}`/tutorials/eigensolve`.

```{image} /_static/images/ui/charts-dispersion-and-fmr-spectrum.png
:alt: Spin-wave dispersion Modal fn(k) view in Analysis showing bv_bulk, de_surface, and pssw_1 branches plotted against path_s in Mrad/m
:align: center
:width: 100%
```

## Compare saved runs

Open the saved results browser to inspect tables and replay recorded
frames. Before comparing curves, check the units, stage and sampling
interval for each run. **Postprocess** can also copy Python code for
working with a trajectory outside Control Room.

```{image} /_static/images/ui/results-saved-navigator-comparison.png
:alt: Results Navigator and Analysis comparison browser showing saved SolutionSet revisions and overlaid spectral/time curves
:align: center
:width: 100%
```

## Source-code index

| Responsibility | Repository path | Stable symbol |
|---|---|---|
| Live time-series module & controls | `apps/control-room/src/modules/live-charts/LiveChartsView.tsx` | `LiveChartsView`, `LiveChartControls` |
| Unified analysis plot container | `apps/control-room/src/modules/analysis-plots/AnalysisPlotsView.tsx` | `AnalysisPlotsView` |
| Dynamic structure factor $S(k,f)$ heatmap | `apps/control-room/src/modules/analysis-plots/DynamicStructureFactorView.tsx` | `DynamicStructureFactorView` |
| Gamma FFT trace & peak table view | `apps/control-room/src/modules/analysis-plots/SpinWaveGammaView.tsx` | `SpinWaveGammaView` |
| ECharts lifecycle & SVG/PNG surface | `apps/control-room/src/modules/analysis-plots/components/EChartsSurface.tsx` | `EChartsSurface` |
| Saved SolutionSet browser & playback | `apps/control-room/src/modules/results-navigator/SavedResultsBrowser.tsx` | `SavedResultsBrowser` |
| Spectrum and mode fields | `apps/control-room/src/modules/analysis-eigensolve/eigensolveAnalysisPlugin.tsx` | `eigensolveAnalysisPlugin` |
| Trajectory analysis | `apps/control-room/src/modules/analysis-postprocess/postprocessAnalysisPlugin.tsx` | `postprocessAnalysisPlugin` |
| Saved runs and trajectories | `apps/control-room/src/modules/start/OpenSavedRunForm.tsx` | `OpenSavedRunForm` |
| Optional panels | `apps/control-room/src/modules/analysis-postprocess/optionalPluginsCatalog.ts` | `OPTIONAL_ANALYZE_MANIFESTS` |
