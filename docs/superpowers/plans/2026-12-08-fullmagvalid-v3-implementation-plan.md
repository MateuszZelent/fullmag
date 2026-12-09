# FullMagValid v3 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans or superpowers:subagent-driven-development to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver the FullMagValid v3 Physical Study Workbench — clean 1-navigation UI, 4-step dynamic Solver Study Wizard (`.mx3` vs Fullmag Python), `.mx3 → Fullmag` translation with fidelity gate, auto-generated & editable FDM/FEM (+Airbox) variant scripts, direct MuMax3 GPU oracle execution with independent cache, live graphical sweep DAGs, cross-solver convergence & residual charts, and cross-checkout drift/dispersion trends.

**Architecture:** Additive SQLite `Migration 010` + typed v3 contracts (`@testlab/contracts`) + pure math convergence/fidelity engine (`@testlab/verification`) + codegen/campaign orchestration (`@testlab/orchestration`) + REST/SSE endpoints (`@testlab/api`) + solver worker spec propagation, `fullmagvalid_harness.py`, and `Mumax3OracleAdapter` (`@testlab/worker-solver`) + clean React Workbench UI with SVG DAG and theme-aware Canvas 2D scientific charts (`@testlab/web`).

**Tech Stack:** TypeScript (Node 24 native `node:sqlite` + `node --test`), React 19 + Vite 6 + Lucide icons, Python 3.12 (`fullmagvalid_harness.py`), Docker multi-stage build verification.

**Spec:** `docs/superpowers/specs/2026-12-08-fullmagvalid-v3-study-workbench-design.md`

## Global Constraints
- Preserve 100% backward compatibility with all existing 82 tests and v1/v2 SQLite rows.
- Enforce zero silent fallback (`PRECISION_MISMATCH`, `LANE_MISMATCH`, `fidelity_status === "diverged"` must NEVER yield `passed`).
- Enforce strict path-traversal guards on all version file reads/writes and safe bounded parsing on MuMax3/CSV/JSON artifacts.
- Keep `testlab/portal/web` free of brittle external runtime CDN dependencies; use native semantic HTML/CSS + Modern Web Guidance accessibility patterns (`tabs`, `branded-select-styling`, `forms`, `responsive-table`).
- Run all TypeScript builds/tests via `Dockerfile.portal --target test` and solver tests via `Dockerfile.solver --target test`.

## Review Focus
1. **Path traversal / symlink escape in `GET /api/versions/:id/files/:path` and `package_files` override:** must reject `..`, leading `/`, backslashes, NUL bytes, and non-normalized paths fail-closed with 400.
2. **False-green parity when experiment fidelity diverges or precision/lane mismatches:** `evaluateThreePartVerdict` and `completeAttempt` must block `passed` whenever `fidelity_status === "diverged"`, `requested_precision !== resolved_precision`, or `requested_lane !== resolved_lane`.
3. **Adaptive timestep misalignment in series comparison & zero/non-finite error in log-log convergence order:** `alignAndCompareSeries` must linearly interpolate cleanly onto common domain bounds without NaN, and `computeObservedConvergenceOrder` must handle zero/constant roundoff floors without Infinity/NaN.
4. **MuMax3 oracle cache isolation & command injection safety:** `Mumax3OracleAdapter` must pass `.mx3` via safe argv array (`execFile`/`spawn`, never shell interpolation), validate `script_path`, and key `oracle_result_cache` on `sha256(script + version + gpu_arch)` independent of Fullmag commit SHA.
5. **UI layout stability at 1280×800 and 1440×900:** zero right-edge header clipping, zero overlapping tab badges, zero double chevrons on `<select>`, zero filter leakage across left navigation sections, and accessible keyboard focus across wizard steps and study tabs.

---

### Task 1: v3 Contracts, Verification Convergence/Fidelity Engine, Migration 010 & Store Campaign/Trends APIs
**Files:**
- Modify: `testlab/contracts/src/types.ts`, `testlab/contracts/src/validation.ts`
- Create: `testlab/portal/verification/src/convergence.ts`, `testlab/portal/verification/test/convergence.test.ts`
- Modify: `testlab/portal/verification/src/index.ts`
- Create: `testlab/portal/orchestration/src/study-codegen.ts`
- Modify: `testlab/portal/orchestration/src/migrations.ts`, `testlab/portal/orchestration/src/index.ts`, `testlab/portal/orchestration/src/store.ts`
- Create: `testlab/portal/orchestration/test/fullmagvalid-v3.test.ts`

- [ ] Write failing tests for convergence alignment, observed order $p$, 3-part verdict blocking, MuMax3 table parser, planner capability matrix, `.mx3` fidelity diagnostics, FEM Airbox script generation, Migration 010, campaign DAG creation, oracle cache isolation, checkout trends with repetition dispersion, and draft criteria dry-run.
- [ ] Implement contracts, verification convergence module, study codegen, Migration 010, and store v3 methods.
- [ ] Verify all `@testlab/contracts`, `@testlab/verification`, and `@testlab/orchestration` tests pass in `Dockerfile.portal --target test`.
- [ ] Commit Task 1 cleanly.

