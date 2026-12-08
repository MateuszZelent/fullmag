# Design: Modal Streaming Storage, Budget Unblocking & Scientific Lean-Up (Project 1 / Stage 1)

**Date:** 2026-12-07  
**Status:** Ready for Final User Approval (builder check completed & integrated)  
**Scope:** Project 1 of 2 (Stage 1: Streaming `modal_eigen_manifest@v2`, budget/GC/recovery fixes, UI honesty, on-demand CLI Zarr export, and scientific representation reduction). Project 2 (Stage 2: 50–500 GB / H100 paged `generation.v3`, C++ cuDSS block ABI, stateful `ArtifactSink`, direct CAS `begin_object()`, spatial Zarr chunking/LOD, virtual Python `Zarr-over-CAS` adapter, on-demand HTTP/Python demag endpoints, `.fms` Linked/Portable ZIP64, time-domain closed segments, dynamic multi-worker storage ledger, multi-GPU cluster publishing) is a separate follow-up project.

---

## 1. Intent & Why

### The Immediate Production Failure
On the live RTX 4080 SUPER FEM GPU stack (`worktrees/cofeb-2300x700-live`, port `13006`, session `simulation-2026-12-07-162725`, `run-live-60e28d1ce455c558a157d834ee2f7a11e4c460d37c76da0d85e405a649393cc9`), a real open-airbox CoFeB thin-film study (`2300 × 700 × 1.7 nm`, `41,020` mesh nodes, `232,116` tetrahedra, `N = 160` eigenmodes, `all_modes=True`) executed cleanly:
- Stage 1 (`Relax 1`) converged in `48.2 s`.
- Stage 2 (`Eigenmodes 2`, FEM GPU FP64 `strict`, augmented cuDSS) converged in `11 min 51 s` (`0.2630 – 2.4754 GHz`, max relative L2 residual `8.44e-11`, `161`-point Fourier projection, `1627/1627` verified files on disk; `230` certified modes found, `160` accepted due to `count=160` → `window_complete: false`).
- **At the final publication step**, `accepted_fem_modal_worker::capture_bundle` (`crates/fullmag-api/src/accepted_fem_modal_worker.rs:156-241`) rejected the finished `4.756 GiB` (`5,106,389,752 B`) generation with:
  `native FEM modal generation exceeds the accepted artifact budget`
  because `max_bytes = min(storage_bytes/2 [3.5 GiB], memory_bytes/8 [5.91 GiB], MODAL_EIGEN_BUNDLE_MAX_BYTES [2.0 GiB]) = 2.0 GiB`.
- Because publication failed before completion receipt persistence, `run_catalog.json` was marked `lifecycle: "failed"` (`artifact_count: 0`, no `worker_execution_completed.v1.json`), `/eigen/*` endpoints returned `404`, and Control Room silently fell back to an analytic Kalinikos–Slavin curve while hiding that 160 converged modes existed on disk.
- Upstream `master` (`ed38d0fe55`) also sets `all_modes=True` by default for single-k periodic/open airbox stages, so every realistic FEM modal run hits this wall.

### Strategic Motivation
1. **Direct-to-disk storage with on-demand loading:** Modal outputs must never be copied through monolithic in-memory buffers (`Vec<u8>`) during worker publication, CAS storage, or Live projection. UI reads only the specific spectrum/mode files requested; external Python workflows can export a self-contained `<stem>.zarr` on demand without automatic disk duplication.
2. **Elimination of arbitrary GB ceilings on total result size:** Total scientific output size must be bounded by actual available disk capacity (with safety headroom), never by arbitrary constants (`2 GiB`), `memory_bytes / 8`, or hardcoded `7 GiB` Docker defaults — establishing the foundation for `50–500 GB` simulations on NVIDIA H100 (`80–100+ GB` VRAM/RAM) systems.
3. **Elimination of redundant representation bloat:** The 160-mode CoFeB run (`4.76 GiB`) contained `~84–86%` avoidable bloat (legacy pretty-printed JSON duplicating binary vectors, raw `q`/`φ` arrays serialized as JSON inside v2 metadata, bit-identical `vector.bin` duplicating Zarr `0.0.0`, and unconditional full-airbox `demag_element_full.bin` reconstructible from `-\nabla\phi`).

---

## 2. Goals, Non-Goals & Anti-Goals

### Hard Milestone Gate Between Phase 1A and Phase 1B
**Phase 1A MUST be independently verified end-to-end on the real 160 CoFeB modes** (`run-live-60e28d1c...` recovered without re-Solve, live-verified in Control Room across `Eigensolve`, `Dispersion`, 2D/3D, A/B, GC, `delete_run` safety, and restart/re-open) **before** starting Phase 1B scientific representation changes.

### Goals — Phase 1A (Streaming Manifest Transport, Budget/GC Fixes, Auditable Recovery & UI Honesty)
1. **Lightweight streaming manifest codec (`fullmag.study.modal_eigen_manifest@v2`):**
   - Publish on the existing single `modal_artifacts` output port (`StudyPortDataKind::Artifact`).
   - Preserve full read compatibility for `fullmag.study.modal_eigen_bundle@v1` (`FMMODB01`) for existing sessions, checkpoints, and `.fms` archives.
   - Stream each unique generation member file directly from disk into CAS via `CasStore::put_file` (64 KiB buffer, O(1) RAM, automatic SHA-256 deduplication across identical files like `vector.bin` and Zarr `0.0.0`), pinning all member refs durably before committing the small manifest `StudyOutputPayload`.
   - Never allocate `BTreeMap<String, Vec<u8>>` or `encode_modal_eigen_bundle` on the v2 publication path.
