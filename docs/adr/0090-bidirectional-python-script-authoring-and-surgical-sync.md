# ADR 0090: Bidirectional Python script authoring, modular `script_builder`, surgical CST synchronization, and generalized center split-screen

- Status: Accepted (architecture frozen for Plans A–D; implementation and runtime/browser verification pending)
- Date: 2026-12-01
- Amends: [ADR 0001](0001-physics-first-python-api.md) (narrowly permits non-executing CST parsing for editor tooling and lossless surgical patching while preserving Python execution / parity-verified `direct_problem.py` as the sole lowering path to `ProblemIR`)
- Complements: [ADR 0011](0011-resource-first-api.md), [ADR 0024](0024-compositional-physics-object-model.md), [ADR 0047](0047-native-windows-python-runtime-ownership.md), [ADR 0053 (authoring & F8)](0053-authoring-method-and-first-run-domain.md), [ADR 0068](0068-python-live-session-client.md), [ADR 0070](0070-retained-workspace-panel-frames.md)
- Design Doc & Plans: [`docs/superpowers/specs/2026-12-01-python-editor-surgical-sync-design.md`](../superpowers/specs/2026-12-01-python-editor-surgical-sync-design.md), [`docs/superpowers/plans/2026-12-01-implementation-plan-index.md`](../superpowers/plans/2026-12-01-implementation-plan-index.md)
- Runtime, Security & UI Contracts: [`docs/design/start-screen/docs/08-script-open.md`](../design/start-screen/docs/08-script-open.md), [`docs/specs/resource-first-control-room-api-v2.md`](../specs/resource-first-control-room-api-v2.md), [`docs/specs/asyncapi/fullmag-live-realtime-v1.json`](../specs/asyncapi/fullmag-live-realtime-v1.json), [`docs/specs/scene-document-authoring-v1.md`](../specs/scene-document-authoring-v1.md), [`docs/specs/python-live-client-v1.md`](../specs/python-live-client-v1.md), [`docs/specs/frontend-v2/10-shell-menu-and-navigation.md`](../specs/frontend-v2/10-shell-menu-and-navigation.md), [`docs/specs/frontend-v2/13-inspector-and-property-editing.md`](../specs/frontend-v2/13-inspector-and-property-editing.md)

## Context

Micromagnetics researchers alternate continuously between two authoring modes:

1. **Hand-authored Python scripts and notebooks (VS Code / Jupyter)** containing `# %%` cells, unit constants (`NM = 1e-9`, `MU0 = 4e-7 * math.pi`), physical expressions (`0.89 / MU0`), environment lookups (`os.environ.get`), helper functions, `for` loops, comments, and commented-out experiment variants.
2. **Interactive Control Room authoring** (3D viewport, Model Explorer, Inspector forms, and live execution) where users refine parameters visually and want to inspect, edit, and evolve the exact Python script alongside the 3D scene.

Four architectural defects block this workflow today:

1. **Monolithic, destructive `script_builder.py`:** `packages/fullmag-py/src/fullmag/runtime/script_builder.py` has grown to 16,513 lines containing two full script renderers (a 2,533-line bootstrap renderer duplicating the canonical renderer), three separate geometry renderers, six overlapping literal formatters, a circular import with `scene_document.py`, and two temporary-file `exec()` hops (`render_scene_document_as_script` and `scene_document_ir._capture_scene_document`). Every UI sync regenerates the entire file from scratch, destroying comments, `# %%` cells, unit conventions, expressions, and loops.
2. **No embedded script authoring loop or remount-free split-screen:** Control Room exposes read-only/export script actions without an embedded Python editor, cursor-aware Command Inspector, or generalized center split-screen. Toggling split view in `ViewportTabHost.tsx` changes React tree depth and remounts `viewport-3d` (risking WebGL context loss and breaking smooth `3D | Script` authoring).
3. **Unresolved script-vs-scene divergence and `Compute` fidelity:** Without server-owned `S2_applied` state, provenance bindings, and a central consistency fence, edits made in a script buffer and edits made in UI forms can silently diverge, or `Compute` can execute a regenerated canonical copy that strips custom user Python logic.
4. **Contract drift and missing introspection:** `crates/fullmag-api` exposes an undocumented `PUT /v2/sessions/current/model/script` alias; `docs/specs/asyncapi/fullmag-live-realtime-v1.json` lags behind Rust `RealtimeResourceName` and lacks a `script` invalidation resource; and there is no single generated DSL schema artifact unifying `packages/fullmag-py`, `public_docs/site/python-api/**/*.source-map.json`, and `crates/fullmag-quantities`.

