---
title: Frontend State and Commands
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-frontend-state-and-commands-root)=
# Frontend State and Commands

Open **Command Search** with `Ctrl+Shift+P` and type part of a command
name. The list depends on the active workspace and selection. Check the
reason next to a disabled command before changing the model.

```{image} /_static/images/ui/command-palette-ctrl-k.png
:alt: Control Room Command Palette (Ctrl+Shift+P) filtering commands with live shortcut and disabled-reason feedback
:align: center
:width: 100%
```

## Why a change may need review

An Inspector draft stays local until you click **Apply**. Two tabs, or
a tab and a Python script, can edit the same study. Each saved change
updates the scene revision. If another client edited the scene first,
Control Room checks whether it can keep your changes.

```{image} /_static/images/ui/inspector-panel-draft.png
:alt: Staged Inspector edit session showing STATE modified badge, Revert and highlighted Apply buttons, and Draft ready to apply bar
:align: center
:width: 100%
```

If you see a revision conflict (`409`), review the new values and
reapply the changes you still want. When the domain, solver or scene
changes between **Apply** and **Compute**, check the inputs again.

A command can be accepted while a job is still running. Check **Jobs**
for completion and **Problems** or **Logs** for errors. If a mesh build
failed, the last successful mesh can still be visible. Check its revision
before using it.

## Work with a Python session

`fm.connect()` registers a Python client with the backend. The browser
receives change notifications over a WebSocket and fetches updated
resources. You can find the session in **Home → Active simulations**.
See {doc}`/getting-started/interactive-python`.

```{image} /_static/images/ui/start-screen-python-live-connect.png
:alt: Live Control Room synchronizing with a connected Python script session
:align: center
:width: 100%
```

## Data formats for client developers

OpenAPI v2 describes the JSON requests for commands and resource metadata.
Fields, grids and tables travel in binary responses. The first four bytes
identify the format. The decoders are in `apps/control-room/src/kernel/api/codecs/`.

| Magic | Codec module | Contents |
|---|---|---|
| `FMVP` (+ `FMMI`) | `fieldVectorCodec.ts` | 3D/spatial scalar & vector fields (`KIND_F64`/`KIND_F32`, versions v2–v5 and v6 artifact delegation) |
| `FMMT` | `topologyCodec.ts` | FEM topology (positions, cell/facet connectivity, global ordinals, cell/facet/boundary markers) |
| `FMRM` | `fdmRegionMembershipCodec.ts` | FDM grid cell-to-region membership (`Uint32Array`, `FMRM_INACTIVE_REGION_ID` sentinel in v2) |
| `FMBM` | `fdmMultilayerActiveMaskCodec.ts` | Per-layer active cell masks for multilayer FDM models |
| `FMFG` | `fdmPlanarGridOverlayCodec.ts` | Structured FDM planar grid overlay lines and cell boundaries for 2D slice views |
| `FMCS` | `crossSectionCodec.ts` | 2D planar slice field and geometry cut payloads |
| `FMQS` | `crossSectionQualityCodec.ts` | 2D cross-section mesh quality profiles |
| `FMMQ` | `meshQualityDataCodec.ts` | FEM element size, edge-length, and quality histograms |
| `FMPP` | `periodicPairsCodec.ts` | Bloch-periodic master/slave boundary facet pairing data |
| `FMTB` | `tableRowsCodec.ts` | Decimated scalar/time-series table rows for charts and exports |
| `FMDS` | `materializedDatasetSliceCodec.ts` | Paged materialized dataset slices for saved-result inspection |
| `FMSP` | `savedSupportCodec.ts` | Saved spatial support geometry/mask payloads for offline playback |

## Source-code index

| Responsibility | Repository path | Stable symbol |
|---|---|---|
| Command palette & command filtering | `apps/control-room/src/modules/overlay/CommandPaletteModule.tsx` | `CommandPaletteView` |
| Command palette shortcut registration | `apps/control-room/src/modules/overlay/manifest.ts` | `overlayManifest` |
| Inspector edit session contract | `apps/control-room/src/modules/inspector/InspectorEditSession.tsx` | `inspectorActionState` |
| Revision-pinned stage execution | `apps/control-room/src/modules/inspector/panels/studyStageApplyAndRun.ts` | `executeStageAfterApply` |
| Python live session & 10s heartbeat | `packages/fullmag-py/src/fullmag/live/_session.py` | `LiveSession` |
| Binary vector/scalar field codec | `apps/control-room/src/kernel/api/codecs/fieldVectorCodec.ts` | `decodeFieldVector` |
| Binary FEM topology codec | `apps/control-room/src/kernel/api/codecs/topologyCodec.ts` | `FMMT_HEADER_LEN` |
| Binary FDM region mask codec | `apps/control-room/src/kernel/api/codecs/fdmRegionMembershipCodec.ts` | `decodeFdmRegionMembership` |
