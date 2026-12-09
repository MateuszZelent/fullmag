# Modal Streaming Storage — Phase 1A Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Ship streaming `fullmag.study.modal_eigen_manifest@v2` publication, CAS-backed virtual artifact resolution, streaming GC/reachability fixes, restart-safe host storage capacity policy, auditable GPU/CPU recovered `SolutionSet` publication (without `worker_execution_completed.v1.json`), and Control Room 5-state / `incomplete_window` scientific honesty — culminating in independent live recovery and verification of the 160 CoFeB eigenmodes on port `13006` before Phase 1B begins.

**Architecture:** Replace monolithic in-memory `FMMODB01` (`Vec<u8>`) modal packing on new writes with a small canonical JSON manifest (`modal_eigen_manifest@v2`, `<= 16 MiB`) whose member files are streamed individually into CAS via 64 KiB `put_file` without unpacking `attempt/analysis/`. Serve accepted v2, legacy v1, and recovered `SolutionSet` modal runs through one `ModalArtifactSource` resolver while keeping `run_catalog.json`, `artifact_catalog.json`, and coordinator journals 100% immutable during post-failure recovery.

**Tech Stack:** Rust (`fullmag-application`, `fullmag-session`, `fullmag-runtime-control`, `fullmag-api`, `axum`, `utoipa`, `sha2`, `serde_json`), TypeScript / React / Vitest (`apps/control-room`), Docker Compose (`scripts/docker_dev.py`).

**Spec:** `docs/superpowers/specs/2026-12-07-modal-streaming-storage-stage1-design.md`

## Global Constraints

- Base implementation branch on latest `origin/master` (`5b75569697`) in a dedicated worktree; never touch `/home/kkingstoun/git/fullmag/fullmag` WIP or stop unrelated Docker containers.
- Preserve single output port `MODAL_EIGEN_OUTPUT_PORT = "modal_artifacts"` (`StudyPortDataKind::Artifact`) and unchanged `StudyOutputPayload { bytes: Vec<u8>, .. }`.
- Preserve full read compatibility for `fullmag.study.modal_eigen_bundle@v1` (`FMMODB01`, capped at `MODAL_EIGEN_BUNDLE_MAX_BYTES = 2 GiB`).
- Bound `modal_eigen_manifest@v2` metadata to `MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES = 16 * 1024 * 1024` and `MODAL_EIGEN_MANIFEST_MAX_MEMBERS = 65_536`; impose zero total-payload limit (`logical_bytes` decoupled from `MODAL_EIGEN_BUNDLE_MAX_BYTES`, `memory_bytes / 8`, and `claim.lease.budget.storage_bytes / 2`).
- Never enable v2 manifest writes before all four `fullmag-session` traversal paths (`reachability.rs` live + archive walkers, `solution_set_catalog.rs::durable_objects_locked`, `accepted_provenance.rs`, `fms.rs`) protect every member `object_ref` from GC.
- Never mutate or delete `run_catalog.json`, `artifact_catalog.json`, `worker_process_exit_receipts/`, leases, or coordinator journal during recovery (Option B: publish recovered `SolutionSet` with `execution_status: Failed`).
- Never compute static `HostResourceLedgerPolicy.total_budget.storage_bytes` from volatile `available_storage_bytes` (breaks `bind_measured_capacity_policy_for_application` on restart).
- Never create writable hardlinks into CAS inodes.
- **Hard Milestone Gate:** Task 9 (independent live verification on the 160 CoFeB modes) MUST pass before starting Phase 1B.

## Review Focus

1. **Duplicate member SHA-256 deduplication during streaming CAS ingest & GC retirement:** `vector.bin` and `mode_fields.zarr/.../0.0.0` share identical SHA-256 digests (`160/160` modes in CoFeB); streaming must `put_file` each unique `object_ref` once, `unique_cas_bytes` must equal the sum over distinct digests, and `gc_preview` must neither duplicate nor drop shared refs across sibling runs (pinned in Task 1 & Task 2 tests).
2. **Container restart on an existing `7 GiB` Docker host ledger:** Restarting `fullmag-runtime-service` against an already-persisted `7 GiB` ledger must pass `bind_measured_capacity_policy_for_application`, while a fresh ledger without `FULLMAG_DOCKER_STORAGE_BYTES` must derive a static total-filesystem budget rather than `7 GiB` (pinned in Task 3 tests).
3. **Recovery tampering & idempotency on GPU attempts lacking `worker_execution_completed.v1.json`:** Recovery must succeed for a valid GPU released lease without `worker_execution_completed.v1.json`, return the identical `SolutionSet` on idempotent retry, and fail closed if even one member file byte changes, `gpu_memory_bytes` / GPU lease disagrees, or a conflicting `generation_id` was already recovered (pinned in Task 5 tests).
4. **Attempt directory absent after session restore/restart:** Serving `spectrum.v2.json`, `fourier_spectrum.v1.json`, mode metadata, and Zarr binary `0.0.0` chunks when `worker-attempts/` has been deleted must transparently resolve from CAS with per-file SHA-256 verification and still reject unknown paths (pinned in Task 6 tests).
5. **Failed-publication UI honesty vs. `Recovered` vs. `Incomplete window`:** Control Room must never silently render Kalinikos–Slavin after a failed publication without an explicit failure + `ANALYTIC MODEL (no published simulation modes)` banner, must show `Recovered` on recovered `SolutionSet` runs, and must surface `Incomplete window: 160 / 230 certified modes` when `window_complete === false` (pinned in Task 7 tests).

---

## File Structure Map

- **Create:**
  - `crates/fullmag-application/src/modal_eigen_manifest.rs` — `ModalEigenManifestV2`, encoder/decoder, canonical & bijective validation.
  - `crates/fullmag-session/src/modal_eigen_manifest_refs.rs` — zero-dep `fullmag-session` reader/validator extracting unique `object_ref -> byte_length` from `modal_eigen_manifest@v2` (avoids any circular dep on `fullmag-application`).
  - `crates/fullmag-runtime-control/src/solution_set/recovered_modal.rs` — `publish_recovered_modal_solution` (Option B recovered `SolutionSet` writer supporting GPU & CPU leases without completion receipt).
  - `crates/fullmag-api/src/recovered_modal_publication.rs` — CLI & HTTP recovery verifier/orchestrator streaming verified on-disk generations into CAS.
  - `crates/fullmag-api/src/modal_artifact_source.rs` — `ModalArtifactSource::{LocalDirectory, CasManifest}` virtual CAS-backed generation reader.