## Decision

Fullmag adopts a unified bidirectional Python script authoring architecture that protects every canonical product invariant: **one Python DSL (`packages/fullmag-py`), one `ProblemIR`, one planner capability vocabulary, one resource-first OpenAPI v2 control plane, one `InspectorTemplate`, and one unified FDM/FEM viewport tree**.

### 1. Narrow Amendment to ADR 0001: Non-Executing CST Parsing for Editor & Surgical Sync

- **Amendment to ADR 0001 line 18:** Fullmag permits **non-executing concrete syntax tree (CST) parsing** of user Python scripts using `@lezer/python` (browser, `<1 ms`) and `tree-sitter` + `tree-sitter-python` in a new Rust crate `crates/fullmag-script-cst` (`<2 ms`) strictly for syntax highlighting, `# %%` folding, error-tolerant cursor inspection, Option-A editability classification, static diagnostics, safe reference scanning, and format-preserving surgical `TextEdit` patching.
- **Unchanged semantic lowering invariant:** Fullmag STILL has no separate text DSL and STILL performs **no static Python execution or source-code-only lowering to `ProblemIR`**. Authoritative lowering of user Python scripts to `ProblemIR` remains exclusively Python execution (`exec()` under explicit R1/R3 user consent), while `SceneDocument -> ProblemIR` uses in-memory `direct_problem.py` parity-tested against canonical script execution.
- **Zero new Python runtime dependencies (`ADR 0047`):** Because authoritative CST analysis and patching live in Rust (`crates/fullmag-script-cst`), the packaged Windows isolated CPython 3.12 runtime and Docker DEV Python environment require zero new third-party pip packages.

### 2. Clean Rewrite of `script_builder.py` into Modular `script_builder/` (`AuthoringDoc` + `StatementIR` + `direct_problem.py`)

- Replace the 16,513-line `packages/fullmag-py/src/fullmag/runtime/script_builder.py` monolith with a 15-module domain package `packages/fullmag-py/src/fullmag/runtime/script_builder/`:
  - `authoring_doc.py` (canonical normalized `AuthoringDoc` + shared decoders/validators lifted out of `scene_document.py` to break the circular import),
  - `extractors/` (`extract_problem.py`, `extract_stages.py`, `extract_geometry.py`, `extract_physics.py`),
  - `statement_ir.py` (typed `ScriptPlan` / `StatementNode` + one unified round-trip literal formatter),
  - `domains/` (9 domain emitters covering **100% of Fullmag domains**: `runtime_solver`, `geometry_materials`, `couplings_boundaries`, `transport_spin`, `antennas_fields`, `mechanics`, `mesh_workflow`, `outputs_monitors`, `stages`),
  - `render.py` (deterministic canonical printer + `render_domain_fragment(domain, payload, surface, style_hints)` exposed via `helper.py render-domain-fragment` so structural CST insertions share the exact same domain emitters — never a second serializer),
  - `direct_problem.py` (in-memory `AuthoringDoc / SceneDocument -> LoadedProblem` materializer over `world.scoped_world_state(...)`, eliminating both temp-file `exec()` hops and deleting the 2,533-line bootstrap renderer while preserving all `world._build_problem` invariants).
- All 17 existing `helper.py` CLI subcommands preserve identical JSON stdout and exit codes (`exit 2` on `ScriptLoadRejected` / `IncompletePhysicsError`).

### 3. Single-Source DSL Schema (`dsl_schema.v1`) and Dual Provenance

