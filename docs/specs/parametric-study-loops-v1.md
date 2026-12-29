# Parametric Study Loops Specification v1

- **Status:** planned normative contract (M0 specification; runtime implementation tracked across Milestones M1–M4)
- **Date:** 2026-12-20
- **Governing ADR:** [ADR 0093](../adr/0093-parametric-study-loops-and-pcss-dag-orchestration.md)
- **Governing Physics:** [Note 0835 — Parametric Field-Dependent Mode Transport and Switching Boundaries](../physics/0835-parametric-field-mode-transport-and-switching-boundaries.md)
- **Related Specifications:** [Frequency-Domain Artifacts v2](frequency-domain-artifacts-v2.md), [Frontend v2 Inspector (13)](frontend-v2/13-inspector-and-property-editing.md), [Compute Resource Execution v1](compute-resource-execution-v1.md), [Capability Matrix v0](capability-matrix-v0.md)

---

## 1. Purpose and Scope

This specification defines the canonical v1 wire, storage, binary-codec, HTTP/OpenAPI v2, UI, and adaptive-refinement contracts for parametric study loops in Fullmag. All layers share one authoritative vocabulary anchored in `crates/fullmag-ir` and `crates/fullmag-authoring`:

1. `study_pipeline.v3` JSON document schema (`StudyPipelineNode::Sweep(SweepLoopNode)`).
2. Self-contained host-WSL `<stem>.zarr/parametric_cube` directory and dataset layout.
3. `FMPC01` little-endian binary columnar tensor format for 60 FPS client slicing.
4. Resource-first OpenAPI v2 routes for PCSS MicroLab DAG orchestration and Parametric Cube analysis.
5. Control Room Explorer loop rail, binding 8-slot Loop Inspector, and `Parametric Mode Workbench`.
6. `AdaptiveBisectionPolicy` for automatic refinement around avoided crossings, soft modes, and switching boundaries.

---

(study-pipeline-v3-schema)=
## 2. `study_pipeline.v3` JSON Schema

### 2.1 Top-Level Document Envelope

