# ADR 0093: Parametric Study Loops, Multi-Dimensional Mode Tracking, and PCSS MicroLab DAG Orchestration

- **Status:** accepted (architectural contract; implementation planned across Milestones M0–M4 — does not promote any execution lane to `production_executable` or `validated`)
- **Date:** 2026-12-20
- **Governing physics:** [docs/physics/0835-parametric-field-mode-transport-and-switching-boundaries.md](../physics/0835-parametric-field-mode-transport-and-switching-boundaries.md)
- **Companion specification:** [docs/specs/parametric-study-loops-v1.md](../specs/parametric-study-loops-v1.md)
- **Related decisions:** [ADR 0009](0009-geometry-invalidates-mesh.md), [ADR 0010](0010-magnetization-does-not-invalidate-mesh.md), [ADR 0011](0011-resource-first-api.md), [ADR 0023](0023-physical-bias-sweep-and-frequency-domain-analysis-boundary.md), [ADR 0035](0035-typed-study-artifact-manifest-and-worker-boundary.md), [ADR 0051](0051-project-output-storage.md), [ADR 0052](0052-compute-resource-placement-and-parallel-sweeps.md), [ADR 0053](0053-fmvp-full-field-identity.md), [ADR 0084](0084-accepted-fem-eigenmodes.md), [ADR 0090](0090-multi-gpu-selection-and-session-reservation.md), [ADR 0092](0092-workspace-limits-and-budget-approvals.md)

## Context

Fullmag already implements four substantive execution building blocks for parametric micromagnetic studies, but they currently exist as four disconnected silos:

1. **Imperative `fm.sweep()` + `fm.microlab_pool()`** (`packages/fullmag-py/src/fullmag/live/sweep.py`, `microlab_pool.py`): provides multi-worker Slurm work-stealing (`remote-controlled`), one-time `shared_files` upload, per-case `point_files` with SHA-256 verification, and strict GPU lane enforcement (`ExecutionLaneViolationError`), but executes outside `ProblemIR` and `StudyPipelineDocument` with no UI round-trip and emits unindexed per-point folders.
2. **Stage-internal `BiasFieldSweep`** (`packages/fullmag-py/src/fullmag/model/eigen.py`, `crates/fullmag-runner/src/fem/eigen_sweep.rs`, ADR 0023): canonical in `ProblemIR` with explicit `relax_each` vs `continuation`, but restricted exclusively to $\mathbf{B}_{\mathrm{ext}}$ at $\mathbf{k} = \mathbf{0}$, hidden inside a single `Eigenmodes` leaf, and executed sequentially in one process even for independent cases.
3. **Flat `StudyPipelineDocument` (`study_pipeline.v1` / `StudyDocumentV2`)** (`crates/fullmag-authoring/src/builder.rs`, `study_contract.rs`, ADR 0052): currently defaults its serialized `version` to `"study_pipeline.v1"` (aliased in Rust as `StudyDocumentV2`, while `StudyPlan` uses `study_plan.v1`–`study_plan.v4`), declaring `Primitive`, `Macro` (`HysteresisLoop`, `ParameterSweep`), and `Group` nodes plus typed `StepOutput` ports, yet the Control Room Explorer renders a flat leaf list and the Python script exporter blocks macro nodes without a shared study-pipeline materializer.
4. **Start-screen MicroLab pool launcher** (`crates/fullmag-api/src/router_v2/handlers/platform/microlab/pools.rs`, `MicroLabPoolLaunchForm.tsx`): backs up to 32 Slurm workers and 1000 shards with pause/resume/cancel/retry and automatic teardown, but the Start form injects raw text placeholders (`{{B_EXT_T}}`) disconnected from the active Control Room model, mesh, and Results tree.

Physicists running bias-field FMR scans, hysteresis-coupled dispersion maps $f(B, \mathbf{k})$, angle/anisotropy/DMI sweeps, or geometry sweeps need one canonical loop abstraction spanning Python DSL, `ProblemIR`, planner invalidation, PCSS MicroLab DAG scheduling, self-contained `<stem>.zarr` storage, and interactive Control Room mode exploration — without duplicating solvers, breaking single-viewport invariants, or weakening GPU/provenance guarantees.