- **Modify:**
  - `crates/fullmag-application/src/{lib.rs,study_artifact.rs,execution.rs}` — register `modal_eigen_manifest@v2`.
  - `crates/fullmag-session/src/{cas.rs,store.rs,reachability.rs,solution_set_catalog.rs,accepted_provenance.rs,fms.rs,frequency_domain_artifact_generation.rs}` — public `put_verified_cas_file`, OOM fixes in `gc_preview` & `follow_store_object_ref`, transitive member traversal for `modal_eigen_manifest@v2`, non-quadratic `read_member_bounded`.
  - `crates/fullmag-api/src/{runtime_service_main.rs,accepted_fem_modal_worker.rs,accepted_modal_lifecycle.rs,accepted_study_worker.rs,accepted_worker_main.rs,main.rs,live_accepted_projection.rs}` — static storage ledger safety, live preflight, streaming v2 publication, skip `attempt/analysis/` unpack, recovery CLI dispatch, projection for v2 + recovered `SolutionSet`.
  - `crates/fullmag-api/src/router_v2/{mod.rs,handlers/analysis/{results.rs,eigen.rs,frequency_domain.rs,run_catalog.rs,sessionless_data.rs},handlers/data/fields.rs}` — `ModalArtifactSource` wiring, recovery HTTP endpoint, `AnalysisRunCatalogItem` recovery/failure fields, OpenAPI regeneration.
  - `apps/control-room/src/{kernel/analysis/{analysisRunCatalogStore.ts,AnalyzeCalculationRunsShelf.tsx},modules/analysis-eigensolve/*,modules/analysis-dispersion/*,modules/inspector/panels/frequency-domain/FrequencyDomainPublishedState.ts}` — 5-state banner, `Recovered` badge, `Incomplete window` badge, K0 Fourier projection label.

---

### Task 1: `fullmag-application` Streaming Codec `fullmag.study.modal_eigen_manifest@v2`

**Files:**
- Create: `crates/fullmag-application/src/modal_eigen_manifest.rs`
- Modify: `crates/fullmag-application/src/lib.rs:45-60`
- Modify: `crates/fullmag-application/src/study_artifact.rs:15-30,360-375`
- Modify: `crates/fullmag-application/src/execution.rs:1388-1405`
- Test: `crates/fullmag-application/src/modal_eigen_manifest.rs` (`#[cfg(test)]`)

**Interfaces:**
- Consumes: `crate::execution::ExecutionError`, `crate::modal_eigen_bundle::MODAL_EIGEN_OUTPUT_PORT`.
- Produces:
  - `pub const MODAL_EIGEN_MANIFEST_CODEC_ID: &str = "fullmag.study.modal_eigen_manifest";`
  - `pub const MODAL_EIGEN_MANIFEST_CODEC_VERSION: &str = "v2";`
  - `pub const MODAL_EIGEN_MANIFEST_SCHEMA_V2: &str = "fullmag.study.modal_eigen_manifest.v2";`
  - `pub const MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES: usize = 16 * 1024 * 1024;`
  - `pub const MODAL_EIGEN_MANIFEST_MAX_MEMBERS: usize = 65_536;`
  - `pub struct ModalEigenManifestOwner { pub session_id: String, pub run_id: String, pub step_id: String, pub stage_kind: String, pub task_id: String, pub attempt_id: String, pub ownership_epoch: u64, pub runtime_id: String }`
  - `pub struct ModalEigenManifestMember { pub object_ref: String, pub byte_length: u64 }`
  - `pub struct ModalEigenManifestRecovery { pub source_attempt_id: String, pub source_ownership_epoch: u64, pub source_exit_receipt_id: String, pub recovered_at: String, pub verification_mode: String }`
  - `pub struct ModalEigenManifestV2 { pub schema_version: String, pub generation_id: String, pub commit: serde_json::Value, pub owner: ModalEigenManifestOwner, pub logical_bytes: u64, pub unique_cas_bytes: u64, pub member_count: usize, pub members: BTreeMap<String, ModalEigenManifestMember>, pub recovery: Option<ModalEigenManifestRecovery> }`
  - `pub fn encode_modal_eigen_manifest_v2(manifest: &ModalEigenManifestV2) -> Result<Vec<u8>, ExecutionError>`
  - `pub fn decode_modal_eigen_manifest_v2(bytes: &[u8]) -> Result<ModalEigenManifestV2, ExecutionError>`
  - `pub fn modal_eigen_manifest_v2_member_refs(bytes: &[u8]) -> Result<BTreeMap<String, u64>, ExecutionError>` (unique `object_ref -> byte_length`, for session/GC callers).
  - `DecodedStudyArtifact::ModalEigenManifestV2(ModalEigenManifestV2)` in `study_artifact.rs`.

- [ ] **Step 1: Write failing unit tests in `crates/fullmag-application/src/modal_eigen_manifest.rs`**

```rust
#[test]
fn roundtrips_manifest_v2_with_large_logical_bytes_and_deduplicated_cas_refs() {
    // Two distinct paths sharing one 30 GiB object_ref -> logical_bytes = 60 GiB + control files,
    // unique_cas_bytes = 30 GiB + control files (proves zero total-payload 2 GiB cap and exact dedup).
    let encoded = encode_modal_eigen_manifest_v2(&sample_manifest_with_shared_30gib_member()).unwrap();
    let decoded = decode_modal_eigen_manifest_v2(&encoded).unwrap();
    assert_eq!(decoded.logical_bytes, 60 * (1u64 << 30) + control_bytes);
    assert_eq!(decoded.unique_cas_bytes, 30 * (1u64 << 30) + control_bytes);
    assert_eq!(modal_eigen_manifest_v2_member_refs(&encoded).unwrap().len(), 4);
}

#[test]
fn rejects_manifest_v2_with_mismatched_commit_member_or_oversized_metadata_or_symbolic_owner() {
    assert!(decode_modal_eigen_manifest_v2(&vec![b' '; MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES + 1]).is_err());
    assert!(encode_modal_eigen_manifest_v2(&manifest_with_mismatched_digest()).is_err());
    assert!(encode_modal_eigen_manifest_v2(&manifest_with_missing_spectrum_and_path()).is_err());
    assert!(encode_modal_eigen_manifest_v2(&manifest_with_symbolic_run_id("run:current")).is_err());
    assert!(encode_modal_eigen_manifest_v2(&manifest_with_case_colliding_paths()).is_err());
}

#[test]
fn decode_study_artifact_dispatches_modal_eigen_manifest_v2_and_preserves_v1() {
    let bytes = encode_modal_eigen_manifest_v2(&sample_manifest_with_recovery()).unwrap();
    let decoded = decode_study_artifact(&resolved_v2_artifact(&bytes), &bytes).unwrap();
    assert!(matches!(decoded, DecodedStudyArtifact::ModalEigenManifestV2(m) if m.recovery.is_some()));
}
```

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p fullmag-application modal_eigen_manifest`
Expected: FAIL (module/symbols not defined).

- [ ] **Step 3: Implement `modal_eigen_manifest.rs` and wire into `lib.rs`, `study_artifact.rs`, and `execution.rs`**

Enforce all 7 invariants from Spec Section 4.1 (`#[serde(deny_unknown_fields)]`, canonical JSON `commit.content` digest matching `generation_id`, bijective `commit.content.members` ↔ `manifest.members`, safe portable case-insensitive-unique paths, required control members `frequency_domain/manifest.v1.json`, `eigen/diagnostics/solver.v1.json`, and either `eigen/spectrum.v2.json` or `eigen/path.json` + `eigen/dispersion.csv`, checked `logical_bytes` / `unique_cas_bytes`, and `recovery` non-empty field checks when `Some`). Register `(StudyPortDataKind::Artifact, MODAL_EIGEN_MANIFEST_CODEC_ID, MODAL_EIGEN_MANIFEST_CODEC_VERSION)` in `execution.rs` alongside v1.