- **`dsl_schema.v1`:** Generated deterministically from three authoritative sources: (1) `packages/fullmag-py` (`ParamMeta` via PEP 593 `Annotated`, `Literal[...]` enum aliases, and `@inherit_doc` on `StudyBuilder` delegators), (2) the `public_docs/site/python-api/**/*.source-map.json` manifests, and (3) the canonical `QuantitySpec` catalog in `crates/fullmag-quantities/src/catalog.rs`. Guarded against drift in CI (`test_public_python_api_documentation.py`) and served via `GET /v2/platform/dsl-schema` with `ETag` and `schema_sha256`. Control Room MUST NOT maintain a hand-written duplicate DSL schema in TypeScript.
- **Dual provenance (Runtime Trace + CST):** Explicit `Apply` (`export-scene-document --with-provenance`) enables a lightweight `ContextVar`-scoped `sys._getframe` recorder across all three DSL styles (`StudyBuilder`, `def build() -> fm.Problem`, and flat API), recording `("base" | "stage:<stage_id>", entity_id, field_path)` call sites (never serialized into `ProblemIR`). `crates/fullmag-script-cst` joins call sites against CST nodes using `(file, f_lineno == call.func.end_lineno, callee_name, line_ordinal)` to handle Python 3.10 multiline method chains and semicolon-separated statements.

### 4. Option-A Surgical Synchronization and Two-Gear Patch Engine

- **Option-A custom-code protection:**
  - `Literal` and `UnitScaledLiteral` (`20 * NM`, `10 * fm.units.nm`) are patched surgically in place (`<2 ms` in Rust CST), preserving unit convention, numeric notation (`800e3` vs `50_000`), quote style, indentation, semicolons `;`, trailing commas, comments, `# %%` cells, and CRLF/LF without BOM.
  - `SingleConstRef` (`MS_PY = 800e3`) presents an explicit user choice: *Edit definition `MS_PY` (N usages)* vs *Override locally*.
  - `ComplexExpr` (`0.89 / MU0`), `EnvRead`, `DictLookup`, `LoopGenerated`, `UnpackedKwargs` (`**kwargs`), `BranchBound`, `HelperIndirected`, and `Unmapped` are never silently overwritten; UI shows the evaluated SI value, line jump, and explicit opt-in override only. Alias pairs (`dt`/`fix_dt`, `tolA`/`tolT`, `hmax`/`maximum_element_size`) and `**kwargs` unpacking are guarded against duplicate-argument `TypeError`.
- **Two-gear patching:** Fast in-place edits execute purely in Rust CST (`<2 ms`); structural insertions/replacements of new entities, modules, or stages across 100% of domains pull typed fragments from `script_builder/render.py` (`render-domain-fragment`) and insert them at deterministic CST anchors.
- **Safe deletion (`DeleteImpactPreview`):** Entity deletion runs a static 10-surface cross-reference scan (`couplings`, `field_drives`, `planar_monitors`, `FrozenSpins`/selections, transports, antennas, `fdm(per_magnet=...)`, inter-stage assignments, loops, and handle references) and returns a preview for explicit confirmation.

### 5. Four-State Session Model, Authoritative `S2_applied` Compute (Option 1A), No-Divergence Fence, and Disk Safety

- **Four state sources:** `(S1 Disk .py, S2 Editor Buffer + server-owned S2_applied, S3 Live SceneDocument scene.v2 + 32-revision in-memory ring buffer, S4 ProblemIR / Active Run)`.
  - `S2_applied` (`AppliedScriptSnapshot`: `source`, `source_sha256`, `scene_revision`, `bindings`, `unpatched_scene_drift`) is owned by active session state in `fullmag-api` + `session-store`.
  - For `.fms` projects (`origin: "project"`), `project/source/script.py` remains **strictly immutable archival provenance**; script authoring modifies working `project/source.py` and archives prior snapshots to `project/source-history/{sha256}.py` on project save.