## Decision

### 1. Canonical Study Loop IR (`study_pipeline.v3`) and Unified Invariants

We extend `StudyPipelineDocument` to schema version **`study_pipeline.v3`** by adding a first-class container variant **`StudyPipelineNode::Sweep(SweepLoopNode)`** alongside `Primitive`, `Macro`, and `Group`:

- **Lossless backward compatibility:** Deserializers MUST read `study_pipeline.v1` (the current default serialized version of `StudyPipelineDocument` / `StudyDocumentV2`) and `study_pipeline.v2` losslessly without mutating archived payloads or fabricating sweep semantics for legacy `MacroStageNode` entries or stage-internal `BiasFieldSweepIR`. Separate `StudyPlan` envelopes continue using `study_plan.v1`–`study_plan.v4`.
- **Protected Fullmag invariants:** One public Python DSL (`with study.sweep(...)` using symbolic `SweepAxis` references, `FieldRetention`, and `ModeTracking` with exact AST/UI round-trip), one `ProblemIR`, one planner capability vocabulary, one resource-first OpenAPI v2 contract, and one unified Control Room Explorer / 8-slot Inspector / single 3D WebGL viewport tree.
- **No duplicate solver or FDM/FEM UI trees:** Loops orchestrate existing stage builders (`Relax`, `Run`, `Eigenmodes`, `FrequencyResponse`, `Mesh`) across all four lanes (FDM CPU, FDM GPU, FEM CPU, FEM GPU) while preserving per-case `requested_execution` (including `auto`) separately from `resolved_execution`.

### 2. Three `SweepStatePolicy` Variants

Every `SweepLoopNode` declares an explicit `state_policy: SweepStatePolicy` governing inter-case causality and legal parallelism:

1. **`independent`**: Each parameter case starts from a deterministic `InitialStateSource` (authored texture or pinned artifact) with zero dependency on neighboring cases. Legal parallelism is `effective_max_parallelism = min(N_cases, max_workers)`.
2. **`continuation`**: Case $i$ depends causally on the accepted state output(s) of case $i - 1$ through typed `PortCarryRule` bindings (and optional `HysteresisSupervisorIR` rollback control). For a pure single-branch continuation chain (e.g., hysteresis relaxation alone), the planner MUST enforce **`effective_max_parallelism = 1`** so the cluster orchestrator never allocates idle Slurm GPUs. Outer independent axes (e.g., field angle $\theta$) or explicit multi-branch hysteresis subtrees (descending branch, ascending branch, minor loops) parallelize across independent branches while keeping each branch's chain strictly serial.
3. **`pipelined_continuation`**: Decomposes stateful continuation followed by stateless downstream stages (such as sequential `Relax(B_i)` feeding `Eigenmodes(B_i, k_1..k_M)` or `FrequencyResponse(B_i)`) into a sequential equilibrium producer up to `sequential_prefix_until_stage_id` and a parallel spectral fan-out pool. Each accepted equilibrium step emits a **SHA-256 verified `m_final.json` checkpoint** (with certified mesh/material identity) that immediately unblocks downstream spectral shards on idle workers while the producer advances to $B_{i+1}$. This preserves 100% physical hysteresis memory while unlocking cluster-wide parallelism.

### 3. Three `SweepInvalidationScope` Levels

Extending [ADR 0009](0009-geometry-invalidates-mesh.md) and [ADR 0010](0010-magnetization-does-not-invalidate-mesh.md), the planner classifies every `SweepLoopNode` into one of three deterministic invalidation levels (`SweepInvalidationScope`):