- [ ] **Step 4: Run `fullmag-application` tests to verify pass**

Run: `cargo test -p fullmag-application`
Expected: PASS (all existing v1 and new v2 tests green).

- [ ] **Step 5: Commit**

```bash
git add crates/fullmag-application/src/modal_eigen_manifest.rs crates/fullmag-application/src/lib.rs crates/fullmag-application/src/study_artifact.rs crates/fullmag-application/src/execution.rs
git commit -m "feat(application): add streaming modal_eigen_manifest@v2 codec without payload size cap"
```

---

### Task 2: `fullmag-session` Streaming CAS Public API, OOM Fixes & Transitive v2 Reachability/GC

**Files:**
- Create: `crates/fullmag-session/src/modal_eigen_manifest_refs.rs`
- Modify: `crates/fullmag-session/src/lib.rs` (declare `pub(crate) mod modal_eigen_manifest_refs;`)
- Modify: `crates/fullmag-session/src/cas.rs:140-185`
- Modify: `crates/fullmag-session/src/store.rs:410-490,7610-7705`
- Modify: `crates/fullmag-session/src/reachability.rs:2280-2335,2915-2945,4450-4505`
- Modify: `crates/fullmag-session/src/solution_set_catalog.rs:440-480`
- Modify: `crates/fullmag-session/src/accepted_provenance.rs:930-985,1560-1610`
- Modify: `crates/fullmag-session/src/frequency_domain_artifact_generation.rs:325-378`
- Test: `crates/fullmag-session/src/store.rs`, `crates/fullmag-session/src/reachability.rs`, `crates/fullmag-session/src/solution_set_catalog.rs`, `crates/fullmag-session/src/frequency_domain_artifact_generation.rs`

**Interfaces:**
- Consumes: Exact JSON schema `fullmag.study.modal_eigen_manifest.v2` (`<= 16 MiB`) defined in Task 1 (parsed directly in `modal_eigen_manifest_refs.rs` because `fullmag-session` does not depend on `fullmag-application`).
- Produces:
  - `pub(crate) fn modal_eigen_manifest_refs::extract_verified_member_refs(bytes: &[u8]) -> Result<BTreeMap<String, u64>>` (validates `<= 16 MiB`, canonical `commit.content` digest, bijective `commit.content.members` ↔ `members` SHA-256 & byte-length parity, returns unique `object_ref -> byte_length`).
  - `pub fn SessionStore::put_verified_cas_file(&self, source: &Path, expected_hash: &str, expected_length: u64) -> Result<String>` (streams via `CasStore::put_file`, 64 KiB buffer, pins durably).
  - `pub fn GenerationCapture::read_member_bounded_unchecked_current(&self, root: &Path, relative: &str, maximum: u64) -> io::Result<Vec<u8>>` (verifies member length + SHA-256 against captured commit without re-parsing `generation.v2.json` on every loop iteration; caller runs `ensure_current(root)?` once per batch).
  - Transitive CAS ref expansion & pin retirement (`store.rs:477,7679,7697`) for `fullmag.study.modal_eigen_manifest@v2` in `reachability.rs` (both live-store and archive walkers), `solution_set_catalog.rs::durable_objects_locked`, and `accepted_provenance.rs`.

- [ ] **Step 1: Write failing tests covering all 4 durability paths, shared-digest dedup, and streaming GC/reachability**

```rust
#[test]
fn modal_manifest_v2_members_are_reachable_from_study_output_and_solution_set_and_protected_from_gc() {
    // Publish a study_output_manifest referencing modal_eigen_manifest@v2 with 2 paths sharing one CAS digest
    // + a second run with a recovered SolutionSet referencing modal_eigen_manifest@v2.
    // Assert:
    // 1. gc_preview().candidates is empty (all member CAS objects protected).
    // 2. Deleting run 1 keeps shared member protected by run 2; deleting run 2 makes all member objects GC candidates.
    // 3. Archive export -> reachability archive walker -> import preserves all member objects.
}

#[test]
fn gc_preview_and_follow_store_object_ref_verify_via_streaming_length_not_full_read() {
    // Store a multi-MB unreachable object + reachable object; corrupt 1 byte on disk and verify
    // gc_preview and reachability fail with CAS integrity error via verified_length / verified_file_length.
}

#[test]
fn generation_capture_batch_read_verifies_hash_without_reparsing_marker_each_file() {
    // Create immutable generation with 10 members, read via read_member_bounded_unchecked_current
    // followed by one ensure_current(); assert tampered member fails and tampered marker fails ensure_current().
}
```

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p fullmag-session modal_manifest_v2`
Expected: FAIL (missing `put_verified_cas_file` / unexpanded manifest members treated as GC candidates).

- [ ] **Step 3: Implement `put_verified_cas_file`, OOM fixes, transitive manifest v2 walkers, and `read_member_bounded_unchecked_current`**

1. Create `crates/fullmag-session/src/modal_eigen_manifest_refs.rs` with `extract_verified_member_refs(bytes: &[u8]) -> Result<BTreeMap<String, u64>>` enforcing `<= 16 MiB`, canonical `commit.content` digest parity, and exact bijective `commit.content.members` ↔ `members` SHA-256/byte-length parity (keeping `fullmag-session` free of any `fullmag-application` dependency).
2. In `store.rs`: expose `SessionStore::put_verified_cas_file` delegating to `self.cas.put_file(source, expected_hash, expected_length)`. Fix `store.rs:7619`: replace `self.cas.get(&hash)?` with `self.cas.verified_length(&hash)?`. Ensure pin retirement (`store.rs:477,7679,7697`) releases pins for all member `object_ref`s now reachable through `reachability` / `solution_sets.durable_objects_locked()`.
3. In `reachability.rs`: fix line `2934` (`follow_store_object_ref`) to call `crate::cas::verified_file_length(&object_path, object_ref)?` instead of `fs::read(&object_path)?`. In both `walk_artifact_catalog_file` and `walk_artifact_catalog` AND in `SolutionSet` walking, when an output/artifact has `codec_id == "fullmag.study.modal_eigen_manifest"` / `codec_version == "v2"` (or `schema_id == "fullmag.study.modal_eigen_manifest@v2"`), read the manifest bounded to `16 MiB` and follow every unique member `object_ref`.
4. In `solution_set_catalog.rs:463` (`durable_objects_locked`): right next to `SOLUTION_TENSOR_SCHEMA`, expand `schema_id == "fullmag.study.modal_eigen_manifest@v2"` into every unique `(object_ref, byte_length)` via `register_durable_object` so pin retirement works automatically on `publish_solution_set`.
5. In `accepted_provenance.rs`: expand `modal_eigen_manifest@v2` member `object_ref`s when walking `study_output_manifest` and `SolutionSet` artifacts.
6. In `frequency_domain_artifact_generation.rs`: add `read_member_bounded_unchecked_current` (keeping `read_member_bounded` delegating to it + `ensure_current(root)?`).

- [ ] **Step 4: Run `fullmag-session` tests to verify pass**

Run: `cargo test -p fullmag-session`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/fullmag-session/src/
git commit -m "feat(session): stream CAS file ingestion, fix GC/reachability OOMs, and traverse modal_eigen_manifest@v2"
```

