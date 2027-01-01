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

## Import a model or a surface

Choose **Import** and check the report for the file you opened.

| File | What to expect |
|---|---|
| FullMag project (`.fms`) | Restores the project, results and history. |
| Python script (`.py`) | Review the source before running it. The import takes a single file, so keep the script self-contained. |
| MuMax3 script (`.mx3`) | Supports a subset of the language, including simple geometry, uniform parameters, grid settings, bias fields, relaxation and time evolution. Check the reported line numbers for unsupported statements before comparing results. |
| STL surface (`.stl`) | Choose the length unit and scale. The surface supplies geometry only. |

The import list also shows OOMMF `.mif` and COMSOL `.mph`. This build
has no importer for either format.

## MicroLab sessions and tasks

From a local workspace, open **Home → Settings → Integrations** and turn
on **Enable MicroLab**. Choose **Generate token in MicroLab**, paste the
CLI token into the account form and select **Sign in**.

On a private computer, select **Remember encrypted token on this trusted host**
to save the login. When the Windows profile is connected, local FullMag
instances for the same Windows user share this login. Without that connection,
the local backend uses its own store.

- **Sign out** keeps the saved login. Select **Resume with saved host token**
  to use it again. With automatic sign-in enabled, FullMag can also restore
  access when you reopen the page unless you explicitly signed out.
- To sign in temporarily, clear **Remember encrypted token on this trusted host**.
  If a login is already saved, choose **Forget saved host token** first.
  **Keep access** cancels the change. **Forget token** removes the saved
  login for every local instance using that profile. It leaves running
  jobs and the token issued by MicroLab intact.
- To replace the saved login, leave the option selected and sign in with
  the new token. If another window changed the profile, check the saved
  login before trying again.

Open **MicroLab** to see your **Interactive Sessions** and **Headless & Sweeps**.
To connect directly to a FullMag server, use the separate **Remote backend** tile.

### Check a long computation

Choose **Inspect** on the workload and open **Diagnostics**. Refresh the
diagnostics and compare two entries in **Standard Error**. A heartbeat
repeats the last solver step. The `idle` value measures time since the
last update, including time spent saving results.

For scripted FEM relaxation with a recent engine image, the same line can
show the current runner and writer operations.

| Message | Meaning |
|---|---|
| `runner=[native Newton solve]` | The native solver call is active. |
| `runner=[building equilibrium snapshot]` | FullMag is preparing the state for the next stage. |
| `runner=[sending writer shutdown]` | FullMag is asking the writer to finish. A full queue can delay this request. |
| `runner=[waiting for writer]` | Check the writer label for the operation still in progress. |
| `writer=[closing stage autosave]` | The writer is finalizing the stage output. |
| `runner=[publishing final artifacts]` | The runner is writing the final result files. |

Older images may show only the last step. Check **Files → Check published
files** for results available to sync. For a study with relaxation followed
by frequency response, look for the second stage before reporting RF progress.

## Open a saved result

Choose **Analyze Studio**. Start with an empty workspace, enter a simulation
folder, or select the batch option for a folder of sweep runs. For a single
trajectory, the path field recognizes `.zarr`, `.zarr.zip`, `.h5` and
`.hdf5`. The backend needs access to that path. The file contents determine
which plots you can open.

For a run saved in a project, supply both its project identifier and its
run identifier.
See {doc}`../visualization/charts-and-playback` for the analysis tools.

## Return to a simulation

- **Active simulations** lists sessions on this backend, including sessions
  controlled from Python. Select one to return to its workspace.
- **Continue** offers recovery when a compatible checkpoint is available.
- **Recent work** lists projects, scripts and saved results.
- **Other instances on this computer** lists other local FullMag services.

Use the expand button on an active simulation to inspect its 3D preview.
Home shows a captured viewport image when one is available for that
geometry. Otherwise, for a built FEM mesh, Home frames the material
surfaces and includes curved edge points. The exterior of the surrounding
air stays out of that view. Open the workspace and use **Mesh View** to
inspect individual elements or check the air mesh.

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
| Left navigation rail & shortcuts | `apps/control-room/src/modules/start/rail/StartRail.tsx` | `StartRail` |
| Problem/template/import launch tiles | `apps/control-room/src/modules/start/home/LaunchTiles.tsx` | `LaunchTiles` |
| Checkpoint recovery card | `apps/control-room/src/modules/start/home/ContinueCard.tsx` | `ContinueCard` |
| Open sessions in current instance | `apps/control-room/src/modules/start/home/ActiveSessions.tsx` | `ActiveSessions` |
| FEM preview before a viewport capture | `crates/fullmag-api/src/router_v2/handlers/sessions/thumbnail_render/fem.rs` | `render` |
| Sibling instance discovery list | `apps/control-room/src/modules/start/home/OtherInstances.tsx` | `OtherInstances` |
| Template script preview & project creation | `apps/control-room/src/modules/start/inspector/TemplateDetails.tsx` | `TemplateDetails` |
| Tab routing & `?port=` resolution | `apps/control-room/src/kernel/layout/tabRoutes.ts` | `parseTabRoute`, `formatTabRoute` |
| Import availability | `apps/control-room/src/modules/start/model/importFormats.ts` | `IMPORT_FORMATS` |
| Optional account | `apps/control-room/src/modules/start/sections/MicroLabAccountSettings.tsx` | `MicroLabAccountSettings` |
| Sessions and tasks | `apps/control-room/src/modules/start/sections/MicroLabSection.tsx` | `MicroLabSection` |
