# Whole-App Analyze & Results Integration (Hybrid A+B) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Integrate the modular Mauve **Analyze & Results Studio** organically into the Fullmag Control Room spine (`Model Builder → Study / Stages → Execution → Results → Viewports → Inspector`) using **Hybrid A+B** with full sessionless / empty-session postprocessing parity for single FDM/FEM simulation folders, multi-run sweep folders, and `.zarr` / `.h5` trajectories.

**Architecture:** Replace 11 fragmented result/playback stores and ADR 0054 (`kernel/analysis-modules/`) with a unified `kernel/analysis/` spine (`AnalysisContextStore`, 4 `AnalysisSourceAdapter`s, `AnalysisPersistenceAdapter`, `DerivedDatasetRegistry`, `ANALYZE_MODULE_REGISTRY`, atomic `analyze.openForSource`). Keep `3D View`, `2D View`, and `Live Charts` 100% pure Live with live-only `ViewportTabHost` splits; turn `modules/analysis-plots` into a thin, physics-free `AnalyzeStudioHost` with its own `[Solo | + 2D | + 3D | A vs B]` split and Canvas2D Z-sorted `SpatialModeViewerPane` hosting 6 lazily loaded, zero-cross-import domain plugins (`analysis-runs`, `analysis-dispersion`, `analysis-resonance`, `analysis-eigensolve`, `analysis-hysteresis`, `analysis-postprocess`), backed by sessionless Rust data-plane endpoints in `crates/fullmag-api`.

**Tech Stack:** Rust (`axum`, `serde`, `utoipa`, `rustfft`, `flate2`, `zip`, optional `hdf5`), Next.js 16 / React 19 / TypeScript, existing `shadcn/ui` (Radix) + `lucide-react` + `echarts` + `react-resizable-panels`, pure Canvas2D (0 extra WebGL contexts), Vitest / Node v24 native TS runner, `cargo test`.

**Spec:** `docs/superpowers/specs/2026-11-26-whole-app-analyze-integration-design.md`

**Already Landed & Green (Do Not Rewrite — Consume Directly):**
- Rust Zarr/H5 trajectory postprocessing (`crates/fullmag-api/src/schemas/trajectory_postprocessing.rs`, `handlers/analysis/trajectory_postprocessing.rs`: 9/9 PASS) & multi-run `results.rs` (46/46 PASS).
- Pure TS physics/fitting/mode/trajectory-API engine (`apps/control-room/src/shared/domain/analysis/{magnonicsPhysics,spectroscopyFitting,modeDiagnostics,trajectoryPostprocessingApi,frequencyDomainChartModels}.ts`: 130/130 PASS, `check-api-hygiene.mjs` PASS).

---

## Global Constraints