---

### Task 3: Restart-Safe Host Storage Policy & Decoupled Live Modal Preflight (`runtime_service_main.rs` & `accepted_fem_modal_worker.rs`)

**Files:**
- Modify: `crates/fullmag-api/src/runtime_service_main.rs:1470-1505,1825-1855`
- Modify: `crates/fullmag-api/src/accepted_fem_modal_worker.rs:21-39,150-180`
- Test: `crates/fullmag-api/src/runtime_service_main.rs`, `crates/fullmag-api/src/accepted_fem_modal_worker.rs`

**Interfaces:**
- Consumes: `fullmag_runtime_control::local_resources::available_storage_bytes`, `fullmag_session::HostResourceLedger`.
- Produces:
  - `pub(crate) fn estimate_modal_generation_bytes(node_count: usize, element_count: usize, sample_count: usize, mode_count: usize, all_modes: bool, legacy_mode_json: bool, include_element_demag: bool) -> u64`
  - `pub(crate) fn modal_preflight_required_storage_bytes(estimated_generation_bytes: u64, estimated_unique_cas_bytes: u64) -> u64` (includes `headroom = max(512 MiB, 5% of estimated)`).
  - `PreparedModalExecution { .., estimated_generation_bytes: u64, required_free_storage_bytes: u64 }` (no `max_bytes` capped at `2 GiB` or `memory_bytes / 8` or `storage_bytes / 2`).
  - Static total-filesystem helper `resolve_docker_host_storage_bytes(store_root: &Path, existing_ledger_storage: Option<u64>) -> Result<u64>` in `runtime_service_main.rs`.

- [ ] **Step 1: Write failing tests for restart-safe `7 GiB` ledger preservation, fresh-ledger static filesystem capacity, and decoupled v2 preflight**

```rust
#[test]
fn docker_host_storage_preserves_existing_7gib_ledger_and_uses_static_fs_capacity_when_fresh() {
    // Existing ledger with 7 GiB -> resolve_docker_host_storage_bytes returns 7 GiB (restart succeeds!).
    // Fresh ledger without FULLMAG_DOCKER_STORAGE_BYTES -> returns static total fs capacity minus reserve (> 7 GiB on large disk).
    // Explicit FULLMAG_DOCKER_STORAGE_BYTES override -> returns parsed override verbatim.
}

#[test]
fn modal_prepare_does_not_cap_output_by_2gib_or_memory_div_8_or_lease_storage_div_2() {
    // Lease with storage_bytes = 7 GiB, memory_bytes = 16 GiB (RAM/8 = 2 GiB):
    // prepare() succeeds for 160 modes on 41,020 nodes and computes required_free_storage_bytes
    // with headroom = max(512 MiB, 5% of estimated) instead of capping at 2 GiB.
}
```

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p fullmag-api docker_host_storage_preserves modal_prepare_does_not_cap`
Expected: FAIL.

- [ ] **Step 3: Implement static host storage resolution and decoupled modal preflight**

1. In `runtime_service_main.rs`: add a `statvfs` total-capacity helper (`f_blocks * f_frsize`, keeping static reserve `max(2 GiB, 5% of total)`). When `FULLMAG_DOCKER_STORAGE_BYTES` is unset, check if an existing persisted host ledger already defines `total_budget.storage_bytes` and reuse it across restarts so `bind_measured_capacity_policy_for_application` never fails; on fresh initialization, use the static total filesystem budget instead of hardcoded `7 GiB`.
2. In `accepted_fem_modal_worker.rs`: remove `max_bytes = (storage_bytes / 2).min(memory_bytes / 8).min(MODAL_EIGEN_BUNDLE_MAX_BYTES)` from v2 execution; compute `estimated_generation_bytes` + `required_free_storage_bytes = estimated_generation_bytes + estimated_unique_cas_bytes + max(512 MiB, estimated / 20)`. Format preflight errors with exact `estimated_bytes`, `required_free_storage_bytes`, `available_bytes`, and target path.

- [ ] **Step 4: Run tests to verify pass**

Run: `cargo test -p fullmag-api docker_host_storage_preserves modal_prepare_does_not_cap`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/fullmag-api/src/runtime_service_main.rs crates/fullmag-api/src/accepted_fem_modal_worker.rs
git commit -m "fix(api): keep host ledger storage static on restart and decouple modal v2 preflight from 2GiB/RAM caps"
```

---

### Task 4: Streaming v2 Modal Worker Publication (`accepted_fem_modal_worker.rs` & `accepted_modal_lifecycle.rs`)

**Files:**
- Modify: `crates/fullmag-api/src/accepted_fem_modal_worker.rs:178-355`
- Modify: `crates/fullmag-api/src/accepted_modal_lifecycle.rs:43-200`
- Modify: `crates/fullmag-api/src/accepted_study_worker.rs:2610-2620`
- Test: `crates/fullmag-api/src/accepted_fem_modal_worker.rs` / `crates/fullmag-api/src/test_roots/accepted_worker.rs`

