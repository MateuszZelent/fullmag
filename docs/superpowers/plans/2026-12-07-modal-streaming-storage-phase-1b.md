# Modal Streaming Storage — Phase 1B Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.
>
> **PREREQUISITE HARD GATE:** Do NOT begin Task 1 until **Phase 1A (`docs/superpowers/plans/2026-12-07-modal-streaming-storage-phase-1a.md`) Task 9** has passed independent live verification on the 160 CoFeB modes on port `13006`.

**Goal:** Cut modal generation disk footprint and I/O by ~84–86% (`4.76 GiB` → `~0.69–0.79 GiB` for 160 CoFeB modes) while preserving full scientific fidelity via direct typed emission, binary FP64 `eigen/coefficients.zarr`, `vector.bin` deduplication, decoupled `ModalStorageProfileIR` (`visualization` / `scientific` [default] / `qualification`), `physical_potential.v2.json` + Rust on-demand `demag_element_full` reconstruction, and an on-demand streaming CLI `<stem>.zarr` exporter for standalone Python analysis.

**Architecture:** Refactor `fullmag-runner` to emit canonical v2 metadata (`~5 KB/mode`), `mode_fields.zarr`, and `coefficients.zarr` (`q`, `φ`, single shared `mass_weights`) directly from typed modal structs instead of roundtripping through pretty-printed `eigen/modes/mode_XXXX.json`. Gate eager `demag_element_full.bin`, `physical_potential.v1.json`, `vector.bin`, and legacy JSON behind explicit `profile="qualification"` or `legacy_export=True`, while providing a Rust P1 gradient helper for `scientific` runs and a 64 KiB streaming CLI `<stem>.zarr` exporter over CAS.

**Tech Stack:** Rust (`fullmag-ir`, `fullmag-application`, `fullmag-runner`, `fullmag-api`), Python (`packages/fullmag-py`, `scripts/*`, `zarr`), pytest, Cargo test.

**Spec:** `docs/superpowers/specs/2026-12-07-modal-streaming-storage-stage1-design.md`

## Global Constraints

- `all_modes=True` continues to control *which* modes are exported; `profile` (`visualization` | `scientific` | `qualification`, default `scientific`) and `legacy_export: bool` (default `false`) control *what* representations are stored.
- Older serialized `ProblemIR` omitting `profile` / `legacy_export` MUST deserialize safely as `profile = Scientific`, `legacy_export = false`.
- NEVER auto-alias `potential_full` to `phi_reduced_complex` for periodic or nonzero-`k` Floquet runs (`\phi_{\mathrm{full}} = C_\phi \phi_{\mathrm{reduced}}`); alias ONLY when open-`k=0` identity map `C_\phi = I` is explicitly proven.
- Preserve independent qualification verification: `profile="qualification"` MUST still emit independent `demag_element_full.bin`, `potential_full.bin`, and `physical_potential.v1.json` so `validate_de_physical_potential.py` and `comsol_modal_field_certificate.py` keep comparing stored fields against independently recomputed gradients.
- On-demand `demag_element_full` reconstruction is Rust-only in Project 1 (HTTP endpoint and `fullmag-py` helper are deferred to Project 2).
- CLI `<stem>.zarr` export is strictly on-demand (zero automatic disk duplication during simulation) and must verify SHA-256 while streaming in 64 KiB chunks.

## Review Focus

