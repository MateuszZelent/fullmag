# Fullmag FEM Mesh UI Audit, Full-Feature Remediation & Retest Implementation Plan

> **For agentic workers:** REQUIRED EXECUTION MODE: `/swarm` coordinated by coordinator (`env-builder`, `code-auditor`, `ui-tester`, `fixer-backend`, `fixer-ui`, `verifier`, `monitor`). Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build an isolated Fullmag Docker DEV instance from `origin/master`, interactively test every programmed FEM mesh generator, `AutomaticMeshPreparationControl` (automesh), airbox parameter, region refinement (`RegionMeshSpec`), mixed topology, P2 order, mesh quality analyzer, and FEM magnetization relaxation directly in the Control Room UI on `mini_buckyball` + `mini_slab_regions`, publish a complete Polish audit report, fix every discovered bug + wire full UI support for all mesh types, mixed meshes, and regions, and re-verify everything directly in the live UI.

**Architecture:** All work executes inside an isolated git worktree (`worktrees/fem-mesh-ui-audit-20261213`, branch `antigravity/fem-mesh-ui-audit-20261213`) branched from `origin/master` (`d6e09ca985`), served via `just docker-dev` with GPU enabled (RTX 4080). Browser verification clicks through live Control Room panels via the `browser` subagent while code auditing runs in parallel; remediation cleanly splits backend (`crates/**`, `packages/**`) and frontend (`apps/control-room/**`) with TDD regression tests before rebuilding the Docker DEV instance for full UI re-verification.

**Tech Stack:** Rust (`fullmag-api`, `fullmag-authoring`, `fullmag-runner`, `fullmag-session`), Python (`fullmag.meshing`, Gmsh OCC/STL, `pytest`), Next.js/React/TypeScript/Three.js (`apps/control-room`, `vitest`), Docker Compose DEV (`just docker-dev`, CUDA GPU RTX 4080).

**Spec:** `/home/kkingstoun/.gemini/antigravity/brain/9e09de4e-acfe-429d-b983-4468f8f65711/2026-12-13-fem-mesh-ui-audit-design.md` (committed into worktree at `docs/superpowers/specs/2026-12-13-fem-mesh-ui-audit-design.md`).

## Global Constraints

- Never modify the dirty main checkout `/home/kkingstoun/git/fullmag/fullmag`; create and work exclusively in `/home/kkingstoun/git/fullmag/worktrees/fem-mesh-ui-audit-20261213` from `origin/master`.
- Register the worktree with `scripts/fullmag_storage.py register` and obey `AGENTS.md` build/storage governance: build and run ONLY via `just docker-dev` in Compose group `fullmag-worktree-<worktree_id>` (no host `cargo`/`cmake`, no in-tree `<worktree>/target`).
- Never bypass UI clicking with direct API/curl calls for audit or retest evidence; all UI verification must run through the real browser against Control Room with WebGL canvas health checks (visible canvas, non-lost context, non-zero drawing buffer).
- Never silently fall back from requested FEM GPU (`gpu`, `projected_gradient_bb`, double precision) to CPU; verify device receipts explicitly.
- Keep binary screenshots (PNG) and generated `mini_buckyball.stl` outside git in `/home/kkingstoun/.gemini/antigravity/brain/9e09de4e-acfe-429d-b983-4468f8f65711/audit_evidence/` (and worker brain dirs for Swarm UI timeline); commit only markdown reports, specs, plans, code fixes, tests, and lightweight generator scripts.
- Write reports, plans, and audits in Polish; keep code comments, identifiers, and commit messages in English.

## Review Focus

