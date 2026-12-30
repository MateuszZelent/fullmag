# Frontend v2 — Live Charts, Analysis, and Quick Chart

**Status:** Implemented ownership contract; pure shadcn/ui Live Charts redesign, unified data plane, and ADR 0096 Modular Analyze Studio + Analytical Model Library (Stage 1A–4 implemented; monolithic `analysis.postprocess` retired from active UI; acceptance evidence in `docs/architecture/analyze-studio-masterplan.md`)

**Date:** 2026-12-30

**Phase:** 6 — modules/parity; this document does not declare global cutover

## 1. Product boundary

The workspace exposes three chart surfaces with different user intent and
lifecycle:

| Surface | Owner and slot | Data intent | Lifecycle |
|---|---|---|---|
| **Live Charts** | `live-charts`, `viewport-main` with Signal & Stage Browser | Active-run scalar time series such as normalized magnetization, energies, torque, convergence, and adaptive step telemetry | Follows relevant resource revisions while visible and can be paused explicitly. |
| **Analyze** | `analysis-plots` (`AnalyzeStudioHost`), `viewport-main` | Analysis of an **explicit selected dataset**, revisioned outputs or standalone analytical models | Loads only the chosen identity. The host owns the internal result split (`Solo`, `+ 2D`, `+ 3D`, `A vs B`). |
| **Quick Chart** | `transport-footer`, `panel-bottom` | Compact view of one explicitly pinned table descriptor (pinned from Live Charts or Analysis) | Mounted only while its footer tab is active; coexists with the spatial viewport |

Visible center modules may pair through `ViewportTabHost` under
[ADR 0091](../../adr/0091-bidirectional-python-script-authoring-and-surgical-sync.md).
The shell owns this outer split, focus and swapping. `AnalyzeStudioHost` owns
only the space inside its panel. A surviving 3D view keeps its single WebGL
context across a swap. Hidden charts release renderers and subscriptions.

The center modules do not import one another's store, controller, or components.
Quick Chart imports neither center module and does not select a center tab
automatically. The shared implementation boundary is `src/shared/analysis-charts`,
`src/shared/domain/analysis`, and `src/kernel/analysis`.

## 2. Data and scientific-trust contract

HTTP v2 resources are authoritative. Realtime events invalidate resource keys;
they do not carry canonical chart histories. Components use generated transport,
the typed `ControlRoomApi` facade, revision-aware resource hooks, and bounded
binary decoders. They do not call `fetch()`, assemble endpoint strings, poll, or
persist scientific payloads.

- **Unified scalar table data plane (`rows.bin`, `FMTB` v1):** Magnetization
  (`mx`, `my`, `mz`), energy terms (`e_ex`, `e_demag`, `e_ext`, `e_ani`,
  `e_dmi`, `e_rotated_dmi`, `e_total`), and solver convergence/step columns
  (`max_torque_Apm`, `max_torque_T`, `max_dm_dt`, `dt`) stream from the unified
  `data/tables/default/rows.bin` binary plane so multi-card Live Charts share a
  single X axis (`t` or `step`) and sample budget (with graceful fallback to the
  legacy energy history endpoint when energy columns are absent).