2. **Decouple total payload size from RAM, lease storage caps & arbitrary constants:**
   - On the v2 path, remove `MODAL_EIGEN_BUNDLE_MAX_BYTES` (`2 GiB`), `memory_bytes / 8`, and `claim.lease.budget.storage_bytes / 2` as ceilings on total generation bytes; enforce bounded metadata limits only on the manifest/commit JSON documents themselves (`<= 16 MiB` manifest, `<= 4 MiB` commit for `generation.v2`).
   - Gate v2 modal runs on live preflight `available_storage_bytes` + safety headroom *before* launching GPU Solve, and emit rich size diagnostics (`used_bytes`, `available_bytes`, `limit_bytes`, top subdirectories) on capacity errors.
   - Keep `HostResourceLedgerPolicy.total_budget.storage_bytes` static and restart-safe (never derived from volatile free space — see Section 4.5).
3. **Zero-copy Live projection & CAS-backed virtual Generation Resolver:**
   - Remove mandatory unpacking of the entire generation into `attempt/analysis/` for `modal_eigen_manifest@v2`.
   - `live_accepted_projection.rs` verifies only the small v2 manifest (`<= 16 MiB`), owner binding, and `frequency_domain/manifest.v1.json` — never reading multi-GB blobs into RAM.
   - API artifact handlers (`results.rs`, `eigen.rs`, `frequency_domain.rs`, `fields.rs`) resolve individual requested files via a `ModalArtifactSource` abstraction (verified local generation fast path when intact + authoritative per-file CAS fallback so restart/re-open works independently of `worker-attempts/`).
   - Fix quadratic overhead in `GenerationCapture::read_member_bounded` (`crates/fullmag-session/src/frequency_domain_artifact_generation.rs:352`): avoid re-reading and re-parsing `generation.v2.json` on every single file read in batch loops.
4. **Full durability, GC, reachability, provenance & `.fms` integration (mandatory before enabling v2 writes):**
   - Register `modal_eigen_manifest@v2` across `fullmag-application`, `fullmag-runtime-control`, and `fullmag-session`.
   - Update all four `fullmag-session` traversal paths (`reachability.rs` live-store walker, `reachability.rs` archive walker, `accepted_provenance.rs`, and `fms.rs` export/import) so every member `object_ref` in a published or recovered `modal_eigen_manifest@v2` is a live reachable CAS edge protected from GC.
   - Fix both verified OOM bugs in `fullmag-session`:
     - `crates/fullmag-session/src/store.rs:7619` (`gc_preview`): replace `self.cas.get(&hash)?` with streaming `self.cas.verified_length(&hash)?`.
     - `crates/fullmag-session/src/reachability.rs:2934` (`follow_store_object_ref`): replace `fs::read(&object_path)?` with streaming `crate::cas::verified_file_length(&object_path, object_ref)?`.
5. **Auditable recovery via Recovered `SolutionSet` (Option B — following `completed_inspection_recovery.rs`):**
   - Preserve the original `run_catalog.json` (`lifecycle: "failed"`), `artifact_catalog.json`, `worker_process_exit_receipts/`, and coordinator journal **100% immutable** (never weakening core journal/lease/admission fences).
   - Publish the independently verified, complete on-disk modal generation (`modal_eigen_manifest@v2`) as an auditable **recovered `SolutionSet`** (`execution_status: Failed`, full recovery provenance evidence), supporting **GPU (and CPU) released leases without `worker_execution_completed.v1.json`**.
   - Extend `live_accepted_projection.rs`, `/v2/analysis/runs`, `results.rs`, `eigen.rs`, `frequency_domain.rs`, `fields.rs`, `delete_run`, GC, `.fms` reachability, and Control Room UI so recovered runs are fully inspectable (`Eigensolve`, `Dispersion`, 2D/3D, A/B, restart/re-open) and clearly labeled **`Recovered`**.
6. **Control Room UI scientific honesty & status clarity:**
   - Display incomplete frequency windows (`window_complete === false` / `truncated_by_requested_count === true`, e.g., `Incomplete window: 160 / 230 certified modes`) prominently in `Eigensolve` and `Dispersion`.
   - Distinguish 5 explicit states in `Eigensolve` / `Dispersion`: (a) solving, (b) publication failed (showing failure reason and explicit note that any analytic overlay is NOT simulation output), (c) recovered (`Recovered` badge on failed-publication run whose verified `SolutionSet` is loaded), (d) published with 0 modes, (e) accepted & published.
   - Label single-`k` (`k=0`) Fourier projection spectra (`fourier_spectrum.v1.json`) explicitly as `Spatial FT of k=0 Eigenmodes`.

### Goals — Phase 1B (Scientific Representation Lean-Up, Storage Profiles & On-Demand CLI Zarr Export)
1. **Remove legacy `eigen/modes/mode_XXXX.json` as an internal intermediate format:**
   - Refactor `eigen_native_artifacts.rs` & `eigen_output.rs:2995` to emit canonical v2 metadata, `mode_fields.zarr`, and binary coefficients directly from typed Rust structs without generating and re-parsing `eigen/modes/mode_XXXX.json`.
   - Keep legacy API endpoint `GET /v2/sessions/current/analysis/eigen/modes/{mode_index}` (`eigen.rs:127`) working via an on-demand compatibility adapter over v2 metadata + Zarr; keep file emission opt-in (`legacy_export=True` or `profile="qualification"`).
   - Store `node_mass_weights` **once** per mesh/DOF-order instead of repeating it 160×.
2. **Move `q` and `φ` coefficients from per-mode v2 JSON into canonical binary FP64 Zarr (`eigen/coefficients.zarr`):**
   - Strip `q_real`, `q_imag`, `phi_real`, `phi_imag` arrays from `eigen/modes/sample_XXXX/mode_XXXX.json` (`584 MiB` → `~1 MiB` total for 160 modes, eliminating the `3.8 MB` JSON parse stall on every mode click in `results.rs:5548`).
   - Store complex FP64 coefficients in `eigen/coefficients.zarr/sample_XXXX/mode_XXXX/{q_complex,phi_reduced_complex}` (`~195 MiB` total) plus shared `basis/mass_weights`.
   - Update `scripts/verify_fem_open_airbox_k0_convergence.py:1359` to read binary `coefficients.zarr` with fallback to legacy inline JSON fields.