1. **Floquet / periodic `k≠0` phase-map potential safety:** Under `profile="scientific"`, nonzero-`k` or periodic runs where `C_\phi != I` must write explicit `potential_full.bin` (never aliasing `phi_reduced_complex`), whereas proven open-`k=0` runs may reference `coefficients.zarr/.../phi_reduced_complex/0.0` (pinned in Task 3 tests).
2. **Legacy `/v2/sessions/current/analysis/eigen/modes/{mode_index}` compatibility when `mode_XXXX.json` is omitted:** Under default `profile="scientific"`, legacy API callers must still receive valid JSON synthesized on demand from `sample_0000/mode_XXXX.json` + Zarr (pinned in Task 4 tests).
3. **Existing `ProblemIR` / v04 wire deserialization backward compatibility:** Deserializing existing JSON scripts/fixtures lacking `profile` or `legacy_export` must succeed with `Scientific` + `legacy_export=false` (pinned in Task 1 tests).
4. **COMSOL & K0 convergence qualification gates:** `validate_de_physical_potential.py` and `comsol_modal_field_certificate.py` under `profile="qualification"` and `verify_fem_open_airbox_k0_convergence.py` under `profile="scientific"` (`coefficients.zarr`) must all pass without relaxing physical tolerances (pinned in Task 4 & Task 7 tests).
5. **CLI `<stem>.zarr` export integrity & no-clobber safety:** `fullmag-api export-modal-zarr` must refuse overwriting an existing directory without `--overwrite`, fail cleanly on any corrupted CAS object, work for both accepted `v2`/`v1` runs and recovered `SolutionSet` runs, and produce a store openable directly via Python `zarr.open` with exact FP64 values (pinned in Task 5 tests).

---

## File Structure Map

- **Create:**
  - `crates/fullmag-api/src/export_modal_zarr.rs` — streaming CLI exporter from CAS (`v2`, `v1`, and recovered `SolutionSet`) to standalone `<stem>.zarr`.
- **Modify:**
  - `crates/fullmag-ir/src/{study.rs,v04_spectral_wire.rs,lib.rs}` — `ModalStorageProfileIR`, `OutputIR::EigenMode { .., profile, legacy_export }`.
  - `packages/fullmag-py/src/fullmag/world.py` & `packages/fullmag-py/src/fullmag/runtime/script_builder/direct_problem.py` — `study.save("mode", ..., profile="scientific", legacy_export=False)`.
  - `crates/fullmag-runner/src/fem/{eigen_native_artifacts.rs,eigen_output.rs,eigen_physical_potential.rs,eigen_native_window.rs,eigen_path_artifacts.rs}` — direct typed emission without legacy JSON roundtrip, `eigen/coefficients.zarr`, single shared `basis/mass_weights`, `physical_potential.v2.json`, Rust `reconstruct_element_demag_field` helper.
  - `crates/fullmag-runner/src/artifacts.rs:2815-2855` — optional `compatibility_binary_payload_path` when `zarr_chunk_path` is valid.
  - `crates/fullmag-api/src/router_v2/handlers/analysis/eigen.rs:125-145` — compatibility adapter for legacy mode JSON endpoint.
  - `crates/fullmag-api/src/{main.rs,accepted_worker_main.rs,accepted_fem_modal_worker.rs}` — `export-modal-zarr` CLI dispatch and profile-calibrated preflight estimator.
  - `packages/fullmag-py/src/fullmag/export3d/bundle_exporter.py:2510-2535` — prefer `zarr_chunk_path` with `compatibility_binary_payload_path` fallback.
  - `scripts/{verify_fem_frequency_domain_eigen_artifacts.py,verify_fem_open_airbox_k0_convergence.py,comsol_modal_field_certificate.py,validate_de_physical_potential.py}` — Zarr/`coefficients.zarr` readers & explicit `profile="qualification"` where independent `v1` evidence is tested.

---

### Task 1: `ModalStorageProfileIR` & `legacy_export` in `fullmag-ir` and `fullmag-py`

**Files:**
- Modify: `crates/fullmag-ir/src/study.rs:2155-2215`
- Modify: `crates/fullmag-ir/src/v04_spectral_wire.rs:115-135,215-235`
- Modify: `crates/fullmag-ir/src/lib.rs:4200-4220`
- Modify: `packages/fullmag-py/src/fullmag/world.py` (`save("mode", ...)`) & `packages/fullmag-py/src/fullmag/runtime/script_builder/direct_problem.py`
- Test: `crates/fullmag-ir/src/study.rs`, `packages/fullmag-py/tests/test_scene_document_problem_ir.py`