**Interfaces:**
- Consumes: `Task 1` (`encode_modal_eigen_manifest_v2`, `decode_modal_eigen_manifest_v2`, `MODAL_EIGEN_MANIFEST_CODEC_*`), `Task 2` (`SessionStore::put_verified_cas_file`, `GenerationCapture::read_member_bounded_unchecked_current`), `Task 3` (`PreparedModalExecution`).
- Produces:
  - `pub(crate) fn publish_streaming_manifest_v2(store: &SessionStore, prepared: &PreparedModalExecution, root: &Path, recovery: Option<ModalEigenManifestRecovery>) -> Result<StudyOutputPayload>`
  - `pub(crate) fn validate_manifest_v2_output(store: &SessionStore, output: &StudyOutputPayload, prepared: &PreparedModalExecution) -> Result<ModalEigenManifestV2>`
  - `accepted_study_worker.rs`: accepts `MODAL_EIGEN_MANIFEST_CODEC_ID` / `MODAL_EIGEN_MANIFEST_CODEC_VERSION` on port `modal_artifacts` (while keeping `MODAL_EIGEN_BUNDLE_CODEC_ID` / `v1` accepted for recovery of old receipts).

- [ ] **Step 1: Write failing integration test proving streaming v2 publication works without `attempt/analysis/` unpack or monolithic bundle allocation**

```rust
#[test]
fn streaming_modal_publication_v2_ingests_files_via_put_file_dedups_and_skips_analysis_unpack() {
    // Construct a realistic immutable generation on disk with duplicate vector.bin + zarr 0.0.0.
    // Call publish_streaming_manifest_v2 + persist_completed_worker_execution.
    // Assert:
    // 1. Returned StudyOutputPayload uses fullmag.study.modal_eigen_manifest@v2 and len() < 64 KiB.
    // 2. Every unique member digest is present in SessionStore CAS with exact verified_length.
    // 3. attempt/analysis/ directory is NOT created.
    // 4. gc_preview().candidates is empty; member pins are cleanly retired after catalog commit.
}
```

- [ ] **Step 2: Run test to verify failure**

Run: `cargo test -p fullmag-api streaming_modal_publication_v2`
Expected: FAIL.

- [ ] **Step 3: Implement `publish_streaming_manifest_v2`, update `accepted_modal_lifecycle.rs` and `accepted_study_worker.rs`**

1. In `publish_streaming_manifest_v2`: capture generation once, check `capture.is_immutable()`, read and validate only the small control JSON members (`frequency_domain/manifest.v1.json`, `eigen/diagnostics/solver.v1.json`, `eigen/spectrum.v2.json` or `eigen/path.json`) via `read_member_bounded_unchecked_current(..., 16 MiB)`. Stream each distinct `(object_ref, path, byte_length)` via `store.put_verified_cas_file`, call `capture.ensure_current(root)?` once after the loop, encode `ModalEigenManifestV2`, validate via `validate_manifest_v2_output`, and return `StudyOutputPayload`.
2. In `accepted_modal_lifecycle.rs`: pass `store` into `adapter::execute`, skip `adapter::restore_published_closure` when `output.codec_id == MODAL_EIGEN_MANIFEST_CODEC_ID`, and keep `restore_published_closure` only when recovering an old v1 receipt.
3. In `accepted_study_worker.rs:2612`: allow `(MODAL_EIGEN_MANIFEST_CODEC_ID, MODAL_EIGEN_MANIFEST_CODEC_VERSION)` for `MODAL_EIGEN_OUTPUT_PORT` in `expected_output_codec_for_port` / receipt validation (keeping v1 supported for legacy recovery).

- [ ] **Step 4: Run `fullmag-api` worker tests to verify pass**

Run: `cargo test -p fullmag-api streaming_modal_publication_v2 accepted_fem_modal`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/fullmag-api/src/accepted_fem_modal_worker.rs crates/fullmag-api/src/accepted_modal_lifecycle.rs crates/fullmag-api/src/accepted_study_worker.rs
git commit -m "feat(api): stream modal generations to CAS via modal_eigen_manifest@v2 without RAM bundling"
```

---

### Task 5: Auditable GPU/CPU Modal Publication Recovery (`SolutionSet`, CLI & HTTP Endpoint)

**Files:**
- Create: `crates/fullmag-runtime-control/src/solution_set/recovered_modal.rs`
- Modify: `crates/fullmag-runtime-control/src/solution_set.rs` & `crates/fullmag-runtime-control/src/lib.rs` (export `publish_recovered_modal_solution`)
- Create: `crates/fullmag-api/src/recovered_modal_publication.rs`
- Modify: `crates/fullmag-api/src/accepted_study_worker.rs` (module export)
- Modify: `crates/fullmag-api/src/accepted_worker_main.rs:20-30` (`--recover-modal-publication` CLI)
- Modify: `crates/fullmag-api/src/main.rs` (`recover-modal-publication` subcommand dispatch on `fullmag-api` binary too)
- Modify: `crates/fullmag-api/src/router_v2/mod.rs` & `crates/fullmag-api/src/router_v2/handlers/analysis/run_catalog.rs` (`POST /v2/analysis/runs/{run_id}/recover-modal-publication`)
- Regenerate: `apps/control-room/src/kernel/api/generated/{openapi-v2.json,openapi-v2-types.ts}`
- Test: `crates/fullmag-runtime-control/src/solution_set/recovered_modal.rs`, `crates/fullmag-api/src/recovered_modal_publication.rs`

**Interfaces:**
- Consumes: `Task 1` (`ModalEigenManifestV2`, `ModalEigenManifestRecovery`), `Task 2` (`SessionStore::put_verified_cas_file`, `SolutionSetCatalog`), `Task 4` (`publish_streaming_manifest_v2`), `completed_inspection_recovery.rs` & `recovered_inspection.rs` patterns.
- Produces:
  - `pub const MODAL_PUBLICATION_RECOVERY_SCHEMA: &str = "fullmag.modal_publication_recovery.v1";`
  - `pub fn fullmag_runtime_control::publish_recovered_modal_solution(store: &SessionStore, accepted: &AcceptedStudySnapshot, claim: &TaskClaim, step_id: &str, manifest_output: &StudyOutputPayload, evidence: &serde_json::Value) -> Result<SolutionSet>`
  - `pub struct RecoverModalPublicationRequest { pub task_id: String, pub attempt_id: String, pub ownership_epoch: u64, pub reason: String }`
  - `pub struct RecoverModalPublicationResponse { pub schema_version: String, pub run_id: String, pub solution_set_id: String, pub generation_id: String, pub mode_count: usize, pub member_count: usize, pub logical_bytes: u64, pub unique_cas_bytes: u64, pub already_recovered: bool }`
  - `pub fn recover_modal_publication(store: &SessionStore, run_id: &str, request: &RecoverModalPublicationRequest) -> Result<RecoverModalPublicationResponse>`
  - HTTP route: `POST /v2/analysis/runs/{run_id}/recover-modal-publication`
  - CLI: `fullmag-api recover-modal-publication --store-root <dir> --run-id <id> --task-id <id> --attempt-id <id> --epoch <n> --reason "<text>"` (and `fullmag-api-accepted-worker --recover-modal-publication ...`).

- [ ] **Step 1: Write failing tests for GPU recovery without `worker_execution_completed.v1.json`, tamper rejection, and idempotency**

```rust
#[test]
fn recovers_failed_gpu_modal_attempt_without_completion_receipt_into_recovered_solution_set() {
    // Fixture: Failed GPU task in run_catalog, WorkerEvent::Failed in journal, Released GPU lease
    // (gpu_memory_bytes > 0), worker_execution_started.v1.json present, NO worker_execution_completed.v1.json,
    // complete immutable generation.v2.json on disk matching Relax->Eigen handoff + mesh topology.
    // Assert:
    // 1. recover_modal_publication succeeds and returns already_recovered == false.
    // 2. Original run_catalog.json stays Failed, artifact_catalog.json untouched, exit receipt & journal untouched.
    // 3. Re-running recover_modal_publication returns identical solution_set_id with already_recovered == true.
    // 4. gc_preview().candidates is empty (manifest + all member CAS objects protected).
}