1. **Stale revision & draft desync across linked inspectors:** Changing an object/region/airbox mesh parameter in one inspector (`ObjectMeshSpecPanel`, `RegionMeshSpec`, `AirboxMeshSizingSpecs`) and switching to `MeshRootSpec` / `SharedDomainMeshSpec` must immediately reflect `stale` freshness, persist draft values after reload, and never silently revert when `AutomaticMeshPreparationControl` toggles ON↔OFF.
2. **Stale 3D magnetization overlay after mesh rebuild:** Running FEM `relax` on mesh rev `N`, then changing mesh parameters and rebuilding to mesh rev `N+1` must never render stale rev-`N` magnetization buffers onto rev-`N+1` topology or lose the WebGL context.
3. **Empty/invalid `boundaryLayer` selectors & invalid sizing ranges (`hmax < hmin`, zero padding):** Authoring `boundaryLayer` without explicit Gmsh tags/selectors or entering invalid `hmax < hmin` / negative padding must surface clear user-facing validation rather than silently doing nothing or returning HTTP 500.
4. **Live mesh build with `object_regions` + mixed topology + P2 (`order = 2`):** Building from UI with a region policy, a mixed strategy (`swept_prism` / `swept_hex` / `thin_film_tetrahedral`), or `order = 2` must neither silently strip `order`/`regions` nor crash `MeshQualitySpec` (`gamma`/`sicn` undefined on hex/prism) nor hide solver compatibility constraints behind opaque errors.
5. **Imported STL (`mini_buckyball.stl`) rebuild loop:** Importing an STL via UI `Import STL`, changing airbox/object sizing, and rebuilding multiple times must preserve the STL asset reference, cavity/exterior air classification, and 3D preview without broken asset URLs or orphaned mesh parts.

---

### Task 1: Isolated Worktree, Spec/Plan Commit, `mini_buckyball.stl` Fixture & Live Docker DEV Instance

**Owner:** `env-builder`

**Files:**
- Create (in worktree): `docs/superpowers/specs/2026-12-13-fem-mesh-ui-audit-design.md`
- Create (in worktree): `docs/superpowers/plans/2026-12-13-fem-mesh-ui-audit-plan.md`
- Create (outside git): `/home/kkingstoun/.gemini/antigravity/brain/9e09de4e-acfe-429d-b983-4468f8f65711/audit_evidence/generate_mini_buckyball.py`
- Create (outside git): `/home/kkingstoun/.gemini/antigravity/brain/9e09de4e-acfe-429d-b983-4468f8f65711/audit_evidence/mini_buckyball.stl`

**Interfaces:**
- Produces: running Control Room frontend URL (`http://127.0.0.1:<port>`), backend API health + confirmed RTX 4080 GPU availability, registered worktree path `/home/kkingstoun/git/fullmag/worktrees/fem-mesh-ui-audit-20261213`, and verified watertight `mini_buckyball.stl` (~1,500–4,000 triangles, outer size ~160 nm).

- [ ] **Step 1: Create and register isolated worktree from `origin/master`**
  Run `git -C /home/kkingstoun/git/fullmag/fullmag worktree add -b antigravity/fem-mesh-ui-audit-20261213 /home/kkingstoun/git/fullmag/worktrees/fem-mesh-ui-audit-20261213 origin/master`, verify `df -h` (`>= 20 GiB` free), and register via `python3 scripts/fullmag_storage.py register` inside the worktree.
- [ ] **Step 2: Commit spec and plan on the task branch**
  Copy both artifacts into `docs/superpowers/specs/2026-12-13-fem-mesh-ui-audit-design.md` and `docs/superpowers/plans/2026-12-13-fem-mesh-ui-audit-plan.md`, check `git diff --cached --name-only`, and commit (`docs(mesh): add FEM mesh UI audit design and plan`).
- [ ] **Step 3: Generate lightweight watertight `mini_buckyball.stl`**
  Write `generate_mini_buckyball.py` in `audit_evidence/` (hollow icosahedral/truncated-icosahedral cage or hollow sphere with 6/12 through-holes, ~1,500–4,000 triangles, watertight manifold verified programmatically for zero open edges and positive volume) and output `audit_evidence/mini_buckyball.stl`.
- [ ] **Step 4: Build & start Docker DEV with GPU**
  Check `just docker-dev` flags in the worktree's `justfile`, launch `just docker-dev "/home/kkingstoun/git/fullmag/worktrees/fem-mesh-ui-audit-20261213" "" "" "require"` (or `"auto"` + inspect startup receipt confirming RTX 4080 GPU is active in backend), and confirm backend API healthy + frontend URL ready. Post exact URL, port, GPU receipt, and STL path to `@ui-tester`, `@code-auditor`, and `@coordinator`.

---

### Task 2: Code-Level Pre-Audit of All Mesh Parameters, Regions, Mixed Topologies, P2 & Automesh

**Owner:** `code-auditor`

