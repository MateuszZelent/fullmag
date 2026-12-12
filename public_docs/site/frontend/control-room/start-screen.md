---
title: Start Screen & Workspace Hub
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-frontend-control-room-start-screen)=
# Start Screen & Workspace Hub

Open **Home** to start a model, return to a running simulation or inspect
saved data. Opening Home leaves your current simulation running.

```{image} /_static/images/ui/start-screen-hub-overview.png
:alt: Control Room Start Screen overview with navigation rail, launch tiles, active simulations, and compute environment widget
:align: center
:width: 100%
```

## Start a study

| Tile | Shortcut | What it opens |
|---|---|---|
| **FDM simulation** | `Ctrl+N` | An empty model on a regular grid. |
| **FEM simulation** | `Ctrl+Shift+N` | An empty model with a mesh that fits the geometry. |
| **From template** | `Ctrl+T` | A collection of studies, including µMAG examples, dispersion and FMR. |
| **Import** | `Ctrl+I` | The import options for models, archives and geometry. |
| **Analyze Studio** | `Ctrl+Shift+A` | A workspace for saved data. You can use it without a live simulation. |
| **Open script…** | | Adds a Python script to recent work. Requires a desktop script host. |
| **Remote backend** | | A connection dialog for a FullMag backend over HTTP or HTTPS. |

Choose a template to preview the model and its Python source. Check the
grid spacing or mesh size before running a template on your device.

```{image} /_static/images/ui/start-screen-model-templates.png
:alt: Control Room Start Screen Templates section showing benchmark presets and script inspection pane
:align: center
:width: 100%
```

## Open a saved result

Choose **Analyze Studio**. Start with an empty workspace, enter a simulation
folder, or select the batch option for a folder of sweep runs. For a single
trajectory, the path field recognizes `.zarr`, `.zarr.zip`, `.h5` and
`.hdf5`. The backend needs access to that path. The file contents determine
which plots you can open.

For a run saved in a project, supply its project and run identifiers.
See {doc}`../visualization/charts-and-playback` for the analysis tools.

## Return to a simulation

- **Active simulations** lists sessions on this backend, including sessions
  controlled from Python. Select one to return to its workspace.
- **Continue** offers recovery when a compatible checkpoint is available.
- **Recent work** lists projects, scripts and saved results.
- **Other instances on this computer** lists other local FullMag services.

```{image} /_static/images/ui/start-screen-recent-sessions.png
:alt: Start Screen active simulations, recent projects and scripts, and sibling Control Room instances on the host
:align: center
:width: 100%
```

## Connect from Python

With Control Room running, attach a Python shell to the instance. By
default, `fm.connect()` uses `FULLMAG_URL` or `http://127.0.0.1:3197`.

```pycon
>>> import fullmag as fm
>>> session = fm.connect()
```

Check **Active simulations** to find the connected session. Follow
{doc}`/getting-started/interactive-python` to create a film and read its field.

```{image} /_static/images/ui/start-screen-python-live-connect.png
:alt: Control Room reflecting an active session driven by a connected Python live script
:align: center
:width: 100%
```

## Source-code index

| Responsibility | Repository path | Stable symbol |
|---|---|---|
| Start screen shell & workspace integration | `apps/control-room/src/modules/start/StartScreen.tsx` | `StartScreen` |
| Left navigation rail & shortcuts | `apps/control-room/src/modules/start/rail/StartRail.tsx` | `StartRail`, `RAIL_SECTIONS` |
| Problem/template/import launch tiles | `apps/control-room/src/modules/start/home/LaunchTiles.tsx` | `LaunchTiles`, `LAUNCH_TILES` |
| Checkpoint recovery card | `apps/control-room/src/modules/start/home/ContinueCard.tsx` | `ContinueCard` |
| Open sessions in current instance | `apps/control-room/src/modules/start/home/ActiveSessions.tsx` | `ActiveSessions` |
| Sibling instance discovery list | `apps/control-room/src/modules/start/home/OtherInstances.tsx` | `OtherInstances` |
| Template script preview & project creation | `apps/control-room/src/modules/start/inspector/TemplateDetails.tsx` | `TemplateDetails` |
| Tab routing & `?port=` resolution | `apps/control-room/src/kernel/layout/tabRoutes.ts` | `parseTabRoute`, `formatTabRoute` |