- **Sessionless and run-scoped postprocessing data plane (Decision 1B):**
  `crates/fullmag-api` serves sessionless `/v2/analysis/...` and
  `/v2/workspace/browse` routes alongside `/v2/sessions/current/...` aliases so
  `Analyze Studio` launches cleanly even in `empty-session`, `project-readonly`,
  and `standalone-folder` modes:
  - `GET /v2/workspace/browse?path=...` (plain-browser directory browsing with
    canonicalized host paths allowed and relative `..` / broken symlinks
    rejected);
  - `GET /v2/analysis/postprocessing/trajectories/list`,
    `POST .../inspect` (`< 50 ms` metadata-first for Zarr v2/v3, `.zarr.zip`,
    HDF5), `POST .../scan-folder` (`< 150 ms` sweep discovery), and
    `POST .../run` (5 `rustfft` transforms, out-of-core chunk reader, optional
    `roi_box: [x0, x1, y0, y1]` hashed into SHA-256 cache, Python `zarr`/`h5py`
    script export);
  - run/folder-scoped `FMVP v5` complex vector fields and `FMMT v2` surface
    meshes validated against the *run's* mesh, sessionless hysteresis details,
    `/v2/persistence/projects/{project_id}/runs/{run_id}` bridging in
    `results.rs`, and `GET/PUT /v2/analysis/persistence/sidecar`
    (`.fullmag-analysis.json` with `workspace.db` / `localStorage` fallback).
- **Column-aware `minmax_lttb` decimation:** Backend decimation in
  `crates/fullmag-api/src/router_v2/handlers/data/tables.rs` preserves bucket
  min/max extrema across the **requested Y columns** (union of per-column
  extrema in chronological order within the target point budget), preventing
  oscillating magnetization traces from being distorted when total energy is
  flat.
- **Physical units and SI scaling:** Normalized dimensionless quantities retain
  scale one and never receive an SI prefix. `SI_SCALES` and `chartUnits.ts`
  support prefixes down to femto (`f`, `1e-15`), atto (`a`, `1e-18`), and zepto
  (`z`, `1e-21`) so micromagnetic energies (`aJ / fJ / zJ`) and sub-picosecond
  timesteps (`fs`) format cleanly without disabling SI prefixes over wide
  dynamic ranges. Axes and tooltips display STIX Two Text physics symbols,
  Unicode minus (`−`), thin space (`\u2009`), and SI units. Incompatible
  physical dimensions are split into separate panes or explicitly labelled
  Twin Y (`Y1 | Y2`) axes.
- **Trustworthy states, provenance badges, and safety (Decision 2B & Call E):**
  Missing, unsupported, degraded, stale, loading, refreshing, and ready states
  remain distinct; a background refresh retains the previous plot and does not
  replace it with a blocking loading surface. Analytical model references
  (Kittel / Smit–Beljers, Kalinikos–Slavin, Damon–Eshbach, Herring–Kittel,
  Exchange-only, SAF Bilayer, Gilbert, Two-Magnon Arias–Mills, Thiele / Vortex
  Gyration) are strictly opt-in (`analyticOverlayEnabled` defaults to `false`;
  explicit `Link` / `Copy` / `Pin` bindings via the shared Analytical Model
  Library) and always carry an explicit **`ANALYTIC MODEL`** badge, separate
  `Validation Status` vs `Applicability Status`, a visibility
  toggle, and a clear click notice when no simulated spatial eigenmode exists;
  client-side stiffness estimates without solver terms are marked strictly
  `unsupported` or **`APPROXIMATE (Client)`**. Bulk `FMVP v5` mode loading is
  bounded by a configurable LRU memory/mode cap with lazy streaming and
  progress feedback. User-facing labels never render `"unknown"` or UTF-8
  Mojibake. Large numeric arrays are never spread into `Math.min(...arr)` /
  `Math.max(...arr)` (explicit loops are used across chart models and
  `FooterTelemetry.tsx`).

Decoded numeric arrays belong to the resource/cache lease (`DerivedPayloadCache`
LRU or resource hooks). Stores contain only bounded identities, display
preferences, ranges, and semantic selections. Local series, cursor, legend,
range, and display-unit changes do not trigger a network request when the
required resource window is already available.

## 3. Live Charts ownership and shell integration

Live Charts owns active-run time-series observation:

- the active table/resource descriptor and revision-aware request composition;
- `selectedSeriesIds` as the only visibility owner, including an empty selection;
- Follow/Pause (`+N new · Resume` badge while paused), bounded range,
  target-point, and display-unit preferences in `fm:live-chart-preferences:v1`;