- **Plugin-First modularity (#1 rule):** Zero cross-plugin imports between `modules/analysis-*` (plugins import only from `@/kernel/analysis/*`, `@/shared/domain/analysis/*`, and `@/shared/ui/*`). `AnalyzeStudioHost` (`modules/analysis-plots`) imports zero domain physics and zero plugin implementations directly (only via `ANALYZE_MODULE_REGISTRY` lazy `load()`).
- **100% Live vs Analyze isolation & single split system (Call A):** `viewport-3d`, `field-map`, and `live-charts` remain strictly Live. Retire `SavedResultsPlaybackViewport` and remove `Analyze + 3D` / `Analyze + 2D` from `ViewportTabHost`'s `CURATED_SPLIT_PRESETS`. `AnalyzeStudioHost` exclusively owns `[Solo | + 2D | + 3D | A vs B]`.
- **WebGL budget (`<= 1` context):** `isWebGlViewportModule(id)` stays strictly `id === "viewport-3d"` (`countActiveWebGlViewports <= 1`). `Dispersion 3D`, `Analyze 3D`, and `Mode A vs B` render on Canvas2D Z-sorted projectors supporting both regular FDM/Zarr grids and unstructured FEM `FMMT v2` / `FMVP v5` triangles (`0` WebGL contexts).
- **Live rails, `PlanarToolbar`, and `Selection` stability (Call D):** Keep `SelectionInspectorOutlet` mounted via `forceMount` + `hidden` + `inert` preserving drafts, scroll, focus, and dynamic object `tab:*` sub-tabs in Right Rail Zone 1. Preserve existing Live Left Rail (`Model | Resources | Live charts | Helper | Jobs | Diagnostics | Errors`), Live Right Rail (`Selection` + `tab:*` | `3D View | Export`), and Phase 1 `PlanarToolbar` in `FieldMapModule` intact. Mauve rail zones swap in ONLY when `Analyze` is active.
- **ADR 0054 supersession (Call B):** `kernel/analysis/` + `ANALYZE_MODULE_REGISTRY` supersedes `kernel/analysis-modules/`; `analysis-postprocess` supersedes `analysis-time-domain`; `resultsExplorerNodes.ts` and `results-navigator` are absorbed into `analysis-runs` + lightweight `Model Builder → Results` shortcuts while preserving scene-persisted `PostprocessingDefinition` records via `AnalysisPersistenceAdapter`.
- **Path security policy (Call C):** Allow explicit canonicalized absolute host paths (`std::fs::canonicalize`, matching `workspace_items.rs` and `trajectory_postprocessing.rs:339-348`); reject uncanonicalized `..` relative traversal, broken symlinks, and unreadable or non-directory targets.
- **Scientific provenance honesty (Decision 2B & Call E):** Always badge auto-rendered analytic surfaces/curves `ANALYTIC MODEL` with a visibility toggle and an explicit click notice when no simulated spatial eigenmode field exists; mark missing solver stiffness strictly `unsupported` or client estimates `APPROXIMATE (Client)`; enforce a configurable LRU memory/mode cap with lazy streaming + progress bar for bulk `FMVP v5` loading.
- **Visual, CSS & API hygiene:** `0` `shadowBlur`/`shadowColor`, flat `1px solid var(--fm-border-default)` chart cards (`box-shadow: none`), `0` `[data-state="active"]` (use `[aria-selected="true"]` / `[aria-pressed="true"]`), `0` raw hex/rgb outside `src/design/styles/theme.css`, `0` `Math.min/max(...arr)` spreads, `0` bare `fetch(` or hand-built `"/v2/"` literals (`node scripts/check-api-hygiene.mjs` PASS), `0` `"unknown"` UI labels, STIX Two Text italic symbols, `tabular-nums`, Unicode minus `−` (`U+2212`) + thin space (`U+2009`).
- **Modern Web Guidance:** Single-row `tabs` (`flex-wrap: nowrap`, overflow `menu` via `IntersectionObserver` + `visibility: hidden`, `[aria-selected="true"]::after` border), `toolbar` (`role="toolbar" aria-orientation="vertical"`, `focusgroup="toolbar vertical wrap"` + `useToolbarRovingFocus` fallback, `aria-pressed`, `aria-disabled`, orthogonal `position-area`), `css-layout` (`container: workspace-topbar / inline-size` + `@container` preventing `1280×800` / `900×800` clipping, `min-inline-size: 0`, `overflow: clip`, `scrollbar-gutter: stable`, `overscroll-behavior: contain`), `usage-aware-component-variations` (`--fm-workspace-surface: live | analyze` with `:where()` fallback + `@container style(--fm-workspace-surface: analyze)` + `[data-workspace-surface="analyze"]`).
- **Repository governance:** Never edit `generated/` by hand (run `just docker-dev-codegen` when OpenAPI sync is executed in Docker), never import/edit `apps/legacy_web`, preserve all `liveChartsOwnershipArchitecture.test.ts` invariants, and do NOT touch Docker or start servers during unit-test tasks.

---

## Review Focus

1. **Empty-session launch & hostile/partial host paths:** Launching Control Room with zero active session directly in `Analyze` and opening an external FEM/Zarr folder containing missing/partial files must load cleanly without `require_current_live_artifact_dir` errors, while relative `..` traversal and broken symlinks must fail closed with HTTP `400`/`403` — pinned by **Task 1** (`browse_and_scan_folder_rejects_relative_traversal_and_broken_symlinks`, `sessionless_run_field_and_hysteresis_load_with_partial_files`) and **Task 8** (`WorkspaceShell.emptySession.test.tsx`).
2. **Folder Batch partial failure, cancellation & SHA-256 resume:** Running a Folder Batch recipe across N trajectories where one file is corrupt or the user clicks `Cancel` mid-run must abort in-flight requests cleanly, report per-file failures without losing completed sweep rows, and resume with `cached: true` hits on re-run — pinned by **Task 2** (`folderBatchOrchestrator.test.ts`) and **Task 6** (`TrajectoryPostprocessPlugin.test.tsx`).
3. **`Selection` draft & `tab:*` survival across Live ↔ Analyze jumps:** Editing a ferromagnetic object field (unapplied dirty draft) on a secondary object `tab:*` sub-tab, clicking a `StageResultLink` to jump into `Analyze`, switching across 3 Mauve analysis modules, and clicking `Selection` must preserve DOM identity, dirty draft values, active `tab:*`, and scroll position with zero remount — pinned by **Task 8** (`WorkspaceSideRail.and.InspectorContexts.test.tsx`).
4. **Clicking an `ANALYTIC MODEL` point with no simulated spatial eigenmode:** Clicking on the auto-rendered Kalinikos–Slavin 3D surface or 2D IFC on a pre-run or 1D dispersion dataset must never crash Canvas2D or fabricate a fake mode — it must show an explicit non-blocking notice (`"No simulated spatial eigenmode for this point — showing analytic model"`) while keeping the analytic `k*` marker interactive — pinned by **Task 5** (`DispersionPlugin.test.tsx`) and **Task 3** (`SpatialModeViewerPane.test.tsx`).
5. **Narrow viewports (`1280×800`, `900×800`) & vertical toolbar keyboard roving focus:** Top tab bar must stay single-row with zero horizontal overflow or right-edge button clipping (moving overflow actions into `menu` cleanly), and vertical left/right `role="toolbar"` icon rails must support `ArrowDown`/`ArrowUp`/`Home`/`End` roving focus with `aria-pressed` / `aria-disabled` and non-occluding orthogonal tooltips — pinned by **Task 8** (`ViewportTabHost.responsive.test.tsx`, `WorkspaceSideRail.rovingFocus.test.tsx`) and **Task 3** (`analysisPlotsCssContract.test.ts`).

---

## File Structure & Parallel Wave Ownership Map

Zero overlapping files exist between any two tasks within the same wave:

| Wave | Task | Exclusive Directory / File Ownership | Parallelizable With |
|---|---|---|---|
| **Wave 1** | **Task 1** | `crates/fullmag-api/src/{schemas/trajectory_postprocessing.rs, schemas/analysis_sessionless.rs, schemas/mod.rs, router_v2/handlers/analysis/trajectory_postprocessing.rs, router_v2/handlers/analysis/results.rs, router_v2/handlers/analysis/hysteresis.rs, router_v2/handlers/analysis/sessionless_data.rs, router_v2/handlers/analysis.rs, router_v2/handlers/data/fields.rs, router_v2/handlers/workspace_items.rs, router_v2/mod.rs}` | Task 2 |
| **Wave 1** | **Task 2** | `apps/control-room/src/kernel/analysis/**` (NEW), `apps/control-room/src/kernel/api/apiPaths.ts`, `apps/control-room/src/shared/domain/analysis/trajectoryPostprocessingApi.{ts,test.ts}`, `apps/control-room/src/kernel/KernelProvider.tsx`, `apps/control-room/src/kernel/types.ts` | Task 1 |
| **Wave 2** | **Task 3** | `apps/control-room/src/modules/analysis-plots/**`, `apps/control-room/src/design/styles/theme.css`, `apps/control-room/src/design/styles/analysis-plots.css` | Tasks 4, 5, 6, 7, 8 |
| **Wave 2** | **Task 4** | `apps/control-room/src/modules/analysis-runs/**` (NEW), `apps/control-room/src/modules/results-navigator/**`, `apps/control-room/src/modules/analysis-hysteresis/**` | Tasks 3, 5, 6, 7, 8 |
| **Wave 2** | **Task 5** | `apps/control-room/src/modules/analysis-dispersion/**`, `apps/control-room/src/modules/analysis-resonance/**`, `apps/control-room/src/modules/analysis-eigensolve/**` (NEW) | Tasks 3, 4, 6, 7, 8 |
| **Wave 2** | **Task 6** | `apps/control-room/src/modules/analysis-postprocess/**` (NEW), `apps/control-room/src/modules/analysis-time-domain/**` | Tasks 3, 4, 5, 7, 8 |
| **Wave 2** | **Task 7** | `apps/control-room/src/modules/explorer/**`, `apps/control-room/src/modules/inspector/panels/stages/**`, `apps/control-room/src/modules/inspector/inspectors/study/stages/**`, `apps/control-room/src/kernel/runtime/studyRuntimeCommandContributions.ts`, `apps/control-room/src/modules/ribbon/**` | Tasks 3, 4, 5, 6, 8 |
| **Wave 2** | **Task 8** | `apps/control-room/src/kernel/layout/**`, `apps/control-room/src/modules/field-map/FieldMapModule.tsx`, `apps/control-room/src/modules/viewport-3d/Viewport3DModule.tsx`, `apps/control-room/src/modules/inspector/{InspectorModule,InspectorContexts,routes/studyResultsStartRoutes}.tsx`, `apps/control-room/src/modules/inspector/inspectors/results/**`, `apps/control-room/src/modules/inspector/panels/{frequency-domain,mode-visualization}/**`, `apps/control-room/src/modules/start/**`, `apps/control-room/src/modules/status-bar/StatusBarModule.tsx`, `apps/control-room/src/modules/registry.ts` | Tasks 3, 4, 5, 6, 7 |
| **Wave 3** | **Task 9** | `docs/specs/frontend-v2/{11-explorer-view,16-charts-analysis-module,32-results-analysis-feature-modules}.md`, `apps/control-room/src/kernel/analysis/analyzeModuleRegistry.architecture.test.ts` | — |
| **Wave 3** | **Task 10** | Read-only full verification gate across Rust, TS, API hygiene, CSS/MWG, and architecture tests | — |

---

## Wave 1 — Foundations (Rust Sessionless Data-Plane & TS Kernel Analysis Spine)

### Task 1: Rust Sessionless Data-Plane, Folder Discovery, `roi_box` & `persistence/projects` Bridge

**Files:**
- Create: `crates/fullmag-api/src/schemas/analysis_sessionless.rs`
- Create: `crates/fullmag-api/src/router_v2/handlers/analysis/sessionless_data.rs`
- Modify: `crates/fullmag-api/src/schemas/trajectory_postprocessing.rs` (add `roi_box`, `TrajectoryFolderScanRequest/Response`, `DetectedSweepParameter`)
- Modify: `crates/fullmag-api/src/schemas/mod.rs` (export `analysis_sessionless`)
- Modify: `crates/fullmag-api/src/router_v2/handlers/analysis/trajectory_postprocessing.rs` (apply `roi_box` crop + hash into SHA-256 cache key; implement `scan_postprocessing_folder`; add Call C path validator helper)
- Modify: `crates/fullmag-api/src/router_v2/handlers/analysis/results.rs` (bridge `/v2/persistence/projects/{project_id}/runs/{run_id}` `solution-sets`/`study-results` into `load_result_indices_for_run`)
- Modify: `crates/fullmag-api/src/router_v2/handlers/analysis/hysteresis.rs` (factor artifact-dir resolution out of `require_current_live_artifact_dir` so run/folder-scoped handlers serve points, branches, minor loops, metrics, and point snapshots sessionlessly)
- Modify: `crates/fullmag-api/src/router_v2/handlers/data/fields.rs` (expose shared helper decoding run-scoped `FMVP v5` complex vector fields and `FMMT v2` surface meshes validated against the *run's* mesh metadata, not the active session's mesh)
- Modify: `crates/fullmag-api/src/router_v2/handlers/workspace_items.rs` (add `browse_directory` handler for `GET /v2/workspace/browse?path=...`)
- Modify: `crates/fullmag-api/src/router_v2/handlers/analysis.rs` & `crates/fullmag-api/src/router_v2/mod.rs` (mount sessionless `/v2/analysis/...` + `/v2/workspace/browse` routes alongside existing `/v2/sessions/current/...` compatibility routes)
- Test: inline `#[cfg(test)] mod tests` in `sessionless_data.rs`, `trajectory_postprocessing.rs`, and `results.rs`

**Interfaces:**
- Consumes: existing `trajectory_postprocessing.rs`, `results.rs::load_result_indices_for_run`, `hysteresis.rs` readers, `fields.rs` `FMVP v5`/`FMMT v2` encoders, `workspace_items.rs` path utilities.
- Produces HTTP v2 endpoints (all `#[serde(rename_all = "snake_case")]` + `ToSchema`):
  - `GET  /v2/workspace/browse?path=...` → `WorkspaceBrowseResponse { current_path, parent_path, entries: Vec<WorkspaceBrowseEntry { name, path, kind: "dir" | "zarr" | "hdf5" | "run_dir" | "file", size_bytes?, readable }> }`
  - `POST /v2/analysis/postprocessing/trajectories/scan-folder` (alias under `/v2/sessions/current/...`) accepting `TrajectoryFolderScanRequest { folder_path, recursive?, glob? }` → `TrajectoryFolderScanResponse { root_path, members: Vec<FolderScanMember>, detected_sweep: Option<DetectedSweepParameter>, warnings: Vec<String> }` (`< 150 ms`)
  - Sessionless aliases `GET /v2/analysis/postprocessing/trajectories/list`, `POST /v2/analysis/postprocessing/trajectories/inspect`, `POST /v2/analysis/postprocessing/trajectories/run` (with `TrajectoryPipelineSpec.roi_box: Option<[usize; 4]>`)
  - `GET /v2/analysis/runs/{run_id}/datasets` (+ `folder_path` query param) & `GET /v2/analysis/runs/{run_id}/fields/{quantity_id}/samples/vector` + `.../mesh` (run-scoped `FMVP v5` + `FMMT v2` validated against the run's mesh)
  - `GET /v2/analysis/runs/{run_id}/hysteresis/{stage_id}/{points,metrics,branches,minor-loops,steps/{point_id}}` (sessionless; accepts `?folder_path=...`)
  - `GET/PUT /v2/analysis/persistence/sidecar?folder_path=...` → `AnalysisSidecarDocument { schema_version: "1", records: Vec<SavedAnalysisRecordDto> }` reading/writing `.fullmag-analysis.json`

- [ ] **Step 1: Write failing Rust unit & router tests (including Review Focus #1)**

Add tests covering:
- `browse_and_scan_folder_rejects_relative_traversal_and_broken_symlinks`: asserts `GET /v2/workspace/browse?path=../etc`, `POST .../scan-folder` with `"../../secret"`, broken symlink, and non-directory path return `400`/`403`, while canonicalized temp absolute host path returns `200` in `< 150 ms` with sorted `.zarr`/`.h5` members and detected sweep param (`H_010mT.zarr`, `H_020mT.zarr` → `name: "H"`, `unit: "mT"`, `values: [10.0, 20.0]`).
- `trajectory_run_roi_box_changes_cache_key_and_crops_spatial_window`: asserts distinct `roi_box: Some([2, 6, 2, 6])` vs `None` yields different SHA-256 `cache_key` and crops `(nx, ny)` in `mode_slice_2d`.
- `sessionless_run_field_and_hysteresis_load_with_partial_files`: builds an empty-session Axum `Router` (no active live session), loads run-scoped `FMVP v5` vector + `FMMT v2` mesh from a temp FEM run dir (validating against the run's mesh), loads hysteresis points/branches/metrics from a temp folder with partial files without invoking `require_current_live_artifact_dir`, and verifies `.fullmag-analysis.json` GET/PUT round-trip.
- `persistence_project_runs_bridge_exposes_solution_sets_in_results_index`: verifies `load_result_indices_for_run` discovers a run stored under `projects/{project_id}/runs/{run_id}/study-results` and sets `capabilities.comparison = true`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `CARGO_INCREMENTAL=0 cargo test -p fullmag-api --bin fullmag-api sessionless_data`
Expected: FAIL (module/routes not defined yet).

- [ ] **Step 3: Implement schemas (`analysis_sessionless.rs`, `roi_box` in `trajectory_postprocessing.rs`) and Call C path validator**

Implement `canonicalize_validated_host_path(raw: &str, expect_dir: bool) -> Result<PathBuf, ApiError>` rejecting relative `..` components before `canonicalize`, broken symlinks (`symlink_metadata` check), unreadable paths, and mismatched dir/file kind.

- [ ] **Step 4: Implement `browse_directory`, `scan_postprocessing_folder`, `roi_box` spatial crop, sessionless `FMVP v5`/`FMMT v2`, sessionless hysteresis, `.fullmag-analysis.json` sidecar, `persistence/projects` bridge, and mount routes in `router_v2/mod.rs`**

Wire all sessionless routes under `/v2/analysis/...` and `/v2/workspace/browse` while keeping `/v2/sessions/current/...` aliases intact so zero existing clients break.

- [ ] **Step 5: Run Rust verification suite**

Run: `CARGO_INCREMENTAL=0 cargo check -p fullmag-api --lib --bin fullmag-api && CARGO_INCREMENTAL=0 cargo test -p fullmag-api --bin fullmag-api trajectory_postprocessing && CARGO_INCREMENTAL=0 cargo test -p fullmag-api --bin fullmag-api sessionless_data && CARGO_INCREMENTAL=0 cargo test -p fullmag-api --bin fullmag-api router_v2::handlers::analysis::results::`
Expected: PASS (`0` errors, `0` warnings in `fullmag-api`, all existing 55 + new tests green).

- [ ] **Step 6: Commit**

```bash
git add crates/fullmag-api/src/
git commit -m "feat(api): add sessionless analysis data-plane, folder browse/scan, roi_box, and sidecar persistence"
```

---

### Task 2: Kernel Analysis Spine (`kernel/analysis/`) & `trajectoryPostprocessingApi` Extensions

**Files:**
- Create: `apps/control-room/src/kernel/analysis/analysisContextTypes.ts`
- Create: `apps/control-room/src/kernel/analysis/analysisContextStore.ts`
- Create: `apps/control-room/src/kernel/analysis/derivedDatasetRegistry.ts`
- Create: `apps/control-room/src/kernel/analysis/analysisSourceAdapters.ts`
- Create: `apps/control-room/src/kernel/analysis/analysisPersistenceAdapter.ts`
- Create: `apps/control-room/src/kernel/analysis/folderBatchOrchestrator.ts`
- Create: `apps/control-room/src/kernel/analysis/analyzeModuleRegistry.ts`
- Create: `apps/control-room/src/kernel/analysis/openAnalyzeForSource.ts`
- Create: `apps/control-room/src/kernel/analysis/index.ts`
- Modify: `apps/control-room/src/kernel/api/apiPaths.ts` (add `WORKSPACE_BROWSE_PATH`, `ANALYSIS_SESSIONLESS_TRAJECTORIES_BASE_PATH`, `ANALYSIS_SESSIONLESS_RUNS_BASE_PATH`, `ANALYSIS_SIDECAR_PERSISTENCE_PATH`)
- Modify: `apps/control-room/src/shared/domain/analysis/trajectoryPostprocessingApi.ts` (+ `.test.ts`) — add `roi_box?: [number, number, number, number] | null`, `scanTrajectoryFolder`, `browseWorkspaceDirectory`, `getAnalysisSidecar`, `putAnalysisSidecar`, sessionless route fallback
- Modify: `apps/control-room/src/kernel/types.ts` & `apps/control-room/src/kernel/KernelProvider.tsx` (attach `analysisContext` + register `analyze.openForSource` command)
- Test: `apps/control-room/src/kernel/analysis/analysisContextStore.test.ts`, `derivedDatasetRegistry.test.ts`, `analysisPersistenceAdapter.test.ts`, `folderBatchOrchestrator.test.ts`, `openAnalyzeForSource.test.ts`

**Interfaces:**
- Consumes: `@/shared/domain/analysis/trajectoryPostprocessingApi`, `@/kernel/api/apiPaths`, `@/kernel/api/generated/openapi-v2-client`, `@/kernel/commands/commandTypes`, `@/kernel/layout/LayoutController`.
- Produces (exported cleanly from `@/kernel/analysis` — ALL Wave 2 tasks import ONLY from here):
  - Types: `AnalyzeModuleId`, `AnalyzeViewSurface`, `AnalyzeSplitMode`, `AnalysisSource` (`active-study | saved-run | folder-batch | standalone-file` with `folderPath?`, `workspaceItemId?`, `stageResultId?`), `AnalysisDatasetKind`, `AnalysisSourceCapabilities`, `AnalysisDatasetDescriptor`, `AnalysisSourceAdapter`, `ActiveResultFieldRef`, `DerivedDataset`, `DerivedDatasetRecipeRef`, `SavedAnalysisRecord`, `AnalysisPersistenceAdapter`, `AnalyzeModuleManifest`, `AnalyzeModulePlugin`, `AnalyzeRightToolPanelDescriptor`, `AnalyzeSpatialCapabilities`, `OpenAnalyzeForSourceInput`, `FolderBatchProgress`, `FolderBatchRunResult`.
  - Runtime API:
    - `analysisContextStore` & `useAnalysisContextSelector(selector)` (SSR-safe `useSyncExternalStore`)
    - `derivedDatasetRegistry` (`register`, `listForSource`, `listForModule`, `getPayload<T>(leaseId)`, `evictAll`) with byte-bounded LRU payload cache (default `256 MB` cap)
    - `analysisSourceAdapterRegistry` (`register`, `inspectCapabilities`, `listDatasets`) pre-wired with 4 built-in adapters (`ActiveStudySourceAdapter`, `SavedRunSourceAdapter`, `FolderBatchSourceAdapter`, `StandaloneTrajectorySourceAdapter`)
    - `createAnalysisPersistenceAdapter(scope, deps)` (`live-scene` via `PostprocessingDefinition` CRUD vs `folder-sidecar` `.fullmag-analysis.json` vs `workspace-local` fallback)
    - `runFolderBatchRecipe(source, spec, options: { aggregationMode: "sweep-map" | "curve-overlay"; concurrency?: number; signal?: AbortSignal; onProgress?: (p: FolderBatchProgress) => void })`
    - `ANALYZE_MODULE_REGISTRY` (`listManifests`, `listCoreManifests`, `listOptionalManifests`, `getManifest`, `registerManifest`, `loadPlugin`, `toggleOptionalModule`) pre-seeded with the 6 core manifests lazily importing `@/modules/analysis-{runs,dispersion,resonance,eigensolve,hysteresis,postprocess}/public`
    - `OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID = "analyze.openForSource"` & `createOpenAnalyzeForSourceCommand(deps)`

- [ ] **Step 1: Write failing unit tests for Kernel Analysis Spine (including Review Focus #2)**

Write tests asserting:
- `analysisContextStore.test.ts`: setting `activeSource`, pinning up to 4 `pinnedCompareSources`, updating `activeResultFieldRef` / `secondaryResultFieldRef`, switching `activeModuleId` preserves per-module `activeRightToolIdByModule`.
- `derivedDatasetRegistry.test.ts`: registering a `dispersion_3d` `DerivedDataset` makes it discoverable via `listForModule("analysis.dispersion")`, LRU evicts oldest payload leases cleanly once byte budget is exceeded, never mutating active identities.
- `analysisPersistenceAdapter.test.ts`: routes to `PostprocessingDefinition` client in `live-scene`, `.fullmag-analysis.json` sidecar API in `folder-sidecar`, and falls back safely to `workspace-local` when sidecar write returns `403`/`501`.
- `folderBatchOrchestrator.test.ts` (**Review Focus #2**): runs 5 members with `concurrency: 2` where member #3 fails — asserts 4 valid rows assemble into `folder_sweep_map` (`shape: [4, nFreq]`) with `failures: [{ path, error }]` instead of aborting all; asserts `AbortController.abort()` cancels remaining queued items immediately; asserts second run hits `cached: true` without recomputing completed items.
- `openAnalyzeForSource.test.ts`: executing `analyze.openForSource` sets `activeSource`, resolves default `moduleId` from capabilities, switches `layout.activeViewportMainModuleId` to `"analysis-plots"`, and does NOT mutate `Model Builder` tree or Live split state.

- [ ] **Step 2: Run tests to verify they fail**

Run: `node --experimental-strip-types --test apps/control-room/src/kernel/analysis/*.test.ts` (or `npx vitest run` when `node_modules` is present)
Expected: FAIL (modules do not exist yet).

- [ ] **Step 3: Extend `apiPaths.ts` & `trajectoryPostprocessingApi.ts`**

Add `roi_box`, `scanTrajectoryFolder`, `browseWorkspaceDirectory`, and sidecar GET/PUT wrappers using `createOpenApiV2Transport` + constants from `apiPaths.ts` (zero bare `fetch(`, zero hand-built `"/v2/"`).

- [ ] **Step 4: Implement all 9 files in `apps/control-room/src/kernel/analysis/` and wire into `KernelProvider.tsx` / `kernel/types.ts`**

Pre-register the 6 core `AnalyzeModuleManifest` entries with lazy dynamic `import("@/modules/analysis-.../public")` so Wave 2 plugin implementations require zero edits to `kernel/analysis/`.

- [ ] **Step 5: Run unit tests + API hygiene check**

Run: `node scripts/check-api-hygiene.mjs` + run all `kernel/analysis/*.test.ts` and `trajectoryPostprocessingApi.test.ts`
Expected: PASS (`0` bare `fetch(`, `0` hand-built `"/v2/"`, all assertions green).

- [ ] **Step 6: Commit**

```bash
git add apps/control-room/src/kernel/analysis/ apps/control-room/src/kernel/api/apiPaths.ts apps/control-room/src/kernel/KernelProvider.tsx apps/control-room/src/kernel/types.ts apps/control-room/src/shared/domain/analysis/trajectoryPostprocessingApi*
git commit -m "feat(kernel): add unified kernel/analysis spine, DerivedDatasetRegistry, and FolderBatchOrchestrator"
```

---

## Wave 2 — Modular Plugins & Whole-App Shell Integration (6 Disjoint Parallel Tracks)

### Task 3: Thin `AnalyzeStudioHost`, `SpatialModeViewerPane` (Canvas2D FDM+FEM) & Design Tokens

**Files:**
- Modify: `apps/control-room/src/design/styles/theme.css` (add `--fm-analyze-accent`, `--fm-analyze-accent-text`, `--fm-analyze-accent-soft`, `--fm-workspace-surface` in Mocha & Latte)
- Modify: `apps/control-room/src/design/styles/analysis-plots.css` (pure shadcn/ui flat 1px cards, Modern Web Guidance `@container`, `@container style(--fm-workspace-surface: analyze)` + `:where()` + `[data-workspace-surface="analyze"]`, `min-inline-size: 0`, `overflow: clip`, `scrollbar-gutter: stable`, `overscroll-behavior: contain`)
- Create: `apps/control-room/src/modules/analysis-plots/components/AnalyzeStudioHost.tsx`
- Create: `apps/control-room/src/modules/analysis-plots/components/AnalyzeTopBarControls.tsx`
- Create: `apps/control-room/src/modules/analysis-plots/components/SpatialModeViewerPane.tsx` (Canvas2D `Analyze 2D` + Z-sorted Canvas2D `Analyze 3D` for regular FDM/Zarr & unstructured FEM `FMMT v2`/`FMVP v5` triangles + `Mode A vs B` strict 1:1 nanodisk aspect + `Space → Plot` ROI box brush + docked 1D chord cut)
- Create: `apps/control-room/src/modules/analysis-plots/components/AnalyzeStateNotice.tsx` (Spec 32 §7 status dictionary + `ANALYTIC MODEL` / `APPROXIMATE (Client)` badges)
- Modify: `apps/control-room/src/modules/analysis-plots/AnalysisPlotsView.tsx` (delegate completely to `AnalyzeStudioHost`, removing dual-stack `AnalysisResultProjectionSurface` over legacy panels and read-only `AnalysisSurfaceHeader`)
- Modify: `apps/control-room/src/modules/analysis-plots/public.ts` & `manifest.ts` (export `AnalyzeTopBarControls`, `AnalyzeStudioHost`, `SpatialModeViewerPane`, `AnalyzeStateNotice` for shell & plugins)
- Test: `apps/control-room/src/modules/analysis-plots/components/AnalyzeStudioHost.test.tsx`, `SpatialModeViewerPane.test.tsx`, `analysisPlotsCssContract.test.ts`

**Interfaces:**
- Consumes: `@/kernel/analysis` (`analysisContextStore`, `useAnalysisContextSelector`, `ANALYZE_MODULE_REGISTRY`), `@/shared/domain/analysis/modeDiagnostics` (`computeModeScalarField`, `sliceComplexMode2D`, `extractModeChordCut`, `extractModeNodalLines`), `@/kernel/visualization/AnalysisFieldOverlayPhaseClock`.
- Produces (from `@/modules/analysis-plots/public`):
  - `AnalyzeTopBarControls` (rendered in the right half of `ViewportTabHost`'s single top row ONLY when `Analyze` is active: `[Active Module pill] [Charts | Analyze 2D | Analyze 3D] [Solo | + 2D | + 3D | A vs B]`)
  - `AnalyzeStudioHost` (zero domain physics; lazy plugin loader + ErrorBoundary + Master–Detail `ResizablePanelGroup`)
  - `SpatialModeViewerPane` (zero WebGL contexts; renders `ActiveResultFieldRef` in `2D`, `3D`, or `Mode A vs B` and emits `onRoiBoxSelect([x0, x1, y0, y1])`)
  - `AnalyzeStateNotice` (shared status/provenance banner)

- [ ] **Step 1: Write failing unit & CSS contract tests (including Review Focus #4 & #5)**

Assert:
- `AnalyzeStudioHost.test.tsx`: loads active plugin lazily via `ANALYZE_MODULE_REGISTRY`, catches plugin throw in isolated ErrorBoundary without crashing shell, toggles `Solo | + 2D | + 3D | A vs B` internally without touching `ViewportTabHost`.
- `SpatialModeViewerPane.test.tsx` (**Review Focus #4**): renders `"No simulated spatial eigenmode for this point — showing analytic model"` cleanly when `activeResultFieldRef` is `null` with `analyticOnlyNotice: true`; renders both regular FDM grid and unstructured FEM triangle mesh onto Canvas2D with `0` WebGL contexts; enforces `width === height` 1:1 viewport box for circular nanodisk in `Mode A vs B`; emits valid `[x0, x1, y0, y1]` on ROI drag.
- `analysisPlotsCssContract.test.ts` (**Review Focus #5**): verifies `analysis-plots.css` contains zero `shadowBlur`/`shadowColor`, zero `[data-state="active"]`, zero raw hex/rgb literals, defines `container-type: inline-size` (`analyze-stage`), `min-inline-size: 0`, `overflow: clip`, `scrollbar-gutter: stable`, `overscroll-behavior: contain`, `@container style(--fm-workspace-surface: analyze)`, and `:where()` fallback.

- [ ] **Step 2: Run tests to verify they fail**

Run: targeted test run on `AnalyzeStudioHost.test.tsx`, `SpatialModeViewerPane.test.tsx`, `analysisPlotsCssContract.test.ts`.
Expected: FAIL.

- [ ] **Step 3: Update `theme.css` and `analysis-plots.css`**

Define `--fm-analyze-accent: var(--fm-chart-mauve)`, `--fm-analyze-accent-text: var(--fm-mauve-text)`, `--fm-analyze-accent-soft`, and `--fm-workspace-surface` in `theme.css`; craft responsive pure shadcn/ui Catppuccin styles in `analysis-plots.css`.

- [ ] **Step 4: Implement `AnalyzeStudioHost`, `AnalyzeTopBarControls`, `SpatialModeViewerPane`, `AnalyzeStateNotice`, and wire `AnalysisPlotsView.tsx` / `public.ts`**

Keep `SpatialModeViewerPane` Canvas2D Z-sorted painter's algorithm fast (`<= 128×128` grid or decimated FEM surface triangles at 60 fps) driven by `AnalysisFieldOverlayPhaseClock` without React re-renders per frame.

- [ ] **Step 5: Run tests to verify pass**

Run: targeted `analysis-plots` tests + `analysisPlotsCssContract.test.ts`.
Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add apps/control-room/src/modules/analysis-plots/ apps/control-room/src/design/styles/theme.css apps/control-room/src/design/styles/analysis-plots.css
git commit -m "feat(analyze-studio): thin AnalyzeStudioHost, Canvas2D SpatialModeViewerPane (FDM+FEM), and Mauve tokens"
```

---

### Task 4: `modules/analysis-runs` (Absorbing `results-navigator`) & `modules/analysis-hysteresis` Plugins

**Files:**
- Create: `apps/control-room/src/modules/analysis-runs/runsAnalysisPlugin.tsx`
- Create: `apps/control-room/src/modules/analysis-runs/components/RunsSweepsLeftPanel.tsx` (flat search + `All | FEM | FDM | Sweeps | Zarr/H5` pills + `[Open Simulation Folder]` + `[Open .zarr / .h5]` + `[+ Compare]` + collapsed `Provenance` accordion)
- Create: `apps/control-room/src/modules/analysis-runs/components/DirectoryBrowserDialog.tsx` (plain-browser directory picker via `GET /v2/workspace/browse` + absolute path paste + recent folders from `workspace.db` + Tauri native dialog bridge when present)
- Create: `apps/control-room/src/modules/analysis-runs/components/RunsCenterWorkspace.tsx` & `RunsRightToolPanels.tsx` (`Run Summary`, `Compare & Refs`, `Saved Recipes`, `Export & Provenance`)
- Create: `apps/control-room/src/modules/analysis-runs/public.ts`
- Modify: `apps/control-room/src/modules/results-navigator/public.ts` (keep minimal helper re-exports needed by legacy inspector callers; mark legacy browser superseded by `analysis-runs`)
- Modify: `apps/control-room/src/modules/analysis-hysteresis/hysteresisAnalysisModule.ts` → `hysteresisAnalysisPlugin.tsx` & `public.ts` (real plugin wrapping `HysteresisChart` + sessionless hysteresis client + non-live archived scalar traces `E(t)`/`⟨m(t)⟩` + `Loop & Branches | Field State 2D/3D | Compare Runs | Export & Python` right panels, reading `AnalysisContextStore` to fix the `SelectionRef` mismatch)
- Test: `apps/control-room/src/modules/analysis-runs/runsAnalysisPlugin.test.tsx`, `apps/control-room/src/modules/analysis-hysteresis/hysteresisAnalysisPlugin.test.tsx`

**Interfaces:**
- Consumes: `@/kernel/analysis`, `@/shared/domain/analysis/trajectoryPostprocessingApi` (`browseWorkspaceDirectory`, `scanTrajectoryFolder`), `@/shared/domain/study/HysteresisChart`.
- Produces:
  - `@/modules/analysis-runs/public`: default export `AnalyzeModulePlugin` (`id: "analysis.runs"`), named `DirectoryBrowserDialog`
  - `@/modules/analysis-hysteresis/public`: default export `AnalyzeModulePlugin` (`id: "analysis.hysteresis"`)

- [ ] **Step 1: Write failing plugin unit tests**

Assert:
- `runsAnalysisPlugin.test.tsx`: lists Current + Saved + Project Runs + Folder Batches + Standalone `.zarr`/`.h5` in one flat shelf with zero `contract gap` nodes and zero wipe on saved-run selection; clicking `[+ Compare]` pins run into `analysisContextStore.pinnedCompareSources`; `DirectoryBrowserDialog` navigates folders via `browseWorkspaceDirectory` and opens selected folder via `analyze.openForSource`.
- `hysteresisAnalysisPlugin.test.tsx`: binds directly to `analysisContextStore.activeSource` (even when `kernel.selection.ref.type === "analysis-result"` — fixing `#82`), renders $M(H)$ loop + non-live archived scalar trace without `Follow/Pause`, and updates `activeResultFieldRef` on field-point click without leaving `Analyze`.

- [ ] **Step 2: Run tests to verify they fail**

Expected: FAIL.

- [ ] **Step 3: Implement `modules/analysis-runs/**` and `modules/analysis-hysteresis/**` (plus clean `results-navigator/public.ts` bridge)**

Ensure zero cross-imports to any other `modules/analysis-*` directory.

- [ ] **Step 4: Run tests to verify pass**

Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add apps/control-room/src/modules/analysis-runs/ apps/control-room/src/modules/results-navigator/ apps/control-room/src/modules/analysis-hysteresis/
git commit -m "feat(analysis-plugins): implement analysis-runs (with folder browser) and analysis-hysteresis plugins"
```

---

### Task 5: `modules/analysis-dispersion`, `modules/analysis-resonance` & `modules/analysis-eigensolve` Plugins

**Files:**
- Modify: `apps/control-room/src/modules/analysis-dispersion/dispersionAnalysisModule.ts` → `dispersionAnalysisPlugin.tsx`, `components/{Dispersion3DCanvas,Ifc2DCanvas,Dispersion1DCutCard,DispersionLeftPanel,DispersionRightToolPanels}.tsx`, `public.ts`
- Modify: `apps/control-room/src/modules/analysis-resonance/resonanceAnalysisModule.ts` → `resonanceAnalysisPlugin.tsx`, `components/{FmrSusceptibilityCard,FieldFrequencyMapCard,GilbertLinewidthCard,ResonanceLeftPanel,ResonanceRightToolPanels}.tsx`, `public.ts`
- Create: `apps/control-room/src/modules/analysis-eigensolve/eigensolveAnalysisPlugin.tsx`, `components/{ModeThumbnailStrip,SignedStiffnessCard,OverlapMatrixCard,EigensolveLeftPanel,EigensolveRightToolPanels}.tsx`, `public.ts`
- Test: `apps/control-room/src/modules/analysis-dispersion/DispersionPlugin.test.tsx`, `apps/control-room/src/modules/analysis-resonance/ResonancePlugin.test.tsx`, `apps/control-room/src/modules/analysis-eigensolve/EigensolvePlugin.test.tsx`

**Interfaces:**
- Consumes: `@/kernel/analysis`, `@/shared/domain/analysis/{magnonicsPhysics,spectroscopyFitting,modeDiagnostics,frequencyDomainChartModels}`, `@/shared/charts/ScientificEChart`, `@/shared/ui/*` (zero imports from `modules/analysis-plots` or sibling `modules/analysis-*` plugins — strict acyclic DAG).
- Produces:
  - `@/modules/analysis-dispersion/public`: default export `AnalyzeModulePlugin` (`id: "analysis.dispersion"`, 4 right tool panels: `Dispersion & KS | IFC & Caustics | 2D/3D Mode | Export & Python`)
  - `@/modules/analysis-resonance/public`: default export `AnalyzeModulePlugin` (`id: "analysis.resonance"`, 4 right tool panels: `FMR & Fits | Antenna / μ-BLS | 2D/3D Mode | Export & Python`)
  - `@/modules/analysis-eigensolve/public`: default export `AnalyzeModulePlugin` (`id: "analysis.eigensolve"`, 4 right tool panels: `Mode & Stiffness | Overlap & A/B | 2D/3D Mode | Export & Python`)

- [ ] **Step 1: Write failing plugin tests (including Review Focus #4, Decision 2B & Call E)**

Assert:
- `DispersionPlugin.test.tsx` (**Review Focus #4 & Decision 2B**): with known Permalloy material params and no 2D `k_grid` dataset, auto-renders 3D Kalinikos–Slavin + DMI surface, projected base IFCs, 2D IFC + caustics ($\kappa_{\text{IFC}}=0$) with explicit `ANALYTIC MODEL` badge & toggle, overlays available 1D simulated points, renders smooth DE `|v_g(k)|` across `k=0` (no downward cusp dip), and clicking an analytic-only point emits `analyticOnlyNotice: true` without throwing. Consumes `DerivedDataset` (`dsf_3d` / `dispersion_2d_ifc`) from `derivedDatasetRegistry` immediately when present.
- `ResonancePlugin.test.tsx` (**Decision 2B**): plots separated $\chi''(f)$ & $\chi'(f)$, runs Virtual Antenna re-weighting (`Uniform | Microstrip | CPW | μ-BLS`), performs inline A/B cursor Lorentzian/Dyson fit, renders `ANALYTIC MODEL` Kittel & Gilbert curves from known material params, and consumes `folder_sweep_map` $P(\text{param}, f)$ from `derivedDatasetRegistry`.
- `EigensolvePlugin.test.tsx` (**Decision 2B & Call E**): sorts Mode Thumbnail Strip by `f | η_ν | V_eff/V | α_eff`; renders explicit `unsupported` state (never fake % bars!) when server stiffness is absent OR strictly `APPROXIMATE (Client)` when client estimate is enabled; enforces configurable bounded LRU bulk mode loading cap (`maxModes` / `maxBytes`) with progress indicator for overlap matrix $|\langle i|j\rangle|$; clicking cell `(i, j)` sets `activeResultFieldRef` + `secondaryResultFieldRef` and switches `splitMode` to `"compare-ab"`.

- [ ] **Step 2: Run tests to verify they fail**

Expected: FAIL.

- [ ] **Step 3: Implement `analysis-dispersion`, `analysis-resonance`, and `analysis-eigensolve` plugins**

Ensure all Canvas2D 3D dispersion / IFC / heatmap renders use `0` `shadowBlur`/`shadowColor`, `0` WebGL contexts, and `0` cross-plugin imports.

- [ ] **Step 4: Run tests to verify pass**

Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add apps/control-room/src/modules/analysis-dispersion/ apps/control-room/src/modules/analysis-resonance/ apps/control-room/src/modules/analysis-eigensolve/
git commit -m "feat(analysis-plugins): implement dispersion (3D/IFC/KS), resonance (FMR/antenna/fits), and eigensolve plugins"
```

---

### Task 6: `modules/analysis-postprocess` (Single + Folder Batch) & `analysis-time-domain` Deprecation

**Files:**
- Create: `apps/control-room/src/modules/analysis-postprocess/postprocessAnalysisPlugin.tsx`
- Create: `apps/control-room/src/modules/analysis-postprocess/components/TrajectoryInspectorStrip.tsx` (`shape`, $\Delta t$, $f_{\text{Nyq}}$, $k_{\max}$, chunked size, uniform-sampling badge)
- Create: `apps/control-room/src/modules/analysis-postprocess/components/PipelineBuilderCard.tsx` (`[t₀, t₁]` sliders over live `⟨m_z(t)⟩` preview, `initial | mean | raw` baseline, absorber ROI crop + live `roi_box` indicator from 2D brush, `Hann | Blackman-Harris | Kaiser | Rect`, `1× | 2× | 4×` zero-pad, 5 transform buttons, `"Run Pipeline → Add to Results"`, `"Copy Python (zarr/h5py)"`)
- Create: `apps/control-room/src/modules/analysis-postprocess/components/FolderBatchRunnerPanel.tsx` (sweep-param editor, `P(param, f)` sweep map vs `Multi-Run Curve Overlay` toggle, progress bar + `Cancel`, per-file failure summary, 1-click `"Open in FMR"` / `"Open in Dispersion"`)
- Create: `apps/control-room/src/modules/analysis-postprocess/components/PostprocessLeftPanel.tsx` & `PostprocessRightToolPanels.tsx` (`Pipeline & Window | Transform & Batch | 2D/3D Mode | Export & Python (zarr/h5py)`)
- Create: `apps/control-room/src/modules/analysis-postprocess/optionalPluginsCatalog.ts` (extensible `+` slot optional manifests: `Transmission S₂₁(f)`, `Magnon Optics`, `Nonlinear STO`)
- Create: `apps/control-room/src/modules/analysis-postprocess/public.ts`
- Modify: `apps/control-room/src/modules/analysis-time-domain/timeDomainAnalysisModule.ts` & `public.ts` (clean deprecation re-export forwarding to `analysis-postprocess` so zero stale imports break)
- Test: `apps/control-room/src/modules/analysis-postprocess/TrajectoryPostprocessPlugin.test.tsx`

**Interfaces:**
- Consumes: `@/kernel/analysis` (`analysisContextStore`, `derivedDatasetRegistry`, `runFolderBatchRecipe`, `createAnalysisPersistenceAdapter`, `ANALYZE_MODULE_REGISTRY`), `@/shared/domain/analysis/trajectoryPostprocessingApi`.
- Produces:
  - `@/modules/analysis-postprocess/public`: default export `AnalyzeModulePlugin` (`id: "analysis.postprocess"`), named `OPTIONAL_ANALYZE_MANIFESTS`

- [ ] **Step 1: Write failing tests (including Review Focus #2)**

Assert:
- Single trajectory flow: inspects `.zarr` metadata, adjusts `[t₀, t₁]` and `roi_box`, runs `temporal_fft` → clicking a peak loads `TrajectoryModeSlice2D` into `activeResultFieldRef`; runs `dispersion_3d` → `"Open in Dispersion"` publishes `DerivedDataset` (`dsf_3d`) and invokes `analyze.openForSource({ moduleId: "analysis.dispersion", derivedDatasetId })`; `"Copy Python (zarr/h5py)"` emits exact spec params.
- Folder Batch flow (**Review Focus #2**): opens `folder-batch`, runs `sweep-map` recipe with progress updates, handles 1 corrupt member cleanly while publishing `folder_sweep_map` to `derivedDatasetRegistry`, cancels cleanly via `Cancel`, and persists recipe via `AnalysisPersistenceAdapter`.

- [ ] **Step 2: Run tests to verify they fail**

Expected: FAIL.

- [ ] **Step 3: Implement `modules/analysis-postprocess/**` and clean deprecation alias in `modules/analysis-time-domain/**`**

- [ ] **Step 4: Run tests to verify pass**

Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add apps/control-room/src/modules/analysis-postprocess/ apps/control-room/src/modules/analysis-time-domain/
git commit -m "feat(analysis-postprocess): implement single Zarr/H5 & Folder Batch Recipe Runner plugin"
```

---

### Task 7: COMSOL Living Links (`Model Builder`, `Stage Inspectors`, Study Commands & `Results` Ribbon)

**Files:**
- Create: `apps/control-room/src/modules/explorer/builders/modelResultsShortcuts.ts` (lightweight 6-item `Results` shortcut branch at bottom of `Session Model`)
- Modify: `apps/control-room/src/modules/explorer/builders/buildModelTree.ts` (append lightweight `Results` shortcut branch below `Study`)
- Modify: `apps/control-room/src/modules/explorer/builders/study/studyExplorerNodes.ts` & `studyStageCommon.ts` (attach `StageResultLink` badge for ready & running/partial stages + `"Open in Analyze → <Module>"` context command)
- Modify: `apps/control-room/src/modules/explorer/builders/resultsExplorerNodes.ts` (remove unconditional permanent `contract gap` nodes `Analysis Views unavailable`/`Derived Values unavailable`; format mode leaves with physical SI units `Mode 1 · 12.03 GHz`)
- Modify: `apps/control-room/src/modules/explorer/builders/objectExplorerNodes.ts` (remove hidden `Model → Object → Active Analysis Overlay` injection)
- Modify: `apps/control-room/src/modules/explorer/ExplorerModule.tsx` (remove destructive `resultContextIsCurrent` wipe around lines 807–828; stop auto-yanking Explorer from `Results` to `Model` around line 920; wire shortcut clicks to `analyze.openForSource`)
- Modify: `apps/control-room/src/modules/inspector/panels/stages/StageSharedControls.tsx`, `HysteresisStageSpec.tsx`, and `inspectors/study/stages/*.tsx` (replace non-clickable `Artifacts:` text in `StageLiveTelemetryPanel` with actionable `"Open in Analyze → <Module>"` + `"Open Live Charts"` CTAs; route `"Preview last saved result"` `openStudyResult` to `analyze.openForSource` instead of hijacking `viewport-3d`; retire embedded `Live & Results` tab duplication in `HysteresisStageSpec`)
- Modify: `apps/control-room/src/kernel/runtime/studyRuntimeCommandContributions.ts:3548-3606` (re-enable all 6 disabled `study.open-*` commands via `analyze.openForSource` + real capability gates)
- Modify: `apps/control-room/src/modules/ribbon/ribbonContributions.tsx:798-870` & `ribbonCommands.ts` (restore modular `Results` Ribbon tab: `Analyze | Compare | Layout | Export`, remove `preview: true` dead groups, surface active `AnalyzeModulePlugin.commands` when in `Analyze`)
- Test: `apps/control-room/src/modules/explorer/builders/modelResultsShortcuts.test.ts`, update `resultsExplorerNodes.test.ts` & `objectExplorerNodes.*.test.ts`, `ribbonContributions.results.test.ts`

**Interfaces:**
- Consumes: `@/kernel/analysis` (`OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID`, `AnalyzeModuleId`, `AnalysisSource`).
- Produces: `buildModelResultsShortcutsNode(snapshot, capabilities)`, `resolveStageAnalyzeTarget(stageKind, stageConfig): AnalyzeModuleId`, clickable `StageResultLink` metadata on stage nodes, re-enabled `study.open-*` commands, live modular `Results` Ribbon tab.

- [ ] **Step 1: Write failing tests for living links & cleanup**

Assert:
- `buildModelTree` appends `model:results:shortcuts` below `model:study` with only applicable physics shortcuts + always-visible `All Runs & Folders…`; zero `SolutionSet`/`Member`/`contract gap` nodes.
- Stage nodes for `eigenmodes`, `frequency_response`, `fft_response`, `hysteresis`, `run` (both `completed` and `running` with partial frames) carry `StageResultLink` mapping 1:1 to target `AnalyzeModuleId`.
- `ExplorerModule` does NOT wipe analysis datasets when a saved run is selected (`resultContextIsCurrent` removed) and does NOT jump back to `Model` on mode focus.
- All 6 `study.open-*` commands report `isEnabled: true` when matching capabilities exist and dispatch `analyze.openForSource`.
- `Results` Ribbon tab renders real `Analyze | Compare | Layout | Export` groups without stripping them as placeholders.

- [ ] **Step 2: Run tests to verify they fail**

Expected: FAIL.

- [ ] **Step 3: Implement COMSOL living links across `explorer/**`, stage inspectors, `studyRuntimeCommandContributions.ts`, and `ribbon/**`**

- [ ] **Step 4: Run tests to verify pass**

Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add apps/control-room/src/modules/explorer/ apps/control-room/src/modules/inspector/panels/stages/ apps/control-room/src/modules/inspector/inspectors/study/stages/ apps/control-room/src/kernel/runtime/studyRuntimeCommandContributions.ts apps/control-room/src/modules/ribbon/
git commit -m "feat(living-links): add COMSOL Model Builder Results shortcuts, StageResultLink CTAs, and modular Results Ribbon"
```

---

### Task 8: Unified Shell, Contextual Side Rails, Single-Row `ViewportTabHost`, `FieldMapModule` Fix, `Inspector` Cleanup & `StartScreen` Empty-Session Launch

**Files:**
- Modify: `apps/control-room/src/kernel/layout/LayoutController.ts:134-199` (change `validCompanion` to swap `primary ↔ companion` when selecting the active companion tab on Live tabs; clear live companion cleanly when entering `analysis-plots` so `AnalyzeStudioHost` exclusively owns its Master–Detail split)
- Modify: `apps/control-room/src/kernel/layout/ViewportTabHost.model.ts` (keep `CURATED_SPLIT_PRESETS` strictly Live-only: `3D + 2D`, `3D + Live Charts`, `2D + Live Charts`; remove any `analysis-plots` companion pairing)
- Modify: `apps/control-room/src/kernel/layout/ViewportTabHost.tsx` (single-row `flex-wrap: nowrap` tabs with visible short labels `3D View | 2D View | Live Charts | Analyze`, `[aria-selected="true"]::after` border underline, `IntersectionObserver` + `visibility: hidden` overflow `menu`, right-side slot mounting `AnalyzeTopBarControls` ONLY in `Analyze`, sets `--fm-workspace-surface` & `data-workspace-surface`)
- Modify: `apps/control-room/src/kernel/layout/WorkspaceSideRail.tsx` (3-zone Left Rail + 2-zone Right Rail with `<hr class="fm-rail-sep" />`, `role="toolbar" aria-orientation="vertical"`, `focusgroup="toolbar vertical wrap"` + `useToolbarRovingFocus`, `aria-pressed`, `aria-disabled`, orthogonal tooltip positioning; preserves Live `Model | Resources | Live charts | Helper | Jobs | Diagnostics | Errors` and Live Right `Selection` + `tab:*` | `3D View | Export`; swaps ONLY middle zones to Mauve `ANALYZE_MODULE_REGISTRY` + `+` popover and active module's `RightToolPanels[]` when `Analyze` is active)
- Modify: `apps/control-room/src/kernel/layout/WorkspaceDockLayout.tsx`, `WorkspaceShellClient.tsx`, `SlotHost.model.ts` (unify `SavedResultsWorkspaceShell` & `ProjectWorkspaceShell` into single parameterized `WorkspaceShell` supporting `workspaceSessionMode: "live-session" | "empty-session" | "project-readonly" | "standalone-folder"`; mount active `AnalyzeModulePlugin.LeftPanel` in left drawer when in Analyze; fix `layout.openSavedResults()` to invoke `analyze.openForSource`)
- Modify: `apps/control-room/src/modules/field-map/FieldMapModule.tsx:161` (replace non-reactive `layout.get().activeViewportMainModuleId === "field-map"` with reactive `useLayoutSelector((l) => l.activeViewportMainModuleId === "field-map" || l.viewportCompanion?.moduleId === "field-map")`; do NOT touch `PlanarToolbar`!)
- Modify: `apps/control-room/src/modules/viewport-3d/Viewport3DModule.tsx:487-490` (remove `SavedResultsPlaybackViewport` hijack — `Viewport3DModule` always renders pure Live 3D)
- Modify: `apps/control-room/src/modules/inspector/InspectorModule.tsx`, `InspectorContexts.tsx`, `routes/studyResultsStartRoutes.tsx`, `inspectors/results/resonance/*`, `inspectors/results/playback/playbackShared.tsx`, `panels/frequency-domain/EigenModeInspectorPanel.tsx`, `panels/mode-visualization/ModeVisualizationOverviewPanel.tsx` (keep `Selection` `forceMount`+`hidden`+`inert` + add `AnalyzeRightToolOutlet`; replace cramped 200px mini-charts with summary + `"Open in Analyze → <Module>"` CTA; retire `ModeHarmonicPhaseControls` `rAF` and `FrequencyDomainModeDisplayControls`; bind `ModeVisualizationOverviewPanel` to `AnalysisContextStore.activeResultFieldRef`; register `object.mode_visualization.{group,field,view}`; wire real export in `PostprocessingModelInspectorView`)
- Modify: `apps/control-room/src/modules/start/StartScreen.tsx`, `OpenSavedRunForm.tsx` (add `"Open Analyze Studio (Empty Session)"` and folder/batch launch actions calling `analyze.openForSource` without starting a live session)
- Modify: `apps/control-room/src/modules/status-bar/StatusBarModule.tsx` (display `Live Session` vs `Analyze (No Session)` / active source label & batch status across all 4 shell modes)
- Modify: `apps/control-room/src/modules/registry.ts` (retire `resultsNavigatorManifest` from `REGISTERED_MODULES`)
- Test: `LayoutController.swap.test.ts`, `ViewportTabHost.responsive.test.tsx`, `WorkspaceSideRail.rovingFocus.test.tsx`, `WorkspaceSideRail.and.InspectorContexts.test.tsx`, `WorkspaceShell.emptySession.test.tsx`, `FieldMapModule.companion.test.tsx`

**Interfaces:**
- Consumes: `@/kernel/analysis`, `@/modules/analysis-plots/public` (`AnalyzeTopBarControls`).
- Produces: unified `WorkspaceShell` (`workspaceSessionMode`), contextual 3-zone/2-zone `WorkspaceSideRail`, single-row overflow-safe `ViewportTabHost`, pure Live `Viewport3DModule`, companion-reactive `FieldMapModule`, clean `InspectorContexts` preserving `Selection` + `tab:*`.

- [ ] **Step 1: Write failing tests (including Review Focus #1, #3 & #5)**

Assert:
- `LayoutController.swap.test.ts`: when `primary = "viewport-3d"` and `companion = "field-map"`, calling `setActiveViewportMainModule("field-map")` swaps to `primary = "field-map"`, `companion = "viewport-3d"` (never drops split!); switching to `"analysis-plots"` suspends/clears live companion so zero dual-split exists.
- `ViewportTabHost.responsive.test.tsx` (**Review Focus #5**): renders visible text labels on single row with `[aria-selected="true"]`, moves overflowing controls into `menu` cleanly at `900px` / `1280px` with zero wrapping, mounts `AnalyzeTopBarControls` only when `Analyze` is active, and keeps `CURATED_SPLIT_PRESETS` strictly Live-only.
- `WorkspaceSideRail.rovingFocus.test.tsx` (**Review Focus #5**): `role="toolbar" aria-orientation="vertical"`, `ArrowDown`/`ArrowUp`/`Home`/`End` move focus smoothly across zone dividers, Live tabs render `Model | Resources | Live charts | Helper | Jobs | Diagnostics | Errors` and `Selection` (+ `tab:*`) | `3D View | Export`, and `Analyze` swaps ONLY middle zones to Mauve `ANALYZE_MODULE_REGISTRY` + active plugin's `RightToolPanels[]`.
- `WorkspaceSideRail.and.InspectorContexts.test.tsx` (**Review Focus #3**): dirty input value, active object `tab:*` sub-tab, and scrollTop inside `SelectionInspectorOutlet` survive switching to `Analyze` → cycling 3 Mauve modules → returning to `Selection` (same DOM node reference, `hidden` + `inert` toggled without unmount).
- `WorkspaceShell.emptySession.test.tsx` (**Review Focus #1**): launching with `sessionState === "no-session"` and active `Analyze` mounts `AnalyzeStudioHost` + Mauve rails + `StatusBarModule` with Live tabs marked `aria-disabled="true"` (zero `"Field preview is not available yet"` dead screen!).
- `FieldMapModule.companion.test.tsx`: `FieldMapModule` activates its visualization resource when mounted as `viewportCompanion.moduleId === "field-map"` alongside `viewport-3d`.

- [ ] **Step 2: Run tests to verify they fail**

Expected: FAIL.

- [ ] **Step 3: Implement layout, side-rail, shell unification, `FieldMapModule` fix, `Viewport3DModule` Live isolation, `Inspector` cleanup, `StartScreen` & `StatusBar`**

Update `inspectorDesignSystemContract.test.ts` ONLY if an assertion references the retired legacy mode-control path; preserve every design-system invariant (`VisualizationTargetInspectorPanel`, zero `<select>`, zero `InspectorSection`).

- [ ] **Step 4: Run tests to verify pass**

Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add apps/control-room/src/kernel/layout/ apps/control-room/src/modules/field-map/ apps/control-room/src/modules/viewport-3d/ apps/control-room/src/modules/inspector/ apps/control-room/src/modules/start/ apps/control-room/src/modules/status-bar/ apps/control-room/src/modules/registry.ts
git commit -m "feat(shell): unify WorkspaceShell (empty-session Analyze), contextual Mauve rails, live-only splits, and Inspector cleanup"
```

---

## Wave 3 — Specification Sync, Architecture Gate & Full Verification

### Task 9: Sync Frontend-v2 Specs (`11`, `16`, `32`) & Add Modularity Architecture Test

**Files:**
- Create: `apps/control-room/src/kernel/analysis/analyzeModuleRegistry.architecture.test.ts`
- Modify: `docs/specs/frontend-v2/11-explorer-view.md` (document lightweight `Model Builder → Results` shortcuts, `StageResultLink`, 3-zone contextual Left Rail preserving Live tabs + Mauve `ANALYZE_MODULE_REGISTRY` in `Analyze`, retirement of `results-navigator` / `resultContextIsCurrent` wipe / `contract gap` nodes / `Model → Active Analysis Overlay` detour)
- Modify: `docs/specs/frontend-v2/16-charts-analysis-module.md` (document Hybrid A+B `AnalyzeStudioHost`, 6 modular plugins, `ANALYTIC MODEL` Decision 2B, Canvas2D Z-sorted `Analyze 3D` 1-WebGL-context strategy, single split system, Folder Batch Zarr/H5 — **strictly preserving every string/regex invariant checked by `liveChartsOwnershipArchitecture.test.ts`**!)
- Modify: `docs/specs/frontend-v2/32-results-analysis-feature-modules.md` (document supersession of ADR 0054 by `kernel/analysis/` + `ANALYZE_MODULE_REGISTRY`, `AnalyzeModulePlugin` contract, 6 core plugins + `+` slot, `AnalysisPersistenceAdapter` for sessionless sidecar `.fullmag-analysis.json` + live `PostprocessingDefinition`, and canonical `ModeVisualizationOverviewPanel` driving `ActiveResultFieldRef`)

**Interfaces:**
- Consumes: `apps/control-room/src/modules/live-charts/liveChartsOwnershipArchitecture.test.ts`, `apps/control-room/src/modules/inspector/inspectorDesignSystemContract.test.ts`, `docs/superpowers/specs/2026-11-26-whole-app-analyze-integration-design.md`.
- Produces: updated frontend-v2 contracts (`11`, `16`, `32`) + automated architecture guard `analyzeModuleRegistry.architecture.test.ts`.

- [ ] **Step 1: Write `analyzeModuleRegistry.architecture.test.ts`**

Static + runtime AST/source assertions verifying:
- `AnalyzeStudioHost` (`modules/analysis-plots/`) has zero imports from `modules/analysis-{runs,dispersion,resonance,eigensolve,hysteresis,postprocess}` (only `@/kernel/analysis`).
- Each of the 6 `modules/analysis-*` directories has zero imports from any sibling `modules/analysis-*` directory.
- Registering a mock plugin `{ id: "analysis.mock-test", core: false, ... }` into `ANALYZE_MODULE_REGISTRY` exposes it cleanly to rail & host without editing shell code.
- `ViewportTabHost.model.ts` contains zero `analysis-plots` entries in `CURATED_SPLIT_PRESETS` and keeps `isWebGlViewportModule` returning `true` strictly for `"viewport-3d"`.

- [ ] **Step 2: Update `11-explorer-view.md`, `16-charts-analysis-module.md`, and `32-results-analysis-feature-modules.md`**

In `16-charts-analysis-module.md`, verify verbatim preservation of:
- `"Live Charts"`, `"Analysis"`, `"Quick Chart"`, `"explicit selected dataset"`
- `"Each mounted chart or comparison pane owns at most one ECharts instance"` and `"Comparison surface intentionally owns two pane instances"`
- Zero lines matching `/Analysis[^\n]*(?:Follow\/Pause|live table|implicitly follows)/i` or `/Quick Chart[^\n]*MountedModule\(analysis-plots/i` or `"Each mounted surface owns at most one instance"`.

- [ ] **Step 3: Run architecture test suites**

Run: `liveChartsOwnershipArchitecture.test.ts`, `inspectorDesignSystemContract.test.ts`, `analyzeModuleRegistry.architecture.test.ts`
Expected: PASS (100% green).

- [ ] **Step 4: Commit**

```bash
git add docs/specs/frontend-v2/11-explorer-view.md docs/specs/frontend-v2/16-charts-analysis-module.md docs/specs/frontend-v2/32-results-analysis-feature-modules.md apps/control-room/src/kernel/analysis/analyzeModuleRegistry.architecture.test.ts
git commit -m "docs(specs): sync frontend-v2 specs (11/16/32) and add Analyze modularity architecture test"
```

---

### Task 10: Full Cross-Stack Verification Gate

**Files:**
- Read-only verification across all touched Rust, TypeScript, CSS, and specification files.

**Interfaces:**
- Consumes: deliverables of Tasks 1–9.
- Produces: verified green build/test/hygiene report ready for browser QA in Docker DEV.

- [ ] **Step 1: Run Rust compilation & full analysis test suite**

Run:
```bash
CARGO_INCREMENTAL=0 cargo check -p fullmag-api --lib --bin fullmag-api \
  && CARGO_INCREMENTAL=0 cargo test -p fullmag-api --bin fullmag-api trajectory_postprocessing \
  && CARGO_INCREMENTAL=0 cargo test -p fullmag-api --bin fullmag-api sessionless_data \
  && CARGO_INCREMENTAL=0 cargo test -p fullmag-api --bin fullmag-api router_v2::handlers::analysis::results::
```
Expected: PASS (`0` errors, `0` warnings in `fullmag-api`, all tests green).

- [ ] **Step 2: Run Control Room API hygiene, TS unit tests, and architecture tests**

Run:
```bash
cd apps/control-room \
  && node scripts/check-api-hygiene.mjs
```
Plus run all new & modified TS test suites (`shared/domain/analysis/*.test.ts`, `kernel/analysis/*.test.ts`, `modules/analysis-*/**/*.test.{ts,tsx}`, `kernel/layout/*.test.{ts,tsx}`, `modules/explorer/**/*.test.{ts,tsx}`, `modules/live-charts/liveChartsOwnershipArchitecture.test.ts`, `modules/inspector/inspectorDesignSystemContract.test.ts`) using Vitest (when `node_modules` is present) or Node v24 native TS execution.
Expected: PASS (`0` failures).

- [ ] **Step 3: Run static UI/CSS/MWG hygiene audit**

Run static grep scan over all modified/new files in `apps/control-room/src/` verifying:
- `0` occurrences of `shadowBlur` or `shadowColor`
- `0` occurrences of `[data-state="active"]`
- `0` raw hex/rgb color literals in `src/design/styles/analysis-plots.css` or `src/modules/analysis-*/`
- `0` `Math.min(...` / `Math.max(...` array spreads in analysis code
- `0` cross-plugin imports across `modules/analysis-*`
- `0` edits inside `apps/legacy_web` or `generated/`

Expected: PASS (`0` violations).

- [ ] **Step 4: Hand off to browser & Docker qualification (post-unit-gate)**

Report exact pass counts and flag Docker-only follow-up checks (`just docker-dev-codegen`, `pnpm --filter control-room typecheck && lint --max-warnings=0`, and Playwright Mocha/Latte `1440×900` / `1280×800` / `900×800` WebGL `1/1` & `Selection` stability smoke) clearly as pending until run in the Docker DEV container.