**Files (Read-only inspection):**
- `crates/fullmag-api/src/live_geometry_mesh_build.rs`
- `crates/fullmag-authoring/src/validation.rs`, `crates/fullmag-authoring/src/builder.rs`, `crates/fullmag-authoring/src/authoring.rs`
- `crates/fullmag-runner/src/capabilities.rs`
- `packages/fullmag-py/src/fullmag/meshing/geometry_mesh_build.py`, `asset_pipeline.py`, `_size_field_plan.py`, `_gmsh_fields.py`
- `apps/control-room/src/modules/inspector/inspectors/mesh/*.tsx`
- `apps/control-room/src/modules/inspector/inspectors/universe/AirboxMesh*.tsx`
- `apps/control-room/src/modules/inspector/inspectors/objects/regions/RegionMeshSpec.tsx`
- `apps/control-room/src/modules/inspector/panels/ObjectMeshPolicyPanelModel.ts` and its panel component(s)
- `AutomaticMeshPreparationControl` & `AirboxSizingDialog` components

**Interfaces:**
- Produces: concrete root-cause inventory & interface contract spec posted on the board for `fixer-backend` and `fixer-ui` covering:
  1. Exact JSON schema extension for `object_regions` in `fullmag.geometry_mesh_build.v1` (`live_geometry_mesh_build.rs` ↔ `geometry_mesh_build.py`) + live reuse + region quality/membership publication.
  2. Exact changes required to support `order = 2` (P2) meshing & quality inspection in UI without stripping `"order"`, plus clean solver rejection messaging when P2 hits P1-only FEM solvers.
  3. Exact inventory of all mesh strategies (`free_tetrahedral`, `thin_film_tetrahedral`, `swept_prism`, `swept_hex`) across UI dropdowns, `capabilities.rs`, `validation.rs`, and Python Gmsh mesher (`_size_field_plan.py` / `asset_pipeline.py`), identifying what is missing or blocked for each.
  4. Exact gaps in `AutomaticMeshPreparationControl`, `boundaryLayer` empty-selector handling, `AirboxMesh*`, `MeshRootSpec`, `SharedDomainMeshSpec`, `MeshSizeFieldSpec`, `MeshBuildHistorySpec`, and `MeshQualitySpec`.

- [ ] **Step 1: Audit Rust ↔ Python live mesh bridge & region pipeline**
  Trace `geometry_only_mesh_payload`, `can_qualify_live_geometry_reuse`, `region_mesh_policy_requires_rebuild`, `build_geometry_only_mesh`, and region quality/membership publication endpoints.
- [ ] **Step 2: Audit all mesh strategies, mixed topology & P2 (`order = 2`)**
  Inspect `capabilities.rs`, `ObjectMeshPolicyPanelModel.ts`, UI panel dropdowns, Python `swept_prism` / `thin_film_tetrahedral` / `swept_hex` paths, `MixedTopologyProvenance`, and `MeshQualitySpec` handling of non-tet elements (`prism6`, `pyramid5`, `hex8`, `tet10`).
- [ ] **Step 3: Audit `AutomaticMeshPreparationControl`, `boundaryLayer` & inspector draft/stale propagation**
  Trace `study.automatic_mesh`, `AirboxSizingDialog`, `"Set by FEM"` locking, and all 5 Review Focus failure modes.
- [ ] **Step 4: Post pre-audit summary to the board**
  Post structured findings (`#seq`) for `@coordinator` and `@ui-tester` so UI testing targets every suspected weak spot.

---

### Task 3: Full Live UI Click-Through Audit Campaign (Groups 1–5) & Polish Audit Report

**Owner:** `ui-tester` (browser clicking & evidence) + `code-auditor` (root-cause correlation & report drafting)

**Files:**
- Create (outside git): screenshots under worker brain dir (flagged `Screenshot: <path> | <caption ≤10 words>`) and copied to `/home/kkingstoun/.gemini/antigravity/brain/9e09de4e-acfe-429d-b983-4468f8f65711/audit_evidence/before/`
- Create (in worktree): `docs/reports/2026-12-13-fem-mesh-ui-audit.md`

**Interfaces:**
- Consumes: Control Room URL & `mini_buckyball.stl` from Task 1; suspected weak spots from Task 2.
- Produces: complete baseline UI metrics table, WebGL/console/API error log, before screenshots, and `docs/reports/2026-12-13-fem-mesh-ui-audit.md` with prioritized P0/P1/P2 bug registry.