3. **Deduplicate `vector.bin` vs `mode_fields.zarr`:**
   - Stop emitting bit-identical `eigen/mode_fields/.../vector.bin` (`300 MiB`) by default when `mode_fields.zarr` is written.
   - Update `crates/fullmag-runner/src/artifacts.rs:2821` and `scripts/comsol_modal_field_certificate.py` / `scripts/verify_fem_frequency_domain_eigen_artifacts.py:2774` so `compatibility_binary_payload_path` is optional when canonical `zarr_chunk_path` is valid (matching `docs/specs/frequency-domain-artifacts-v2.md:1155`).
4. **Decoupled modal storage profiles (`visualization` | `scientific` [default] | `qualification`):**
   - Keep `all_modes=True` controlling mode selection; add `profile` (default `scientific`) and `legacy_export: bool = False`.
   - **`scientific` (default, ~687–787 MiB for 160 CoFeB modes — ~84–86% reduction):** spectrum, diagnostics, Fourier projection, `mode_fields.zarr`, lightweight v2 metadata, `coefficients.zarr` (`q`, `φ`, shared `mass_weights`), and `physical_potential.v2.json` (referencing shared open-`k=0` `φ` bytes when `C_\phi = I` is proven; separate `potential_full.bin` for Floquet `k≠0`), with element-level `demag_element_full` declared `on_demand_p1_gradient` backed by a shared Rust reconstruction function in `fullmag-runner`.
   - **`qualification` (opt-in):** full independent `demag_element_full.bin`, `potential_full.bin`, `physical_potential.v1.json`, and compatibility exports required by C1/A1 gates, `scripts/validate_de_physical_potential.py:231`, and `scripts/comsol_modal_field_certificate.py:34,1298-1345`.
   - **`visualization` (opt-in, ~307 MiB for 160 CoFeB modes):** spectrum, diagnostics, Fourier projection, `mode_fields.zarr`, lightweight v2 metadata, mesh/provenance only.
5. **Minimal on-demand streaming CLI Zarr exporter (`fullmag-api export-modal-zarr`):**
   - Streams a published or recovered `modal_eigen_manifest@v2` (or legacy `v1`) directly from CAS into a self-contained `<stem>.zarr` directory (+ lightweight spectrum/metadata files) readable directly from Python (`zarr.open`) without a running backend.
   - Strictly on-demand (zero automatic disk duplication); uses 64 KiB streaming copy with SHA-256 verification per file.

### Non-Goals (Explicitly Deferred to Project 2)
- Paged `frequency_domain_artifact_generation.v3` (>65,536 members / >4 MiB commit marker, e.g., `50 k × 200 modes`).
- Stateful `ArtifactSink` replacing `Vec<AuxiliaryArtifact>` inside `fullmag-runner` and streaming C++ cuDSS FFI block ABI (`solve_next_certified_block`).
- Direct zero-copy `CasStore::begin_object()` streaming writer.
- Spatial Zarr sub-chunking, compression codecs, and LOD rendering inside `fields.rs:7783`.
- Standalone Python virtual `Zarr-over-CAS` store adapter (`fullmag-py`).
- HTTP endpoint and `fullmag-py` helper for on-demand `demag_element_full` reconstruction.
- Multi-`k` sliding-window tracking, time-domain closed trajectory segments, `relax_handoff` / `frequency_response` / `frozen_state` migrations, `initialize_fdm_host` (`16 CPU / 64 GiB`) policy changes, dynamic multi-worker `HostResourceLedger` storage reservations/migrations, and `.fms` Linked vs Portable ZIP64 streaming archive rewrite.

### Anti-Goals
- **Silent GC data loss:** Enabling `modal_eigen_manifest@v2` writes before `reachability.rs`, `gc_preview`, `accepted_provenance.rs`, and `SolutionSet` CAS pin retirement traverse all member CAS refs.
- **Weakening immutable durability invariants:** Mutating `run_catalog.json`, `artifact_catalog.json`, `worker_process_exit_receipts/`, or coordinator journal during recovery, or exposing writable hardlinks into CAS inodes.
- **Breaking restarts on existing Docker ledgers:** Feeding volatile `available_storage_bytes` into static `HostResourceLedgerPolicy.total_budget.storage_bytes` (which would trip `bind_measured_capacity_policy_for_application` on restart).
- **Breaking existing sessions or qualification gates:** Regressing `FMMODB01` (`v1`) reads, COMSOL `v1` qualification certificates, `validate_de_physical_potential.py`, or K0 convergence verification.
- **Misleading UI fallbacks:** Rendering an analytic dispersion curve after a failed publication without an explicit failure/fallback indicator.

---

## 3. Approaches Considered & Selected

### Storage & Publication Architecture
| Approach | Summary | Trade-offs | Verdict |
|---|---|---|---|
| **1. Pure CAS Manifest** | Replace `FMMODB01` with a flat CAS manifest referencing per-file CAS objects | Strong immutability/GC/recovery; lacks direct external Zarr export without adapter | Partially adopted |
| **2. External Project Storage Only** | Store Zarr only in `AcceptedProjectStorage` outside CAS, put only path + commit in `SessionStore` | Zero CAS copy, direct Python access; weakens `.fms` portability, risks broken paths on move, diverges from CAS durability model | Partially adopted |
| **3. Split into N `StudyOutputPort`s** | Extend `frequency_response` pattern to 1 port per mode/sample | Explodes to 10,000 ports for 50 k × 200 modes; fights Zarr structure | **Rejected** |
| **Hybrid 1+2 (Selected)** | **Single `modal_artifacts` port carrying lightweight `modal_eigen_manifest@v2` + per-file streaming CAS objects + CAS-backed virtual `ModalArtifactSource` resolver + on-demand CLI `<stem>.zarr` exporter (Phase 1B) + `scientific` lean representation** | Preserves full CAS immutability, SHA-256, GC, recovery, and `.fms` compatibility while eliminating monolithic RAM transport, removing arbitrary GB limits, enabling standalone Python Zarr export on demand, and cutting storage 84–86% | **Selected** |