- **Sync states & No-Divergence Fence:** States `IN_SYNC`, `BUFFER_AHEAD`, `SCENE_AHEAD`, `SCENE_AHEAD_UNPATCHED`, and `DIVERGED`, plus orthogonal flags `DISK_CONFLICT` (stat+SHA-256 on API calls + lightweight 1–2 s stat-poll of the single active `script_path`) and `RUN_LOCKED` (`409 accepted_execution_input_locked` per ADR 0053 F8; buffer editing, CST analysis, and disk save remain allowed during active runs). A central `beforeModelMutation` interceptor in `ControlRoomApi` guards all model/meshing mutating endpoints (excluding `/model/script/*`) during `BUFFER_AHEAD`, offering: (1) *Apply Script First* (default), (2) *Disjoint-Span Rebase* (only when `POST /model/script/patch { mode: "rebase_check" }` proves disjoint byte spans and Option-A safety), or (3) *Discard Script Edits & Apply UI Change*.
- **Direct `Compute` on `S2_applied` (Option 1A):**
  - When `S2_applied` exists and is `IN_SYNC` with `S3` (after `Apply to Scene` or clean surgical UI patches into `S2_applied`), `Compute` executes **exact `S2_applied` bytes** through `live_accepted_execution.rs` and `accepted_source_capture.py` with full asset-closure pinning and `sha256` provenance.
  - When a UI edit hits an Option-A-protected construct (`SCENE_AHEAD_UNPATCHED`), `Compute` fails closed with `409 script_scene_unpatched_conflict` and requires an explicit user choice: resolve in script and `Apply`, or explicitly opt into `allow_canonical_scene_fallback: true` (recorded explicitly in provenance).
  - Pure UI sessions without `S2_applied` (`None`) lower directly via `direct_problem.py`.
  - Solver execution lanes (FDM CPU, FDM GPU, FEM CPU, FEM GPU), requested vs resolved execution provenance, and no-silent-CPU-fallback rules remain completely unchanged.
- **Script security (R1–R8) and `disk_write_policy`:**
  - `analyze`, `patch`, and `restore` never execute Python (R1). Renderer never submits arbitrary filesystem paths to HTTP endpoints (R2). `apply` requires explicit user consent bound to `(script_binding_id / path_key, binding_revision, script_sha256, session_scope)` (`consent: { executed_by_user: true, script_sha256, script_binding_id, binding_revision }`), 3-part `x-fullmag-session-scope`, and the Tauri session pin from `prepare_for_authoring` (R3, aligning with `08-script-open.md`). Because server-owned active file identity (`script_binding_id` corresponding to canonical `path_key`) and `binding_revision` are part of the consent key, two different files with identical bytes (resolving different relative imports/STLs/assets) OR re-binding another file inside the same session ALWAYS require fresh explicit modal consent, in addition to first execution of an external disk file and any `DISK_CONFLICT`; subsequent `Apply (Ctrl+Enter)` gestures on the same bound file and `binding_revision` inside the same session serve as explicit user consent.
  - `disk_write_policy` is one of: `direct` (`/state` RW), `explicit_save_only` (host RW or Docker DEV subtree under `FULLMAG_SCRIPT_OUTPUT_SOURCE_DIR` mapped strictly with containment checks to `/opt/fullmag/script-output/...`, enforcing `expected_disk_sha256` -> `409 script_disk_conflict`, `script-backups/` backup, and atomic UTF-8 without BOM preserving CRLF/LF), `export_copy_only` (RO `/opt/fullmag/source/...` outside `FULLMAG_SCRIPT_OUTPUT_SOURCE_DIR`, returning `403 script_path_read_only_in_container` for `target: "session_script"`), or `host_dialog_required` (Tauri `script_save_new` and new R2-compliant `script_save_and_bind` returning an opaque `WorkspaceItem` ID).

### 6. OpenAPI v2 Routes, Realtime Invalidation, and Removal of Undocumented `PUT /model/script`

