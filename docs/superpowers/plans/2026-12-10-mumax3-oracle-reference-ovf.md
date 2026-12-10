# MuMax3 Oracle Reference & OVF/Zarr Extraction Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Enable MuMax3 Oracle to serve as both a dynamic parity reference (`parity.close`) and an on-demand calibration/freeze source (`numeric.close` with verified `observables.json` provenance), with native OVF 2.0 parsing, safe final-state capture epilogue, and Fullmag `final_magnetization`/Zarr fallback extraction.

**Architecture:** Extend `testlab/contracts` with backward-compatible Oracle provenance fields and `hasOracleParityAssertions`; add a pure zero-dependency OVF 2.0 parser (`ovf-parser.ts`) and non-destructive final-state epilogue (`TableSave`, `SaveAs` to a dedicated final capture, `__FMV_SCALAR__` energies) to `mumax3-oracle.ts`; add `m_norm_final` + `final_magnetization`/Zarr fallback + `final_m_summary.json` to `fullmagvalid_harness.py`; upgrade `store.ts` & `server.ts` for oracle-eligibility, standalone cache parity, fail-closed campaign guards, and `GET /api/studies/:id/oracle-reference`; and expose criterion source switching, one-click `m.average()`/energy presets, and the MuMax3 calibration card in `portal/web`.

**Tech Stack:** TypeScript (Node 24, `node:test`, SQLite `better-sqlite3`), Python 3 (`unittest`, optional `zarr`/`numpy`), React + Vite (`@testlab/web`).

**Spec:** `docs/superpowers/specs/2026-12-10-mumax3-oracle-reference-ovf-design.md`

## Global Constraints

- Never overwrite the package's `reference.mx3`; keep `resolved_solver_spec.script_sha256` anchored to the original `reference.mx3`.
- Never use `NumericCloseAssertion.reference.sha256` for `.ovf` SHA-256 (that field triggers `reference_artifacts` lookup in `store.ts:4934-4994`); use `oracle_run_id`, `oracle_artifact_path`, `oracle_artifact_sha256` for the verified `observables.json` of the same attempt.
- Never emit false-green `passed` when MuMax3 Oracle fails, diverges (`fidelity_status === "diverged"`), or lacks the required observable.
- Respect the existing DMI guard in `mumax3-oracle.ts:137-142`: never alias `e_exch` to `e_ex` when `Dind`/`Dbulk` is present/unresolved.
- Energy preset defaults MUST use `atol = 1e-24` (J) and `rtol = 1e-2` so zero-valued disabled energy channels do not produce zero allowed tolerance.

## Review Focus

1. **Corrupted/truncated or big-endian OVF 2.0 binary file:** `parseOvf2Buffer` must detect endianness via the OVF test value (`1234567.0` / `123456789012345.0`) and return fail-closed error on mismatch or truncated payload rather than NaN/garbage metrics. (Pinned in Task 2.)
2. **MuMax3 script with `Relax();` only (no `TableSave`, no `Save(m)`, no `TableAdd(E_*)`):** Epilogue appends `TableSave()`, a dedicated final `SaveAs`, and `__FMV_SCALAR__` energy prints without mutating `reference.mx3`; `observables.json` contains `mx_final`, `my_final`, `mz_final`, `m_norm_final`, `ovf_mx_final`, and energies. (Pinned in Task 2.)
3. **Masked geometry (`SetGeom`) with a partially filled cell:** `mx_final/my_final/mz_final` preserve MuMax3 geometry-weighted `m.Average()` from the final table. OVF active-cell and whole-grid averages remain diagnostics. (Pinned in Task 2.)
4. **Recalibration with stale frozen `numeric.close` values:** MuMax3 run with `execution_status === "completed"` and `fidelity_status === "verified"` still records `oracle_result_cache`, appears in `GET /api/studies/:id/oracle-reference`, and unblocks sibling `BASELINE_PENDING` runs, while a `fidelity_status === "diverged"` MuMax3 run remains strictly uncached. (Pinned in Task 4.)
5. **Standalone `enqueueRun` (`campaignId === null`) on a `parity.close (oracle_mumax3)` scenario:** Resolves baseline against cached MuMax3 run matching `reference.mx3` SHA-256 (or remains `BASELINE_PENDING` when absent); campaign creation rejects `include_mumax3_oracle: false` fail-closed. (Pinned in Task 4.)

---

### Task 1: Contracts — OVF Provenance & Oracle Parity Helpers

**Files:**
- Modify: `testlab/contracts/src/types.ts`
- Modify: `testlab/contracts/src/validation.ts`
- Modify: `testlab/contracts/src/yaml.ts`
- Modify: `testlab/contracts/src/index.ts`
- Modify: `testlab/contracts/scenario-v1.schema.json`
- Test: `testlab/contracts/test/contracts.test.ts`

**Interfaces:**
- Produces:
  - `NumericCloseAssertion.reference`: adds optional `oracle_run_id?: string`, `oracle_artifact_path?: string`, `oracle_artifact_sha256?: string`.
  - `OracleReferenceSummary` & `OracleReferenceResponse` types in `@testlab/contracts`.
  - `hasOracleParityAssertions(assertions: readonly ScenarioAssertion[]): boolean` exported from `@testlab/contracts`.