### Recovery Architecture (Chosen: Option B)
| Option | Summary | Trade-offs | Verdict |
|---|---|---|---|
| **Option A** | Mutate `run_catalog.json` to `Succeeded` + append `artifact_catalog.json` under a new recovery receipt; relax 5 core journal/lease/admission fences | Allows downstream stages to chain off recovered stage, but modifies 5 core durability/replay fences in `fullmag-session` & `fullmag-runtime-control` | **Rejected** |
| **Option B (Selected)** | **Keep `run_catalog.json` (`Failed`), `artifact_catalog.json`, and coordinator journal immutable; publish verified `modal_eigen_manifest@v2` as an auditable recovered `SolutionSet` (following `completed_inspection_recovery.rs`, extended for GPU leases without `worker_execution_completed.v1.json`)** | Zero weakening of core session/journal fences; native integration with `SolutionSet` CAS pin retirement, GC, `.fms`, and `delete_run`; clear `Recovered` UI provenance; downstream stage chaining remains closed off failed runs | **Selected** |

---

## 4. Detailed Architecture & Contracts

### 4.1 Codec & Schema: `fullmag.study.modal_eigen_manifest@v2`
- **Constants** (`crates/fullmag-application/src/modal_eigen_manifest.rs`, exported from `lib.rs`):
  - `MODAL_EIGEN_OUTPUT_PORT = "modal_artifacts"` (unchanged single port).
  - `MODAL_EIGEN_MANIFEST_CODEC_ID = "fullmag.study.modal_eigen_manifest"`
  - `MODAL_EIGEN_MANIFEST_CODEC_VERSION = "v2"`
  - `MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES: usize = 16 * 1024 * 1024` (bounds ONLY the manifest JSON document, NOT `logical_bytes`).
  - `MODAL_EIGEN_MANIFEST_MAX_MEMBERS: usize = 65_536` (Stage 1 bound matching `generation.v2`; lifted by paged `generation.v3` in Project 2).
- **Canonical JSON Payload** (`#[serde(deny_unknown_fields)]`, canonical sorted keys):
  ```json
  {
    "schema_version": "fullmag.study.modal_eigen_manifest.v2",
    "generation_id": "sha256:<64-hex>",
    "commit": { "... exact GenerationCommit (frequency_domain_artifact_generation.v2) ..." },
    "owner": {
      "session_id": "<session-id>",
      "run_id": "<run-id>",
      "step_id": "<stage-id>",
      "stage_kind": "eigenmodes",
      "task_id": "<task-id>",
      "attempt_id": "<attempt-id>",
      "ownership_epoch": 1,
      "runtime_id": "runtime:modal:<attempt-id>:epoch-<epoch>"
    },
    "logical_bytes": 5105957258,
    "unique_cas_bytes": 4764000000,
    "member_count": 1627,
    "members": {
      "eigen/spectrum.v2.json": {
        "object_ref": "<64-hex-sha256>",
        "byte_length": 700416
      }
    },
    "recovery": null
  }
  ```
- **Invariants enforced by `decode_modal_eigen_manifest_v2`:**
  1. `bytes.len() <= MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES`.
  2. `commit.content.schema_version == "frequency_domain_artifact_generation.v2"` and `commit.generation_id == generation_id` matches `sha256(canonical_json(commit.content))`.
  3. `commit.content.producer` matches `(owner.run_id, owner.step_id, owner.stage_kind)` and rejects symbolic IDs (`current`, `run:current`, `*:current`).
  4. Exact 1:1 bijective match between `commit.content.members` and `manifest.members`: every path is safe/portable (case-insensitive unique, no traversal), `member.object_ref` equals the 64-hex suffix of `commit.content.members[path].sha256` (`sha256:<hex>`), and `byte_length` matches identically.
  5. Required modal control members exist: `frequency_domain/manifest.v1.json`, `eigen/diagnostics/solver.v1.json`, and either `eigen/spectrum.v2.json` or (`eigen/path.json` + `eigen/dispersion.csv`).
  6. `logical_bytes == sum(member.byte_length)` (checked arithmetic) and `unique_cas_bytes == sum(byte_length over distinct object_ref)`.
  7. Optional `recovery` metadata (set only when published via auditable recovery):
     ```json
     {
       "source_attempt_id": "<original-failed-attempt-id>",
       "source_ownership_epoch": 1,
       "source_exit_receipt_id": "<worker-process-exit-id>",
       "recovered_at": "2026-12-07T20:00:00Z",
       "verification_mode": "full_member_sha256_and_owner_verified"
     }
     ```
- **`StudyOutputPayload` stays unchanged (`bytes: Vec<u8>`):** because `modal_eigen_manifest@v2` encodes ONLY the small manifest JSON (~350 KB for 160 modes), no host-local path leaks into the orchestration contract.