- **Hero `(1+2)` default Overview layout:** wide `Magnetization ⟨m⟩(t)` hero
  card above side-by-side `Energies` and `Convergence` (default **Log Y**)
  cards, plus `Stack`, `2×2` (adding `Adaptive Step Δt`), and per-pane expand
  (`⤢`) with `@container` responsive collapse and zero nested scrollbars;
- **Dynamic study-module tabs:** `Overview | ⟨m⟩ | E | τ` are always available;
  contextual study-module views (such as `Hysteresis M(H)` or `FMR χ″(f)`) are
  **never hardcoded** on permanently and mount dynamically only when active in
  the current `Study` / `StageExecutionResource` / session capabilities;
- **Twin Y (`Y1 | Y2`) and direct axis manipulation:** one-click Single Y ↔ Twin
  Y toggle on multi-scale cards (`Magnetization`, `Energies`), click-to-assign
  series between `Y1` and `Y2`, Shift+click hide/solo, hover trace isolation
  with zero glow, direct axis-gutter drag/wheel scrubbing on `X`/`Y1`/`Y2`,
  box-zoom on plot, compact `Axes` numeric bounds popover, and `Fit` /
  double-click resetting both ECharts zoom and server-side `fixed` range plus
  manual Y bounds;
- **Synchronized instrumentation:** linked crosshairs via `echarts.connect`,
  clickable Stage Timeline Ribbon, synchronized **A/B delta cursors** (`t_A`,
  `t_B`, `Δt`, `1/Δt`, `Δy`), toggleable X-axis overview minimap brush, and
  export/handoff actions (`CSV`, `PNG`, `Pin to Quick Chart`, `Send [t_A, t_B]
  to FFT`);
- **Left Icon Rail `Live charts` tab (`explorerTabs.ts`):** mounts the exported
  `LiveChartSignalBrowser` panel inside the Explorer drawer (`frontend.md` §4)
  without auto-hijacking the right Inspector on mount or preset change. Point
  selection updates the Inspector only on explicit user click, storing true
  physical `{ xSI, ySI, unit, seriesId, seriesLabel, stageLabel, pointIndex }`
  in `selection.ref`.

Live Charts does not own postprocessing comparison datasets, artifact selection,
the Quick Chart workspace store, or 3D viewport state.

## 4. Analysis ownership

[Analyze Studio](36-analyze-studio.md) defines the multi-instance target.
The host selects an instance and its output revision. Opening a chart reads
existing data. Each computation requires an explicit command. Analytical
references are opt-in and a model can be evaluated without a simulation.
The following Hybrid A+B details describe the starting point for migration.

### Hybrid A+B implementation

Analysis requires an explicit selected dataset, run, folder batch, or
standalone `.zarr`/`.h5` identity bound in `AnalysisContextStore` before
loading simulated data (with explicit `ANALYTIC MODEL` overlays allowed from
known material parameters). The chosen view must match the active source or
derived dataset manifest; a loading or mismatched manifest fails closed and
cannot start another family's requests.

- **Thin physics-free host (`AnalyzeStudioHost` in `modules/analysis-plots`):**
  Retires legacy dual-stack rendering (`AnalysisResultProjectionSurface` over
  legacy panels) and the read-only header. Renders the active plugin lazily via
  `ANALYZE_MODULE_REGISTRY` inside an isolated error boundary, provides
  right-side top-bar controls (`[Charts | Analyze 2D | Analyze 3D]` +
  `[Solo | + 2D | + 3D | A vs B]`) in `ViewportTabHost`'s single top row, and
  coordinates bidirectional `Plot ↔ Space ROI` brushing with
  `SpatialModeViewerPane`.