**Interfaces:**
- Consumes: existing `OutputIR::EigenMode` & `OutputV04Wire::EigenMode`.
- Produces:
  - `#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "snake_case")] pub enum ModalStorageProfileIR { Visualization, #[default] Scientific, Qualification }`
  - `OutputIR::EigenMode { field: String, all_modes: bool, indices: Vec<u32>, branches: Vec<u32>, sample_selector: Option<SampleSelectorIR>, #[serde(default)] profile: ModalStorageProfileIR, #[serde(default)] legacy_export: bool }`
  - Python DSL: `study.save("mode", all_modes=True, profile="scientific", legacy_export=False)` emitting matching IR fields (and default `profile="scientific"` for `ed38d0fe55` auto-emitted single-k stages).

- [ ] **Step 1: Write failing Rust & Python serialization/deserialization tests**

```rust
#[test]
fn eigen_mode_output_defaults_missing_profile_to_scientific_and_roundtrips_all_profiles() {
    let legacy_json = r#"{"kind":"eigen_mode","field":"mode","all_modes":true,"indices":[],"branches":[]}"#;
    let parsed: OutputIR = serde_json::from_str(legacy_json).unwrap();
    assert!(matches!(parsed, OutputIR::EigenMode { profile: ModalStorageProfileIR::Scientific, legacy_export: false, .. }));
}
```
And in `packages/fullmag-py/tests/test_scene_document_problem_ir.py`: test `study.save("mode", all_modes=True, profile="qualification", legacy_export=True)` and invalid profile rejection (`ValueError`).

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p fullmag-ir eigen_mode_output_defaults && pytest packages/fullmag-py/tests/test_scene_document_problem_ir.py -k profile`
Expected: FAIL.

- [ ] **Step 3: Implement `ModalStorageProfileIR`, `OutputIR::EigenMode` fields, wire mapping, and Python `save("mode", ...)` parameters**

Ensure `#[serde(default)]` keeps existing JSON/IR fixtures backward compatible and rejects unknown profile strings cleanly in both Rust and Python.

- [ ] **Step 4: Run Rust & Python tests to verify pass**

Run: `cargo test -p fullmag-ir -p fullmag-application && pytest packages/fullmag-py/tests/test_scene_document_problem_ir.py`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/fullmag-ir/ crates/fullmag-application/ packages/fullmag-py/
git commit -m "feat(ir,py): add ModalStorageProfileIR (visualization/scientific/qualification) and legacy_export option"
```

---

### Task 2: Direct Typed Emission, Binary `eigen/coefficients.zarr` & `vector.bin` Deduplication (`fullmag-runner`)

**Files:**
- Modify: `crates/fullmag-runner/src/fem/eigen_native_artifacts.rs:955-1205,1380-1400`
- Modify: `crates/fullmag-runner/src/fem/eigen_output.rs:1815-1968,2990-3270`
- Test: `crates/fullmag-runner/src/fem/eigen_tests.rs`

**Interfaces:**
- Consumes: `Task 1` (`ModalStorageProfileIR`, `OutputIR::EigenMode`), `NativeModalEigenpair`.
- Produces:
  - `pub(super) struct TypedModalEmissionMode<'a> { pub raw_mode_index: u64, pub summary: &'a serde_json::Value, pub real: &'a [[f64; 3]], pub imag: &'a [[f64; 3]], pub amplitude: &'a [f64], pub q_vector: &'a [Complex64], pub phi_vector: &'a [Complex64], pub legacy_payload_if_requested: Option<serde_json::Value> }`
  - `pub(super) fn write_eigen_v2_bundle_typed(plan: &FemEigenPlanIR, summary_payload: &serde_json::Value, typed_modes: &[TypedModalEmissionMode<'_>], node_mass_weights: &[f64], profile: ModalStorageProfileIR, legacy_export: bool, auxiliary_artifacts: &mut Vec<AuxiliaryArtifact>, sample_index: usize, outputs: &[OutputIR], defer_mode_output_selection_binding: bool) -> Result<(), RunError>`
  - Canonical binary Zarr paths under `eigen/coefficients.zarr`:
    - `eigen/coefficients.zarr/basis/mass_weights/0` (`[n_nodes]`, `<f8`, emitted once)
    - `eigen/coefficients.zarr/sample_{sample:04}/mode_{mode:04}/q_complex/0.0` (`[q_dof_count, 2]`, `<f8`)
    - `eigen/coefficients.zarr/sample_{sample:04}/mode_{mode:04}/phi_reduced_complex/0.0` (`[phi_dof_count, 2]`, `<f8`)
  - Compact `eigen/modes/sample_{sample:04}/mode_{mode:04}.json` (~5 KB/mode; omits `q_real`, `q_imag`, `phi_real`, `phi_imag` arrays; includes `coefficients` object with Zarr chunk paths + SHA-256 when `profile != Visualization`).

