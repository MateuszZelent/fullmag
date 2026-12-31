---
title: Control Room capability register
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-frontend-capability-register)=
# Control Room capabilities

This page lists the workflows you can edit in Control Room and those that
require Python. Some results are visible in the browser even when their
settings can only be authored in Python.

| Status | Meaning |
|---|---|
| `implemented` | The Control Room provides an editor or results view for the listed workflow. |
| `partial` | The editor covers part of the Python API. The table notes the main limits. |
| `inspection-only` | The Control Room displays data but does not edit it. |
| `Python-only` | Use the Python API to author this feature. |

## Workspace and model authoring

| Area | Where to find it | Status and limits | Main source |
|---|---|---|---|
| Start screen, templates, imports and recent work | **Home** | `implemented`. FullMag archives, self-contained Python scripts, STL and a subset of MuMax3 are supported. Opening a local script depends on the desktop script host. | `StartScreen`, `LaunchTiles` |
| MicroLab | **Home → Settings → Integrations**, then **MicroLab** | `implemented`. Sign in, manage a saved login on a trusted local host, and view sessions and tasks. Queuing jobs requires a verified FullMag release. | `MicroLabAccountSettings`, `MicroLabSection` |
| Workspace navigation | Top bar, ribbon, Explorer and Command Search (`Ctrl+Shift+P`) | `implemented`. The `Definitions` and `Automation` ribbon tabs remain hidden. | `AppMenuBar`, `RibbonModule`, `EXPLORER_TABS` |
| Geometry | **Model → Objects → Geometry** | `implemented`. Create primitives, import STL, combine shapes, make arrays, and edit placement. Rotate and Scale ribbon buttons are disabled. | `GeometryObjectInspectorPanel`, `GeometryStackEditor` |
| Materials and physics modules | Object **Material** and **Physics** inspectors; Material Library | `partial`. Common magnetic, elastic, magnetoelastic, finite-strain and piezoelectric settings have editors. Callable spatial fields remain Python-only. | `ObjectMaterialInspectorPanel`, `ElasticityModuleCard`, `PiezoelectricModuleCard` |
| Regions | **Model → Objects → Regions** | `partial`. Region shapes and material, mesh and texture overrides are available. | `RegionsCollectionInspectorPanel`, `ObjectRegionOverviewInspectorPanel` |
| Initial magnetization | Object or region **Magnetic Texture** inspector | `implemented` for built-in presets, transforms, and OVF/NPZ imports. Custom callable textures remain Python-only. | `MagneticTextureInspectorPanel`, `MAGNETIZATION_TEXTURE_PRESETS` |
| Magnetic interactions and couplings | Object **Physics**, **Couplings**, and **Field Drives** | `partial`. Editors are gated by active solver capabilities. | `ObjectPhysicsInspectorPanel`, `FieldDriveInspectorPanel`, `CouplingInspectorPanel` |
| Antennas and transport | Object **Antennas**, **Transport**, **Spin**, and **Interfaces** | `implemented` for the editors shown in the workspace. | `AntennaOverviewInspectorSpecPanel`, `CurrentTransportInspectorPanel`, `SpinTorqueInspectorPanel` |
| Mechanics, acoustics and electric boundary conditions | **Model → Physics** or **Physics → Mechanics & Acoustics** | `implemented` for uniform loads, mechanical boundary conditions, acoustic drives, electric boundary conditions and compliant interfaces. | `MechanicalLoadsSection`, `MechanicalBoundaryConditionsInspectorPanel`, `AcousticDrivesInspectorPanel`, `ElectricBoundaryConditionsInspectorPanel` |
| FEM mesh | **Model → Mesh**, object or region **Mesh**, and **Airbox** | `implemented` for the exposed policies and build actions. `swept_hex` is disabled. | `MeshRootInspectorSpecPanel`, `ObjectMeshInspectorSpecPanel`, `AirboxMeshParametersInspectorSpecPanel` |
| FDM grid | **Model → Mesh** | `implemented` for grid sizing, build, and read-only cell and layer inspection. | `MeshRootInspectorSpecPanel`, `FdmGridInspectorSpecPanel` |
| Study and stages | **Study**, **Execution**, **Stages**, and **Recovery** | `partial`. Run and Relax include mechanical solver settings. Linear eigenmodes and frequency response include equilibrium displacement and mechanical damping. Common hysteresis settings are editable. Custom Python stage closures are read-only. | `StudyRootInspectorPanel`, `StudyStageDraftEditor` |

