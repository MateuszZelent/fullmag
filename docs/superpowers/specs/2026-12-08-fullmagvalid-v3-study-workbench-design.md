# FullMagValid v3 — Physical Study Workbench, Solver Convergence & MuMax3 Oracle Design Specification

- **Date:** 2026-12-08
- **Status:** Approved by user (interactive mockup `fullmagvalid-v3-mockup.html` accepted)
- **Branch / Worktree:** `antigravity/fullmagvalid-v3` (`/home/kkingstoun/git/worktrees/fullmagvalid-v3`)
- **Scope:** Full architectural & UI/UX evolution of `testlab/` into a production scientific solver validation workbench covering all Fullmag solvers (`FDM/FEM × CPU/GPU × fp32/fp64`), direct MuMax3 reference oracle execution, 3-dimensional orthogonal verdicts (Execution / Experiment Fidelity / Physics & Convergence), auto-generated & user-editable FDM/FEM (+Airbox) variant scripts, live graphical sweep DAGs, and cross-checkout numerical drift analytics.

---

## 1. Core Architectural Decisions

### 1.1. Versioned Physical Study (`PhysicalStudy`) as the Primary Unit
Instead of duplicating a single physics problem into separate scenarios per backend (`mumag-sp4-fdm-cpu`, `mumag-sp4-fdm-gpu`, `mumag-sp4-fem-cpu`), **one versioned scenario/study** owns:
- **Source of truth:** either a MuMax3 script (`reference.mx3`) OR a native Fullmag Python DSL script (`scenario.py` / `study.py`), selected in a dynamic multi-step wizard.
- **Automated `.mx3 → Fullmag` translation with fidelity diagnostics:** invokes the Fullmag importer (with deterministic static fallback matching `packages/fullmag-py/src/fullmag/importers/mx3/emitter.py:722-745`), surfacing exact line-numbered `partial` / `unsupported` items (such as mid-stage `m = ...` resets and `alpha` mutations in `anisenergy.mx3`).
- **Auto-generated & user-editable execution variants:** for each selected discretization (`fdm`, `fdm_multilayer`, `fem` with `poisson_robin` / `poisson_dirichlet` Airbox + Gmsh mesh hints, or `fem` `fredkin_koehler` body-only mesh), the system renders an inspectable effective Python script before launch and allows per-variant user overrides persisted cleanly inside the study version.
- **Explicit expected results & dry-run criteria evaluation:** numeric expectations (`expected_value`, SI `unit`, `atol`, `rtol`, `norm`), reference series, and cross-solver `parity.close` assertions are directly visible, editable as new immutable versions `v(N+1)`, and testable against stored runs (`POST /api/studies/:id/evaluate-draft-criteria`) before publishing.

### 1.2. Three-Dimensional Orthogonal Verdict (Eliminating False-Green Parity)
Every solver run reports three independent dimensions (never collapsed into an ambiguous flat pass):
1. **`execution_status`:** `completed | failed | timed_out | infra_error | unsupported_combination | cancelled` — verifies clean execution, `target_execution_id`, and zero silent fallback (`PRECISION_MISMATCH` and `LANE_MISMATCH` fail hard).
2. **`fidelity_status`:** `verified | warning | diverged | not_applicable` — verifies experiment equivalence (stage initial states, per-stage parameters like damping $\alpha$, geometry/mesh/Airbox contract, zero unacknowledged importer gaps). **Invariant:** `fidelity_status === "diverged"` blocks `physics_verdict` (`blocked_by_fidelity`) and prevents overall `passed`.
3. **`physics_verdict`:** `passed | failed | incomplete | blocked_by_fidelity | not_evaluated` — numeric accuracy against static reference, analytical formula, live MuMax3 oracle, or cross-solver baseline, plus convergence order $p$ across $\Delta t$ or spatial mesh $h$.

### 1.3. Real Fullmag Planner Matrix & Direct MuMax3 Oracle
- **Planner capability matrix (grounded verbatim in `crates/fullmag-plan/src/fdm.rs:2639`, `crates/fullmag-plan/src/fem.rs:2831`, `crates/fullmag-ir/src/execution.rs:54`):**
  - `FDM CPU`: `double` (FP64) only; `single` explicitly blocked (`requires CUDA`).
  - `FDM GPU (CUDA)`: `double` (`full_double.v1`) and `single` (`single_storage_fp64_reduction.v1`, FP64 energy reductions).
  - `FEM CPU (MFEM)`: `double` (FP64) only (`Poisson-Robin + Airbox`, `Poisson-Dirichlet + Airbox`, `Fredkin-Koehler` body-only); `single` explicitly blocked.
  - `FEM GPU (MFEM/libCEED)`: `double` (FP64) only; `single` explicitly blocked.