- [ ] **Step 1: Write failing unit tests in `crates/fullmag-runner/src/fem/eigen_tests.rs` for all three profiles**

```rust
#[test]
fn scientific_profile_emits_typed_zarr_and_binary_coefficients_without_legacy_json_or_vector_bin() {
    // Emit 2 modes under Scientific profile (legacy_export=false).
    // Assert:
    // 1. eigen/mode_fields.zarr/sample_0000/mode_0000/vector_xyz_complex/0.0.0 exists.
    // 2. eigen/coefficients.zarr/sample_0000/mode_0000/{q_complex,phi_reduced_complex}/0.0 and basis/mass_weights/0 exist with exact FP64 LE bytes.
    // 3. eigen/modes/sample_0000/mode_0000.json has NO q_real/q_imag/phi_real/phi_imag keys and size < 16 KiB.
    // 4. eigen/modes/mode_0000.json and eigen/mode_fields/sample_0000/mode_0000/vector.bin are ABSENT.
}

#[test]
fn visualization_profile_omits_coefficients_and_qualification_or_legacy_export_emits_compat_files() {
    // Assert Visualization omits coefficients.zarr; Qualification / legacy_export=true emits mode_XXXX.json and vector.bin.
}
```

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p fullmag-runner scientific_profile_emits_typed_zarr visualization_profile_omits`
Expected: FAIL.

- [ ] **Step 3: Refactor `eigen_native_artifacts.rs` and `eigen_output.rs` to use `write_eigen_v2_bundle_typed`**

Eliminate building/parsing `eigen/modes/mode_XXXX.json` when `legacy_export == false && profile != Qualification`. Write `eigen/coefficients.zarr` for `Scientific` and `Qualification` with exact `<f8` little-endian `[re, im]` layout and single shared `basis/mass_weights/0`. Omit `compatibility_binary_payload_path` and `vector.bin` unless `legacy_export || profile == Qualification`. Avoid duplicating `node_mass_weights` per mode.

- [ ] **Step 4: Run `fullmag-runner` eigen tests to verify pass**

Run: `cargo test -p fullmag-runner fem::eigen`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/fullmag-runner/src/fem/eigen_native_artifacts.rs crates/fullmag-runner/src/fem/eigen_output.rs crates/fullmag-runner/src/fem/eigen_tests.rs
git commit -m "feat(runner): emit typed modal Zarr and binary coefficients.zarr without legacy JSON or vector.bin bloat"
```

---

### Task 3: `physical_potential.v2.json`, Open-`k=0` Identity Sharing & Rust On-Demand Demag Reconstruction

**Files:**
- Modify: `crates/fullmag-runner/src/fem/eigen_physical_potential.rs:1-278`
- Modify: `crates/fullmag-runner/src/fem/eigen_native_window.rs:119-189,1575-1600`
- Modify: `crates/fullmag-runner/src/fem/eigen_path_artifacts.rs:3805-4135`
- Test: `crates/fullmag-runner/src/fem/eigen_physical_potential.rs`, `crates/fullmag-runner/src/fem/eigen_native_window.rs`