1. **`spectral_only`**: Sweep axes mutate only frequency-domain or spectral controls (e.g., wavevector $\mathbf{k}$, RF drive frequency, small-signal amplitude). Both `Mesh` and `Relax` execute once outside the loop; workers share the frozen mesh and frozen equilibrium state.
2. **`equilibrium_fixed_mesh`**: Sweep axes mutate fields or material parameters that leave geometry invariant (e.g., $\mathbf{B}_{\mathrm{ext}}$, field angle, $M_s$, $A_{\mathrm{ex}}$, $K_u$, $D$, current density $J$, temperature $T$). `Mesh` executes once outside the loop, receives an immutable `topology_fingerprint`, and is distributed once per worker session via `shared_files`. Freezing mesh topology eliminates numerical mesh jitter on $f(B)$ curves and guarantees identical node/cell indexing for exact modal overlap matrices.
3. **`geometry_and_mesh`**: At least one axis mutates geometric dimensions, CAD parameters, or mesh discretization. `Mesh` executes inside the loop per case. Pointwise same-mesh modal overlap is illegal across differing topologies; branch tracking MUST switch explicitly to mesh-independent projection/Fourier overlap or emit an explicit topology-mismatch diagnostic rather than pairing incompatible node indices.

### 4. Four `ModalFieldRetentionPolicy` Variants

Because 2D sweeps (e.g., $30 \text{ field steps} \times 41 \text{ }\mathbf{k}\text{-points} \times 12 \text{ modes} = 14\,760$ complex 3D FEM eigenvectors) can reach tens of gigabytes while the scalar/spectral hypercube (`parametric_cube`) stays within a few megabytes, every loop containing modal stages carries an explicit `ModalFieldRetentionPolicy`:

1. **`all`**: Retain full 3D modal eigenvector chunks for every `(case_idx, k_idx, mode_idx)`.
2. **`top_modes`**: Retain 3D eigenvector chunks only for the top `top_k` modes per `(case_idx, k_idx)` (ranked by declared criterion, default lowest physical frequency or highest FMR coupling weight $\eta_\nu$).
3. **`stride`**: Retain 3D eigenvector chunks on every `stride`-th outer parameter case (always including endpoints $0$ and $N_{\mathrm{cases}} - 1$).
4. **`spectrum_only`**: Omit all 3D eigenvector chunks while still computing on-worker overlaps/observables and persisting the complete `parametric_cube` (frequencies, linewidths, $\eta_{\mathrm{FMR}}$, IPR, group velocities, branch IDs, overlaps, switching boundaries, and optional `equilibrium_m` per case).

Retention policy governs *which* 3D fields are materialized and transferred; workspace byte-budget thresholds and operator approvals remain governed independently by [ADR 0092](0092-workspace-limits-and-budget-approvals.md).

### 5. PCSS MicroLab DAG Orchestration, Strict GPU Provenance, and Host WSL Storage

- **Reuse the existing MicroLab pool protocol:** Study-loop orchestration extends `crates/fullmag-api/src/router_v2/handlers/platform/microlab/pools.rs` (`remote-controlled` warm workers, staggered elastic scaling, dynamic work-stealing, pause/resume/cancel/retry, automatic Slurm teardown) via a DAG-aware coordinator; no parallel cluster daemon or raw text-template launcher is introduced for canonical studies.
- **Zero silent GPU → CPU fallback:** On PCSS MicroLab's `proxima` partition (and for any explicit `device="gpu"` request), every completed shard MUST return a valid `fullmag.run_manifest.v1` proving `resolved.device == "gpu"`, a canonical physical `GPU-<uuid>` identity (ADR 0090), and `fallback_used == false`. Missing, mismatched, or CPU-fallback receipts fail the shard closed without committing invalid points to the cube.
- **Self-contained local WSL ext4 `<stem>.zarr/parametric_cube`:** Every completed shard is downloaded, SHA-256 verified, and atomically committed into the self-contained `<stem>.zarr` dataset on host WSL ext4 before ephemeral MicroLab scratch storage is released (consistent with [ADR 0051](0051-project-output-storage.md)). Partial completions remain readable and inspectable with `status: "partial"` and support selective shard retry. Windows filesystems receive only explicit operator-requested report copies.

### 6. Resource-First OpenAPI v2 and Binary Data Plane Contract

Per [ADR 0011](0011-resource-first-api.md) and [ADR 0053](0053-fmvp-full-field-identity.md), the Control Room communicates exclusively through thin revision-driven JSON manifests and typed binary data-plane resources:

- **Thin JSON manifest:** `GET /v2/sessions/current/analysis/parametric-cubes/{dataset_id}` exposes axes, metadata, `topology_fingerprint`, retention policy, switching boundaries, plaquette holonomy warnings, per-case requested/resolved provenance, and binary links — never inlining dense tensors.
- **`FMPC01` binary tensor:** `GET /v2/sessions/current/analysis/parametric-cubes/{dataset_id}/tensor.bin` streams the entire columnar scalar/spectral/tracking hypercube (`application/octet-stream`) in one immutable fetch (<50 ms for typical cubes), enabling 60 FPS local axis pivoting and slicing in the `Parametric Mode Workbench`.
- **Scoped on-demand `FMVP` mode slices:** `GET /v2/sessions/current/analysis/parametric-cubes/{dataset_id}/mode-field` streams a single `(case_idx, k_idx, mode_idx)` eigenvector or equilibrium slice on demand using existing `FMVP` framing into the unified 3D WebGL viewport (with client LRU caching).
- **Fail-closed `409 Conflict` responses:**
  - `409 mode_field_omitted_by_retention`: returned whenever a client requests a 3D eigenvector omitted by `ModalFieldRetentionPolicy`; the UI shows a non-destructive notice while keeping all spectral plots interactive.
  - `409 stale_eigen_mode_mesh`: returned whenever persisted `source_mesh_identity` / `topology_fingerprint` is missing, invalid, or mismatches the active viewport mesh (extending the existing check in `crates/fullmag-api/src/router_v2/handlers/data/fields.rs`).

### 7. Rust Crate Boundary Ruling (`fullmag-ir` Ownership)

Inspection of workspace manifests confirms that `fullmag-authoring`, `fullmag-plan`, `fullmag-runner`, and `fullmag-application` all depend on `fullmag-ir`, whereas `fullmag-application` and `fullmag-runner` have no dependency edge between each other. Therefore:

- All shared parametric sweep IR contracts, `SweepStatePolicy`, `SweepInvalidationScope`, `ModalFieldRetentionPolicy`, `AdaptiveBisectionPolicy`, parallel-transport `ModeTrackingIR` extensions, `SwitchingBoundaryIR`, `PlaquetteHolonomyWarningIR`, and `ParametricCubeManifestIR` / `FMPC01` wire descriptors **MUST live in `crates/fullmag-ir`**.
- `crates/fullmag-authoring` owns `StudyPipelineDocument` (`v3`) and `SweepLoopNode` AST/UI authoring models referencing `fullmag-ir` types.
- `crates/fullmag-plan` owns invalidation classification (`sweep_invalidation.rs`) and `StudyPlan` DAG lowering.
- `crates/fullmag-runner` owns numerical mode-transport tracking (`eigen/parametric_tracking.rs`) and `<stem>.zarr/parametric_cube` writing. Specifically, `parametric_tracking.rs` evaluates the **squared** normalized overlap $O_{mn} \in [0, 1]$ (Note `0835` Eq. `eq-transported-modal-overlap`) uniformly on both $B$- and $\mathbf{k}$-edges with parametric default `overlap_floor = 0.55`, whereas legacy standalone $\mathbf{k}$-only `crates/fullmag-runner/src/eigen/tracking.rs::mass_weighted_overlap_outcome` retains its **unsquared** amplitude overlap $|\langle u, v \rangle|/(\|u\|\|v\|)$ and default `overlap_floor = 0.50` so existing $\mathbf{k}$-path tests and artifacts suffer zero regression.
- `crates/fullmag-application` and `crates/fullmag-api` consume the shared `fullmag-ir` types for orchestration and OpenAPI v2 projection, keeping `fullmag-application` and `fullmag-runner` strictly acyclic.

## Consequences

### Positive

- Unifies Python DSL, `StudyPipelineDocument` (`v3`), planner, MicroLab pool orchestration, Zarr persistence, and Control Room visualization under one round-trippable model.
- Unlocks near-linear cluster speedup for hysteresis-coupled modal/dispersion studies through `pipelined_continuation` without sacrificing causal equilibrium continuity.
- Prevents wasted Slurm GPU allocations on pure continuation chains (`effective_max_parallelism = 1`) and prevents silent mesh jitter through `equilibrium_fixed_mesh` topology locking.
- Bounds disk and network footprint via `ModalFieldRetentionPolicy` while keeping interactive 60 FPS spectral exploration via `FMPC01` and on-demand `FMVP`.