- **6 self-contained core domain plugins (zero cross-plugin imports) + `+` slot:**
  1. `modules/analysis-runs` (`analysis.runs`) — flat `Results & Sweeps` shelf,
     `DirectoryBrowserDialog`, `[+ Compare]` pins (max 4), `Provenance`, saved
     recipes via `AnalysisPersistenceAdapter`.
  2. `modules/analysis-dispersion` (`analysis.dispersion`) — rotatable Canvas2D
     Z-sorted 3D $f(k_z, k_y)$ surface (`0` WebGL) with color-matched base IFC
     projection, dashed ROI box, draggable $f_0$ plane, 3 regimes (`Dipolar
     DE/BV`, `Exchange Wide`, `OOP FVMSW`), PSSW $n=1$, 3D slab/$\mathbf{H}_0$
     gizmo; linked 2D Marching Squares IFC with smooth $\mathbf{v}_g$
     (one-sided at $k=0$), automatic caustic detector ($\kappa_{\text{IFC}}=0$,
     $\pm\theta_c$, focusing gain, walk-off $\psi$), DMI non-reciprocity
     $\Delta f(\mathbf{k})$ / $f(-\mathbf{k})$ ghost; 1D $f(k)$ + twin
     $|v_g(k)|$ + $S(k, f)$ cut; auto `ANALYTIC MODEL` Kalinikos–Slavin layer.
  3. `modules/analysis-resonance` (`analysis.resonance`) — separated $\chi'(f)$
     and $\chi''(f)$ + $P_{\text{abs}}(f)$ + $\arg\chi(f)$, TetraX Virtual
     Antenna / $\mu$-BLS re-weighting (`Uniform | Microstrip | CPW | μ-BLS`),
     inline A/B Lorentzian/Dyson fit, 2D $P(H_0, f)$ / lock-in $dP/dH$ map with
     Kittel fit & `ANALYTIC MODEL`, and $\Delta f(f)$ Gilbert $\alpha$ + TMS.
  4. `modules/analysis-eigensolve` (`analysis.eigensolve`) — sortable Visual
     Mode Thumbnail Strip (`f | η_ν | V_eff/V | α_eff`), `frontend.md` §9
     diverging signed dynamic stiffness $\Delta E_{\nu,I}$ (`unsupported` or
     `APPROXIMATE (Client)` when server terms are absent), clickable $N\times N$
     overlap matrix $|\langle i|j\rangle|$ opening `Mode A vs B` with $2g$,
     Verba–Körber $\mathcal{E}_\nu$, $V_{\text{eff}}/V$, $\tau_\nu$,
     $L_{\text{dec}}$, and Call E bounded LRU bulk `FMVP v5` loading.
  5. `modules/analysis-hysteresis` (`analysis.hysteresis`) — sessionless $M(H)$
     loops/branches/minor loops ($H_c^\pm, M_r^\pm, H_{\text{sat}}$) and
     archived non-live scalar traces ($E(t), \langle\mathbf{m}(t)\rangle$) bound
     directly to `AnalysisContextStore` with in-place domain-state preview.
  6. `modules/analysis-postprocess` (`analysis.postprocess`, superseding
     `analysis-time-domain`) — single `.zarr`/`.h5` and **Folder Batch Recipe
     Runner** (`P(param, f)` sweep map + `Multi-Run Curve Overlay` via
     `FolderBatchOrchestrator` with `concurrency = 2..4`, `AbortController`,
     and SHA-256 cache reuse), `[t₀, t₁]` trim, baseline, absorber ROI +
     `roi_box`, windowing, zero-pad, 5 transforms (`Temporal FFT` + mode slice,
     `2D S(k, f)`, `3D S(k_z, k_y, f)` → Dispersion handoff, `STFT P(t, f)`,
     `Core / Skyrmion Q(t)`), `DerivedDatasetRegistry` chaining, and Python
     (`zarr`/`h5py`) script export.