**Interfaces:**
- Consumes: `Task 1` (`ModalStorageProfileIR`), `Task 2` (`eigen/coefficients.zarr/.../phi_reduced_complex/0.0`).
- Produces:
  - `pub fn reconstruct_element_demag_field_from_full_potential(topology: &MeshTopology, phi_full: &[Complex64]) -> Result<Vec<[Complex64; 3]>, RunError>` (reuses `element_demag_field`, exported for internal Rust consumers).
  - `pub(super) fn physical_potential_artifacts_for_profile(topology: &MeshTopology, reduced: &[Complex64], scalar_class_count: usize, classes: &[u32], phases: &[Complex64], sample_index: usize, mode_index: usize, provenance: &serde_json::Value, profile: ModalStorageProfileIR, open_k0_phi_zarr_ref: Option<(&str, &str)>) -> Result<Vec<AuxiliaryArtifact>, RunError>`
  - `physical_potential.v2.json` (`schema_version: "fem_modal_physical_potential.v2"`) for `Scientific`:
    - When `open_k0_phi_zarr_ref` is `Some((path, sha256))` AND identity map `classes == 0..n_nodes && phases == all(1+0i)` is verified: references that canonical Zarr path (`representation_identity: "open_k0_identity_map"`) with zero duplicate `potential_full.bin`.
    - Otherwise (periodic or Floquet `k≠0`): writes explicit `potential_full.bin`.
    - Marks `"demag_field": { "storage": "on_demand_p1_gradient", "reconstruction": "-grad(phi_full)", "recovery": "none", "count": topology.elements.len(), "unit": "A/m" }` (no eager `demag_element_full.bin`).
  - `Qualification` emits exact `physical_potential.v1.json` + `potential_full.bin` + `demag_element_full.bin`; `Visualization` emits none.

- [ ] **Step 1: Write failing tests for open-`k=0` aliasing, Floquet non-aliasing, `Qualification` v1 preservation, and Rust reconstruction bit-parity**

```rust
#[test]
fn scientific_open_k0_aliases_phi_and_reconstructs_bit_exact_element_demag() {
    // Prove identity map -> emits physical_potential.v2.json referencing phi_reduced_complex/0.0,
    // omits demag_element_full.bin and potential_full.bin; reconstruct_element_demag_field_from_full_potential
    // matches Qualification demag_element_full.bin bit-for-bit.
}

#[test]
fn scientific_floquet_nonzero_k_never_aliases_reduced_phi_and_writes_potential_full_bin() {
    // Non-identity phase or equivalence class -> writes potential_full.bin explicitly even under Scientific.
}
```

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p fullmag-runner scientific_open_k0_aliases scientific_floquet_nonzero_k_never_aliases`
Expected: FAIL.

- [ ] **Step 3: Implement `reconstruct_element_demag_field_from_full_potential` and `physical_potential_artifacts_for_profile`**

Wire profile selection into `eigen_native_window.rs` and `eigen_path_artifacts.rs`. Assert `is_identity_scalar_map(classes, phases)` explicitly before allowing open-`k=0` Zarr aliasing.

- [ ] **Step 4: Run `fullmag-runner` physical potential & path artifact tests**

Run: `cargo test -p fullmag-runner eigen_physical_potential path_potential_publication`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/fullmag-runner/src/fem/eigen_physical_potential.rs crates/fullmag-runner/src/fem/eigen_native_window.rs crates/fullmag-runner/src/fem/eigen_path_artifacts.rs
git commit -m "feat(runner): add physical_potential.v2.json with open-k0 sharing and Rust on-demand demag reconstruction"
```

---

### Task 4: Validator, Legacy API Adapter & Python Scientific/Qualification Script Migrations

