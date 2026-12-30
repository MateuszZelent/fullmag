# Frontend v2 - Explorer View

**Status:** Implemented (ADR 0096 Modular Analyze Studio Stage 1–4 + 2-icon Mauve Analyze rail + 5 opening intents; verified in Podman/Docker DEV Playwright E2E)
**Date:** 2026-12-30

## 1. Purpose

The explorer is the primary navigation and selection surface. It replaces scattered model tree, results tree, mesh tree, jobs tree, and diagnostics shortcuts with one coherent left-drawer host whose icon rail adapts cleanly between Live simulation workspaces (`3D View`, `2D View`, `Live Charts`) and the modular Mauve `Analyze Studio` (`Analyze`).

## 2. Explorer Tabs and 3-Zone Contextual Left Rail

Since 2026-11-20 the left rail (`WorkspaceSideRail side="left"`) renders vertical icons with Modern Web Guidance `toolbar` semantics (`role="toolbar" aria-orientation="vertical"`, `focusgroup="toolbar wrap block"` + `useToolbarRovingFocus` fallback, `aria-pressed`, `aria-disabled`, orthogonal `position-area: inline-end` tooltips, and `<hr class="fm-rail-sep" />` dividers).

Since 2026-11-26 (**Hybrid A+B**), the left rail uses a fixed **3-zone anatomy**:

| Zone | When a Live tab is active (`3D View` / `2D View` / `Live Charts`) | When `Analyze` is active (`--fm-workspace-surface: analyze`, Mauve) |
|---|---|---|
| **Top (Global, always present)** | `Model` (Model Builder) | `Model` (always reachable without leaving `Analyze`; `aria-disabled="true"` with reason in `empty-session` / `standalone-folder` modes) |
| **Middle (Contextual)** | Preserved Live tabs: `Resources`, `Live charts`, `Helper` (Blue/Teal/Green; `FieldMapModule`'s Phase 1 `PlanarToolbar` stays intact with zero extracted `2D Layers` panel) | **ADR 0096 Modular Analyze (2 fixed Mauve icons):** **`Analyze Tree`** (`Data Sources`, `Analytical Models`, `Analyses`, user folders, ordering, search, Save Workspace) and **`＋ Add Analysis`** (searchable module catalog, 5 starter templates, and `Analytical Model Library` browser). Monolithic `analysis.postprocess` is retired from active UI in Stage 4; legacy saved definitions migrate non-destructively on read. |
| **Bottom (Global footer, always present)** | `Jobs`, `Diagnostics`, `Errors` (with `sessionErrorCount` badge) | `Jobs`, `Diagnostics`, `Errors` (with `sessionErrorCount` badge) |

Tabs filter the same canonical resource graph and `AnalysisContextStore` rather than creating disconnected state models. The panel header shows the active tab or module name, a filter field, and a collapse action. Tree rows use the shared selection rule from `09-css-design-system.md` §1a (selected row raised, domain icon, dirty/error dot for nodes with unapplied changes or validation errors).

### 2a. Analyze Tree and source browsing

The [Analyze Studio target](36-analyze-studio.md) keeps `Analyze Tree` and
`＋ Add Analysis` in the contextual zone. The tree groups `Data Sources`,
`Analytical Models` and `Analyses`. Adding an instance changes the tree while
the rail stays fixed. The following Hybrid A+B shelf supplies the browsing
features that migrate into `Data Sources`.

#### Hybrid A+B source shelf (`modules/analysis-runs`)

Inside `Analyze`, clicking a Mauve icon on the left rail mounts the active plugin's `LeftPanel` via `AnalyzeLeftPanelHost`. The default `Runs & Sweeps` shelf (`modules/analysis-runs`, absorbing legacy `modules/results-navigator`, `SavedResultsBrowser`, and `StudyResultHistory`) replaces the old stacked 6-widget `Results` drawer:

- **Unified flat card list:** Active Study (running/partial/completed), Saved Runs, Project Runs (`/v2/persistence/projects/{id}/runs`), Folder Batches / Parameter Sweeps (collapsed to a single card with a Parameter Scrubber), and Standalone `.zarr` / `.h5` trajectories.
- **First-class actions:** Search input + `All | FEM | FDM | Sweeps | Zarr/H5` filter pills, **`[Open Simulation Folder]`** (plain-browser `DirectoryBrowserDialog` backed by `GET /v2/workspace/browse` + canonicalized absolute host path paste + `workspace.db` recent folders + Tauri native dialog bridge), **`[Open .zarr / .h5]`**, **`[+ Compare]`** per card (pinning up to 4 sources into `analysisContextStore`), and a collapsed **`Provenance`** accordion holding raw UUIDs, revisions, digests, and paths.
- **Retired anti-patterns (removed 2026-11-26):**
  - No `resultContextIsCurrent` gate wiping analysis/dispersion/eigenmode datasets when inspecting a saved run.
  - No permanent unconditional `contract gap` error nodes (`Analysis Views unavailable`, `Derived Values unavailable`).
  - No hidden `Model → Object → Active Analysis Overlay` injection and no auto-yank from `Results`/`Analyze` back to the `Model` tab on mode focus.
  - Physical SI labels (`Mode 1 · k_y = 15.0 rad/µm · 12.03 GHz`) instead of raw `Sample 0 · Mode 1` indices.

## 3. Node Contract

Every explorer node uses a common shape:

```typescript
export interface ExplorerNode {
  id: string;
  kind: ExplorerNodeKind;
  label: string;
  icon: IconToken;
  parentId: string | null;
  children?: ExplorerNode[];
  resourceRef?: ResourceRef;
  selectionRef?: SelectionRef;
  status?: "ready" | "stale" | "running" | "failed" | "degraded" | "unsupported";
  capabilityGate?: CapabilityGate;
  contextCommands?: CommandId[];
}
```

Nodes are derived from resources. They are never the canonical model.

## 4. Selection Semantics

Selection is global and explicit:

```mermaid
flowchart LR
  Explorer["Explorer click"] --> Event["workspace:selection-changed"]
  Event --> SelectionStore["kernel selection store"]
  SelectionStore --> Inspector["Inspector"]
  SelectionStore --> Viewport["Viewport highlight"]
  SelectionStore --> Ribbon["Command gates"]
```

Viewport picking uses the same event. Inspector focus requests use the same selection identity. Selection is not focus and not visibility. Clicking a `Model Builder → Results` shortcut or a stage `StageResultLink` invokes the atomic kernel command `analyze.openForSource(...)`, which binds `AnalysisContextStore` and switches to `Analyze` without mutating or unmounting `Model Builder` or `Selection` drafts.

## 5. Tree Rendering

Requirements:

- virtualize when row count exceeds a small fixed threshold;
- derive indentation from tree depth;
- keep row height stable;
- preserve expanded nodes per tab in explorer store;
- support keyboard navigation;
- support search/filter without mutating canonical resources;
- show stale/degraded/unsupported states;
- use `scrollbar-gutter: stable` and `overscroll-behavior: contain` on scrollable drawers;
- expose context menu commands from command registry.

## 6. Context Menus

Context menus render command registry entries whose `scope` and `selection` gates match the node.

Examples:

- object: rename, duplicate, assign material asset, isolate, focus in viewport, mesh settings;
- object regions: edit object-derived region name/visibility and inspect material/magnetization refs;
- object magnetic parameters: edit material assignment, material parameters, and interaction stack;
- object magnetic texture: edit magnetization texture assignment and inspect mapping/transform;
- object visualization: focus visualization inspector, clear per-object display overrides, copy/paste display style;
- airbox visualization: focus airbox display inspector, reset airbox display, apply current view defaults;
- mesh build: open report, rebuild, export mesh;
- field: set as viewport quantity, add chart if scalar-compatible, export;
- stage: run from here, disable, duplicate, inspect provenance, **Open in Analyze → `<Module>`** (whenever ready or partial results exist).

No context menu item calls module-private functions directly.

## 7. Explorer Store

Allowed local state:

- active tab;
- expanded node ids by tab;
- filter text;
- selected keyboard row;
- context menu anchor;
- optional sort mode.

Forbidden local state:

- full scene document;
- field vectors;
- mesh topology;
- command completion snapshots;
- inspector draft state;
- saved-run / playback / postprocessing ownership (owned exclusively by `kernel/analysis/analysisContextStore.ts`).

## 8. Performance

The explorer must not rebuild the full tree on every status tick. It rebuilds when the relevant resource revision changes:

- model tree from scene/model revision;
- resources tree from field/mesh/scalar/catalog revisions;
- results shortcuts and `StageResultLink` badges from stage/artifact/analysis revisions;
- jobs tree from command/run/stage revisions;
- diagnostics tree from diagnostics/debug revisions.

Tree model builders are pure functions with tests.

## 9. Visualization Nodes

Every scene object node has a `Visualization` child. The child selects the per-object visualization inspector and uses the same canonical target id as the View ribbon and viewport render model:

- scene object target: `object:<object_id>`;
- airbox target: `airbox`;
- future 2D slice target: the same object or airbox id plus a 2D mode suffix when the 2D backend needs mode-specific state.

The explorer does not own visibility or display style. It only exposes the node that lets the inspector focus the target-specific controls. `Model` object subtrees must **not** inject `Active Analysis Overlay` children; spatial mode visualization is owned inside `Analyze Studio` (`ActiveResultFieldRef`) and inspected via the canonical `ModeVisualizationOverviewPanel`.

`Debug` is the last semantic child of each supported `Visualization` node. It selects an observation-only inspector for the same canonical target as its parent; it is not another appearance-settings page and does not create a second target for a mesh carrier. In particular, Airbox Debug selects target `airbox` and must report all of its mesh-part carriers separately as data-plane carriers.

The Model tree and stable node ids are:

```text
Session Model
├── Universe
│   └── Airbox                                      model:airbox
│       ├── Mesh                                    model:airbox:mesh
│       │   ├── Parameters                          model:airbox:mesh:parameters
│       │   ├── Quality Gates                       model:airbox:mesh:quality-gates
│       │   ├── Statistics                          model:airbox:mesh:statistics
│       │   ├── Topology                            model:airbox:mesh:topology
│       │   └── Build & Provenance                  model:airbox:mesh:build
│       └── Visualization                           model:airbox:visualization
│           └── Debug                               model:airbox:visualization:debug
├── Objects
│   └── <Object>
│       ├── Visualization                           <object-parent-id>:visualization
│       │   └── Debug                               <object-parent-id>:visualization:debug
│       └── Regions
│           └── <Region>
│               └── Visualization                   <region-node-id>:visualization
│                   └── Debug                       <region-node-id>:visualization:debug
├── Study
│   ├── Stages
│   │   └── <Stage>  [StageResultLink badge -> Open in Analyze]
│   ├── Execution
│   └── Recovery
└── Results                                         model:results:shortcuts
    ├── Eigenmodes                                  (when present -> analysis.eigensolve)
    ├── Dispersion f(k)                             (when present -> analysis.dispersion)
    ├── FMR / χ(f)                                  (when present -> analysis.resonance)
    ├── Hysteresis M(H)                             (when present -> analysis.hysteresis)
    ├── Time-Domain .zarr / .h5                     (when present -> analysis.fft-spectrum draft / source open)
    └── All Runs & Folders…                         (always -> analysis.runs)
```

`model:airbox:mesh` and `model:airbox:visualization` remain stable because existing commands and ribbon tests address them. The former global `model:mesh:airbox-quality` node is replaced by `model:airbox:mesh:quality-gates`; the two must never be visible together. Debug badges are static or derived from an already-published bounded debug snapshot. Building the Explorer tree must not fetch visualization or field resources merely to populate a Debug badge.

## 10. Geometry Object Nodes

Scene objects come from the `model/scene` resource. A micromagnetic model is object-first: material parameters, regions, magnetization texture, mesh policy, and visualization are focused through the selected ferromagnetic object. Material and magnetization entries may remain reusable backend assets, but the Model explorer must not expose them as standalone primary branches.

The explorer must render object subtrees that can focus authoring, mesh, and visualization panels without creating another scene store:

```text
Objects
  <object name>
    Geometry
    Regions
    Magnetic Parameters
      Material: <asset>
      Exchange
      Demagnetization
      <optional interactions>
    Magnetic Texture
    Mesh
    Visualization
```

The Geometry child focuses primitive dimensions and transform. Regions focuses the object-derived region resource and future per-object region gradients. Magnetic Parameters owns material assignment, material scalar/tensor parameters, and object interaction stack. Magnetic Texture owns the object magnetization reference and texture mapping/transform inspection. The Mesh child focuses object mesh settings, build state, reports, and quality. Newly created objects should be selected immediately after the backend commits the create transaction, then shown as primitive-only or mesh-stale until meshing resources publish current topology.

Object rows expose mesh/geometry badges derived from resources: primitive-only, mesh stale, mesh building, mesh ready, mesh failed, validation blocked. Deleting an object clears selection if the deleted object or one of its children was selected.

## 11. Renderer addressability invariant

Every semantic and pickable 3D render target must have exactly one stable Model Explorer node. Viewport picking stores that Explorer node id, never a topology carrier id. A selection originating in the viewport switches to the Model tab, expands the full ancestor path, remains visible under an active filter, scrolls into view, and becomes the active tree row.

Airbox carriers (`__air__`, `part:__air__`, and roles `air`/`airbox`) map only to `model:airbox`. A magnetic carrier maps to its existing authored object. Renderable parts without an existing scene owner appear under `Mesh -> Unassigned mesh parts`; their node ids use `model:mesh:unassigned:<encoded-part-id>`. Grid, axes, lights, gizmos, bounds helpers, and selection shells are non-semantic and non-pickable.

The viewport must reject blank, duplicate, or otherwise unaddressable carriers before creating scientific passes or picking handlers and publish the bounded diagnostic `unaddressable-render-target:<count>`.

## 12. Model Builder links to Analyze

The [five opening intents](36-analyze-studio.md#3-pięć-intencji-otwierania)
apply to Home, Study, stage badges, menus and the ribbon. A generic link selects
the source, a module-specific link creates a draft and a result link opens the
specified existing revision. None of these actions runs a computation.

### Implemented entry points (`analyze.openSource` / `createDraftInstance` / `openResult`)

To maintain a zero-friction link between defining/running a `Study` and inspecting its outputs without turning `Model Builder` into a deep storage browser:

- **Lightweight `Results` shortcut branch (`modelResultsShortcuts.ts`):** Placed below `Study` under `Session Model`. Lists only lightweight navigation shortcuts to `Analyze Studio` modules that apply to the active study (plus `All Runs & Folders…`). Never duplicates `SolutionSet / Member / Artifact / Projection` storage hierarchies.
- **Per-stage `StageResultLink` badges:** `studyExplorerNodes.ts` attaches a clickable `StageResultLink` (mapped 1:1 via `resolveStageAnalyzeTarget(stageKind, stageConfig)`) to every `Study → Stages` node that has ready or partial outputs (including in-progress runs with saved `.zarr`/`.h5` frames or partial sweeps).
- **Stage Inspector & Telemetry CTAs:** `StageLiveTelemetryPanel` and every executable Stage inspector replace non-clickable `Artifacts:` prose with actionable **`"Open in Analyze → <Module>"`** and **`"Open Live Charts"`** buttons, and route `"Preview last saved result"` (`openStudyResult`) into `analyze.openForSource` rather than hijacking `viewport-3d`.