- **Unified Canvas2D `SpatialModeViewerPane` (`ActiveResultFieldRef`):**
  Renders `Analyze 2D` (slice + `marchingSquares` nodal lines + docked 1D chord
  cut + `Space → Plot` `roi_box` brush), `Analyze 3D` (Z-sorted Canvas2D
  supporting regular FDM/Zarr grids and unstructured FEM `FMMT v2`/`FMVP v5`
  triangles driven by `AnalysisFieldOverlayPhaseClock`), and `Mode A vs B`
  (strict 1:1 nanodisk aspect) with `0` extra WebGL contexts (`|m̃|`,
  amplitude-masked `twilight` `φ`, animated `Re[m̃ e^(−iφ)]`, Stokes `s₃`).
- **Consolidated 2-zone Right Rail:** Preserves `Selection` (`forceMount` +
  `hidden` + `inert` + dynamic object `tab:*` sub-tabs) in Zone 1 and swaps Zone
  2 to the active plugin's Mauve `RightToolPanels[]` only while `Analyze` is
  active (retiring cramped 200px Inspector mini-charts and duplicate phase
  controls).

Analysis owns `fm:analysis-view-preferences:v2`, `AnalysisContextStore`,
`DerivedDatasetRegistry`, comparison pins, display units, fixed range,
provenance, point selection, and explicit export/pin commands. It never reuses
Live Charts preferences or tail controls.

## 5. Quick Chart ownership

`transport-footer` (`FooterModule.tsx`) is the only `panel-bottom` manifest
owner. Quick Chart uses `quickChartWorkspaceStore`, a bounded descriptor parser,
shared chart contracts, and table resource hooks. Both Live Charts and Analysis
may pin descriptors to Quick Chart; `FooterModule.tsx` presents clean source and
signal labels (never `"unknown"`), an unpin control, and a direct jump back to
Live Charts when applicable. New descriptors contain `selectedSeriesIds`; no new
writer emits `yAxisIds`. Empty selection performs no request and creates no
ECharts instance.

Opening, pinning, zooming, selecting units or series, and closing Quick Chart
must cause zero 3D field/topology requests, camera changes, unchanged-buffer
uploads, or 3D dirty frames. Unmount releases the ECharts instance, observer,
listeners, pending animation frame, and export object URLs.

## 6. Compatibility window

All compatibility paths are bounded, read-only, and have named owners:

| Reader | Owner | Removal gate |
|---|---|---|
| `fm:analysis-chart-preferences:v1` live selection | `liveChartPreferences.ts` | Remove after one released preference schema version writes `fm:live-chart-preferences:v1` and browser migration tests prove no old live identity remains. |
| `comparisonSelectedSeriesKeys` | `analysisViewPreferences.ts` | Remove after one released `analysis-view-preferences:v2` writer uses `selectedSeriesIds` and migration tests prove no stored descriptor depends on the old field. |
| Quick Chart `yAxisIds` | `quickChartWorkspace.ts`; `explorerTypes.ts` admits the same input only | Remove after one released Control Room version writes only `selectedSeriesIds` and migration tests prove no persisted or Explorer descriptor depends on it. |

Compatibility readers never write the old key or field. `apps/legacy_web`
remains reference-only under Phase 6 governance and is not imported or modified.

## 7. Renderer, visual styling, and accessibility

ECharts Canvas remains behind the module-neutral renderer owner. Each mounted
chart or comparison pane owns at most one ECharts instance and disposes every
instance on unmount. A Comparison surface intentionally owns two pane instances
while both panes are mounted. Custom 2D/3D magnonics surfaces (`Dispersion 3D`,
`2D IFC`, `Analyze 2D`, `Analyze 3D`, `Mode A vs B`) render on Canvas2D (`0`
WebGL contexts), preserving the strict `<= 1` WebGL context budget for
`viewport-3d`. Data animation is off; short chrome transitions use central
Catppuccin Mocha/Latte tokens and respect `prefers-reduced-motion`.