- **Canonical HTTP v2 endpoints (`crates/fullmag-api`):**
  1. `GET /v2/platform/dsl-schema` (`ETag`, `schema_sha256`, no active session required, permitted by development admission).
  2. Extended `GET /v2/sessions/current/model/script` (`script_revision`, `scene_revision`, `script_binding_id`, `binding_revision`, `source_sha256`, `disk_sha256`, `disk_write_policy`, `unsaved_to_disk`, `disk_drift`, `bindings`; returns `S2_applied` or lazily renders starter script for scratch `origin: "none"`).
  3. `POST /v2/sessions/current/model/script/analyze` (non-executing Rust CST analysis).
  4. `POST /v2/sessions/current/model/script/patch` (`mode: "preview" | "rebase_check"`, accepting `target_scene_revision` from the 32-revision ring buffer or `proposed_target_scene` / `proposed_target_paths`).
  5. `POST /v2/sessions/current/model/script/apply` (fast `export-scene-document --source-snapshot --with-provenance`, R3 consent bound to `(script_binding_id, binding_revision, script_sha256)` + scope + Tauri pin, updates S3 and `S2_applied`).
  6. `POST /v2/sessions/current/model/script/save` (R2/R4 path-free save, `target: "session_script" | "managed_copy"`, `expected_disk_sha256`).
  7. `POST /v2/sessions/current/model/script/restore` (atomic server-side paired Undo/Redo restore accepting `{ expected_scene_revision, expected_script_revision, target_scene_revision | scene_document, applied_source, applied_source_sha256, bindings? }`; verifies optimistic concurrency `409` on revision mismatch and `409 accepted_execution_input_locked` during active runs, atomically restores BOTH `SceneDocument` (`S3`) and exact historical `S2_applied` bytes WITHOUT re-executing Python, bumps `scene_revision` + `script_revision`, and emits thin WS invalidation for `SceneDocument` + `Script`).
- **Removal of undocumented alias:** Remove `PUT /v2/sessions/current/model/script` (returns `405 Method Not Allowed`); retain `POST /v2/sessions/current/model/syncs` as the canonical script-export copy route.
- **Thin status & WebSocket (`fullmag.live.v1`):** Add `status.capabilities.script_authoring`, `RealtimeResourceRevisionMap.script_revision`, and `RealtimeResourceName::Script` (`"script"`). WebSocket carries thin invalidation only — never script text or `SceneDocument` payloads. Align `docs/specs/asyncapi/fullmag-live-realtime-v1.json` with all current Rust `RealtimeResourceName` variants (`planar_monitors`, `planar_fields`, `events`, `script`).

### 7. Control Room Shell, Remount-Free Generalized Split-Screen, Unified Dynamic Command Inspector, and Two-Level Paired Undo