### Tradeoffs and Constraints

- Introducing `study_pipeline.v3`, `FMPC01`, and new OpenAPI v2 routes requires synchronized code generation across Rust (`utoipa`), TypeScript (`openapi-v2-types.ts`), and Python DSL schema guards.
- `pipelined_continuation` requires deterministic `m_final.json` checkpoint serialization and SHA-256 verification on every handoff boundary, adding small coordinator bookkeeping overhead per field step.
- **Non-promotion invariant:** Accepting this ADR and authoring its physics note (`0835`) and v1 specification establishes architectural contracts only; it does **not** promote any FDM or FEM CPU/GPU lane to `production_executable` or `validated`.

## Implementation Obligations

| Layer / Concern | Owner Modules (Planned / Updated) | Required Contract & Verification |
|---|---|---|
| Shared IR, tracking & cube types | `crates/fullmag-ir/src/{eigen_contract.rs,study.rs,parametric_sweep.rs}` | Acyclic dependency check; serde round-trip & fail-closed validation for policies, switching boundaries, and `FMPC01` metadata |
| Study loop authoring (`v3`) | `crates/fullmag-authoring/src/{builder.rs,study_contract.rs}` | Lossless `v1`/`v2` read, `v3` `SweepLoopNode` serialization, nested loop validation |
| Invalidation & DAG planning | `crates/fullmag-plan/src/{sweep_invalidation.rs,study_lowering.rs}` | Exact 3-level `SweepInvalidationScope`, `effective_max_parallelism = 1` for pure continuation, zero GPU fallback |
| Mode transport & Zarr cube writer | `crates/fullmag-runner/src/eigen/parametric_tracking.rs` | Rodrigues orthogonality, antiparallel guard (no `NaN`), Hungarian assignment, 2D MCST + plaquette holonomy, atomic `<stem>.zarr/parametric_cube` |
| Python DSL & script round-trip | `packages/fullmag-py/src/fullmag/{world.py,model/eigen.py,model/sweep.py,runtime/script_builder/render.py}` | `with study.sweep(...)`, `SweepAxis`, `FieldRetention`, `ModeTracking` round-trip tests and schema sync |
| OpenAPI v2 & MicroLab DAG orchestrator | `crates/fullmag-api/src/router_v2/handlers/{platform/microlab/pools.rs,platform/microlab/study_sweeps.rs,analysis/parametric_cubes.rs}` | OpenAPI generation, `FMPC01` codec parity, `409 mode_field_omitted_by_retention`, `409 stale_eigen_mode_mesh`, SHA-256 & GPU UUID verification |
| Control Room Explorer, Inspector & Workbench | `apps/control-room/src/{kernel/api/generated/*,modules/explorer/builders/study/*,modules/inspector/*,modules/analysis-eigensolve/*}` | Loop rail, 8-slot `InspectorTemplate`, `FMPC01` client decoder, single-viewport `FMVP` sync, browser/WebGL QA |
| Scientific & capability docs | `docs/physics/0835-*.md`, `docs/specs/parametric-study-loops-v1.md`, `docs/specs/capability-matrix-v0.md` | `validate_scientific_docs.py`, cross-link checks, non-promotional capability rows |

### Legacy and Transitional Paths

| Legacy Path | Owner | Compatibility Scope | Removal / Demotion Criterion |
|---|---|---|---|
| Imperative `fm.sweep()` + `fm.microlab_pool()` | `packages/fullmag-py/src/fullmag/live/{sweep.py,microlab_pool.py}` | Permanently supported for custom Python/Jupyter scripts; adapted to emit the same `<stem>.zarr/parametric_cube` layout | Kept; unindexed ad-hoc folder writer deprecated once Zarr cube writer is default |
| Stage-internal `BiasFieldSweepIR` | `crates/fullmag-ir/src/study.rs`, `crates/fullmag-runner/src/fem/eigen_sweep.rs` | Read-only backward compatibility for existing scripts and `eigen/field_sweep.v1.json` artifacts | Kept for historical replay; UI authors new scans as `SweepLoopNode` |
| `MicroLabPoolLaunchForm` raw `{{B_EXT_T}}` template mode | `apps/control-room/src/modules/start/sections/MicroLabPoolLaunchForm.tsx` | Transitional manual batch launcher while study-loop dispatch matures | Demoted to active-pool monitor & advanced raw-script fallback once `/v2/platform/microlab/study-sweeps/*` passes browser QA |