**Files:**
- Modify: `crates/fullmag-runner/src/artifacts.rs:2815-2855`
- Modify: `crates/fullmag-api/src/router_v2/handlers/analysis/eigen.rs:125-150`
- Modify: `packages/fullmag-py/src/fullmag/export3d/bundle_exporter.py:2510-2535`
- Modify: `scripts/verify_fem_frequency_domain_eigen_artifacts.py:2765-2805`
- Modify: `scripts/verify_fem_open_airbox_k0_convergence.py:1345-1390`
- Modify: `scripts/comsol_modal_field_certificate.py:760-795`
- Modify: `scripts/validate_de_physical_potential.py` (ensure example/invocation requests `profile="qualification"`)
- Test: `crates/fullmag-runner/src/artifacts.rs`, `crates/fullmag-api/src/router_v2/handlers/analysis/eigen.rs`, `scripts/test_verify_fem_frequency_domain_eigen_artifacts.py`, `scripts/test_comsol_modal_field_certificate.py`

**Interfaces:**
- Consumes: `Task 2` (`coefficients.zarr`, optional `compatibility_binary_payload_path`), `Task 3` (`physical_potential.v2.json` vs `v1`), Phase 1A `ModalArtifactSource`.
- Produces:
  - Optional `compatibility_binary_payload_path` validation when `zarr_chunk_path` is valid (matching `docs/specs/frequency-domain-artifacts-v2.md:1155`).
  - On-demand compatibility serializer in `eigen.rs::read_selected_eigen_mode` when `sample_index == None` and `eigen/modes/mode_XXXX.json` is absent: synthesizes `{ index, frequency_hz, real, imag, amplitude, phase, ... }` from `sample_0000/mode_XXXX.json` + `zarr_chunk_path`.
  - `verify_fem_open_airbox_k0_convergence.py` reads `q`/`φ` from `coefficients.zarr` (with inline JSON fallback).
  - `comsol_modal_field_certificate.py` reads mode vectors from `zarr_chunk_path` (with `vector.bin` fallback) while keeping its `physical_potential.v1.json` certificate under `profile="qualification"`.

- [ ] **Step 1: Write failing tests for optional `compatibility_binary_payload_path`, legacy API adapter synthesis, and Python Zarr/`coefficients.zarr` readers**

```rust
#[test]
fn legacy_mode_endpoint_synthesizes_compatible_json_when_legacy_file_omitted() {
    // Fixture with sample_0000/mode_0000.json + mode_fields.zarr/.../0.0.0 and NO eigen/modes/mode_0000.json.
    // Call read_selected_eigen_mode(&source, None, 0) -> Ok(value) with real, imag, amplitude, phase arrays matching Zarr.
}
```
And add unit test in `scripts/test_verify_fem_frequency_domain_eigen_artifacts.py` verifying a `scientific` fixture without `vector.bin` passes artifact contract validation.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p fullmag-api legacy_mode_endpoint_synthesizes && pytest scripts/test_verify_fem_frequency_domain_eigen_artifacts.py scripts/test_comsol_modal_field_certificate.py`
Expected: FAIL.

- [ ] **Step 3: Implement validator relaxation, legacy mode adapter, and Python script migrations**

Update `artifacts.rs:2821`, `eigen.rs:127`, `bundle_exporter.py:2514`, `verify_fem_frequency_domain_eigen_artifacts.py:2774`, `verify_fem_open_airbox_k0_convergence.py:1359`, and `comsol_modal_field_certificate.py:769`. Ensure qualification scripts/tests requesting eager `demag_element_full.bin` pass `profile="qualification"` explicitly.

- [ ] **Step 4: Run Rust & Python tests to verify pass**

Run: `cargo test -p fullmag-runner artifacts && cargo test -p fullmag-api eigen && pytest scripts/test_verify_fem_frequency_domain_eigen_artifacts.py scripts/test_comsol_modal_field_certificate.py`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/fullmag-runner/src/artifacts.rs crates/fullmag-api/src/router_v2/handlers/analysis/eigen.rs packages/fullmag-py/src/fullmag/export3d/bundle_exporter.py scripts/
git commit -m "feat(runner,api,scripts): migrate validators, legacy mode endpoint, and Python readers to canonical Zarr"
```

---

### Task 5: Minimal On-Demand Streaming CLI `<stem>.zarr` Exporter