#[test]
fn rejects_recovery_on_tampered_member_or_mismatched_gpu_lease_or_conflicting_generation() {
    // Flip 1 byte in one mode file -> Err (SHA-256 mismatch, zero SolutionSet written).
    // Tamper lease gpu_memory_bytes -> Err.
    // Attempt recovery with a different generation_id after one is already recovered -> Err.
}
```

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p fullmag-runtime-control recovered_modal && cargo test -p fullmag-api recovered_modal_publication`
Expected: FAIL.

- [ ] **Step 3: Implement `recovered_modal.rs`, `recovered_modal_publication.rs`, CLI subcommands, HTTP handler, and regenerate OpenAPI**

1. In `recovered_modal.rs`: mirror `recovered_inspection.rs` Option B invariants, supporting **both `ResourceKind::Cpu` and `ResourceKind::Gpu`** released leases (validating `gpu_memory_bytes` + GPU resource ID match), accepting `StudyStepKind::Primitive { stage_kind: StudyPrimitiveStageKind::Eigenmodes }`, validating `modal_eigen_manifest@v2` + recovery evidence (`MODAL_PUBLICATION_RECOVERY_SCHEMA`), publishing a closed `SolutionSet` with `execution_status: SolutionExecutionStatus::Failed`, member artifact `schema_id: "fullmag.study.modal_eigen_manifest@v2"`, diagnostic recovery evidence artifact, and deterministic `solution_set_id = format!("recovered-modal-{}", canonical_json_sha256(...))`. Keep `run_catalog.json`, `artifact_catalog.json`, and coordinator journal untouched.
2. In `recovered_modal_publication.rs`: verify all pre-write checks from Spec Section 4.6 (including `worker_execution_started.v1.json`, Relax→Eigen equilibrium handoff digest + mesh topology fingerprint against `run_intent` / preparation receipt, `frequency_domain/manifest.v1.json` contract, and `100%` member SHA-256 verification while streaming via `put_verified_cas_file`), then invoke `publish_recovered_modal_solution`.
3. Wire CLI in `main.rs` and `accepted_worker_main.rs`, add `POST /v2/analysis/runs/{run_id}/recover-modal-publication` in `run_catalog.rs` + `router_v2/mod.rs`, and regenerate OpenAPI (`fullmag-api-openapi`) + TS types.

- [ ] **Step 4: Run tests and OpenAPI determinism check**

Run: `cargo test -p fullmag-runtime-control recovered_modal && cargo test -p fullmag-api recovered_modal_publication`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/fullmag-runtime-control/src/ crates/fullmag-api/src/ apps/control-room/src/kernel/api/generated/
git commit -m "feat(api,runtime-control): add auditable GPU/CPU modal publication recovery via recovered SolutionSet"
```

---

### Task 6: CAS-Backed `ModalArtifactSource` Resolver, Live Projection & `/v2/analysis/runs` Integration

**Files:**
- Create: `crates/fullmag-api/src/modal_artifact_source.rs`
- Modify: `crates/fullmag-api/src/live_accepted_projection.rs:280-310,1725-1790,2915-3120,4435-4455`
- Modify: `crates/fullmag-api/src/router_v2/handlers/analysis/{results.rs,eigen.rs,frequency_domain.rs,run_catalog.rs,sessionless_data.rs}`
- Modify: `crates/fullmag-api/src/router_v2/handlers/data/fields.rs:6740-6900,7750-7820`
- Regenerate: `apps/control-room/src/kernel/api/generated/{openapi-v2.json,openapi-v2-types.ts}`
- Test: `crates/fullmag-api/src/modal_artifact_source.rs`, `crates/fullmag-api/src/live_accepted_projection.rs`, `crates/fullmag-api/src/router_v2/handlers/analysis/run_catalog.rs`

**Interfaces:**
- Consumes: `Task 1` (`ModalEigenManifestV2`), `Task 2` (`SessionStore::cas`, `SolutionSetCatalog`), `Task 5` (recovered `SolutionSet` schema).
- Produces:
  - `pub(crate) enum ModalArtifactSource { LocalDirectory { root: PathBuf, generation: Option<GenerationCapture> }, CasManifest { store: Arc<SessionStore>, manifest: Arc<ModalEigenManifestV2>, local_fast_root: Option<PathBuf>, is_recovered: bool } }`
  - `impl ModalArtifactSource { pub fn contains_member(&self, relative_path: &str) -> bool; pub fn read_member_bytes(&self, relative_path: &str, max_bytes: u64) -> Result<Option<(Vec<u8>, String)>, ApiError>; pub fn read_member_json(&self, relative_path: &str, max_bytes: u64) -> Result<Option<(serde_json::Value, String)>, ApiError>; pub fn generation_id(&self) -> Option<&str>; pub fn is_recovered(&self) -> bool; }`
  - Extended `CompletedModalEigenProjection { pub source: ModalArtifactSource, pub step_id: String, pub is_recovered: bool, pub recovery_solution_set_id: Option<String> }`
  - Extended `AnalysisRunCatalogItem`: optional `recovery_status: Option<String>` (`Some("recovered")`), `recovered_generation_id: Option<String>`, `failure_reason: Option<String>`.

- [ ] **Step 1: Write failing tests for CAS-only serving (attempt dir deleted), recovered run listing, and `delete_run` cleanup**

```rust
#[test]
fn cas_manifest_source_serves_spectrum_fourier_and_zarr_chunk_when_attempt_dir_is_deleted() {
    // Publish v2 modal manifest + recovered SolutionSet, delete worker-attempts/ directory on disk.
    // Assert:
    // 1. completed_modal_eigen_projection succeeds without reading full generation into RAM.
    // 2. ModalArtifactSource::CasManifest reads spectrum.v2.json, fourier_spectrum.v1.json,
    //    mode_0000.json, and vector_xyz_complex/0.0.0 directly from CAS with exact SHA-256 verification.
    // 3. Unknown paths return Ok(None) (strict generation closure).
    // 4. GET /v2/analysis/runs reports lifecycle="failed", recovery_status="recovered",
    //    has_eigenmodes=true, has_fourier_spectrum=true, mode_count=Some(N).
    // 5. DELETE /v2/analysis/runs/{run_id} removes the recovered SolutionSet and gc_preview()
    //    lists all now-unreferenced member CAS objects as reclaimable.
}
```

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p fullmag-api cas_manifest_source_serves`
Expected: FAIL.