## Migration and Rollback

- **State classification:**
  - *Implemented (pre-existing foundations):* `StudyPipelineDocument` (`study_pipeline.v1` default / `StudyDocumentV2` alias) and `StudyPlan` (`study_plan.v1`–`v4`), `BiasFieldSweepIR`, `ModeTrackingIR` (standalone $\mathbf{k}$-path unsquared overlap with `overlap_floor = 0.50`), `ConsistentP1TrackingMetric`, `pools.rs` warm-worker pool, `FMVP` v2–v6 codecs, `stale_eigen_mode_mesh` conflict check.
  - *Planned (Milestones M0–M4):* `study_pipeline.v3` `SweepLoopNode`, `SweepInvalidationScope`, `pipelined_continuation` DAG coordinator, parallel-transport `parametric_tracking.rs`, `<stem>.zarr/parametric_cube`, `FMPC01` binary resource, Control Room loop rail / Loop Inspector / `Parametric Mode Workbench`, `AdaptiveBisectionPolicy`, and Pilot Case `#0` auto-sizing.
  - *Unsafe (explicitly forbidden):* Silent GPU → CPU fallback on `proxima` or forced-GPU jobs; silent node-index modal overlap across geometry-mutating meshes; silent evaluation of Rodrigues transport near $c \le -1 + \varepsilon_{\mathrm{rot}}$ without emitting `SwitchingBoundary`; storing the only copy of sweep outputs inside ephemeral MicroLab or Docker volumes.
- **Migration:** Existing `study_pipeline.v1`/`v2` documents and `eigen/field_sweep.v1.json` artifacts remain readable without automatic mutation. New loop authoring writes `study_pipeline.v3` only when a `SweepLoopNode` is present.
- **Rollback:** Disabling the feature stops emitting `study_pipeline.v3` and `parametric_cube` endpoints and hides the `Parametric Mode Workbench` route while preserving all persisted `<stem>.zarr` datasets on host WSL ext4 and leaving single-stage / `BiasFieldSweep` workflows intact.

## Tests and Validation

Before any capability row advances beyond `planned` / `source_visible`:

1. **Mathematical & Rust unit gates:** Rodrigues $R_i \in \mathrm{SO}(3)$ orthogonality and tangency preservation, antiparallel guard zero-`NaN` switching boundary test, synthetic avoided-crossing Hungarian assignment, 2D $(B, \mathbf{k})$ MCST + non-trivial plaquette holonomy detection, and `FMPC01` golden byte-layout / malformed-buffer fail-closed tests.
2. **IR, planner & Python round-trip gates:** `with study.sweep(...)` → `study_pipeline.v3` → script export → AST equivalence; invalidation scope classification (`spectral_only` / `equilibrium_fixed_mesh` / `geometry_and_mesh`); `effective_max_parallelism = 1` proof for pure continuation; forced-GPU rejection tests.
3. **API & Control Room UI gates:** OpenAPI v2 schema generation (`just docker-dev-codegen`), TypeScript `FMPC01` decoder parity against Rust fixtures, `409 mode_field_omitted_by_retention` and `409 stale_eigen_mode_mesh` HTTP tests, Explorer loop-rail + 8-slot Inspector + Workbench unit tests, and live browser/WebGL QA (visible canvas, non-zero drawing buffer, live 3D mode click).
4. **Managed runtime & PCSS MicroLab gates:** End-to-end managed container and PCSS `proxima` GPU run verifying `fullmag.run_manifest.v1` GPU UUID provenance (`fallback_used=false`), SHA-256 `m_final.json` pipelined handoff, atomic `<stem>.zarr/parametric_cube` commit on WSL ext4, and selective shard retry.