- **5th center tab `Script` (`script-editor`)** in slot `viewport-main` (`3D Viewport` | `2D View` | `Live Charts` | `Analysis` | `Script`), built on CodeMirror 6 + `@codemirror/lang-python` with session-scoped `scriptEditorStore` (`useSyncExternalStore`) preserving `EditorState`, cursor, folds, and undo stack across tab switches while preserving `ADR 0070` (`canvasCount === 0` when `viewport-3d` is inactive). All syntax/editor colors live exclusively in `apps/control-room/src/design/styles/theme.css` (`--fm-syntax-*`, `--fm-editor-*`, Catppuccin Mocha & Latte, zero raw `#hex` in TS/TSX, zero `backdrop-filter` on scrolling code surfaces).
- **Generalized remount-free Split-Screen (`ViewportTabHost` + `LayoutController`):** Always render one stable `<ResizablePanelGroup>` tree in native visual order (slot 0 = left/top, slot 1 = right/bottom; zero CSS `row-reverse`/`column-reverse`, preserving native `react-resizable-panels` v4 pointer drag and keyboard arrow-key directions) while mounting visible center `<MountedModule>` instances inside a single stable keyed React list (keyed by `moduleId`) portaled into slot 0 / slot 1 containers via `createPortal`. Toggling `Single` / `Split Right (beside)` / `Split Down (below)` / `Swap` (`viewportCompanion.reversed`), closing primary (`Analysis | 3D -> 3D`), or closing companion NEVER changes a surviving module's React parent, never remounts `viewport-3d` (`mountCount === 1`), and never loses the WebGL context. Support any distinct pair of center tabs, `focusedCenterPane: "primary" | "companion"` (updated on pointer and keyboard `onFocusCapture`), `Alt+Click`, tab context menu, `View → Split View` commands (`workspace.split-{beside,below,swap,flip,close}` backed by typed `CommandContext.modules`), `isCenterModuleVisible` gating across companion-capable center modules, and validated persistence in `controlRoomUiState.ts`.
- **8th left-rail Explorer tab `Outline` (`script-outline`)** exposing `# %%` cells, constants/functions with usage counts, domain-grouped commands, and clickable CST diagnostics without altering the `Model` tree (which gains `Go to Script`).
- **5-context Dynamic Command Inspector via `InspectorTemplate`:** Selection kinds `script.command`, `script.incomplete`, `script.constant`, `script.cell`, and `script.document` render inside the single 8-slot `InspectorTemplate` using `dsl_schema.v1`. Cursor updates respect focus non-fighting rules (never stealing focus from `3D`/`Explorer`).
- **Two-level paired undo & `PendingFormRegistry` mode `scriptBuffer`:**
  - *Level 1 (Command Inspector -> Buffer):* Excluded from `InspectorDirtySelectionGuard`; each edit dispatches an atomic CodeMirror transaction (`userEvent: "inspector.patch"`, ~300 ms slider coalescing), eliminating unsaved-change popups while clicking across script lines.
  - *Level 2 (Buffer -> Scene):* One `scriptBuffer` entry in `PendingFormRegistry` guarding `Compute` and session-destructive transitions (`New Problem`, `Open Project`, `Open Saved Results`, `ScriptProjectActivation`). `AuthoringHistoryController` (bounded to 50 entries) records paired `{ scene_before, scene_after, script_before, script_after, source }` snapshots and calls atomic `POST /v2/sessions/current/model/script/restore` so undo/redo atomically restores BOTH `SceneDocument` (`S3`) and byte-exact `S2_applied` on the server without re-executing Python.

## Consequences

- **Positive:** Eliminates the 16,513-line `script_builder.py` monolith and double temp-file `exec()`; enables lossless round-trip editing alongside VS Code/Jupyter without destroying comments, expressions, or loops; guarantees `Compute` executes exact user-applied scripts; keeps WebGL zero-remount across split-screen workflows; establishes one CI-guarded DSL schema across Python, Rust, and TypeScript.
- **Trade-offs:** Adds `tree-sitter` and `tree-sitter-python` to the Rust workspace (`crates/fullmag-script-cst`), CodeMirror 6 packages to `apps/control-room`, and bounded in-memory session state (32-revision `SceneDocument` ring buffer + `AppliedScriptSnapshot`).
- **Strict governance:** Zero new Python runtime pip dependencies; zero duplicate TypeScript DSL schemas or second domain serializers; zero weakening of R1–R8 script security, `ADR 0070` WebGL lifecycle, or `ADR 0011` thin-WS boundaries.

## Implementation Obligations

### Documentation & Specifications (Plan A Task 1)
- Create `docs/adr/0090-bidirectional-python-script-authoring-and-surgical-sync.md` and amend `docs/adr/0001-physics-first-python-api.md`.
- Copy approved Design Doc and 5 plan artifacts to `docs/superpowers/specs/` and `docs/superpowers/plans/`.
- Update `docs/specs/resource-first-control-room-api-v2.md`, `docs/specs/asyncapi/fullmag-live-realtime-v1.json`, `docs/specs/scene-document-authoring-v1.md`, `docs/specs/python-live-client-v1.md`, `docs/specs/frontend-v2/10-shell-menu-and-navigation.md`, and `docs/specs/frontend-v2/13-inspector-and-property-editing.md`.