- [ ] **Step 1: Group 1 — Baseline, `AutomaticMeshPreparationControl` (automesh), `mini_buckyball_csg` & `mini_buckyball.stl`, Global FEM Sizing & Build History**
  In Control Room via `browser`:
  - Create FEM GPU session, construct `mini_buckyball_csg` (hollow sphere `R_out=80nm`, `R_in=55nm`, 6 axial cylindrical through-holes via `Subtract A − B`), assign ferromagnet (`Ms=400 kA/m`, `Aex=8 pJ/m`) + demag/open airbox.
  - Test `AutomaticMeshPreparationControl` ON (`AirboxSizingDialog`, tolerances, `"Set by FEM"` locks, build mesh, inspect quality & 3D) → toggle OFF (verify unlock & draft stability).
  - Test `MeshRootSpec` / `SharedDomainMeshSpec`: `Load Effective Defaults`, `hmax`/`hmin` (coarse vs fine + invalid `hmax < hmin`), `growthRate`, `curvatureFactor`, `enableNarrowRegionRefinement` (`elementsAcrossThickness`, `narrowRegionResolution`), `optimizeQuality` ON/OFF + `Netgen`, `HighOrder`, `Relocate3D`, `MeshRebuildConfirmDialog`, and `MeshBuildHistorySpec` restore draft → rebuild.
  - Open separate FEM session and import `mini_buckyball.stl` via UI `StartScreen → Import STL`, verify 3D preview, build mesh, change sizing, rebuild, and check quality.
- [ ] **Step 2: Group 2 — Object Mesh Policy, All Mesh Types/Strategies, Mixed Meshes, Size Fields & Regions**
  - On `mini_buckyball_csg`: test `calibrateFor`, `sizePreset` (Coarse/Normal/Fine), `sizeFactor`, `sizeFromCurvature`, `algorithm2d`, `algorithm3d`, `order` (P1 vs P2), `smoothingSteps`, `optimize`, `optimizeIterations`, `manualBoxSizeField`, `coreRelaxation`, `boundaryLayer` (empty selector + explicit selector), `edge*`/`corner*`/`interface*`, and `MeshSizeFieldSpec` list/filters.
  - On `mini_slab_regions` (`120 × 80 × 16 nm` + inner region): test `RegionMeshSpec` (policy ON, `maxElementSize`, `minElementSize`, `transitionDistance`, rebuild, membership & quality per region) and all `meshStrategy` options (`free_tetrahedral`, `thin_film_tetrahedral`, `swept_prism`, `swept_hex`, `throughThickness*`, `exactLayerCount`).
- [ ] **Step 3: Group 3 — Airbox / Universe (`AirboxMesh*`)**
  - Test `extentMode` (`auto` vs `manual` size/center), `padding` (small vs large), `airbox_hmax`, `airbox_hmin`, `airbox_grading` (`default`, `auto`, `geometric`, `linear`), `airbox_growth_rate`, `curvatureFactor`, `narrowGapResolution`, `AirboxMeshTopologySpec` (visibility/wireframe/bounds in 3D), `AirboxMeshStatisticsSpec`, `AirboxMeshQualityGatesSpec`, and cross-panel `stale` propagation.
- [ ] **Step 4: Group 4 — Mesh Quality Analysis (`MeshQualitySpec`)**
  - Click all metrics (`All`, `SICN`, `Gamma`, `Skewness`, `Aspect Ratio`), inspect histograms, min/p05/mean/max, quality gates, hover histogram bins and click worst elements (`MeshSizeHighlightLayer` 3D highlighting + WebGL check). Record how quality shifts across automesh, coarse unoptimized, `Netgen`/`Relocate3D`, `curvatureFactor`/`narrowRegion`, and `airbox_grading`.
- [ ] **Step 5: Group 5 — FEM Solver Magnetization Impact (`relax`)**
  - Run `relax` (`projected_gradient_bb`, double precision, **FEM GPU**) from UI on `mini_buckyball_csg` for ≥4 mesh/airbox configurations (baseline automesh, finer ferromagnet, small vs large/graded airbox, different optimizer/sizing) + 1 control run on **FEM CPU**. Verify device receipts (zero silent CPU fallback), compare $\langle m \rangle$ and demag/exchange energies, and verify 3D magnetization rendering clears/updates cleanly after a subsequent mesh rebuild.