**Files:**
- Create: `crates/fullmag-api/src/export_modal_zarr.rs`
- Modify: `crates/fullmag-api/src/main.rs` & `crates/fullmag-api/src/accepted_worker_main.rs` (`export-modal-zarr` subcommand)
- Modify: `crates/fullmag-session/src/cas.rs` (expose public `CasStore::copy_verified_to_writer(&self, hash: &str, expected_length: u64, writer: &mut impl Write) -> Result<()>` wrapping `copy_verified_file` if currently `pub(crate)`)
- Test: `crates/fullmag-api/src/export_modal_zarr.rs`

**Interfaces:**
- Consumes: Phase 1A `completed_modal_eigen_projection` / `ModalArtifactSource`, `CasStore::copy_verified_to_writer` (64 KiB streaming buffer + SHA-256 verification).
- Produces:
  - `pub struct ExportModalZarrRequest { pub store_root: PathBuf, pub run_id: String, pub output_dir: PathBuf, pub overwrite: bool }`
  - `pub struct ExportModalZarrSummary { pub run_id: String, pub generation_id: String, pub is_recovered: bool, pub exported_files: usize, pub exported_bytes: u64, pub output_dir: PathBuf }`
  - `pub fn export_modal_zarr(request: &ExportModalZarrRequest) -> Result<ExportModalZarrSummary>`
  - CLI: `fullmag-api export-modal-zarr --store-root <dir> --run-id <id> --output <stem>.zarr [--overwrite]`

- [ ] **Step 1: Write failing tests for streaming `<stem>.zarr` export (accepted v2 + recovered `SolutionSet`), no-clobber safety, and corruption detection**

```rust
#[test]
fn exports_recovered_and_accepted_modal_v2_to_self_contained_zarr_dir_and_refuses_clobber() {
    // Export from CAS (with worker-attempts/ deleted) into temp/<stem>.zarr.
    // Assert:
    // 1. Export writes .zgroup, .zattrs, mode_fields.zarr (and coefficients.zarr if present),
    //    spectrum.v2.json, fourier_spectrum.v1.json, and export_manifest.v1.json.
    // 2. Re-running without --overwrite returns Err; with --overwrite succeeds.
    // 3. Corrupting 1 byte in a CAS chunk fails export cleanly and leaves no partial destination dir.
}
```

- [ ] **Step 2: Run test to verify failure**

Run: `cargo test -p fullmag-api export_modal_zarr`
Expected: FAIL.

- [ ] **Step 3: Implement `export_modal_zarr.rs`, expose streaming CAS copy, and wire CLI subcommand**

Stage into a sibling temporary directory on the destination filesystem, stream every Zarr & spectrum/metadata member via 64 KiB `copy_verified_to_writer`, write `export_manifest.v1.json` (recording `run_id`, `generation_id`, `is_recovered`, SHA-256 per exported file), and atomically rename into `<stem>.zarr` (discarding staging dir on any error).

- [ ] **Step 4: Run test + Python `zarr.open` roundtrip check**