### 4.2 Streaming Publication Flow (Worker → CAS)
In `crates/fullmag-api/src/accepted_fem_modal_worker.rs`, `accepted_modal_lifecycle.rs`, and `accepted_study_worker.rs`:
1. **Preflight (before Solve):**
   - Estimate conservative generation size from mesh node/element count, requested mode count, k-sample count, and storage profile (`visualization` / `scientific` / `qualification`).
   - Measure live available disk capacity on `store.root()` (and `AcceptedProjectStorage` paths if configured) via `available_storage_bytes`.
   - Require `estimated_generation_bytes + estimated_unique_cas_bytes + headroom` (`headroom = max(512 MiB, 5% of estimated)` — **our call**). Fail fast before launching GPU solve with structured diagnostics (`estimated_bytes`, `available_bytes`, `headroom_bytes`) if insufficient space exists.
   - **No total-size ceiling from `MODAL_EIGEN_BUNDLE_MAX_BYTES`, `memory_bytes / 8`, or `claim.lease.budget.storage_bytes / 2`** on the v2 modal path (only keep bounded metadata limits on sample descriptors and control JSON files).
2. **Solve:** Runner executes and writes immutable generation under `native_root`.
3. **Streaming CAS Ingestion (replaces `capture_bundle`):**
   - Capture the immutable generation once (`artifact_generation::capture(native_root)`).
   - Verify `capture.is_immutable()` and validate the small control JSON members (`frequency_domain/manifest.v1.json`, `eigen/spectrum.v2.json` or `eigen/path.json`, `eigen/diagnostics/solver.v1.json`) bounded to `16 MiB` each.
   - Iterate unique `(object_ref, source_path, byte_length)` across `capture.commit.content.members` and stream each file into CAS via public `SessionStore::put_verified_cas_file` (wrapping `CasStore::put_file`, 64 KiB buffer, SHA-256 verified and durably pinned per object before commit).
   - Verify `capture.ensure_current(native_root)?` once after the loop (not per file!).
   - Build and validate the `modal_eigen_manifest@v2` JSON bytes, return as `StudyOutputPayload` on port `modal_artifacts`.
   - Pin lifecycle: once `persist_completed_worker_execution` / `artifact_catalog.json` durably records the manifest (whose member refs are now reachable via `reachability.rs`), member CAS pins are released cleanly through the existing store pin-retirement path.
4. **No `restore_published_closure` unpack on v2:**
   - `accepted_modal_lifecycle.rs` skips `restore_published_closure` for `modal_eigen_manifest@v2`, eliminating the third full copy to `attempt/analysis/`.

### 4.3 Live Projection & CAS-Backed Virtual Generation Resolver
In `crates/fullmag-api/src/live_accepted_projection.rs` and `crates/fullmag-api/src/router_v2/handlers/analysis/{results.rs,eigen.rs,frequency_domain.rs,runs.rs}` + `data/fields.rs`:
1. **`completed_modal_eigen_projection` resolves three authoritative modal sources in precedence order:**
   - **Normal accepted `modal_eigen_manifest@v2`** (from `Succeeded` task in `run_catalog` + `artifact_catalog`): reads ONLY the manifest (`<= 16 MiB`) from CAS, validates owner tuple & `frequency_domain/manifest.v1.json` (`<= 16 MiB`), returns CAS-backed projection.
   - **Legacy accepted `modal_eigen_bundle@v1` (`FMMODB01`)**: existing path preserved untouched (bounded by `MODAL_EIGEN_BUNDLE_MAX_BYTES = 2 GiB`).
   - **Recovered `SolutionSet` carrying `modal_eigen_manifest@v2`** (for a `Failed` run that underwent auditable recovery — Option B): verifies the `SolutionSet` catalog binding, manifest owner tuple, recovery evidence, and `frequency_domain/manifest.v1.json` (`<= 16 MiB`), and returns the same CAS-backed projection marked `is_recovered: true` with recovery provenance metadata.
2. **CAS-Backed Virtual Generation Resolver (`ModalArtifactSource` — our call):**
   - Variants:
     - `LocalDirectory { root, generation }` (for legacy v1, folder browse, and external `folder_path`),
     - `CasManifest { store, manifest, local_fast_root: Option<PathBuf>, is_recovered: bool }` (for v2 accepted & recovered runs).
   - Single-file read semantics:
     - Look up `(object_ref, expected_len)` in `manifest.members` — absent paths return `None` immediately (strict generation closure, no fallback to mutable directories).
     - Read bounded bytes from `local_fast_root` (only if generation commit matches and file length + SHA-256 match `object_ref`) or authoritatively from `store.cas().get_bounded(&object_ref, single_member_limit)` (verifying SHA-256 and regular-file invariants).
     - Works identically whether `worker-attempts/` exists on disk or has been removed after session restore/import!
   - Fix `GenerationCapture::read_member_bounded` (`crates/fullmag-session/src/frequency_domain_artifact_generation.rs:352`): avoid re-reading and re-parsing the full `generation.v2.json` on every single member read in batch loops (verify marker once before/after or verify member hash against already-captured commit).

### 4.4 Durability, GC, Reachability, Provenance, `delete_run` & `.fms` Integration
All four `fullmag-session` traversal paths must support `modal_eigen_manifest@v2` (both in `study_output_manifest` AND in recovered `SolutionSet` members) before enabling v2 writes:
1. **`reachability.rs` (live-store walker & archive walker):**
   - Traverse every unique `member.object_ref` in `modal_eigen_manifest@v2` whether referenced via `artifact_catalog.json` (`study_output_manifest`) OR via a recovered `SolutionSet` catalog entry!
   - Fix `follow_store_object_ref` (`reachability.rs:2934`): replace `fs::read(&object_path)?` with streaming `crate::cas::verified_file_length(&object_path, object_ref)?`.
2. **`store.rs` (`gc_preview`) & CAS Pin Retirement:**
   - Fix `store.rs:7619`: replace `self.cas.get(&hash)?` with streaming `self.cas.verified_length(&hash)?`.
   - Ensure `delete_run` cleanly removes any recovered `SolutionSet` bound to the deleted run and verifies that once removed (and pins released), all unreferenced member CAS objects become cleanable GC candidates while still-referenced objects from other runs remain protected.