- [ ] **Step 3: Implement `ModalArtifactSource`, wire into `live_accepted_projection.rs` and all analysis/field endpoints, and update `run_catalog.rs`**

1. In `modal_artifact_source.rs`: implement `CasManifest` lookup against `manifest.members`. On `read_member_bytes`, if `local_fast_root` exists and the file's length + SHA-256 match `member.object_ref`, return it; otherwise read directly from `store.cas().get_bounded(&member.object_ref, max_bytes)`. Return `Ok(None)` if `relative_path` is not in `manifest.members`.
2. In `live_accepted_projection.rs`: resolve precedence (1) accepted `modal_eigen_manifest@v2`, (2) legacy accepted `modal_eigen_bundle@v1`, (3) recovered modal `SolutionSet` (`schema_id == "fullmag.study.modal_eigen_manifest@v2"`). Verify only the small manifest (`<= 16 MiB`) + `frequency_domain/manifest.v1.json` (`<= 16 MiB`) from CAS.
3. Update `results.rs`, `eigen.rs`, `frequency_domain.rs`, `sessionless_data.rs`, and `data/fields.rs` to accept `&ModalArtifactSource` so spectrum, dispersion, Fourier, mode metadata, and FMVP Zarr binary chunk endpoints all work seamlessly from `CasManifest` (both current session and run-scoped `/v2/analysis/runs/{run_id}/*`).
4. Update `run_catalog.rs`: populate `recovery_status`, `recovered_generation_id`, `failure_reason` (extracted from latest failed task exit receipt), and inspect `ModalArtifactSource::CasManifest` for `capabilities`, `mode_count`, `saved_mode_count`, `k_point_count`. Regenerate OpenAPI/TS bindings.

- [ ] **Step 4: Run `fullmag-api` tests to verify pass**

Run: `cargo test -p fullmag-api cas_manifest_source live_accepted_projection run_catalog`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/fullmag-api/src/ apps/control-room/src/kernel/api/generated/
git commit -m "feat(api): serve v2 and recovered modal runs via CAS-backed ModalArtifactSource resolver"
```

---

### Task 7: Control Room UI — 5-State Honesty, `Recovered` Badge, `Incomplete Window` Warning & K0 FT Label

**Files:**
- Modify: `apps/control-room/src/kernel/analysis/analysisRunCatalogStore.ts`
- Modify: `apps/control-room/src/kernel/analysis/AnalyzeCalculationRunsShelf.tsx`
- Modify: `apps/control-room/src/modules/inspector/panels/frequency-domain/FrequencyDomainPublishedState.ts`
- Modify: `apps/control-room/src/modules/analysis-eigensolve/eigensolveAnalysisPlugin.tsx` (and/or its status banner subcomponent)
- Modify: `apps/control-room/src/modules/analysis-dispersion/dispersionAnalysisPlugin.tsx` (and/or `components/FourierDispersionSpectrumCard.tsx`)
- Test: `apps/control-room/src/kernel/analysis/AnalyzeCalculationRunsShelf.test.tsx`, `apps/control-room/src/modules/analysis-eigensolve/EigensolvePlugin.test.tsx`, `apps/control-room/src/modules/analysis-dispersion/DispersionPlugin.test.tsx`

**Interfaces:**
- Consumes: `Task 6` OpenAPI fields on `AnalysisRunCatalogItem` (`recovery_status`, `recovered_generation_id`, `failure_reason`) and existing `spectrum.v2.json` / `solver_diagnostics` fields (`window_complete`, `truncated_by_requested_count`, `certified_mode_count`, `accepted_mode_count`).
- Produces:
  - `export type ModalPublicationUiState = "solving" | "publication_failed" | "recovered" | "published_empty" | "published";`
  - `export function deriveModalPublicationUiState(run: AnalysisRunCatalogItem | null, modeCount: number): ModalPublicationUiState`
  - UI badges/banners:
    - Run shelf & headers: distinct `Recovered` badge when `run.recovery_status === "recovered"` (while keeping `failed` execution tooltip).
    - `Eigensolve` & `Dispersion` headers: amber badge `Incomplete window: {accepted} / {certified} certified modes` when `window_complete === false` or `truncated_by_requested_count === true`.
    - Failed publication banner: displays `Publication failed — computed modes not published` + `run.failure_reason`, and marks analytic overlay explicitly `ANALYTIC MODEL (no published simulation modes)`.
    - Dispersion K0 Fourier badge: `Spatial FT of k=0 Eigenmodes — {kCount} k-projection points`.

- [ ] **Step 1: Write failing Vitest tests for all 5 publication states, `Recovered` run selection, `Incomplete window` badge, and K0 FT label**

```tsx
test("shows explicit publication_failed banner and analytic-fallback badge rather than silent Kalinikos-Slavin", () => {
  // Render Dispersion/Eigensolve with run { lifecycle: "failed", recovery_status: null, failure_reason: "exceeds budget", capabilities: { has_eigenmodes: false } }.
  // Assert "Publication failed" + failure reason + "ANALYTIC MODEL (no published simulation modes)" are rendered.
});