Run: `cargo test -p fullmag-api export_modal_zarr`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/fullmag-session/src/cas.rs crates/fullmag-api/src/export_modal_zarr.rs crates/fullmag-api/src/main.rs crates/fullmag-api/src/accepted_worker_main.rs
git commit -m "feat(api): add on-demand streaming CLI exporter for self-contained modal <stem>.zarr"
```

---

### Task 6: Calibrate Preflight Size Estimator for `visualization` / `scientific` / `qualification` Profiles

**Files:**
- Modify: `crates/fullmag-api/src/accepted_fem_modal_worker.rs` (`estimate_modal_generation_bytes`)
- Test: `crates/fullmag-api/src/accepted_fem_modal_worker.rs`

**Interfaces:**
- Consumes: `Task 1` (`ModalStorageProfileIR`), Phase 1A Task 3 (`modal_preflight_required_storage_bytes`).
- Produces: Updated signature `pub(crate) fn estimate_modal_generation_bytes(node_count: usize, element_count: usize, sample_count: usize, mode_count: usize, all_modes: bool, profile: ModalStorageProfileIR, legacy_export: bool) -> u64` matching measured CoFeB ratios (`visualization ~310 MiB`, `scientific ~700–800 MiB`, `qualification ~4.8 GiB` for 160 modes / 41,020 nodes / 232,116 tets).

- [ ] **Step 1: Write failing unit test asserting calibrated estimates for the 41,020-node / 160-mode CoFeB benchmark**

```rust
#[test]
fn preflight_estimate_reflects_profile_storage_reduction() {
    let vis = estimate_modal_generation_bytes(41_020, 232_116, 1, 160, true, ModalStorageProfileIR::Visualization, false);
    let sci = estimate_modal_generation_bytes(41_020, 232_116, 1, 160, true, ModalStorageProfileIR::Scientific, false);
    let qual = estimate_modal_generation_bytes(41_020, 232_116, 1, 160, true, ModalStorageProfileIR::Qualification, true);
    assert!(vis < 500 * 1024 * 1024);
    assert!(sci > vis && sci < 1_200 * 1024 * 1024);
    assert!(qual > 3_500 * 1024 * 1024);
}
```

- [ ] **Step 2: Run test to verify failure**

Run: `cargo test -p fullmag-api preflight_estimate_reflects_profile`
Expected: FAIL.

- [ ] **Step 3: Implement profile-aware estimation formula in `accepted_fem_modal_worker.rs`**

Wire `OutputIR::EigenMode { profile, legacy_export, .. }` from `prepared.problem.outputs` into the preflight calculation.

- [ ] **Step 4: Run test to verify pass**

Run: `cargo test -p fullmag-api preflight_estimate_reflects_profile`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/fullmag-api/src/accepted_fem_modal_worker.rs
git commit -m "feat(api): calibrate modal preflight disk estimator for visualization/scientific/qualification profiles"
```

---

### Task 7: Phase 1B Full Automated + Live Scientific Verification (160 & ≥200 Modes + Python `zarr.open`)

**Files:**
- Verification only (plus rebuilding `cofeb-2300x700-live` stack via `scripts/docker_dev.py`).

- [ ] **Step 1: Run full Rust & Python test suites across all touched crates and qualification scripts**

Run:
```bash
cargo test -p fullmag-ir -p fullmag-application -p fullmag-session -p fullmag-runtime-control -p fullmag-runner --lib
cargo test -p fullmag-api --lib
pytest packages/fullmag-py/tests/test_scene_document_problem_ir.py scripts/test_verify_fem_frequency_domain_eigen_artifacts.py scripts/test_comsol_modal_field_certificate.py
```
Expected: PASS (0 failures).

- [ ] **Step 2: Rebuild `cofeb-2300x700-live` stack (`13006`) and run fresh CoFeB 160-mode & `>= 200`-mode studies under default `profile="scientific"`**

Verify:
1. Previously recovered `run-live-60e28d1c...` (`SolutionSet`) still loads cleanly after upgrade.
2. Fresh 160-mode CoFeB run succeeds and publishes via `modal_eigen_manifest@v2` with `logical_bytes <= 1 GiB` (~0.7–0.8 GiB vs `4.76 GiB` previously).
3. Fresh `>= 200`-mode run (e.g. `count=240` capturing all ~230 modes in `[0.25, 3.25] GHz` so `window_complete: true`!) completes and publishes cleanly into `Eigensolve` & `Dispersion`.

- [ ] **Step 3: Verify standalone `<stem>.zarr` CLI export in Python without backend**

Run `fullmag-api export-modal-zarr` on the fresh `scientific` run and verify via Python `zarr.open(...)`:
- `mode_fields.zarr` shape `[41020, 3, 2]` FP64 values readable with zero NaN/Inf.
- `coefficients.zarr` `q_complex`, `phi_reduced_complex`, and shared `basis/mass_weights` readable and finite.
- `gc_preview` lists zero live member objects as candidates.