- **MuMax3 Reference Oracle (`engine: "mumax3"`, CUDA FP32):**
  - Hybrid execution adapter (`FULLMAGVALID_MUMAX3_DOCKER_IMAGE` with `--gpus all --network none`, falling back to explicit `FULLMAGVALID_MUMAX3_BIN` / `/usr/bin/mumax3` when configured, fail-closed `missing_oracle_capability` if unavailable; always records `mumax3 -v`, GPU model, CUDA version, and `sha256(reference.mx3)`).
  - Independent oracle cache (`oracle_result_cache`) keyed by `sha256(reference.mx3 + mumax3_version + gpu_arch)`, decoupled from Fullmag Git commit SHA so unchanged `.mx3` references are reused automatically across Fullmag checkouts unless `force_rerun` is requested.
  - Normalizes `*.out/table.txt` and `expect(...)` output into canonical SI `series.json` + `observables.json` + `oracle_execution.json` (preserving `E_zeeman` ↔ `E_ext` mapping).

### 1.4. Clean Workbench UI/UX (1 Navigation, 4 Study Tabs, Live DAG, Scientific Charts)
- **Removes Office Ribbon (`CommandRibbon.tsx`) and redundant 8-tab center bar (`tl-center-tabs-bar`)**, reclaiming ~154 px vertical space and eliminating the overlapping mode badge and right-clipped header at 1280×800 and 1440×900.
- **Fixes double `<select>` chevrons** using Modern Web Guidance (`appearance: base-select` with styled `::picker-icon` + `@supports not` fallback).
- **Per-section isolated filter state** (zero filter leakage between *Badania fizyczne*, *UI E2E*, *Repo/CI*, *Kolejka*).
- **Grouped physical study catalog** (by `study_family` / `product_area`) instead of a flat 91-item list.
- **4-step Dynamic Solver Study Wizard** (`MuMax3 (.mx3)` 4-step path vs `Fullmag Python` 3-step path) with live FEM Airbox config, editable generated scripts, live simulation count, and multi-worker allocation plan.
- **Saved Study Workbench (4 always-visible tabs):**
  1. **`Graf i postęp (Live DAG)`** — interactive SVG sweep tree (Root → MuMax3 Oracle + parallel solver × sweep branches → Aggregation), segmented campaign progress bar, worker badges, and click-to-inspect node drawer.
  2. **`Wyniki i zbieżność`** — synchronized trajectory + residual ($\Delta(x)$ linear & $\log_{10}$) charts with tolerance bands and interactive crosshair + $\log$-$\log$ convergence plot with observed order $p$ and cross-solver KPI table.
  3. **`Definicja, skrypty i wzorce`** — multi-file code viewer/editor (`reference.mx3`, `study.py`, variant overrides, `scenario.yaml`), explicit expected values with inline editing, and dry-run criteria evaluation on stored runs.
  4. **`Historia checkoutów (A/B)`** — multi-solver numeric trend across executed SHAs, Base A vs Candidate B comparison & 1-click series re-run, expandable repetition details (min/median/max/$\sigma$, build, GPU/CPU, criteria revision).

---

## 2. Builder Calls & Backward Compatibility
- **Zero new external npm runtime dependencies required in `testlab/portal/web`:** Canvas 2D + SVG scientific charts and syntax-aware code viewer/editor are implemented in strict TypeScript with live theme synchronization and zero offline/air-gap build friction.
- **100% SQLite backward compatibility:** `Migration 010` uses strictly additive columns/tables (`comparison_campaigns`, `attempt_numeric_metrics`, `oracle_result_cache`), preserving all existing v1/v2 scenarios, versions, runs, and CI reports.
- **Golden Acceptance Studies included in catalog:** `anisenergy-parity-convergence` (MuMax3 + 2-stage Fullmag + $\Delta t$ sweep + FEM Airbox) and `regional-exchange-spatial-convergence` (analytical non-uniform exchange wave, `nx = 8/16/32`, FDM vs FEM spatial order $p$).
