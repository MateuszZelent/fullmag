---
title: Ribbon, Multi-Instance Tabs & Semantic Explorer
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-frontend-control-room-ribbon-and-explorer)=
# Ribbon, Tabs, and Explorer

The top bar switches between Home and open sessions. The ribbon contains commands for the current
workspace. The Explorer on the left shows the selected study, its resources, results, jobs, and
messages.

## Sessions and commands

**Home** opens the Start Screen without stopping an open session. Session tabs can also point to
another local Control Room instance, for example a second development group.

Use **Command Search** (`Ctrl+Shift+P`) to find an action by name. Disabled commands show why they
are unavailable in the current study or solver lane.

```{image} /_static/images/ui/multi-instance-session-tabs.png
:alt: Control Room tabs showing Home, the current session, and another local instance
:align: center
:width: 100%
```

## Ribbon tabs

| Tab | Common tasks |
|---|---|
| **Workspace** | Save fields and change panel visibility or camera behavior. |
| **View** | Choose field quantities, adjust the viewport, and create planar monitors. |
| **Geometry** | Create or import shapes, edit Boolean geometry, move objects, and build geometry. |
| **Materials** | Apply magnetization presets and import field files. Edit material values in the Inspector. |
| **Physics** | Add interactions, drives, antennas, absorbing layers, and constraints supported by the active solver lane. |
| **Mesh** | Set FDM grid spacing or build FEM meshes. |
| **Study** | Add stages and prepare, run, pause, or stop a study. |
| **Results** | Choose displayed quantities and export fields or state. |
| **Analysis** | Appears for selected analysis results and links plots with spatial fields. |

Set rotation, pivot and scale in the Geometry Inspector's **Placement** tab.
The **Rotate** and **Scale** ribbon commands are disabled. The **Definitions**
and **Automation** tabs are hidden while their commands remain in preview.

```{image} /_static/images/ui/ribbon-tabs-geometry.png
:alt: Geometry ribbon with shape creation, Boolean operations, Move, build, and focus commands
:align: center
:width: 100%
```

## Explorer

| Tab | What it shows |
|---|---|
| **Model** | Objects, materials, physics, meshes, monitors, and ordered study stages. Select an item to open its Inspector. |
| **Resources** | Session materials, mesh manifests, field catalogs, and other backing resources. |
| **Results** | Time tables, hysteresis data, eigenmodes, dispersion, FMR sweeps, and saved `SolutionSet` runs. Select an eigenmode result to open **Analyze → Eigensolve**. |
| **Jobs** | Queued and running commands, including mesh builds. |
| **Diagnostics** | Preparation checks, solver information, and transport health. |
| **Helper** | Workflow guidance and readiness checks. |
| **Errors** | Session errors with links to the related object, stage, or diagnostic. |

Linear eigenmode results open in **Analyze → Eigensolve**, where you can select modes, inspect
available 2D and 3D fields, compare modes, and review overlap and stiffness diagnostics. For a guided
example, see {doc}`/tutorials/eigensolve`.

```{image} /_static/images/ui/explorer-results-tab.png
:alt: Results Explorer showing time-domain data, eigenmodes, frequency sweeps, and saved results
:align: center
:width: 100%
```

## Footer

The footer contains **Logs**, **Telemetry**, **Diagnostics**, **Engine**, **Operations**, **Problems**,
and **Quick Chart**. Use **Operations** to follow stage progress and **Problems** to review failed
commands or readiness blockers. The status bar shows session state, connection status, mesh state,
and resolved execution device.

During a large mesh preparation, **Compute accepted** means the session has already
received your request. Follow it in **Operations**. The first solver sample can arrive
several minutes later. **Checking Compute status** appears while the command queue
catches up with the session. Wait until it refreshes. **Model ready — waiting for
Compute** applies when the model is ready for a manual start.

## Source-code index

| Responsibility | Repository path | Stable symbol |
|---|---|---|
| Session tabs and routes | `apps/control-room/src/kernel/layout/InstanceTabStrip.tsx` | `InstanceTabStrip` |
| Menu bar | `apps/control-room/src/kernel/layout/AppMenuBar.tsx` | `AppMenuBar` |
| Command search | `apps/control-room/src/modules/overlay/CommandPaletteModule.tsx` | `CommandPaletteView` |
| Ribbon commands | `apps/control-room/src/modules/ribbon/ribbonContributions.tsx` | `stripRibbonPlaceholders` |
| Explorer tabs | `apps/control-room/src/modules/explorer/explorerTabs.ts` | `EXPLORER_TABS` |
| Results tree | `apps/control-room/src/modules/results-navigator/resultsNavigatorModel.ts` | `buildFrequencyDomainResultsTree` |
| Footer | `apps/control-room/src/modules/footer/FooterModule.tsx` | `FooterModule` |
| Status bar | `apps/control-room/src/modules/status-bar/StatusBarModule.tsx` | `StatusBarModule` |