3. **`accepted_provenance.rs` & `fms.rs`:**
   - Include `modal_eigen_manifest@v2` member `object_ref`s in provenance closure and `.fms` archive export/import (within Project 1's existing `.fms` ZIP bounds).

### 4.5 Host Storage Capacity & Budget Policy (Builder-Check Resolution — Our Call)
To fix the `7 GiB` ceiling **without breaking container restarts** on `HostResourceLedger::bind_measured_capacity_policy_for_application` (`crates/fullmag-session/src/host_resource_ledger.rs:2712-2730`, which requires exact equality of persisted `HostResourceLedgerPolicy.total_budget.storage_bytes` across restarts and forbids changing it in `validate_policy_transition`):
1. **Decouple v2 modal total output size from `claim.lease.budget.storage_bytes`:** Total `logical_bytes` / `unique_cas_bytes` for `modal_eigen_manifest@v2` are gated strictly by live preflight `available_storage_bytes` + headroom (Section 4.2), NOT by `lease.budget.storage_bytes / 2`. Existing `7 GiB` Docker ledgers (including `cofeb-2300x700-live`) immediately unblock 160–500+ mode runs with zero host-ledger migration required.
2. **Keep `HostResourceLedgerPolicy.total_budget.storage_bytes` static & restart-safe (`runtime_service_main.rs:1472,1832`):**
   - Never derive `total_budget.storage_bytes` from volatile `available_storage_bytes`.
   - Honor explicit `FULLMAG_DOCKER_STORAGE_BYTES` when set; when unset on a **fresh** ledger creation, derive from **static total filesystem capacity** (`statvfs` total blocks × fragment size, minus a static safety reserve) rather than hardcoded `7 GiB`, while preserving existing persisted ledgers' `storage_bytes` across restarts so `bind_measured_capacity_policy_for_application` never breaks deployed volumes.
   - Dynamic multi-worker storage reservations and quiescent storage-capacity migration stay in Project 2.

### 4.6 Auditable Recovery via Recovered `SolutionSet` (Option B — User Decision)
Modeled directly on `crates/fullmag-api/src/completed_inspection_recovery.rs` and `crates/fullmag-runtime-control/src/solution_set/recovered_inspection.rs`, extended for **GPU and CPU modal attempts lacking `worker_execution_completed.v1.json`**:
- **Entry points (our call):**
  1. CLI subcommand: `fullmag-api recover-modal-publication --store-root <dir> --run-id <id> --task-id <id> --attempt-id <id> --epoch <n> --reason "<text>"`
  2. Operator HTTP endpoint: `POST /v2/analysis/runs/{run_id}/recover-modal-publication` (`{ task_id, attempt_id, ownership_epoch, reason }`)
- **Strict Verification Chain (Read-Only Checks Before Any Write):**
  1. Load `run_catalog.json`, `run_intent.json`, `artifact_catalog.json`, `task_admissions/<task>/<attempt>.json`, `resource_leases/.../<lease>.json`, and `worker_process_exit_receipts/` for `(run_id, task_id, attempt_id, ownership_epoch)`.
  2. Confirm the task is `Failed` in `run_catalog.json` with a matching `WorkerEvent::Failed` terminal journal entry and a `Released` lease (`Cpu` OR `Gpu`, matching `cpu_millis`, `memory_bytes`, `gpu_memory_bytes`, `storage_bytes`, `resource_id`, `lease_token`, and `exit_sequence == lease.heartbeat_sequence`).
  3. Confirm `worker_execution_started.v1.json` exists and matches `(run_id, task_id, attempt_id, ownership_epoch)`, while **`worker_execution_completed.v1.json` is allowed to be absent** (because failure happened in post-solve publication). Refuse if an accepted or already-recovered conflicting publication exists with a different `generation_id`.
  4. Capture the immutable generation on disk (`worker-attempts/<task>/<attempt>/epoch-<n>/frequency_domain/generations/<id>/generation.v2.json`) and verify:
     - `capture.is_immutable()` and canonical `generation_id == sha256(canonical_json(commit.content))`,
     - `commit.content.producer == (run_id, stage_id, "eigenmodes")`,
     - `frequency_domain/manifest.v1.json` matches `(session_id, run_id, stage_id, runtime_id)` and execution contract (`fem`, `double`, `strict`, `full_2x2`, matching requested/resolved device),
     - Relax→Eigen equilibrium handoff digest and source mesh topology fingerprint match the accepted `run_intent` and preparation receipt,
     - Required modal spectrum/diagnostics files exist and pass `validate_output` residual/sample checks,
     - **Every single member file (`1627/1627` for CoFeB)** matches its declared `byte_length` and `sha256` while streaming into CAS via `put_file`.
- **Immutable Audit Commit:**
  1. Never mutate or delete `run_catalog.json`, `artifact_catalog.json`, `worker_process_exit_receipts/`, leases, or coordinator journal.
  2. Write `modal_eigen_manifest@v2` (with populated `recovery` metadata referencing `source_attempt_id`, `source_ownership_epoch`, `source_exit_receipt_id`, `recovered_at`, `verification_mode`) into CAS.
  3. Commit a new **recovered `SolutionSet`** (`execution_status: Failed`, member artifact pointing to the `modal_eigen_manifest@v2` CAS object + canonical recovery provenance evidence document) through `SessionStore`'s `SolutionSet` commit transaction (retiring temporary CAS pins cleanly once reachable!).
  4. Idempotency: re-running recovery for the same `(run_id, task_id, attempt_id, ownership_epoch, generation_id)` returns the existing recovered `SolutionSet` without duplicating records or objects.
- **API & Run Catalog Surfacing:**
  - `GET /v2/analysis/runs` includes recovered modal `SolutionSet` runs with `lifecycle: "failed"`, `recovery_status: "recovered"`, `has_eigenmodes: true`, `has_fourier_spectrum: true`, `recovered_generation_id`, and full run-scoped `/v2/analysis/runs/{run_id}/frequency-domain/*` & `/v2/data/fields/*` serving via `ModalArtifactSource::CasManifest`.
  - Downstream study stages cannot automatically depend on a `Failed` (recovered) task.

### 4.7 Control Room UI Scientific Honesty (Phase 1A)
In `apps/control-room/src/modules/analysis-eigensolve/`, `analysis-dispersion/`, and shared frequency-domain summary components:
1. **Incomplete window badge:** Whenever `window_complete === false` or `truncated_by_requested_count === true`, show an amber warning badge in both `Eigensolve` and `Dispersion` headers (e.g., `Incomplete window: 160 / 230 certified modes (truncated by count=160)`).
2. **Explicit 5-state publication banner:** Distinguish cleanly between:
   - `Solving…`,
   - `Publication failed — computed modes not published` (shows backend failure reason; analytic overlay explicitly tagged `ANALYTIC MODEL (no published simulation modes)`),
   - `Recovered` (distinct badge on recovered `SolutionSet` runs showing full verified simulation modes + recovery provenance tooltip),
   - `0 modes found in window` (published empty spectrum),
   - `Published`.
3. **K0 Fourier projection clarity:** Label `fourier_spectrum.v1.json` from a `k=0` solve explicitly as `Spatial FT of k=0 Eigenmodes — 161 k-projection points` so it is never conflated with independent finite-`k` Bloch eigenproblems.

### 4.8 Phase 1B — Scientific Representation Lean-Up, Profiles & On-Demand CLI Zarr Export
*(Starts ONLY after Phase 1A passes independent live verification on the 160 CoFeB modes.)*
1. **Profile Contract (`ModalStorageProfileIR`):**
   - Enum: `Visualization`, `Scientific` (**default**), `Qualification`, plus optional `legacy_export: bool = false` on `OutputIR::EigenMode` / Python `study.save("mode", all_modes=True, profile="scientific", legacy_export=False)`.
   - Backward compatibility: older `ProblemIR` omitting `profile` deserializes as `Scientific`.
2. **Direct Typed Emission (No Legacy JSON Roundtrip):**
   - Refactor `eigen_native_artifacts.rs` and `eigen_output.rs:2995` to build v2 metadata (`~5 KB/mode`), `mode_fields.zarr`, and binary coefficients directly from typed Rust structs without generating and re-parsing `eigen/modes/mode_XXXX.json`.
   - Emit `eigen/modes/mode_XXXX.json` and `eigen/mode_fields/.../vector.bin` ONLY when `legacy_export == true` or `profile == Qualification`.
   - Keep `GET /v2/sessions/current/analysis/eigen/modes/{mode_index}` (`eigen.rs:127`) working via an on-demand compatibility adapter over v2 metadata + Zarr.
3. **Binary Coefficients Zarr (`eigen/coefficients.zarr`) — `Scientific` & `Qualification`:**
   - Zarr v2, uncompressed `<f8` little-endian:
     - `eigen/coefficients.zarr/basis/mass_weights/0` (`[n_nodes]`, `<f8`, written ONCE per generation)
     - `eigen/coefficients.zarr/sample_XXXX/mode_XXXX/q_complex/0.0` (`[q_dof_count, 2]`, `<f8`)
     - `eigen/coefficients.zarr/sample_XXXX/mode_XXXX/phi_reduced_complex/0.0` (`[phi_dof_count, 2]`, `<f8`)
   - Paths + SHA-256 recorded in lightweight `eigen/modes/sample_XXXX/mode_XXXX.json`.
   - Migrate `scripts/verify_fem_open_airbox_k0_convergence.py:1359` to read `coefficients.zarr` with fallback to legacy JSON fields.
4. **Physical Potential & On-Demand Element Demag (Rust-only in Project 1 — User Decision):**
   - **`Qualification`:** Unchanged (`potential_full.bin`, `demag_element_full.bin`, `physical_potential.v1.json`) — preserves `scripts/validate_de_physical_potential.py` and `scripts/comsol_modal_field_certificate.py` (`physical_potential.v1.json` + `potential_full.bin`) qualification contracts intact (**builder-check resolution, our call**).
   - **`Scientific` (default):** Emits `physical_potential.v2.json` referencing canonical full potential (aliasing `eigen/coefficients.zarr/.../phi_reduced_complex/0.0` when open-`k=0` `C_\phi = I` is proven; writing `potential_full.bin` for Floquet `k≠0`) and marking `demag_field` as `on_demand_p1_gradient` (`-\nabla\phi_{\mathrm{full}}`), backed by a shared Rust reconstruction helper in `fullmag-runner` (no HTTP/Python demag endpoint in Project 1).
   - **`Visualization`:** Omits `coefficients.zarr` and physical potential artifacts.
   - Update `crates/fullmag-runner/src/artifacts.rs:2821` and `scripts/verify_fem_frequency_domain_eigen_artifacts.py:2774` so `compatibility_binary_payload_path` (`vector.bin`) is optional when canonical `zarr_chunk_path` is valid; update `scripts/comsol_modal_field_certificate.py` to accept `zarr_chunk_path` with `vector.bin` fallback while continuing to run COMSOL campaigns under `profile="qualification"`.
5. **Minimal On-Demand Streaming CLI Zarr Exporter (Phase 1B — User Decision):**
   - Command: `fullmag-api export-modal-zarr --store-root <dir> --run-id <id> --output <stem>.zarr` (accepts either accepted `v2`/`v1` modal publications OR recovered modal `SolutionSet`s).
   - Streams canonical Zarr arrays (`mode_fields.zarr`, `coefficients.zarr` when present) plus spectrum/metadata sidecars straight from CAS via bounded 64 KiB `copy_verified_file` with per-file SHA-256 verification into a self-contained `<stem>.zarr` directory readable directly in Python (`zarr.open`) without a running backend.
   - Refuses overwriting existing output unless `--overwrite` is passed; zero automatic duplication during simulation.

---

## 5. Summary of Decisions & What Is Left to the Builder

### Decided by the User
- Split into **Full Project 1** (Phase 1A → hard verification gate on 160 CoFeB modes → Phase 1B) followed separately by **Project 2** (50–500 GB / H100).
- **Hybrid 1+2** storage architecture (`modal_eigen_manifest@v2` + CAS content truth + lazy `ModalArtifactSource` resolver).
- **Option B recovery:** immutable `Failed` `run_catalog.json` & coordinator journal + auditable recovered `SolutionSet` with full provenance, `Recovered` label, GPU lease support without `worker_execution_completed.v1.json`, GC/`delete_run`/restart/UI support, zero re-Solve.
- **On-demand streaming CLI `<stem>.zarr` exporter** in Phase 1B (full Python `Zarr-over-CAS` virtual adapter deferred to Project 2).
- **Rust-only on-demand `demag_element_full` reconstruction** in Phase 1B (HTTP/Python demag helpers deferred to Project 2), preserving independent `qualification` validation.
- **`profile="scientific"` as default.**

### Our Engineering Calls (For User Confirmation While Reading)
1. **Host ledger restart stability (Builder Check #2):** Decouple v2 modal total output size from `claim.lease.budget.storage_bytes` (gating strictly on live preflight `available_storage_bytes` + headroom) and keep `HostResourceLedgerPolicy.total_budget.storage_bytes` static (never volatile free space, derived from static total filesystem capacity only on fresh ledgers, preserving existing `7 GiB` ledgers across restarts).
2. **COMSOL qualification contract (Builder Check #4):** Route COMSOL / C1-A1 qualification runs through `profile="qualification"` so `physical_potential.v1.json` remains untouched as the COMSOL certificate contract, while relaxing `compatibility_binary_payload_path` (`vector.bin`) to optional in `artifacts.rs:2821` and `verify_fem_frequency_domain_eigen_artifacts.py:2774`.
3. **Preflight headroom formula:** `max(512 MiB, 5% of estimated output)` free disk headroom before launching solve.
4. **No mandatory `attempt/analysis/` unpack for v2:** Serve v2 runs via `ModalArtifactSource::CasManifest` (verified local fast path + authoritative CAS fallback), avoiding writable hardlinks into CAS inodes.
5. **Recovery trigger surface:** Provide both CLI (`fullmag-api recover-modal-publication`) and operator HTTP endpoint (`POST /v2/analysis/runs/{run_id}/recover-modal-publication`).
6. **Base branch:** Branch from latest `origin/master` (`5b75569697`), then sync/rebuild the `cofeb-2300x700-live` stack (`13006`) after Phase 1A tests pass to execute and verify live 160-mode recovery before starting Phase 1B.

### Left to the Builder
- Exact internal Rust module layout, helper function signatures, and error variant names across crates.
- Exact preflight size-estimation coefficients (calibrated against the 41,020-node / 232,116-tet CoFeB benchmark).
- OpenAPI schema & TypeScript client regeneration for the recovery endpoint and run-catalog recovery fields.
- Exact Control Room badge/banner styling using existing design tokens.

---

## 6. Verification & Acceptance Criteria (Project 1)

| Phase | Area | Verification Gate |
|---|---|---|
| **1A (Gate)** | **CoFeB 160-mode recovery (no re-Solve)** | Recover `run-live-60e28d1c...` (`1627/1627` verified files, GPU lease, no `worker_execution_completed.v1.json`) into a recovered `SolutionSet`; `run_catalog.json` remains `Failed` and coordinator journal untouched; live Control Room on `127.0.0.1:13006` displays `Recovered` badge, `Incomplete window: 160 / 230`, all 160 modes in `Eigensolve`, Fourier dispersion in `Dispersion`, and interactive 2D/3D/A-B mode fields. |
| **1A (Gate)** | **O(1) RAM transport, GC & `delete_run`** | Unit/integration tests prove `modal_eigen_manifest@v2` streams via `put_file`, `gc_preview` and `reachability` use streaming verification (zero full-blob `fs::read`/`cas.get`), zero live v2 or recovered-`SolutionSet` member objects are GC candidates, and deleting the run releases them cleanly. |
| **1A (Gate)** | **Restart & attempt-dir independence** | Restarting backend / opening session with `worker-attempts/` absent still serves spectrum, Fourier dispersion, and individual Zarr mode fields from CAS with SHA-256 verification; existing `7 GiB` Docker host ledger restarts cleanly without policy mismatch. |
| **1A (Gate)** | **Backward compatibility & UI 5-state honesty** | Existing `modal_eigen_bundle@v1` (`FMMODB01`) sessions work unchanged; Control Room tests verify failed-publication state shows error + explicit analytic-fallback badge instead of silent Kalinikos–Slavin fallback. |
| **1B** | **Fresh CoFeB & N ≥ 200 run under `scientific`** | Fresh Relax + Eigenmodes (`160` and `>= 200` modes) completes and publishes via `modal_eigen_manifest@v2` under default `profile="scientific"` (`<= 1 GiB` for 160 modes vs `4.76 GiB` before). |
| **1B** | **On-demand CLI `<stem>.zarr` export** | `fullmag-api export-modal-zarr` streams a self-contained `<stem>.zarr` readable directly via Python `zarr.open` with zero backend running, verifying SHA-256 of every exported file. |
| **1B** | **Scientific & qualification tests** | All affected Rust tests, Python contract tests (`verify_fem_open_airbox_k0_convergence.py`, `validate_de_physical_potential.py` under `qualification`, `comsol_modal_field_certificate.py` under `qualification`, `verify_fem_frequency_domain_eigen_artifacts.py`, `test_scene_document_problem_ir.py`), and Control Room Vitest/typecheck/lint pass. |
