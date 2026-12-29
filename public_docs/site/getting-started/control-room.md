---
title: Control Room User Guide
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-getting-started-control-room)=
# Control Room User Guide

Open the address printed by the {doc}`launcher <installation>`. On **Home**,
start a new FDM or FEM simulation, choose **From template**, or open a
running session under **Active simulations**. This is also where you can
find a study you control from {doc}`interactive-python`.

To work with a saved run, choose **Analyze Studio**. The
{doc}`start screen guide <../frontend/control-room/start-screen>` covers
file imports, remote backends and the optional MicroLab account.

```{figure} /_static/images/ui/start-screen-hub-overview.png
:alt: FullMag Control Room Start Screen Workspace Hub
:class: fm-ui-figure
:width: 100%

Choose a template to explore a model with geometry and material parameters already in place.
```

## Set up the model

Use the ribbon to add objects. Select an object in **Model** on the left
to edit it in the **Inspector** on the right. Press `Ctrl+Shift+P` to
search for a command by name.

```{figure} /_static/images/ui/control-room-workspace-overview.png
:alt: FullMag Control Room Workspace Overview in Catppuccin Mocha Dark Theme
:class: fm-ui-figure
:width: 100%

Select a body in the tree to see its properties alongside the 3D view.
```

1. In **Geometry**, create a body or import a surface. Check dimensions
   and placement before adding more objects.
2. Assign a material and initial magnetization. In **Physics**, check the
   interactions and applied field. Some options depend on the solver.
3. For staged edits, choose **Apply** to commit the draft or **Revert** to
   discard it. Changing the camera or theme leaves the model unchanged.
4. Set the FDM cell size or build the FEM mesh. Inspect thin layers, holes
   and interfaces before starting the calculation.

For a complete example, follow the {doc}`FDM <../tutorials/control-room-fdm-relaxation>`
or {doc}`FEM <../tutorials/control-room-fem-relaxation>` relaxation guide.

## Run or repeat a stage

Open **Study** and select a stage. Check its initial state, stopping rule
and output interval. Choose **Compute** to run a prepared study. To repeat
a stage, check whether it should start from the original texture or an
earlier compatible solution. A different initial state can lead to a
different local minimum.

```{figure} /_static/images/ui/inspector-study-stages-and-rerun.png
:alt: Control Room Study Stage Inspector with Initial Magnetization and Re-Run Controls
:class: fm-ui-figure
:width: 380px

The stage inspector lets you check the starting state before running again.
```

Use **Jobs** to follow a calculation and **Live charts** to watch the
averages. A completed job can still have stopped at its step limit. Check
the stage's stopping reason and the status bar's device and mesh status.
If it stopped unexpectedly, check **Errors** and **Diagnostics**.

## Inspect the results

| Task | Where to look |
|---|---|
| Examine a local feature | Rotate the 3D view or cut an XY, XZ or YZ section in **Planar 2D**. |
| Check relaxation | Follow the energy and torque. Compare the final value with the requested tolerance. |
| Inspect a resonance | Open the spectrum in **Analyze → Eigensolve** and select a mode to view its saved profile. |
| Reuse the model in Python | Choose **File → Save canonical copy as…** and check the exported study. |

```{figure} /_static/images/ui/charts-dispersion-and-fmr-spectrum.png
:alt: Control Room Spin-Wave Dispersion and FMR Frequency-Response Plots
:class: fm-ui-figure
:width: 100%

Use the dispersion view to compare frequencies at different wave vectors.
```

See {doc}`../tutorials/eigensolve` for the difference between natural modes
and a driven spectrum. The {doc}`Control Room reference <../frontend/index>`
covers the panels in detail. Check {doc}`../frontend/capability-register`
for features that require a script.

## Source-code index

- `apps/control-room/src/modules/explorer/explorerTabs.ts` — `EXPLORER_TABS` lists the available views.
- `apps/control-room/src/modules/inspector/manifest.ts` — `inspectorManifest` registers the editor.
- `apps/control-room/src/modules/status-bar/StatusBarModule.tsx` — `StatusBarModule` displays runtime information.