- [ ] **Step 1:** Add failing contract tests in `testlab/contracts/test/contracts.test.ts` covering: (a) `numeric.close` round-trip validation + YAML canonicalization with `oracle_run_id`, `oracle_artifact_path`, `oracle_artifact_sha256`, (b) rejection of invalid `oracle_artifact_sha256` or unsafe `oracle_artifact_path`, (c) `hasOracleParityAssertions` returning `true` for `parity.close` (`oracle_mumax3`) and `false` otherwise.
- [ ] **Step 2:** Run `npm test -w @testlab/contracts` and verify failure.
- [ ] **Step 3:** Implement fields, validation, YAML serialization, JSON schema updates, and `hasOracleParityAssertions`.
- [ ] **Step 4:** Run `npm test -w @testlab/contracts` and verify PASS.
- [ ] **Step 5:** Commit Task 1 + spec/plan docs.

---

### Task 2: MuMax3 Oracle — OVF 2.0 Parser & Safe Final-State Epilogue

**Files:**
- Create: `testlab/workers/solver/src/ovf-parser.ts`
- Modify: `testlab/workers/solver/src/mumax3-oracle.ts`
- Modify: `testlab/workers/solver/src/index.ts`
- Test: `testlab/workers/solver/test/mx3-oracle-observables.test.ts`

**Interfaces:**
- Produces:
  - `parseOvf2Buffer(buf: Buffer): ParsedOvf2Summary` (supports Binary 4 LE/BE, Binary 8 LE/BE, Text; throws on bad header/check value/truncation).
  - `findFinalMagnetizationOvf` accepts the expected final capture filename and rejects symlinks. The execution record identifies an OVF, Zarr or HDF5 output when present.
  - `buildSafeFinalStateEpilogue(mx3Source: string): { script: string; appendedLines: readonly string[] }`
  - `parseFmvScalarOutputs(stdoutText: string, mx3Source?: string): Record<string, number>`
  - `Mumax3OracleAdapter` uploads `ovf_summary.json` and `final_m.ovf` (≤ 16 MiB), populates canonical + `ovf_*` observables, records `auto_capture_epilogue` & `oracle_capture_version: "ovf_epilogue_v2"` in `oracle_execution.json`.

- [ ] **Step 1:** Add failing unit tests in `testlab/workers/solver/test/mx3-oracle-observables.test.ts` for: OVF 2.0 Binary 4 LE/BE, Binary 8 LE, Text, masked geometry (`active_cells < total_cells`), corrupt check value / truncated buffer fail-closed, epilogue insertion after `Relax()` (even when `TableAutoSave` is present), a dedicated final capture when a user `SaveAs` follows the last step, `__FMV_SCALAR__` parsing respecting DMI guard, and end-to-end `Mumax3OracleAdapter` test that `.ovf` without `table.txt` preserves diagnostic fields and can recover the canonical mean from the final component averages when all three are present.
- [ ] **Step 2:** Run `npm test -w @testlab/worker-solver` (or `node --test test/mx3-oracle-observables.test.ts`) and verify failure.
- [ ] **Step 3:** Implement `ovf-parser.ts` and integrate into `mumax3-oracle.ts`.
- [ ] **Step 4:** Run worker-solver tests and verify PASS.
- [ ] **Step 5:** Commit Task 2.

---

### Task 3: Fullmag Harness — `m_norm_final`, `final_magnetization` / Zarr Fallback & `final_m_summary.json`

**Files:**
- Modify: `testlab/workers/solver/python/fullmagvalid_harness.py`
- Test: `testlab/workers/solver/python/test_fullmagvalid_harness.py`

**Interfaces:**
- Produces:
  - `observables["m_norm_final"]` whenever `mx_final`, `my_final`, `mz_final` are known.
  - `_extract_final_m_stats(res, stage_out_dir)` computing active-cell average from `res.final_magnetization` or latest `.zarr` magnetization frame, populating `mx_final/my_final/mz_final/m_norm_final` when missing from `final_step`.
  - Artifact `final_m_summary.json` written to `out_dir`.

- [ ] **Step 1:** Add failing Python unit tests in `testlab/workers/solver/python/test_fullmagvalid_harness.py` covering `m_norm_final` emission, diagnostic readout from `res.final_magnetization` and the last native Zarr frame, and the absence of canonical components when solver weights are unavailable.
- [ ] **Step 2:** Run `python3 -m unittest testlab/workers/solver/python/test_fullmagvalid_harness.py` and verify failure.
- [ ] **Step 3:** Implement extraction helper and wire into `execute_captured_study` in `fullmagvalid_harness.py`.
- [ ] **Step 4:** Run Python unittest suite and verify PASS.
- [ ] **Step 5:** Commit Task 3.

---

### Task 4: Orchestration & API — Oracle Reference Endpoint, Recalibration Eligibility, Standalone Cache Parity & Campaign Guard