Visual styling follows the pure `shadcn/ui` Catppuccin aesthetic
(`docs/design/inspector-redesign/src/inspector/custom.tsx`) and Modern Web
Guidance (`tabs`, `toolbar`, `css-layout`, `usage-aware-component-variations`):

- flat chart cards (`1px solid var(--fm-border-default)`) with zero outer
  `box-shadow`, zero `shadowBlur`/`shadowColor` neon glows on traces, and zero
  muddy colored stage-tint background rectangles;
- globally stable Catppuccin chart tokens (`--fm-chart-blue`, `--fm-chart-teal`,
  `--fm-chart-green`, `--fm-chart-peach`, `--fm-chart-mauve`) plus Analyze
  Mauve surface aliases (`--fm-analyze-accent`, `--fm-analyze-accent-text`,
  `--fm-analyze-accent-soft`, `--fm-workspace-surface: live | analyze`) scoped
  via `:where()` and `@container style(--fm-workspace-surface: analyze)` with
  `[data-workspace-surface="analyze"]` fallback;
- single-row `tabs` (`[aria-selected="true"]::after`, overflow `menu` via
  `IntersectionObserver` + `visibility: hidden`, zero `[data-state="active"]`),
  `container: workspace-topbar / inline-size` + `analyze-stage` `@container`
  queries, `min-inline-size: 0`, `overflow: clip`, `scrollbar-gutter: stable`,
  and `overscroll-behavior: contain`;
- horizontal dashed gridlines (`vertical: false`), crisp `<LineChart>` traces
  for multi-series panes, subtle area gradient fills (`0.16 → 0`) reserved for
  single-series panes (`Convergence`, `FMR`), and `8×8 px` rounded-square legend
  and tooltip swatches.

Every chart has a readable title, labelled axes, visible units, DOM summary,
keyboard-accessible series controls, explicit unsupported/degraded reasons, and
a bounded points table. State is not communicated by color alone.

## 8. Acceptance evidence

Unit and architecture tests must prove:

- exact normalized values, full `f/a/z` SI scaling, and no prefixed
  dimensionless unit;
- multi-column `minmax_lttb` extrema preservation across requested Y columns and
  unified energy columns in `data/tables/default/rows.bin`;
- every `mx`/`my`/`mz` visibility combination with zero request for local
  actions, Log Y scaling, Twin Y (`Y1 | Y2`) per-series assignment, and `Fit`
  clearing server-side fixed range;
- retained-data background refresh and no idle or irrelevant-revision work;
- independent module/store/import ownership, visible-only center mounting,
  `ViewportTabHost` splits between distinct center tabs (`primary ↔ companion` swap), zero
  cross-plugin imports (`analyzeModuleRegistry.architecture.test.ts`), and at
  most one active `viewport-3d` WebGL context;
- explicit selected dataset and source gating, `ANALYTIC MODEL` and
  `APPROXIMATE (Client)` provenance honesty, sessionless Rust data-plane
  (`FMVP v5`/`FMMT v2`, hysteresis, `browse`, `scan-folder`, `roi_box`,
  `.fullmag-analysis.json` sidecar), and Folder Batch resilience/cancellation;
- Quick Chart active-tab-only mounting, Live Charts + Analysis pinning without
  `"unknown"` labels, current descriptor writes, cleanup, and 3D isolation;
- bounded compatibility reads with owner and removal condition;
- typecheck, API/architecture hygiene (`scripts/check-api-hygiene.mjs`), and
  dead-path scans.

Browser qualification must additionally prove Mocha/Latte, reduced motion,
keyboard flows (`role="toolbar"` roving focus + single-row `tabs` overflow at
`1280×800` and `900×800`), 200% zoom, `Selection` draft/scroll/`tab:*` survival
across Live ↔ Analyze switches, lifecycle/memory budgets, and a healthy WebGL
context with a non-zero drawing buffer after returning to 3D. Missing browser
evidence is reported as pending, not inferred from unit tests.