- [ ] **Step 6: Publish initial audit report (`docs/reports/2026-12-13-fem-mesh-ui-audit.md`)**
  `code-auditor` compiles all tables, findings, before-screenshot references, and P0/P1/P2 root-cause items, and posts `[done]` to `@coordinator`.

---

### Task 4: Backend Remediation — Regions (`object_regions`), All Mesh Types/Mixed Meshes, P2 Mesh Build & Backend Audit Fixes

**Owner:** `fixer-backend` (dispatched after Task 2+3 findings; owns `crates/**`, `packages/**`)

**Files:**
- Modify: `crates/fullmag-api/src/live_geometry_mesh_build.rs`
- Modify: `crates/fullmag-authoring/src/authoring.rs`, `crates/fullmag-authoring/src/validation.rs` (as required by audit)
- Modify: `crates/fullmag-runner/src/capabilities.rs` (capability publication for verified mesh strategies)
- Modify: `packages/fullmag-py/src/fullmag/meshing/geometry_mesh_build.py`, `_size_field_plan.py`, `asset_pipeline.py`, `_gmsh_fields.py` (as required by audit)
- Test: Rust `cargo test` (inside Docker DEV container) and Python `pytest` (inside Docker DEV container)

**Interfaces:**
- Consumes: exact P0/P1/P2 backend bug list and schema spec from Task 2 & Task 3.
- Produces:
  - Extended `fullmag.geometry_mesh_build.v1` payload serializing `object_regions` (with region geometry + `mesh_policy`), live geometry reuse support for scenes with regions, and published region membership & per-region quality statistics.
  - Full live-mesh support for `free_tetrahedral`, `thin_film_tetrahedral`, `swept_prism` (mixed prism6/pyramid5/tet4), `swept_hex` (swept hex8 + conforming transition / clear validated bounds where geometry is non-sweepable), `throughThickness*` / `exactLayerCount`, and `order = 2` (P2) mesh generation + quality statistics (with explicit, clear solver admission diagnostics if a P1-only solver runs on a P2 mesh).
  - Fixes for every backend P0/P1 bug discovered in Task 3 (including `boundaryLayer` diagnostics/handling, `AutomaticMeshPreparationControl` backend behavior, airbox grading/sizing wiring).

- [ ] **Step 1: Write failing Rust & Python tests for `object_regions` in `geometry_only_mesh_payload` and `build_geometry_only_mesh`**
  Pin region serialization, Gmsh local refinement (smaller element size inside region than outside), region membership mapping, and per-region quality metrics.
- [ ] **Step 2: Run tests to verify failure, implement region pipeline end-to-end, re-run tests to green**
  Run inside the Docker DEV backend container (`docker compose exec` / managed container test command — never host `cargo`).
- [ ] **Step 3: Write failing tests & implement full support for all mesh types (`thin_film_tetrahedral`, `swept_prism`, `swept_hex`, mixed topology) and `order = 2` (P2) live meshing**
  Verify mixed cell counts (`prism6`/`pyramid5`/`tet4`/`hex8`), P2 (`tet10`) node/element counts & quality metrics, and clean validation messages for non-sweepable geometry or P1-only solver stages.