**Files:**
- Modify: `testlab/portal/orchestration/src/store.ts`
- Modify: `testlab/portal/api/src/server.ts`
- Test: `testlab/portal/orchestration/test/fullmagvalid-v3.test.ts`
- Test: `testlab/portal/api/test/fullmagvalid-v3-api.test.ts`

**Interfaces:**
- Consumes: `hasOracleParityAssertions`, `OracleReferenceResponse` from Task 1; `ovf_summary.json` from Task 2.
- Produces:
  - `store.getScenarioOracleReference(scenarioId: string, versionId?: string | null): OracleReferenceResponse`
  - `GET /api/studies/:scenarioId/oracle-reference?version_id=<optional>`
  - Oracle eligibility (`solver_engine === "mumax3" && execution_status === "completed" && fidelity_status !== "diverged"` + `solver.completed` passed) for `oracle_result_cache`, `findParityBaselineMetricInternal`, and `reevaluatePendingParityForCampaignsInternal`, skipping empty `{}` stale cache entries.
  - Exact baseline-field lookup in `findParityBaselineMetricInternal` and standalone parity from a cache entry with the required observation and verified artifact bytes.
  - Fail-closed `createComparisonCampaign` guard for `parity.close (oracle_mumax3)`.

- [ ] **Step 1:** Add failing orchestration & API tests for all 5 behaviors (including Review Focus items #4 & #5).
- [ ] **Step 2:** Run orchestration & API tests and verify failure.
- [ ] **Step 3:** Implement `store.ts` & `server.ts` changes cleanly.
- [ ] **Step 4:** Run `@testlab/orchestration` and `@testlab/api` test suites and verify PASS.
- [ ] **Step 5:** Commit Task 4.

---

### Task 5: Web UI — Criterion Source Switcher, Presets, MuMax3 Calibration Card & Campaign Enforcement

**Files:**
- Modify: `testlab/portal/web/src/api/client.ts`
- Modify: `testlab/portal/web/src/model/studyDefinitionDraft.ts`
- Modify: `testlab/portal/web/src/model/v3Helpers.ts`
- Modify: `testlab/portal/web/src/components/StudyDefinitionTab.tsx`
- Modify: `testlab/portal/web/src/components/StudyWizard.tsx`
- Modify: `testlab/portal/web/src/components/StudyVariantsCampaignTab.tsx`
- Test: `testlab/portal/web/test/studyDefinitionDraft.test.ts` (or existing web tests) & `testlab/portal/web/test/v3Helpers.test.ts`

**Interfaces:**
- Consumes: `testlabApi.getScenarioOracleReference(scenarioId, versionId?)`, `hasOracleParityAssertions`, `NumericCloseAssertion.reference` provenance fields.
- Produces:
  - `EditableAssertionRow` supporting `parity.close` creation, mode switching (`numeric.close` ↔ `parity.close`), `baselineField` editing, deletion, and OVF provenance fields (`oracleRunId`, `oracleArtifactPath`, `oracleArtifactSha256`).
  - Helper functions for preset insertion (`m.average()`, energies with DMI awareness and `atol=1e-24, rtol=1e-2`) and calibration selection merge (update/add checked observables, preserve unrelated custom rows & custom tolerances).
  - Calibration card in `StudyDefinitionTab` with live status, run/re-run MuMax3 trigger, script-version matching, masked-geometry notice, observable checkboxes (default: `mx/my/mz_final` + non-zero energies; zero energies unchecked), and two bulk actions ("Ustaw jako wzorzec MuMax3" / "Zamroź jako stałe").
  - Automatic enabling + lock notice for MuMax3 Oracle in `StudyVariantsCampaignTab` and `StudyWizard` Step 3 when `parity.close (oracle_mumax3)` assertions exist.

- [ ] **Step 1:** Add failing unit tests for `studyDefinitionDraft` & `v3Helpers` (mode switch `numeric.close ↔ parity.close`, preset generation with DMI & `atol=1e-24`, calibration merge preserving custom rows/tolerances, verified observable provenance round-trip).
- [ ] **Step 2:** Run `npm test -w @testlab/web` and verify failure.
- [ ] **Step 3:** Implement client method, draft model helpers, and UI components cleanly.
- [ ] **Step 4:** Run `npm run build && npm test && npm run typecheck` across all 10 workspaces and verify PASS.
- [ ] **Step 5:** Commit Task 5.

---

### Task 6: Final Integration Verification, PR, CI, Merge, Worktree Cleanup & Orion `runner-solver` Rebuild

- [ ] **Step 1:** Run full `npm run build && npm test && npm run typecheck` + Python `unittest` (`test_fullmagvalid_harness.py`) + live OVF parse check.
- [ ] **Step 2:** Push branch `antigravity/fullmagvalid-mumax3-oracle-ref`, open PR to `master`, monitor CI to 100% green, merge PR, fast-forward main checkout `master`, close & remove worktree + branch cleanly.
- [ ] **Step 3:** Rebuild Orion `fullmagvalid-remote-runner` `runner-solver` container from updated `master` (so the live GPU worker gets the new OVF 2.0 parser, safe epilogue, and updated `fullmagvalid_harness.py`) and verify `restarts=0` + healthy worker registration.