`StudyPipelineDocument` upgrades from its current serialized default `"study_pipeline.v1"` (Rust alias `StudyDocumentV2`, distinct from `StudyPlan`'s `study_plan.v1`–`study_plan.v4`) and `"study_pipeline.v2"` to `"study_pipeline.v3"` while preserving lossless deserialization of `study_pipeline.v1` and `study_pipeline.v2` documents. The illustrative example below shows a 3-point excerpt (`10`, `155`, `300 mT` converted to SI $\mathrm{A\,m^{-1}}$):

```json
{
  "version": "study_pipeline.v3",
  "nodes": [
    {
      "node_kind": "sweep",
      "id": "sweep_bias_field_scan",
      "label": "Bias Field B_x [10 -> 300 mT]",
      "enabled": true,
      "source": "script_imported",
      "axes": [
        {
          "name": "B_ext_x",
          "target_path": "interactions.zeeman.field_a_per_m[0]",
          "expression": null,
          "generator": {
            "kind": "linspace",
            "start_si": 7957.747154594767,
            "stop_si": 238732.41463784303,
            "count": 3
          },
          "si_unit": "A/m",
          "display_unit": "T",
          "values_si": [7957.747154594767, 123345.0808962189, 238732.41463784303]
        }
      ],
      "combinator": "product",
      "state_policy": {
        "kind": "pipelined_continuation",
        "carry_ports": [
          {
            "from_stage_id": "eq",
            "from_port": "final_state",
            "to_stage_id": "eq",
            "to_port": "initial_state"
          }
        ],
        "rollback_supervisor": null,
        "sequential_prefix_until_stage_id": "eq"
      },
      "invalidation_scope": "equilibrium_fixed_mesh",
      "field_retention": {
        "policy": "top_modes",
        "top_k": 6,
        "stride": null,
        "store_equilibrium_m": true
      },
      "adaptive_bisection": {
        "enabled": false,
        "max_depth": 3,
        "max_additional_cases": 16,
        "min_step_si": 79.57747154594767,
        "overlap_trigger_threshold": 0.75,
        "equilibrium_jump_trigger": 0.15,
        "soft_mode_frequency_hz": null,
        "holonomy_trigger": true
      },
      "compute_routing": {
        "default": "pcss_per_compute",
        "stage_kind_routes": { "mesh": "local" },
        "max_workers": 20
      },
      "children": [
        {
          "node_kind": "primitive",
          "id": "set_field",
          "label": "Set External Field",
          "enabled": true,
          "stage_kind": "set_field",
          "payload": {
            "h_ext_a_per_m_expr": ["$sw.B_ext_x", 1591.5494309189535, 0.0]
          }
        },
        {
          "node_kind": "primitive",
          "id": "eq",
          "label": "Relax Equilibrium",
          "enabled": true,
          "stage_kind": "relax",
          "payload": { "torque_tolerance_a_per_m": 1e-4 }
        },
        {
          "node_kind": "primitive",
          "id": "eigen",
          "label": "Eigenmodes (G -> Z)",
          "enabled": true,
          "stage_kind": "eigenmodes",
          "payload": {
            "count": 12,
            "mode_tracking": {
              "method": "overlap_hungarian",
              "track_axes": ["B_ext_x", "k"],
              "overlap_floor": 0.55,
              "switching_threshold": 0.35,
              "antiparallel_eps": 1e-6,
              "frequency_window_hz": null,
              "max_branch_gap": 1,
              "plaquette_holonomy_check": true
            }
          }
        }
      ]
    }
  ]
}
```

### 2.2 Normative Field Definitions (`SweepLoopNode`)

| Field | Rust / JSON Type | Validation & Semantics |
|---|---|---|
| `node_kind` | `"sweep"` | Discriminator for `StudyPipelineNode::Sweep(SweepLoopNode)` |
| `id` | `String` | Unique non-empty identifier within the `StudyPipelineDocument` (`[a-zA-Z0-9_-]+`) |
| `label` | `String` | Human-readable label; never activates physics |
| `enabled` | `bool` | Default `true`; disabled loops are skipped by lowering while preserved in document |
| `axes` | `Vec<SweepAxisSpec>` | Non-empty ordered list of symbolic sweep axes; unique `name` within nested scope |
| `axes[].generator` | `linspace \| logspace \| explicit_list \| symmetric_loop` | Deterministic SI sample generator; `values_si` MUST contain finite `f64` values matching the generator |
| `axes[].si_unit` | `String` | Canonical SI unit string (`"A/m"`, `"rad/m"`, `"Hz"`, `"rad"`, `"m"`, `"A/m^2"`, `"J/m^3"`, `"J/m^2"`, `"K"`, `"1"`) |
| `axes[].display_unit` | `String` | UI/Python display unit (e.g., `"T"` or `"mT"` for `"A/m"` via $B = \mu_0 H$); never alters SI semantics. Symbolic references `$sw.<axis>` in child payloads (such as `h_ext_a_per_m_expr`) ALWAYS substitute canonical SI `values_si`; Python helpers such as `study.b_ext(...)` convert literal Tesla arguments via $H = B / \mu_0$ at IR lowering time so no expression ever mixes `A/m` and `T` |
| `combinator` | `"product" \| "zip"` | `product`: Cartesian product $\prod_d N_d$ in row-major axis order; `zip`: requires equal lengths $N_0 = \dots = N_{D-1}$ |
| `state_policy` | `SweepStatePolicy` | Tagged enum: `independent`, `continuation`, or `pipelined_continuation` (see §2.3) |
| `invalidation_scope` | `Option<SweepInvalidationScope>` | Planner-computed (`spectral_only`, `equilibrium_fixed_mesh`, `geometry_and_mesh`); authoring omits or treats as read-only diagnostic |
| `field_retention` | `ModalFieldRetentionPolicy` | Tagged policy: `all`, `top_modes` (`top_k >= 1`), `stride` (`stride >= 1`), or `spectrum_only`; `store_equilibrium_m: bool` (default `true`) |
| `adaptive_bisection` | `Option<AdaptiveBisectionPolicy>` | Optional adaptive refinement specification (see §7) |
| `compute_routing` | `Option<SweepComputeRoutingSpec>` | Non-secret target/routing policy (`default`, `stage_kind_routes`, `max_workers` in `[1, 32]`); secrets/tokens are forbidden |
| `children` | `Vec<StudyPipelineNode>` | Non-empty ordered child pipeline nodes; MAY contain nested `SweepLoopNode` containers (max nesting depth 4) |

#### Symbolic `set_field` Child Payload Contract

Inside a `SweepLoopNode`, a `primitive` child with `stage_kind == "set_field"` specifies the per-case uniform external magnetic field strictly in canonical SI units via one of two mutually exclusive payload keys:

- **Cartesian SI (`h_ext_a_per_m_expr`)**: 3-element JSON array `[hx, hy, hz]` where each entry is either a finite `f64` in `A/m` or a symbolic reference `"$sw.<axis>"` targeting an enclosing axis with `si_unit == "A/m"`. Authored via `study.b_ext(bx, by, bz)` (converting literal Tesla values via $H = B / \mu_0$) or `study.h_ext(hx, hy, hz)` (pure SI).
- **Spherical SI (`h_ext_spherical_si_expr`, optional)**: JSON object `{"magnitude_a_per_m": ..., "theta_rad": ..., "phi_rad": ...}` where `magnitude_a_per_m` is a finite `f64` in `A/m` or `"$sw.<axis>"` (`si_unit == "A/m"`), and `theta_rad` (polar angle from $+z$) and `phi_rad` (azimuthal angle from $+x$ in the $xy$-plane) are finite `f64` values in `rad` or `"$sw.<axis>"` (`si_unit == "rad"`). Lowered at case evaluation via $(H_x, H_y, H_z) = H(\sin\theta\cos\phi, \sin\theta\sin\phi, \cos\theta)$. Authored via `study.b_ext(magnitude, theta=..., phi=...)` (converting literal Tesla/degree arguments at IR lowering time) or SI-native `study.h_ext(magnitude, theta_rad=..., phi_rad=...)` (bit-exact lossless fallback with zero conversion drift).

(sweep-invalidation-and-state-policy)=
### 2.3 `SweepStatePolicy` and `SweepInvalidationScope` Rules

1. **`independent`**:
   - Fields: `seed: InitialStateSource` (`authored_initial_state` or `pinned_artifact`).
   - `effective_max_parallelism = min(N_cases, max_workers)`.
2. **`continuation`**:
   - Fields: `carry_ports: Vec<PortCarryRule>`, `rollback_supervisor: Option<HysteresisSupervisorIR>`.
   - Pure single-branch continuation MUST resolve `effective_max_parallelism = 1` with explicit diagnostic reason `pure_continuation_chain_serial`.
   - When nested inside an outer `independent` loop of size $N_{\mathrm{outer}}$, each outer case owns an independent continuation chain, yielding `effective_max_parallelism = min(N_outer, max_workers)`.
3. **`pipelined_continuation`**:
   - Fields: `carry_ports`, `rollback_supervisor`, `sequential_prefix_until_stage_id: String`.
   - Validation MUST verify that `sequential_prefix_until_stage_id` names a child stage before at least one stateless downstream consumer stage (`eigenmodes` or `frequency_response`), and that no downstream stage carries state back into case $i + 1$.
   - The producer runs sequentially on 1 warm worker, publishing SHA-256 verified `m_final.json` checkpoints; downstream stages fan out across up to `max(1, max_workers - 1)` workers (or dynamic work-stealing across all `max_workers` once the producer finishes).
4. **`SweepInvalidationScope` classification (`crates/fullmag-plan/src/sweep_invalidation.rs`)**:
   - `spectral_only`: all axis `target_path` entries are restricted to spectral/drive parameters (`k_sampling`, `frequency_hz`, `rf_drive_amplitude`, `small_signal_excitation`).
   - `equilibrium_fixed_mesh`: no geometry/mesh paths are mutated, and at least one static field, material, current, or thermal parameter is mutated (`zeeman`, `material.*`, `dmi.*`, `anisotropy.*`, `current_density`, `temperature`). Nominal mesh is built once with immutable `topology_fingerprint` and attached to `shared_files`.
   - `geometry_and_mesh`: any axis mutates geometry dimensions, region bounds, CAD parameters, or mesh sizing. Mesh construction executes inside the loop per case.

### 2.4 Deterministic Case Identifiers

Each expanded case receives a canonical immutable `case_id`:
- 1D sweep: `case_0000` .. `case_{N-1:04}` (zero-padded to at least 4 digits).
- Nested / multi-axis sweep: row-major tuple index `case_{i0:04}_{i1:04}` alongside a monotonic linear `case_index: u32`.
- Adaptive bisection insertions receive deterministic refinement IDs `case_ref_{depth}_{ordinal:04}` while maintaining sorted parameter-coordinate order in `parametric_cube/axes`.

---

(parametric-cube-zarr-layout)=
## 3. `<stem>.zarr/parametric_cube` Layout

Every completed or partial parametric study writes a self-contained Zarr directory adjacent to `<stem>.py` on the host WSL ext4 filesystem (never relying on ephemeral Docker or MicroLab volumes as the sole copy):

```text
<stem>.zarr/
├── zarr.json                               # Zarr v3 root group metadata (format=3, node_type="group")
├── fullmag-study-manifest.v1.json          # Provenance, study_pipeline.v3 snapshot, DAG, per-case requested vs resolved execution, SHA-256 receipts
├── shared/
│   └── nominal_mesh/
│       ├── mesh_identity.v1.json           # topology_fingerprint (SHA-256), node_count, cell_count, discretization ("fem"|"fdm")
│       └── geometry_or_mesh_carrier.*      # Immutable shared nominal mesh (present for spectral_only & equilibrium_fixed_mesh)
├── parametric_cube/
│   ├── zarr.json                           # Group metadata + schema="fullmag.parametric_cube.v1", revision, status ("complete"|"partial"|"failed")
│   ├── axes/
│   │   ├── axis_00_<name>                  # f64 [N_cases] (or [N_cases, 3] for vector axes) in SI units
│   │   ├── k_vec                           # f64 [N_k, 3] in rad/m (when modal/dispersion stage present; [1, 3] zeros for K0)
│   │   └── k_path_s                        # f64 [N_k] cumulative reciprocal path length in rad/m
│   ├── equilibrium_scalars/
│   │   ├── m_avg                           # f64 [N_cases, 3] dimensionless mean magnetization
│   │   ├── e_total_j                       # f64 [N_cases] total energy in J
│   │   ├── e_zeeman_j                      # f64 [N_cases] Zeeman energy in J
│   │   ├── e_demag_j                       # f64 [N_cases] demagnetization energy in J
│   │   ├── e_exchange_j                    # f64 [N_cases] exchange energy in J
│   │   ├── e_anisotropy_j                  # f64 [N_cases] anisotropy energy in J
│   │   ├── e_dmi_j                         # f64 [N_cases] DMI energy in J
│   │   └── max_torque_a_per_m              # f64 [N_cases] final equilibrium torque residual in A/m
│   ├── spectrum/
│   │   ├── freq_hz                         # f64 [N_cases, N_k, N_modes] eigenfrequency in Hz (NaN if unsolved/missing)
│   │   ├── linewidth_hz                    # f64 [N_cases, N_k, N_modes] modal HWHM linewidth in Hz
│   │   ├── eta_fmr                         # f64 [N_cases, N_k, N_modes] dimensionless RF coupling weight
│   │   ├── bls_intensity                   # f64 [N_cases, N_k, N_modes] dimensionless BLS proxy weight
│   │   ├── ipr                             # f64 [N_cases, N_k, N_modes] inverse participation ratio (dimensionless)
│   │   ├── v_group_m_per_s                 # f64 [N_cases, N_k, N_modes] group velocity in m/s
│   │   └── ellipticity                     # f64 [N_cases, N_k, N_modes] precession ellipticity in [0, 1]
│   └── tracking/
│       ├── branch_id                       # i32 [N_cases, N_k, N_modes] (-1 = untracked/unsolved)
│       ├── overlap_prev_axis0              # f64 [N_cases-1, N_k, N_modes] parallel-transported overlap along axis 0
│       ├── overlap_prev_k                  # f64 [N_cases, N_k-1, N_modes] overlap along k-path
│       ├── field_retained_mask             # u8  [N_cases, N_k, N_modes] (1 = 3D chunk present, 0 = omitted by retention)
│       ├── switching_boundaries.v1.json    # Typed SwitchingBoundaryIR records (interval, delta_m_max, c_min, reason)
│       └── plaquette_holonomy.v1.json      # Typed PlaquetteHolonomyWarningIR records for 2D (B, k) sheets
└── fields/
    ├── equilibrium_m/                      # f64 [N_cases, N_nodes, 3], chunked (1, N_nodes, 3), written when store_equilibrium_m=true
    └── eigenmodes_dm/                      # complex64 [N_cases, N_k, N_modes, N_nodes, 3], chunked (1, 1, 1, N_nodes, 3), sparse per retention policy
```

### 3.1 Atomic Incremental Commit & Partial Dataset Semantics

1. Each shard writes its chunk files and temporary manifest into `<stem>.zarr/.staging/<shard_id>/`, verifies SHA-256 digests and GPU provenance (`fullmag.run_manifest.v1`), and atomically renames committed chunks into place before advancing `revision` in `fullmag-study-manifest.v1.json`.
2. Unsolved or failed case slots remain filled with `NaN` (floats), `-1` (`branch_id`), and `0` (`field_retained_mask`).
3. If $0 < N_{\mathrm{completed}} < N_{\mathrm{cases}}$ when a pool stops or encounters shard failures, the manifest records `status: "partial"` and lists `failed_case_indices`; the dataset remains fully usable in the Control Room and eligible for selective shard retry.

---

(fmpc01-binary-format)=
## 4. `FMPC01` Binary Tensor Format

The `FMPC01` binary protocol delivers the complete scalar, spectral, and branch-tracking hypercube over `GET /v2/sessions/current/analysis/parametric-cubes/{dataset_id}/tensor.bin` with `Content-Type: application/octet-stream`. All multi-byte integers and IEEE-754 floats are **little-endian**.

### 4.1 Fixed 64-Byte File Header

| Byte Offset | Size (B) | Type | Field | Contract / Fail-Closed Rule |
|---|---|---|---|---|
| `0..6` | 6 | `[u8; 6]` | `magic` | Exact ASCII `b"FMPC01"` |
| `6..8` | 2 | `u16` | `version` | Must equal `1` |
| `8..10` | 2 | `u16` | `flags` | Bit 0: `has_k_axis`; Bit 1: `has_tracking`; Bit 2: `has_switching_boundaries`; Bit 3: `has_plaquette_holonomy`; Bit 4: `is_partial`; Bits 5–15 MUST be `0` |
| `10..12` | 2 | `u16` | `axis_count` | Number of parametric sweep axes $D \ge 1$ |
| `12..16` | 4 | `u32` | `column_count` | Number of column descriptors $C \ge 1$ |
| `16..20` | 4 | `u32` | `case_count` | $N_{\mathrm{cases}} \ge 1$ |
| `20..24` | 4 | `u32` | `k_count` | $N_k \ge 1$ (`1` for K0-only sweeps) |
| `24..28` | 4 | `u32` | `mode_count` | $N_{\mathrm{modes}} \ge 0$ (`0` for equilibrium-only sweeps) |
| `28..32` | 4 | `u32` | `metadata_json_len` | Unpadded UTF-8 byte length of the JSON metadata block |
| `32..36` | 4 | `u32` | `metadata_padded_len` | 8-byte aligned length $\ge$ `metadata_json_len`; padding bytes MUST be `0x00` |
| `36..40` | 4 | `u32` | `column_table_offset` | Must equal `64 + metadata_padded_len` (8-byte aligned) |
| `40..48` | 8 | `u64` | `data_offset` | Must equal `column_table_offset + 32 * column_count` (8-byte aligned) |
| `48..56` | 8 | `u64` | `total_payload_bytes` | Exact total buffer length in bytes; reject truncated or trailing bytes |
| `56..64` | 8 | `[u8; 8]` | `reserved` | Must be all `0x00`; non-zero fails closed |

### 4.2 Metadata JSON Block (`64 .. 64 + metadata_json_len`)

UTF-8 JSON object containing:
- `dataset_id`, `revision`, `status` (`"complete" | "partial" | "failed"`), `topology_fingerprint`, `invalidation_scope`, `field_retention`,
- `axes`: array of `{ name, si_unit, display_unit, shape }`,
- `columns`: array of `{ index, name, semantic_id, si_unit }` (matching `column_count` 1:1),
- `switching_boundaries`: compact array of `SwitchingBoundaryIR`,
- `plaquette_holonomy`: compact array of `PlaquetteHolonomyWarningIR`.

### 4.3 Column Descriptor Table (`column_count × 32` Bytes)

| Offset | Size (B) | Type | Field | Values |
|---|---|---|---|---|
| `0..2` | 2 | `u16` | `semantic_id` | Canonical column ID from §4.4 |
| `2..3` | 1 | `u8` | `dtype` | `1 = f64`, `2 = f32`, `3 = i32`, `4 = u32`, `5 = u8` |
| `3..4` | 1 | `u8` | `rank_scope` | `0 = axis`, `1 = case`, `2 = case_k`, `3 = case_k_mode`, `4 = edge_axis0`, `5 = edge_k`, `6 = k_only` |
| `4..8` | 4 | `u32` | `components_per_entry` | Scalar `1`, 3-vector `3`, etc. |
| `8..16` | 8 | `u64` | `byte_offset` | Relative to `data_offset`; MUST be 8-byte aligned; any inter-column alignment padding bytes MUST be `0x00` |
| `16..24` | 8 | `u64` | `byte_length` | Exact payload byte size `element_count * components_per_entry * sizeof(dtype)` |
| `24..32` | 8 | `u64` | `element_count` | Logical entry count matching `rank_scope` per the normative table below |

#### Normative `rank_scope` $\to$ `element_count` Table

Let `axis0_len = axes[0].shape[0]` (the length of outer sweep axis `0`, which divides `case_count` under `product` and equals `case_count` under 1D sweeps or `zip`):

| `rank_scope` | Name | Required `element_count` | Notes & Degenerate Bounds |
|---|---|---|---|
| `0` | `axis` | `case_count` | One column per parametric axis (`axis_count` columns total with `semantic_id = 1`); `components_per_entry = 1` (scalar) or `3` (vector) |
| `1` | `case` | `case_count` | Per-case equilibrium scalars / vectors |
| `2` | `case_k` | `case_count * k_count` | Case- and wavevector-indexed quantities |
| `3` | `case_k_mode` | `case_count * k_count * mode_count` | Dense modal hypercube (`0` when `mode_count == 0`) |
| `4` | `edge_axis0` | `0` if `axis0_len <= 1`, else `(case_count / axis0_len) * (axis0_len - 1) * k_count * mode_count` | Degenerates to `0` when `axis0_len <= 1` or `mode_count == 0` (equals `(case_count - 1) * k_count * mode_count` for 1D outer sweeps) |
| `5` | `edge_k` | `0` if `k_count <= 1`, else `case_count * (k_count - 1) * mode_count` | Degenerates to `0` for $K_0$-only sweeps (`k_count == 1`) or `mode_count == 0` |
| `6` | `k_only` | `k_count` | Shared reciprocal path arrays (`k_vec` with `components_per_entry = 3`, `k_path_s` with `components_per_entry = 1`) |

### 4.4 Canonical Column Registry

Zarr datasets under `<stem>.zarr/parametric_cube` store scientific scalars and overlaps in full `f64` precision. In `FMPC01`, primary physical coordinates and spectral frequencies (`axis_values`, `k_vec`, `k_path_s`, `m_avg`, `e_total_j`, `max_torque_a_per_m`, `freq_hz`, `linewidth_hz`) remain `f64`, while UI/visualization observable encodings (`eta_fmr`, `bls_intensity`, `ipr`, `v_group_m_per_s`, `ellipticity`, `overlap_prev_axis0`, `overlap_prev_k`) are intentionally narrowed from Zarr `f64` to IEEE-754 `f32` to halve browser transfer size without affecting authoritative `f64` Zarr archives.

| `semantic_id` | Name | `dtype` | `rank_scope` | Components | SI Unit | Notes |
|---|---|---|---|---|---|---|
| `1` | `axis_values` | `f64` | `0 (axis)` | `1` or `3` | per axis | One column per axis (`axis_count` total), ordered by metadata index |
| `2` | `k_vec` | `f64` | `6 (k_only)` | `3` | $\mathrm{rad\,m^{-1}}$ | Shared wavevector sample coordinates (`element_count = k_count`) |
| `3` | `k_path_s` | `f64` | `6 (k_only)` | `1` | $\mathrm{rad\,m^{-1}}$ | Cumulative k-path coordinate (`element_count = k_count`) |
| `10` | `m_avg` | `f64` | `1 (case)` | `3` | $1$ | Mean equilibrium magnetization |
| `11` | `e_total_j` | `f64` | `1 (case)` | `1` | $\mathrm{J}$ | Total equilibrium energy |
| `12` | `max_torque_a_per_m` | `f64` | `1 (case)` | `1` | $\mathrm{A\,m^{-1}}$ | Accepted relaxation torque residual |
| `20` | `freq_hz` | `f64` | `3 (case_k_mode)` | `1` | $\mathrm{Hz}$ | Physical eigenfrequency |
| `21` | `linewidth_hz` | `f64` | `3 (case_k_mode)` | `1` | $\mathrm{Hz}$ | Modal HWHM linewidth |
| `22` | `eta_fmr` | `f32` | `3 (case_k_mode)` | `1` | $1$ | Uniform RF FMR coupling weight (narrowed from Zarr `f64`) |
| `23` | `bls_intensity` | `f32` | `3 (case_k_mode)` | `1` | $1$ | BLS intensity proxy (narrowed from Zarr `f64`) |
| `24` | `ipr` | `f32` | `3 (case_k_mode)` | `1` | $1$ | Spatial localization inverse participation ratio (narrowed from Zarr `f64`) |
| `25` | `v_group_m_per_s` | `f32` | `3 (case_k_mode)` | `1` | $\mathrm{m\,s^{-1}}$ | Group velocity $\partial\omega/\partial k$ (narrowed from Zarr `f64`) |
| `26` | `ellipticity` | `f32` | `3 (case_k_mode)` | `1` | $1$ | Precession ellipticity (narrowed from Zarr `f64`) |
| `30` | `branch_id` | `i32` | `3 (case_k_mode)` | `1` | $1$ | Tracked branch/sheet ID (`-1` = untracked) |
| `31` | `overlap_prev_axis0` | `f32` | `4 (edge_axis0)` | `1` | $1$ | Parallel-transported squared overlap across outer axis (narrowed from Zarr `f64`) |
| `32` | `overlap_prev_k` | `f32` | `5 (edge_k)` | `1` | $1$ | Squared overlap across adjacent k-samples (narrowed from Zarr `f64`) |
| `33` | `field_retained_mask` | `u8` | `3 (case_k_mode)` | `1` | $1$ | `1` if 3D eigenvector exists in Zarr, `0` if omitted |

### 4.5 Fail-Closed Decoder Rules

Both Rust and TypeScript (`apps/control-room`) decoders MUST reject buffers with:
- wrong magic, unsupported version, unknown flag bits, or non-zero reserved/metadata-padding/inter-column-padding bytes;
- `total_payload_bytes != buffer.len()` or misaligned offsets (`offset % 8 != 0`);
- overlapping column byte ranges or out-of-bounds `[data_offset + byte_offset, +byte_length]`;
- unknown `rank_scope` (> `6`) or mismatch between `element_count` and the normative `rank_scope` $\to$ `element_count` table in §4.3 (including degenerate `0`-length edge arrays when `axis0_len <= 1` or `k_count <= 1`).

---

(openapi-v2-routes)=
## 5. OpenAPI v2 Route Family

All routes live under `/v2/*`, project Rust `utoipa` schemas into `apps/control-room/src/kernel/api/generated/openapi-v2.json` and `openapi-v2-types.ts`, and preserve `requested_execution` separately from `resolved_execution`.

### 5.1 PCSS MicroLab Study-Sweep Orchestration Routes

| Method & Path | Request / Query | Response & Status Codes | Semantics |
|---|---|---|---|
| `POST /v2/platform/microlab/study-sweeps/plan` | `StudySweepPlanRequest` (`session_revision`, `study_pipeline` or active session ref, optional `compute_routing`, `pilot_only`) | `200 StudySweepExecutionPlan`; `400` invalid IR; `409` stale session revision; `422` capability rejection | Pure compile & dry-run (zero Slurm side effects). Returns `invalidation_scope`, `effective_max_parallelism`, `shared_files` list, expanded case table, shard DAG topology, estimated transfer/storage size, and explicit physics/capability notices. |
| `POST /v2/platform/microlab/study-sweeps/runs` | `StudySweepRunRequest` (`plan_digest_sha256`, `session_revision`, `output_stem`, `partition` e.g. `proxima`, `max_workers`, `requested_device`, `pilot_only`) | `202 StudySweepPoolSummary`; `409` stale revision or budget approval required (ADR 0092); `422` unsupported GPU/lane request | Submits the DAG to the warm MicroLab pool (`pools.rs`), locks `shared_files`, enforces strict GPU provenance (`fallback_used=false`), and streams verified shards atomically into host WSL `<stem>.zarr`. |
| `GET /v2/platform/microlab/study-sweeps/runs/{pool_id}` | Path `pool_id` | `200 StudySweepPoolStatus`; `404` unknown pool | Thin JSON progress resource (pool state, worker states, shard states, `dataset_id`, `completed_cases`, `failed_case_indices`, pilot timing/VRAM measurements). |
| `POST /v2/platform/microlab/study-sweeps/runs/{pool_id}/retry` | `StudySweepRetryRequest` (`case_indices: Option<Vec<u32>>`, default all failed shards) | `202 StudySweepPoolSummary`; `404` unknown pool; `409` pool still active or no retryable shards | Re-enqueues only failed/timed-out cases without overwriting already committed cases in `<stem>.zarr`. |

### 5.2 Parametric Cube Analysis Routes

| Method & Path | Query / Headers | Response & Status Codes | Semantics |
|---|---|---|---|
| `GET /v2/sessions/current/analysis/parametric-cubes/{dataset_id}` | Optional `If-None-Match` | `200 ParametricCubeManifest`; `304 Not Modified`; `404` unknown dataset | Thin JSON control-plane manifest (`ETag`, `revision`, axes, `topology_fingerprint`, `field_retention`, switching boundaries, plaquette holonomy warnings, per-case requested/resolved provenance, binary links). |
| `GET /v2/sessions/current/analysis/parametric-cubes/{dataset_id}/tensor.bin` | Optional `If-None-Match` | `200 application/octet-stream` (`FMPC01`); `304`; `404` | Complete columnar hypercube binary tensor. |
| `GET /v2/sessions/current/analysis/parametric-cubes/{dataset_id}/mode-field` | Query: `case_index: u32`, `field_kind: "eigenmode_dm" \| "equilibrium_m"` (default `"eigenmode_dm"`), optional `k_index: Option<u32>`, `mode_index: Option<u32>`, `view: Option<"real" \| "imag" \| "abs" \| "phase">` (default `"real"`), `phase_rad: Option<f64>` (default `0.0`); `k_index`, `mode_index`, `view`, and `phase_rad` are required/active for `"eigenmode_dm"` and optional/ignored when `field_kind == "equilibrium_m"` | `200 application/octet-stream` (`FMVP`); `400` missing `k_index`/`mode_index` for `eigenmode_dm`; `404` out-of-range index; **`409 mode_field_omitted_by_retention`**; **`409 stale_eigen_mode_mesh`** | Streams a single on-demand 3D field slice in `FMVP` framing for the unified 3D WebGL viewport. |

### 5.3 Mandatory `409 Conflict` Error Payloads

1. **`409 mode_field_omitted_by_retention`**:
   ```json
   {
     "error_code": "mode_field_omitted_by_retention",
     "dataset_id": "ds_yig_fmr_01",
     "case_index": 14,
     "k_index": 20,
     "mode_index": 9,
     "retention_policy": { "policy": "top_modes", "top_k": 6 },
     "message": "3D eigenmode field (case=14, k=20, mode=9) was omitted by ModalFieldRetentionPolicy (top_modes, top_k=6)."
   }
   ```
2. **`409 stale_eigen_mode_mesh`**:
   ```json
   {
     "error_code": "stale_eigen_mode_mesh",
     "dataset_id": "ds_yig_fmr_01",
     "expected_topology_fingerprint": "sha256:...",
     "active_viewport_topology_fingerprint": "sha256:...",
     "message": "stale_eigen_mode_mesh: persisted parametric cube mesh identity does not match the active session viewport mesh."
   }
   ```

### 5.4 Realtime Invalidation Events

When a shard commits atomically to `<stem>.zarr`, the backend publishes a thin realtime event (`parametric_cube_updated`: `{ dataset_id, revision, completed_cases, total_cases, status }`). Frontend resource hooks invalidate and refetch `manifest` / `tensor.bin` by revision without pushing arrays over the event channel.

---

(ui-workbench-contract)=
## 6. Control Room UI Specification

### 6.1 Explorer Loop Rail (`Model -> Study`)

In `apps/control-room/src/modules/explorer/builders/study/`, `StudyPipelineNode::Sweep` renders as a collapsible parent container with a continuous vertical **loop rail** connecting its child stages (including nested loops):

- Inline loop badges display: case count, invalidation status (`Topology Locked` for `spectral_only`/`equilibrium_fixed_mesh`, `Per-Case Mesh` for `geometry_and_mesh`), state policy (`Independent`, `Continuation · 1× Serial`, `Pipelined · 1+K×`), and target (`Local` / `PCSS N× GPU`).
- Child stages inherit visual indentation on the loop rail; downstream fan-out stages in `pipelined_continuation` show a distinct parallel fan-out pill.

### 6.2 8-Slot Loop Inspector (`InspectorTemplate`)

Selecting a `SweepLoopNode` renders inside the single binding `InspectorTemplate` ([spec 13](frontend-v2/13-inspector-and-property-editing.md#1a-one-inspector-template-2026-11-20-binding)) with exact slot allocation:

1. **Path & node actions:** `Study / Stages / Loop: <label>`, find property, actions menu (`Duplicate`, `Export Python`, `Delete`).
2. **Identity:** Study-domain loop glyph, inline-editable name, kind `SweepLoop`, copyable `node_id`, single state pill (`Ready · 30 cases` / `Running · 18/30` / `Partial · 28/30`).
3. **Facts (max 4 tiles, wrapped, never "unknown"):** `Cases` (e.g., `30 × 41 = 1,230`), `Mesh` (`Shared (1×)` / `Per-Case`), `State` (`Pipelined Continuation`), `Target` (`PCSS 20× GPU` / `Local`).
4. **Tabs:** `Axes & Range` | `State & Hysteresis` | `Case Table` | `PCSS Pool`.
5. **Notices:** Typed planner/physics notices with quick fixes (e.g., warning when `independent` crosses a coercive region without saturation seed; notice explaining `effective_max_parallelism = 1` on pure continuation; refusal notice when explicit GPU has no compatible backend).
6. **Sections (collapsible with summary & dirty/error badges):** Axis definitions & combinator (`product` / `zip`), State carry ports & rollback supervisor, `ModalFieldRetentionPolicy` & storage estimate, `AdaptiveBisectionPolicy`, Case Preview Table (`Preview Case in 3D`), and `Pilot Case (#0) & Auto-Sizing` runner showing measured peak RAM/VRAM, runtime $t_0$, and recommended Slurm worker count / walltime.
7. **Property rows:** Label, physics symbol card (definition, SI unit, typical range), control with in-field unit switcher (`mT`/`T`/`kA/m`, `deg`/`rad`, `rad/μm`/`rad/m`), copy-as-Python context action, per-field revert.
8. **Commit bar:** Floating `staged` commit bar (`Revert` / `Apply`, `Ctrl+Enter`), prompting confirmation when an edit changes `invalidation_scope` to `geometry_and_mesh` or invalidates an active run.

### 6.3 `Parametric Mode Workbench` (Analyze / Results)

- **Single data load, 60 FPS interaction:** Fetches `ParametricCubeManifest` + `tensor.bin` (`FMPC01`) into typed arrays; all axis pivots, dimension sliders, observable filters, and cursor readouts run locally in memory with zero network round-trips.
- **Dimension Pivot & Slicer Bar:** Selects `X-Axis` ($B$, $k$, or any named sweep axis) and renders scrubbable sliders for every remaining dimension (e.g., scrubbing $B$ across $+300 \to -300\;\mathrm{mT}$ animates the live $f(k)$ dispersion curve at 60 FPS).
- **Synchronized plots:**
  - 1D $f(B)$ at fixed $k$ or 1D $f(k)$ at fixed $B$ with dashed vertical `SwitchingBoundary` markers and `PlaquetteHolonomyWarning` badges;
  - 2D map $f(B, k)$ or intensity map $\chi''(B, f)$ with crosshair cursor;
  - Coupled mini hysteresis / equilibrium strip ($\langle m_\alpha \rangle(B)$ or $E_{\mathrm{total}}(B)$) aligned on the exact $B$ axis.
- **Observable Encoding:** Curve color/opacity/width selector: `Tracked Branch ID` (with one-click toggle to `Raw Mode Index`), `FMR Coupling η_ν`, `BLS Intensity`, `Localization (IPR)`, and `Overlap Confidence`.
- **Unified 3D WebGL Viewport Sync:** Clicking any `(case_idx, k_idx, mode_idx)` point or stepping along a tracked branch with `←` / `→` loads the on-demand `FMVP` slices for $\delta\mathbf{m}(\mathbf{r})$ (Re/Im/Abs/Phase) and $\mathbf{m}_0(\mathbf{r}; B_i)$ through an LRU cache into the single Control Room WebGL viewport. `409 mode_field_omitted_by_retention` shows a clean inline banner without clearing spectral plots; `409 stale_eigen_mode_mesh` blocks mismatched rendering and prompts mesh re-selection.

---

(adaptive-bisection-policy)=
## 7. `AdaptiveBisectionPolicy`

### 7.1 Schema and Defaults

| Field | Type | Default | SI Unit | Validation Domain | Meaning |
|---|---|---|---|---|---|
| `enabled` | `bool` | `false` | $1$ | `{true, false}` | Enables post-baseline adaptive midpoint insertion |
| `max_depth` | `u8` | `3` | $1$ | `[1, 8]` | Maximum recursive bisection depth per baseline interval |
| `max_additional_cases` | `u32` | `16` | $1$ | `[1, 512]` | Hard global cap on dynamically inserted cases |
| `min_step_si` | `f64` | required when `enabled=true` | axis SI | $> 0$, finite | Minimum allowed parameter interval width preventing infinite bisection at true discontinuities |
| `overlap_trigger_threshold` | `f64` | `0.75` | $1$ | `(0, 1)` | Bisect interval $(i, i+1)$ when the Hungarian-matched edge confidence $\min_{(m,n) \in \pi_{i \to i+1}^*} O_{mn}(i \to i+1) < O_{\mathrm{refine}}$ (matching $s(e)$ in Note `0835` Eq. `eq-2d-mcst-sheet-labeling`), or when any tracked mode at step $i$ is left unmatched in $\pi_{i \to i+1}^*$ |
| `equilibrium_jump_trigger` | `f64` | `0.15` | $1$ | `(0, 2)` | Bisect interval $(i, i+1)$ when $\Delta m_{\max}(i \to i+1) > \Delta m_{\mathrm{refine}}$ |
| `soft_mode_frequency_hz` | `Option<f64>` | `null` | $\mathrm{Hz}$ | `> 0` if present | Bisect interval bracketing a soft mode $\min_n f_n < f_{\mathrm{soft}}$ |
| `holonomy_trigger` | `bool` | `true` | $1$ | `{true, false}` | Bisect 2D intervals bordering any elementary plaquette with $h(\square_{i,j}) = 1$ |

### 7.2 Scheduling & Physical Causality Rules

1. Baseline cases execute first; refinement evaluates adjacent intervals $(i, i+1)$ in descending priority order (largest equilibrium jump or lowest overlap first) subject to `max_depth`, `max_additional_cases`, and $|x_{i+1} - x_i| \ge 2\,\text{min\_step\_si}$.
2. **For `independent` sweeps:** Midpoints $x_{i+1/2} = \frac{1}{2}(x_i + x_{i+1})$ are enqueued immediately into the warm MicroLab worker pool before pool teardown.
3. **For `continuation` and `pipelined_continuation` sweeps:** Midpoint refinement MUST seed from the accepted left-endpoint checkpoint $\mathbf{m}_0(x_i)$ (never backward from $x_{i+1}$ across a switching jump) and re-evaluate the sub-chain $x_i \to x_{i+1/2} \to x_{i+1}$ when a switching boundary shifts, preserving exact hysteresis causality. If `|x_{i+1} - x_i| < 2 * min_step_si`, bisection stops cleanly and records the localized `SwitchingBoundary` interval width in `switching_boundaries.v1.json`.