### Source Modules & Generated Artifacts (Plans A–D)
- **Plan A (Control Room Split-Screen):** `apps/control-room/src/kernel/layout/{layoutTypes.ts,LayoutController.ts,useLayout.ts,ViewportTabHost.tsx,shellCommands.ts,appMenuModel.tsx}`, `apps/control-room/src/kernel/persistence/controlRoomUiState.ts`, `apps/control-room/src/design/styles/viewport-tabs.css`.
- **Plan B (Modular `script_builder/`):** Replace `packages/fullmag-py/src/fullmag/runtime/script_builder.py` with `script_builder/{__init__.py,authoring_doc.py,statement_ir.py,render.py,direct_problem.py,extractors/*,domains/*}`; add `scoped_world_state` in `world.py`; switch `scene_document_ir.py` to `direct_problem.py`; add `render-domain-fragment` in `helper.py`.
- **Plan C (Schema, Provenance, Rust CST, API v2 & `S2_applied` Compute):** `packages/fullmag-py/src/fullmag/{_schema_meta.py,runtime/dsl_schema.py,runtime/dsl_schema.v1.json,runtime/provenance.py}`, `packages/fullmag-py/src/fullmag/live/_hooks.py`, `crates/fullmag-script-cst/`, `crates/fullmag-api/src/{router_v2/handlers/model/script_authoring.rs,router_v2/mod.rs,openapi_v2.rs,script.rs,live_accepted_execution.rs,schemas/realtime.rs,schemas/status.rs,handlers/persistence/projects.rs}`, plus regenerated `apps/control-room/src/kernel/api/generated/**` exclusively via `just docker-dev-codegen`.
- **Plan D (Control Room `script-editor`, Dynamic Inspector, `Outline`, Tauri & Shim Retirement):** `apps/control-room/src/modules/script-editor/*`, `apps/control-room/src/modules/inspector/{routes/scriptCommandRoutes.tsx,panels/script-command/*}`, `apps/control-room/src/modules/explorer/ScriptOutlinePanel.tsx`, `apps/control-room/src/kernel/{api/ControlRoomApi.ts,authoring/PendingFormRegistry.ts,authoring/AuthoringHistoryController.ts,realtime/RealtimeInvalidationBridge.ts}`, `apps/desktop/src-tauri/src/script_save.rs`.

### Transitional Bridges, Owners, and Removal Criteria
1. **`_COMPAT_PRIVATE_EXPORTS` in `packages/fullmag-py/src/fullmag/runtime/script_builder/__init__.py`:**
   - *Owner:* Plan B (introduction) and Plan D Task 6 (retirement).
   - *Scope:* Re-exports externally imported private `_` helper symbols so all existing repo importers (`scene_document_ir.py`, `scripts/*`, and unit tests) stay green during the domain-by-domain rewrite.
   - *Removal criterion:* Removed in Plan D Task 6 once all callers migrate to public `script_builder/domains/*` and `script_builder/extractors/*` APIs and the full Python + Rust round-trip suites pass.
2. **Temporary `script_builder/_legacy.py`:**
   - *Owner:* Plan B Tasks 1–6.
   - *Scope:* Holds unmigrated legacy renderer functions during mechanical package conversion and domain-by-domain `StatementIR` migration.
   - *Removal criterion:* Deleted in Plan B Task 6 when `direct_problem.py` replaces the bootstrap renderer and all 9 domain emitters pass golden parity.
3. **Undocumented `PUT /v2/sessions/current/model/script`:**
   - *Owner:* Plan C Task 5.
   - *Removal criterion:* Removed immediately when the 7 canonical script routes land; no compatibility shim is retained (`POST /v2/sessions/current/model/syncs` remains the canonical export endpoint).

## Migration and Rollback Plan