### Task 2: Portal API v3 Routes, Solver Worker Spec Propagation, `fullmagvalid_harness.py`, and `Mumax3OracleAdapter`
**Files:**
- Modify: `testlab/portal/api/src/server.ts`
- Create: `testlab/portal/api/test/fullmagvalid-v3-api.test.ts`
- Create: `testlab/workers/solver/src/mumax3-oracle.ts`, `testlab/workers/solver/python/fullmagvalid_harness.py`
- Modify: `testlab/workers/solver/src/index.ts`, `testlab/workers/solver/test/solver.test.ts`
- Modify: `testlab/deploy/Dockerfile.solver`, `testlab/deploy/Dockerfile.portal`

- [ ] Write failing API integration tests for `/api/planner/capabilities`, `/api/versions/:id/files`, `/api/studies/translate-mx3`, `/api/studies/:id/render-variants`, `/api/studies/:id/campaigns`, `/api/campaigns/:id`, `/api/studies/:id/results/compare`, `/api/studies/:id/results/convergence`, `/api/studies/:id/checkout-trends`, and `/api/studies/:id/evaluate-draft-criteria` (including path-traversal rejection and RBAC checks).
- [ ] Write failing worker tests for `FULLMAGVALID_SOLVER_SPEC_JSON` propagation, variant override script execution, `fullmagvalid_harness.py` fidelity/provenance output, and `Mumax3OracleAdapter` execution + `table.txt` normalization + fail-closed missing binary.
- [ ] Implement API routes, solver worker updates, Python harness, and `Mumax3OracleAdapter`.
- [ ] Verify all API + solver worker tests pass in Docker (`Dockerfile.portal --target test` & `Dockerfile.solver --target test`).
- [ ] Commit Task 2 cleanly.

### Task 3: FullMagValid v3 Clean Workbench UI, 4-Step Wizard, Live SVG Sweep DAG, Convergence & Trend Charts
**Files:**
- Modify: `testlab/portal/web/src/api/client.ts`, `testlab/portal/web/src/styles/testlab.css`, `testlab/portal/web/src/App.tsx`, `testlab/portal/web/src/components/AppHeader.tsx`, `testlab/portal/web/src/components/LeftNavigationPanel.tsx`, `testlab/portal/web/src/components/SideRail.tsx`, `testlab/portal/web/src/components/ScenarioCard.tsx`
- Create: `testlab/portal/web/src/model/v3Helpers.ts`, `testlab/portal/web/src/components/StudyWizard.tsx`, `testlab/portal/web/src/components/SweepDagGraph.tsx`, `testlab/portal/web/src/components/ConvergenceChartsView.tsx`, `testlab/portal/web/src/components/StudyDefinitionTab.tsx`, `testlab/portal/web/src/components/CheckoutHistoryTab.tsx`
- Create: `testlab/portal/web/test/v3Helpers.test.ts`

- [ ] Remove Office `CommandRibbon` and redundant 8-tab center bar; fix header right-clipping, double `<select>` chevrons, and cross-view filter leakage; group left catalog by physical study family.
- [ ] Implement `StudyWizard`, `SweepDagGraph`, `ConvergenceChartsView`, `StudyDefinitionTab`, and `CheckoutHistoryTab` following Modern Web Guidance accessibility standards.
- [ ] Write unit tests for `v3Helpers` (wizard step tree branching, job count & worker routing, DAG layout geometry, convergence/trend scaling helpers).
- [ ] Verify `npm run typecheck && npm test` and Vite production build pass cleanly.
- [ ] Commit Task 3 cleanly.

### Task 4: Canonical Golden Acceptance Benchmark Studies (`anisenergy` & `regional-exchange-spatial-convergence`)
**Files:**
- Create: `testlab/adapters/fullmag-scenarios/anisenergy-parity-convergence/{scenario.yaml,reference.mx3,scenario.py}`
- Create: `testlab/adapters/fullmag-scenarios/regional-exchange-spatial-convergence/{scenario.yaml,scenario.py}`
- Modify: `testlab/catalog/repo-suites.json`

- [ ] Package both canonical Golden Acceptance benchmarks with full fidelity assertions, multi-variant default matrices (MuMax3 + FDM CPU/GPU fp32/fp64 + FEM Airbox), and sweep points (`dt` 40/20/10 fs and `nx` 8/16/32).
- [ ] Verify catalog sync loads both studies cleanly and passes all unit/API/portal tests.
- [ ] Commit Task 4 cleanly.

### Task 5: Independent Code & Security Review, Live Browser UI Verification, PR, CI & Closeout
- [ ] Dispatch fresh Independent Code & Security Reviewer subagent to inspect full branch diff; fix all Critical/Important findings and add regression tests.
- [ ] Boot the built v3 portal locally in Docker and inspect live rendered UI via `browser` subagent at `1440×900` & `1280×800` (wizard branching, FEM Airbox live codegen, SVG sweep DAG, convergence & trend charts, zero overlap/clipping/double chevrons).
- [ ] Run full test suites (`Dockerfile.portal --target test`, `Dockerfile.portal --target runtime`, `Dockerfile.solver --target test`, Python `unittest`), push branch, open PR to `master`, verify CI, integrate, and close out worktree.