## Results and visualization

| Area | Where to find it | Status and limits | Main source |
|---|---|---|---|
| Analyze Studio | **Home → Analyze Studio** | `implemented` for saved runs, folders and trajectories. Available tools depend on the data. | `OpenSavedRunForm` |
| Optional analysis panels | **Analyze → +** | `partial`. Previews for transmission, magnon optics and nonlinear oscillators link to the relevant analysis tools. | `OPTIONAL_ANALYZE_MANIFESTS` |
| Linear eigensolve | **Analyze → Eigensolve**, opened from an eigenmode result | `implemented` for published spectra and mode fields. Select modes, filter by wavevector, compare fields, and inspect overlap and stiffness diagnostics. This view does not run the solver. | `eigensolveAnalysisPlugin`, `EigenmodeSpectrumCard`, `OverlapMatrixCard` |
| Dispersion, FMR and time-series analysis | **Analyze → Dispersion**, **FMR & Resonance**, **Hysteresis**, and charts | `implemented` for plots of time traces, Fourier-derived $S(k,f)$, modal dispersion and driven response results. | `dispersionAnalysisPlugin`, `AnalysisPlotsView`, `FmrResponseSweepInspectorPanel` |
| 3D viewport | **3D View** and **Results** ribbon tabs | `implemented`. Shows fields, geometry, meshes, mode overlays, clipping, and PNG export. Rendering does not certify mesh quality. | `Viewport3DModule`, `ObjectVisualizationController` |
| 2D Field Map | **Planar Monitors** and **Field Map** | `implemented` for slices, layers, profiles, measurements, and PNG/CSV export. | `FieldMapModule`, `PlanarMonitorTemplatePanel` |
| Saved results | **Explorer → Results** | `inspection-only` for saved fields, tables, playback, and comparisons. | `SavedResultsBrowser`, `MaterializedDatasetTemplateInspectorPanel` |
| Runtime and diagnostics | **Runtime**, **Jobs**, **Diagnostics**, and Footer | `inspection-only` for execution, provenance, logs, preparation blockers, and errors. | `RuntimeResourceInspectorPanel`, `RunProgressPanel`, `ProblemsPanel` |

## Python-only features

| Feature | Current Control Room support |
|---|---|
| Nonlinear orbits, Floquet stability and dispersive eigenproblems | No dedicated stage editor. Use the Python API. |
| Two-way editing of a Python script in Control Room | Not available. **File → Save canonical copy as…** exports an editable script, and `fm.connect()` connects a live Python session. |
| Callable spatial material fields, callable textures, and custom stage closures | No authoring editor. Python-authored stage closures appear as read-only summaries. |
| Standalone `fm.Problem` or raw `ProblemIR` editing | Not available. Control Room edits session-backed studies. |
| `swept_hex` mesh strategy | Disabled in the current mesh editor. |

For details, see the {doc}`inspector guides </frontend/inspectors/index>`,
{doc}`study authoring </frontend/inspectors/studies-and-stages>`, and the
{doc}`eigensolve tutorial </tutorials/eigensolve>`.

## Source-code index

| Responsibility | Repository path | Stable symbol |
|---|---|---|
| Start screen | `apps/control-room/src/modules/start/StartScreen.tsx` | `StartScreen` |
| Explorer tabs | `apps/control-room/src/modules/explorer/explorerTabs.ts` | `EXPLORER_TABS` |
| Inspector routing | `apps/control-room/src/modules/inspector/inspectorRouteCatalog.tsx` | `resolveInspectorRoute` |
| Study stage editing | `apps/control-room/src/modules/inspector/panels/StudyStageDraftEditor.tsx` | `StudyStageDraftEditor` |
| Eigensolve results | `apps/control-room/src/modules/analysis-eigensolve/eigensolveAnalysisPlugin.tsx` | `eigensolveAnalysisPlugin` |
| Dispersion analysis | `apps/control-room/src/modules/analysis-dispersion/dispersionAnalysisPlugin.tsx` | `dispersionAnalysisPlugin` |
| 3D viewport | `apps/control-room/src/modules/viewport-3d/Viewport3DModule.tsx` | `Viewport3DModule` |
| 2D field map | `apps/control-room/src/modules/field-map/FieldMapModule.tsx` | `FieldMapModule` |