- [ ] **Step 4: Fix all remaining backend P0/P1/P2 audit findings with regression tests (including Review Focus items #3 and #4)**
- [ ] **Step 5: Commit logical backend changes on `antigravity/fem-mesh-ui-audit-20261213`**
  Verify `git diff --cached --name-only` before each commit.

---

### Task 5: Frontend Remediation — Full UI Mesh Controls (All Types, Mixed, Regions, P2, Automesh, Airbox, Quality) & UI Audit Fixes

**Owner:** `fixer-ui` (dispatched after Task 2+3 findings; owns `apps/control-room/**`)

**Files:**
- Modify (targeted by audit):
  - `apps/control-room/src/modules/inspector/panels/ObjectMeshPolicyPanelModel.ts` and `ObjectMeshSpecPanel` / `ObjectMeshPolicyPanel`
  - `apps/control-room/src/modules/inspector/inspectors/objects/regions/RegionMeshSpec.tsx`
  - `apps/control-room/src/modules/inspector/inspectors/mesh/{MeshRootSpec,SharedDomainMeshSpec,MeshQualitySpec,MeshSizeFieldSpec,MeshBuildHistorySpec,MeshPartSpec}.tsx`
  - `apps/control-room/src/modules/inspector/inspectors/universe/AirboxMesh*.tsx` and `AutomaticMeshPreparationControl` / `AirboxSizingDialog`
  - `apps/control-room/src/modules/viewport-3d/**` (only if WebGL/stale-field/highlight bugs are found)
- Test: Vitest suites in `apps/control-room/src/**` (run inside Docker DEV frontend container)

**Interfaces:**
- Consumes: backend API contracts & capabilities updated in Task 4; UI P0/P1/P2 bug list from Task 3.
- Produces: complete UI support for all mesh strategies (`free_tetrahedral`, `thin_film_tetrahedral`, `swept_prism`, `swept_hex`), `exactLayerCount` / `throughThickness*`, `order` (P1/P2), `RegionMeshSpec` (authoring + build + membership + quality), `AutomaticMeshPreparationControl`, `boundaryLayer` validation, mixed-topology quality display (`MeshQualitySpec`), and clean stale-field/draft/revision behavior across all panels.

- [ ] **Step 1: Write failing Vitest regression tests for every UI bug from Task 3 + Review Focus items (#1, #2, #3, #4, #5)**
- [ ] **Step 2: Run Vitest inside Docker DEV frontend container to confirm failures**
- [ ] **Step 3: Implement UI fixes and full mesh-type/mixed/region controls while preserving the single SpecInspectorHost visual language (`.agents/instructions/frontend.md`)**
- [ ] **Step 4: Run Vitest + TypeScript typecheck/lint inside Docker DEV frontend container until green**
- [ ] **Step 5: Commit logical frontend changes on `antigravity/fem-mesh-ui-audit-20261213`**

---

### Task 6: Verification, Docker DEV Rebuild, Full Live UI Retest (Before/After) & Final Integration

**Owner:** `verifier` (code/tests review) + `env-builder` (Docker rebuild) + `ui-tester` (full live UI retest) + `code-auditor` (final audit Before/After update)

**Files:**
- Modify: `docs/reports/2026-12-13-fem-mesh-ui-audit.md` (add `Weryfikacja po naprawach (Przed / Po)` section)
- Create (outside git): `/home/kkingstoun/.gemini/antigravity/brain/9e09de4e-acfe-429d-b983-4468f8f65711/audit_evidence/after/*.png`

- [ ] **Step 1: Independent code & test verification (`verifier`)**
  Review full branch diff (`git diff origin/master...HEAD`), verify all Rust, Python, and Vitest test suites pass inside Docker DEV containers, confirm zero untracked artifacts or host `target/` directories.
- [ ] **Step 2: Rebuild & reconcile Docker DEV (`env-builder`)**
  Run `just docker-dev` for the worktree so the backend binary and frontend bundle reflect all Task 4 + Task 5 commits; confirm healthy API + GPU receipt + frontend URL.
- [ ] **Step 3: Full live UI retest (`ui-tester`)**
  Re-click directly in Control Room via `browser` across:
  - every previously failing P0/P1/P2 scenario from Task 3,
  - full `RegionMeshSpec` workflow on `mini_slab_regions` (local refinement visible in 3D, counts, and per-region quality),
  - every mesh type & mixed topology (`free_tetrahedral`, `thin_film_tetrahedral`, `swept_prism` mixed prism+pyramid+tet, `swept_hex`, `order=2` P2 meshing + quality),
  - full loop on `mini_buckyball_csg` and `mini_buckyball.stl`: `AutomaticMeshPreparationControl` ON/OFF → manual parameter change → `Rebuild` → `MeshQualitySpec` (all 4 metrics + hover/worst 3D highlight) → `AirboxMesh*` changes → FEM GPU `relax` magnetization check → subsequent rebuild clearing stale field cleanly.
  Capture after-screenshots (flagged for Swarm UI timeline + copied to `audit_evidence/after/`).
- [ ] **Step 4: Update audit report with Before/After results and commit (`code-auditor`)**
  Commit final `docs/reports/2026-12-13-fem-mesh-ui-audit.md` on `antigravity/fem-mesh-ui-audit-20261213`.
- [ ] **Step 5: Push branch & open PR to `master` (if permitted by remote/CI)**
  Follow `AGENTS.md` integration lifecycle: push branch `antigravity/fem-mesh-ui-audit-20261213`, open PR to `master`, report PR URL and exact status (or complete merge + `just worktree-close` once CI passes).