test("renders Recovered badge, Incomplete window 160 / 230 warning, and Spatial FT of k=0 Eigenmodes label", () => {
  // Render with run { lifecycle: "failed", recovery_status: "recovered", capabilities: { has_eigenmodes: true, has_fourier_spectrum: true } }
  // and spectrum metadata { window_complete: false, truncated_by_requested_count: true, certified_mode_count: 230, accepted_mode_count: 160 }.
  // Assert "Recovered", "Incomplete window: 160 / 230", and "Spatial FT of k=0 Eigenmodes" are visible.
});
```

- [ ] **Step 2: Run Vitest to verify failure**

Run: `pnpm --dir apps/control-room exec vitest run src/kernel/analysis/AnalyzeCalculationRunsShelf.test.tsx src/modules/analysis-eigensolve/EigensolvePlugin.test.tsx src/modules/analysis-dispersion/DispersionPlugin.test.tsx`
Expected: FAIL.

- [ ] **Step 3: Implement `deriveModalPublicationUiState` and UI badges/banners across run shelf, Eigensolve, and Dispersion**

Allow `analysisRunCatalogStore.ts` to select and load runs where `run.recovery_status === "recovered"` alongside `lifecycle === "succeeded"`. Wire the 5-state banner, `Incomplete window` amber badge, and K0 spatial FT badge using existing Control Room design tokens (respecting responsive layout/RWD established in PR #699).

- [ ] **Step 4: Run Vitest, TypeScript typecheck, and ESLint**

Run: `pnpm --dir apps/control-room typecheck && pnpm --dir apps/control-room exec eslint --max-warnings=0 src/kernel/analysis/ src/modules/analysis-eigensolve/ src/modules/analysis-dispersion/ && pnpm --dir apps/control-room exec vitest run src/kernel/analysis/AnalyzeCalculationRunsShelf.test.tsx src/modules/analysis-eigensolve/EigensolvePlugin.test.tsx src/modules/analysis-dispersion/DispersionPlugin.test.tsx`
Expected: PASS (0 errors, 0 warnings).

- [ ] **Step 5: Commit**

```bash
git add apps/control-room/src/
git commit -m "feat(control-room): show 5-state modal publication status, Recovered badge, incomplete-window warning, and K0 FT label"
```

---

### Task 8: Phase 1A Full Automated Verification Gate

**Files:**
- Test only (no product edits unless fixing failures found during verification).

- [ ] **Step 1: Run full Rust unit/integration suites for all touched crates**

Run: `cargo test -p fullmag-application -p fullmag-session -p fullmag-runtime-control && cargo test -p fullmag-api --lib`
Expected: PASS (all tests green, including existing v1 `FMMODB01` compatibility tests).

- [ ] **Step 2: Run Control Room build, typecheck, lint, and full Analyze Vitest suite**

Run: `pnpm --dir apps/control-room typecheck && pnpm --dir apps/control-room build && pnpm --dir apps/control-room exec vitest run src/kernel/analysis/ src/modules/analysis-eigensolve/ src/modules/analysis-dispersion/ src/modules/inspector/panels/frequency-domain/`
Expected: PASS.

- [ ] **Step 3: Check OpenAPI determinism & `git diff --check`**

Run: `git diff --check`
Expected: Clean exit 0.

---

### Task 9 (HARD MILESTONE GATE): Independent Live Recovery & Verification on 160 CoFeB Modes (Port `13006`)

**Files:**
- Live runtime verification on `worktrees/cofeb-2300x700-live` (`http://127.0.0.1:13006/session/simulation-2026-12-07-162725`).

- [ ] **Step 1: Sync `cofeb-2300x700-live` to Phase 1A branch and rebuild stack via official `scripts/docker_dev.py`**

Run official rebuild/restart for the `cofeb-2300x700-live` stack (confirming the existing `7 GiB` host ledger restarts cleanly with zero policy mismatch error!).

- [ ] **Step 2: Execute auditable recovery on `run-live-60e28d1ce455c558a157d834ee2f7a11e4c460d37c76da0d85e405a649393cc9` (NO re-Solve)**

Run inside the `13006` backend container:
```bash
/opt/fullmag/package/bin/fullmag-api recover-modal-publication \
  --store-root /state/runs/docker-all/session-store \
  --run-id run-live-60e28d1ce455c558a157d834ee2f7a11e4c460d37c76da0d85e405a649393cc9 \
  --task-id task-20d142a448c885960ba43d9d284e72dee788451421dbb7ca6abbf32d59f51113 \
  --attempt-id attempt-e64285662f6b4e6ca7dcb3214a326d89 \
  --epoch 1 \
  --reason "Recover verified 160-mode CoFeB generation after modal_eigen_manifest@v2 migration"
```
Expected: JSON summary reporting `mode_count: 160`, `member_count: 1627`, `already_recovered: false`. Re-running returns `already_recovered: true` with identical `solution_set_id`.

- [ ] **Step 3: Verify durability invariants (`run_catalog.json`, GC, restart, CAS serving)**

Verify:
1. `run_catalog.json` still shows `lifecycle: "failed"` and original coordinator journal & exit receipt are bit-identical.
2. `gc_preview` reports zero recovered member CAS objects as candidates.
3. Restarting backend container preserves recovered run availability immediately.
4. `GET /v2/analysis/runs` lists `run-live-60e28d1c...` with `recovery_status: "recovered"`, `has_eigenmodes: true`, `has_fourier_spectrum: true`, `mode_count: 160`.
5. Run-scoped `/eigen/spectrum.v2`, `/eigen/fourier-spectrum.v1`, and FMVP mode-field binary endpoints return HTTP `200` for modes `0`, `79`, and `159`.

- [ ] **Step 4: Live browser verification in Control Room (`http://127.0.0.1:13006/session/simulation-2026-12-07-162725`)**

Delegate to `browser` subagent to verify and capture screenshot evidence:
- `Recovered` badge visible on `run-live-60e28d1c...`.
- `Incomplete window: 160 / 230` amber badge visible.
- `Eigensolve` shows all 160 modes (`0.263 – 2.475 GHz`) and renders interactive 2D, 3D, and A/B mode fields with zero console errors.
- `Dispersion` renders the simulated `Spatial FT of k=0 Eigenmodes` intensity heatmap with Kalinikos–Slavin overlay and click-mode-to-visualize jump.

- [ ] **Step 5: Record Phase 1A gate passage before unlocking Phase 1B**

Only after Steps 1–4 pass 100% may execution proceed to `docs/superpowers/plans/2026-12-07-modal-streaming-storage-phase-1b.md`.