### Lifecycle States
- **Implemented (at ADR creation):** None of the runtime/UI changes in Plans A–D are merged yet; this ADR and companion specs freeze the contract.
- **Planned:** Delivered incrementally across four independently verifiable plans: Plan A (contracts + generalized Split-Screen), Plan B (modular `script_builder/` + `direct_problem.py`), Plan C (`dsl_schema.v1` + provenance + `crates/fullmag-script-cst` + API v2 + `S2_applied` Compute), and Plan D (`script-editor` + 5-context Inspector + `Outline` + Tauri + shim retirement).
- **Unsafe states (forbidden):**
  - Executing user Python on file open, keystroke, `/analyze`, or `/patch` (violates R1).
  - Accepting renderer-supplied filesystem paths in HTTP save/apply endpoints (violates R2) or writing to `/opt/fullmag/source` outside `FULLMAG_SCRIPT_OUTPUT_SOURCE_DIR`.
  - Silently executing stale `S2_applied` or silently dropping user script logic during `Compute` while `SCENE_AHEAD_UNPATCHED` is active.
  - Hiding an inactive `viewport-3d` canvas via `display: none` or `forceMount` (violates ADR 0070).
  - Mutating `project/source/script.py` inside `.fms` archives.

### Rollback Strategy
- **Frontend layout/editor:** Disabling `script-editor` registration or `capabilities.script_authoring` hides the `Script` tab and `Outline` cleanly while preserving generalized Split-Screen (`3D`/`2D`/`Live Charts`/`Analysis`) and existing `POST /model/syncs` canonical script export. Malformed persisted `viewportCompanion` values are dropped defensively by `readLayoutState`.
- **Backend execution:** If a session has no `S2_applied` (`None`) or explicitly requests `allow_canonical_scene_fallback: true`, `Compute` falls back transparently to canonical `SceneDocument` lowering without losing session state or corrupting `.fms` archives.
- **`script_builder/` rewrite:** Every migration step (S1 -> S2 -> S3) is gated by golden `ProblemIR` / `SceneDocument` parity tests before removing `_legacy.py`, so any failing domain can be reverted at commit granularity without breaking `helper.py` CLI contracts.

## Tests and Validation

- **Contract & schema gates:** `python3 -m json.tool docs/specs/asyncapi/fullmag-live-realtime-v1.json > /dev/null`, `./scripts/ci/contract_guard.sh --strict`, and CI drift guard `test_public_python_api_documentation.py` verifying `dsl_schema.v1.json`.
- **Python `script_builder/` & provenance parity (in worktree Docker DEV `backend` container):** Full `packages/fullmag-py/tests` suite (`-B -p no:cacheprovider`), `test_script_builder_package_compat.py` (fresh-process import order), `test_script_builder_statement_ir.py`, `test_script_builder_direct_problem_parity.py` (monkeypatched `exec`/`TemporaryDirectory` forbidden + IR parity across domains and `examples/` corpus), `test_script_provenance_trace.py`, and Rust `cargo test --locked -p fullmag-authoring --test explicit_domain_python_roundtrip`.
- **Rust CST & API v2 gates (in worktree Docker DEV `backend` container):** `cargo test --locked -p fullmag-script-cst` (11 Option-A classes, multiline `end_lineno` joins, alias pairs, `**kwargs`, CRLF/LF preservation, 10-surface safe delete, `rebase_check`, `<2 ms` latency, `examples/` corpus), `cargo test --locked -p fullmag-api --bin fullmag-api` (`dsl-schema`, `405` on removed `PUT`, 32-rev ring buffer, `analyze`/`patch`/`apply`/`save`/`restore`, R3 consent bound to `(script_binding_id, binding_revision, script_sha256)`, atomic paired restore `409` concurrency, `403` container RO guard, `409 script_disk_conflict`, `409 script_scene_unpatched_conflict`, direct `S2_applied` `Compute`, `.fms` immutability), and `just docker-dev-codegen`.
- **Control Room, Tauri & WebGL browser qualification:** `pnpm --dir apps/control-room` `typecheck`, `lint` (`--max-warnings=0`), `check:architecture-hygiene`, `check:api-hygiene`, `check:design`, `test`, `build` (`output: "export"`), `react-doctor`, `cargo test` on `apps/desktop/src-tauri` (`script_save_and_bind`), `audit:viewport-main-tab-memory` (including `script-editor`), and browser WebGL verification in both **Catppuccin Mocha (dark)** and **Catppuccin Latte (light)** plus narrow Inspector confirming `mountCount === 1`, visible canvas, non-zero drawing buffer, `contextLosses === 0`, and Object/Airbox Inspector stability.
