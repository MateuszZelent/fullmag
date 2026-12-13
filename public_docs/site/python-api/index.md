---
title: Python API
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-python-api-root)=
# Python API

Start with `import fullmag as fm`. In a script, create a study with
`fm.study(...)`, define the model and add stages in the order you want
them to run. Use SI units unless the parameter name specifies another
unit. For an interactive session, connect to a running instance with
`fm.connect()`.

| Task | Start here |
|---|---|
| Write your first script | {doc}`FDM film <../getting-started/first-fdm-simulation>` or {doc}`FEM film <../getting-started/first-fem-simulation>` |
| Define a sample | {doc}`geometry/index`, {doc}`materials/index` and {doc}`magnets-and-textures/index` |
| Set a grid, mesh or boundary | {doc}`meshing/index` and {doc}`boundary-conditions/index` |
| Relax, evolve in time or sweep a field | {doc}`studies/index` and {doc}`dynamics/index` |
| Find resonances or follow a nonlinear orbit | {doc}`Choose a spectral calculation <../tutorials/eigensolve>` |
| Inspect fields or compare spectra | {doc}`outputs/index` and {doc}`runtime/results` |
| Work in a notebook | {doc}`../getting-started/interactive-python` |

See the {doc}`Control Room feature list <../frontend/capability-register>`
to find the equivalent settings in the browser.

```{image} /_static/images/ui/control-room-workspace-overview.png
:alt: FullMag Control Room workspace with Ribbon, Model Explorer, interactive 3D Viewport, Semantic Inspector, and status bar
:align: center
:width: 100%
```

## Python modules

| Module | Use it to | Reference |
|---|---|---|
| `fullmag.shapes` | Build and transform shapes, waveguides and arrays. | {doc}`geometry/index` |
| `fullmag.fields` | Spatial material parameter field factories (`constant`, `linear`, `radial`, `sampled`, `function`) | {doc}`materials/spatial-parameter-fields` |
| `fullmag.init` | Initial magnetization value classes, preset texture evaluators, and field-state I/O (`load_magnetization`, `save_magnetization`, `load_field_state`, `save_field_state`, `FieldState`) | {doc}`magnets-and-textures/index`, {doc}`runtime/artifacts` |
| `fullmag.couplings` | Inter-object, inter-region, and surface coupling endpoints and registries | {doc}`interactions/inter-region-couplings` |
| `fullmag.antennas` | Ready-to-use wavevector/spatial excitation builders (`gaussian_k_source`, `delayed_sine`, `READY_ANTENNAS`) | {doc}`current-and-excitations/index` |
| `fullmag.units` | SI scaling constants (`nm`, `um`, `mm`, `ps`, `ns`, `MHz`, `GHz`, `mT`, `T`) | {doc}`problem/index` |
| `fullmag.live` | Interactive live-session attachment, transactions, streaming reads, parameter sweeps, and notebook monitors (`fm.connect()`, `fm.sweep()`, `fullmag.live.jupyter.monitor`) | {doc}`runtime/live-session` |
| `fullmag.client` | Typed HTTP/WebSocket API client, binary FMVP/FMTB decoders, and revision-conflict exceptions | {doc}`runtime/live-session` |
| `fullmag.analysis` | Post-processing utilities for state comparison, vortex-core tracking, FFT spectra, Lorentzian linewidth fits, and FEM-to-Cartesian restriction | {doc}`outputs/index` |
| `fullmag.export3d` | 3D visualization exporters (`export_glb`, `export_gltf`, `export_pvd`, `export_grid_3d`, `export_mesh_3d`, `export_mode_animation_3d`) | {doc}`outputs/index` |

## Solver settings

- **FDM.** `FdmPrecisionPolicy` selects double precision or single-precision
  storage with FP64 reductions. `FDMDemag` controls the FFT backend and the
  common cell size for a multilayer calculation.
- **FEM.** `study.fem_demag_solver(...)` accepts a GPU strategy of `"auto"`,
  `"cg_amg"` or `"cudss"`. `study.fem_bb_preconditioner(...)` selects the
  preconditioner for relaxation. For a driven response, see
  {doc}`studies/frequency-response`.
- **Changing device.** Use `study.stages.change_device(...)` between stages.
  Check {doc}`../validation/qualification-status` for the combinations
  tested on each device and {ref}`numerical-methods-performance` for timings.

## Export a live study

After editing a model in a notebook, use `fm.export_script()` to get a
Python script. In Control Room, choose **File → Save canonical copy as…**.
Review the exported stages and their initial states before rerunning it.

```{image} /_static/images/ui/ribbon-tabs-automation-python.png
:alt: Control Room File menu showing Save canonical copy as... for canonical Python script export alongside the Workspace ribbon and Model Explorer
:align: center
:width: 100%
```

```{toctree}
:maxdepth: 4

problem/index
geometry/index
materials/index
magnets-and-textures/index
interactions/index
current-and-excitations/index
boundary-conditions/index
meshing/index
discretization/index
dynamics/index
studies/index
outputs/index
runtime/index
```
