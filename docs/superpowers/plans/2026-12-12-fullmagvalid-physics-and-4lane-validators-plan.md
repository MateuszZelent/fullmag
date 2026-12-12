# FullMagValid v4 — Rygor Naukowy 4 Torów, Importer AST `.mx3` i Walidatory Fizyczne (`field3d.close`) — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Wdrożyć pełny rygor naukowy FullMagValid v4 dla wszystkich 4 torów solvera (`FDM CPU`, `FDM GPU`, `FEM CPU`, `FEM GPU` × `FP32`/`FP64`): mostek natywnego importera AST `.mx3`, bramkę fail-closed `blocked_by_fidelity`, atestację `FemGpuExecutionReceipt.v1` i wieloetapowej proweniencji, sprzężone skalowanie Airboxa $R_{\text{air}}(s_k)$, obsługę wszystkich 13 rodzin `StudyIR`, lokalny na workerze komparator pól 3D `OVF 2.0 ↔ Zarr` (`field3d.close`), 7 pierwszoklasowych silników asercji fizycznych oraz kanoniczne pakiety badań `Release Gate v1` w Git.

**Architecture:** Translacja `.mx3 → Fullmag` zostaje przełączona z regexowego analizatora TypeScript na czysty, oparty na drzewie AST pakiet `packages/fullmag-py/src/fullmag/importers/mx3/` wywoływany lokalnie lub przez szybki pas `provision_jobs(lane = 'fast_rpc')`, a każda nieobsłużona konstrukcja fizyczna blokuje kwalifikację przez `fidelity_status = "blocked_by_fidelity"`. Surowe katalogi etapów `.zarr` pozostają na dysku `ext4` workera GPU (`TESTLAB_SCRATCH_DIR`), gdzie `fullmagvalid_harness.py` i `fullmagvalid_field3d.py` wykonują wszystkie 13 rodzin `StudyIR` (`until = 0.0`), weryfikują pokwitowania rezydencji GPU oraz liczą redukcję przestrzenną 3D `OVF 2.0 ↔ Zarr` z użyciem `MeshIR` z `_fullmag_core.extract_fem_mesh_ir_json`, wysyłając do Huba wyłącznie certyfikowane metryki JSON i przekroje diagnostyczne (`< 500 KiB`).

**Tech Stack:** TypeScript 5.8 (`@testlab/contracts`, `@testlab/verification`, `@testlab/orchestration`, `@testlab/worker-solver`, `node:test`, `node:sqlite`), Python 3.12 (`packages/fullmag-py`, `numpy`, `scipy`, `zarr`, `pytest` / `unittest`), PyO3 / Rust (`_fullmag_core.run_problem_json`, `_fullmag_core.extract_fem_mesh_ir_json`, `FemGpuExecutionReceipt`).

**Spec:** `docs/superpowers/specs/2026-12-12-fullmagvalid-v4-production-and-stage-recorder-design.md` (Sekcje §5.1–5.5 oraz §6.3; współdzieli migrację SQLite `012` i `artifacts-stream` z `docs/superpowers/plans/2026-12-12-fullmagvalid-hub-infra-and-ops-plan.md`).

## Global Constraints

- **Node & Test Runtime:** Node.js `>=22.13.0`; pakiety `testlab/` budowane i testowane przez `npm test -w <workspace>` (`tsc` + `node --test`); testy Pythona uruchamiane przez `pytest` / `python3 -m unittest` z `PYTHONPATH=packages/fullmag-py/src:testlab/workers/solver/python`.
- **Izolacja worktree i zakaz in-tree `target/` (`AGENTS.md`):** Praca wyłącznie w zarejestrowanym worktree (`fullmag_storage.py register`); jakiekolwiek przebudowy natywnego Rusta/PyO3 wyłącznie w grupie Docker Compose checkoutu (`just docker-dev`) lub przez `fullmag_storage.py run -- cargo ...` — nigdy surowym `cargo build` zapisującym do `<repo-root>/target`.
- **Zero cichego fallbacku GPU → CPU:** Wymuszone `fdm_gpu` oraz `fem_gpu` (`execution_mode = "device_resident"`) nie mogą przejść z fallbackiem CPU ani niezamówionym `hybrid_cpu_poisson` (`FEM_GPU_HYBRID_FALLBACK_FORBIDDEN`).
- **Zero zalewu chunków `.zarr` po sieci:** Katalogi etapów `.zarr` zapisywane są wyłącznie w `TESTLAB_SCRATCH_DIR` poza `ctx.outputDir`; artefakty wynikowe `field3d.close` wysyłane do Huba zajmują `< 500 KiB`, a opcjonalne archiwum pola końcowego `.tar.zst` płynie wyłącznie strumieniowo przez `PUT /api/workers/attempts/:id/artifacts-stream` (`< 4 MiB` RAM).
- **Zero auto-kwalifikacji zaślepek katalogowych:** `syncDeclarativeCatalog` musi zakończyć się błędem fail-closed przy braku fizycznego katalogu scenariusza, pliku wejściowego lub `sha256` artefaktu referencyjnego.
- **Budżet SQLite Huba:** Operacje weryfikacji i zapisu metryk w `DatabaseSync` muszą mieścić się w budżecie `< 15 ms` na transakcję i nie mogą zapisywać wielomegabajtowych `series_json` w kolumnach `TEXT` tabeli `oracle_result_cache`.
- **Język i ścieżki:** Narracja dokumentacji i komunikaty UI po polsku; identyfikatory w kodzie, typy, nazwy testów i komunikaty commitów po angielsku; wyłącznie ścieżki względne względem korzenia repozytorium.

## Review Focus

1. **Wieloregionowy `.mx3` z niejednorodnym $M_s$ ($M_{s,1} \neq M_{s,2}$) porównywany po `mx_final` z `m.Average()` wyroczni MuMax3:** `m.Average()` w MuMax3 liczy średnią objętościową po aktywnych komórkach, podczas gdy `StepStats` Fullmaga zwraca średnią ważoną momentem $M_s dV$ — mostek i harness muszą jawnie wystawiać `*_volume_weighted` oraz `*_moment_weighted` i blokować niejednoznaczny alias `mx_final` kodem `HETEROGENEOUS_MS_AVERAGING_AMBIGUITY` *(przypięte do Task 2 `test_valid_bridge_flags_heterogeneous_ms` oraz Task 6 `test_heterogeneous_ms_emits_both_averages_and_blocks_ambiguous_alias`)*.
2. **Przesunięty początek układu współrzędnych `OVF 2.0` (`[0, L]` vs wycentrowane `[-L/2, L/2]` w Fullmagu) oraz niewycięty Airbox FEM (`element_markers == 0`) w `field3d.close`:** brak wyrównania afinicznego pudełka $\Omega_{\text{mag}}$ lub włączenie elementów powietrza ($M_s = 0$) do całki $L^2$ daje fałszywy błąd $O(1)$ dla identycznego stanu magnetyzacji *(przypięte do Task 7 `parses world bounds xmin..zmax and base coordinates` oraz Task 8 `test_affine_world_alignment_and_airbox_excision`)*.
3. **Bieg wieloetapowy (`Stage 1` relaksacja → `Stage 2` dynamika), w którym `Stage 1` spadł do `hybrid_cpu_poisson`, a `Stage 2` wykonał się jako `device_resident` na `fem_gpu`:** walidacja czytająca wyłącznie ostatni etap przepuściłaby nieczysty przebieg — atestacja musi sprawdzić każdy element `stages_provenance[1..N]` i odrzucić próbę z `FEM_GPU_HYBRID_FALLBACK_FORBIDDEN` *(przypięte do Task 3 `test_multistage_provenance_rejects_stage1_hybrid_cpu_poisson`)*.
4. **Plateau błędu dalekiego pola lub podłoga szumu maszynowego `FP64` ($< 10^{-14}$) podczas sweepu zbieżności `nx`:** stały promień Airboxa załamuje nachylenie $p_{\text{obs}} \to 0$ na gęstych siatkach FEM, a osiągnięcie zera maszynowego na najgęstszej siatce zaniża regresję log-log — generator musi skalować $R_{\text{air}}(s_k) = R_{\text{air},0} s_k^\beta$, a `evaluateConvergenceOrder` filtrować `noiseFloor` i weryfikować monotoniczne malenie ogona *(przypięte do Task 4 `scales FEM airbox radius with beta 1/2 for robin and 2/3 for dirichlet` oraz Task 9 `enforces min_order_p, R2 >= 0.98, and noise-floor tail handling`)*.
5. **Skrypt `.mx3` z wyłączoną wymianą (`Aex = 0`) lub bez przypisania `alpha` przed `Run()` oraz tryb offline `static_analyzer`:** żaden translator nie może fabrykować Permalloyu ($A_{\text{ex}} = 13\ \text{pJ/m}$) ani tłumienia $\alpha = 0.02$ (w MuMax3 domyślne $\alpha = 0.0$), a wynik z trybu offline `static_analyzer` musi nieść `STATIC_FALLBACK_UNVERIFIED` (`severity: "unsupported"`), uniemożliwiając kwalifikację *(przypięte do Task 2 `test_zero_aex_and_default_zero_alpha_without_permalloy_fabrication` oraz Task 5 `blocks physics_verdict and sets fidelity_status=blocked_by_fidelity when version has unsupported diagnostics or STATIC_FALLBACK_UNVERIFIED`)*.

---

## Mapa Struktury Plików (File Structure)

- **Kontrakty i walidacja schematów (`testlab/contracts/`):**
  - Modify: `testlab/contracts/src/types.ts` — rozszerzenie `FidelityStatusKind` o `"blocked_by_fidelity"`, typy `FemGpuExecutionReceiptV1`, `FdmGpuExecutionReceiptV2`, `StageProvenanceRecord`, `Mx3ValidBridgeOutput`, `ToleranceProfileId` oraz 7 typów asercji fizycznych v4.
  - Modify: `testlab/contracts/src/validation.ts` — walidatory manifestu `scenario.yaml` dla nowych asercji (`series.close`, `field3d.close`, `convergence.order`, `spectrum.peaks`, `hysteresis.metrics`, `stochastic.ensemble`, `perf.regression`).
  - Create: `testlab/contracts/test/physics-v4-contracts.test.ts` — testy schematów i serializacji kontraktów fizycznych v4.
- **Mostek AST `.mx3` i generator wariantów (`packages/fullmag-py/` + `testlab/portal/orchestration/` + `testlab/adapters/fullmag-provisioner/`):**
  - Create: `packages/fullmag-py/src/fullmag/importers/mx3/valid_bridge.py` — bezstanowy moduł CLI (`stdin` `.mx3` → `stdout` `Mx3ValidBridgeOutput` JSON) oparty na `translate_mx3`.
  - Create: `packages/fullmag-py/tests/test_mx3_valid_bridge.py` — testy semantyki fizycznej mostka ($\alpha=0$, $A_{\text{ex}}=0$, $\gamma_{\text{MuMax3}}$, $l_{\text{ex}}/\delta_w$, niejednorodne $M_s$, CSG `SetGeom`).
  - Modify: `testlab/adapters/fullmag-provisioner/server.mjs` — obsługa `rpc_kind === "translate_mx3"` na pasie `provision_jobs(lane = 'fast_rpc')`.
  - Modify: `testlab/portal/orchestration/src/study-codegen.ts` — klient mostka AST / `fast_rpc`, poprawa stałych fallbacku `static_analyzer`, legalność `fdm_multilayer`, emisja `relaxation` oraz sprzężone skalowanie Airboxa $R_{\text{air}}(s_k) = R_{\text{air},0}s_k^\beta$.
  - Modify: `testlab/portal/api/src/server.ts` — przełączenie `POST /api/studies/translate-mx3` na asynchroniczny mostek AST z fallbackiem oznaczonym `STATIC_FALLBACK_UNVERIFIED`.
  - Create: `testlab/portal/orchestration/test/mx3-bridge-translation.test.ts` oraz `testlab/portal/orchestration/test/variant-airbox-multilayer.test.ts`.
- **Harness Pythona, 13 rodzin `StudyIR`, izolacja Zarr i komparator 3D (`testlab/workers/solver/`):**
  - Modify: `testlab/workers/solver/python/fullmagvalid_harness.py` — atestacja `FemGpuExecutionReceipt.v1` / `FdmGpuExecutionReceipt.v2`, tablica `stages_provenance[1..N]`, wykonanie 13 rodzin `StudyIR` (`until = 0.0`), ekstrakcja `e_dmi`/`e_rotated_dmi`, parametryczne `energy_conservation_spec`, eksport `fem_mesh_ir.json` i podwójne uśrednianie `M_s`.
  - Create: `testlab/workers/solver/python/fullmagvalid_field3d.py` — lokalny komparator przestrzenny 3D `OVF 2.0 ↔ Zarr` (`Worker-Side Spatial Reduction`).
  - Modify: `testlab/workers/solver/src/ovf-parser.ts`, `testlab/workers/solver/src/mumax3-oracle.ts`, `testlab/workers/solver/src/index.ts` — pełna ramka `xmin..zmax` w OVF, prawdziwe `oracle_version` + `gpu_arch`, przekierowanie `.zarr` do `TESTLAB_SCRATCH_DIR` i wywołanie `fullmagvalid_field3d.py`.
  - Create/Modify: `testlab/workers/solver/python/test_fullmagvalid_harness.py`, `testlab/workers/solver/python/test_study_families_and_observables.py`, `testlab/workers/solver/python/test_fullmagvalid_field3d.py`, `testlab/workers/solver/test/ovf-world-bounds-and-zarr-isolation.test.ts`.
- **Silniki 7 asercji fizycznych, bramka `blocked_by_fidelity` i katalog `Release Gate v1` (`testlab/portal/verification/`, `testlab/portal/orchestration/`, `testlab/adapters/fullmag-scenarios/`, `testlab/catalog/`):**
  - Modify: `testlab/portal/verification/src/index.ts`, `testlab/portal/verification/src/convergence.ts`, `testlab/portal/verification/src/anisenergy.ts` + Create: `testlab/portal/verification/src/physics-validators.ts` — pełna obsługa `norm`, profili tolerancji i 7 pierwszoklasowych asercji fizycznych.
  - Modify: `testlab/portal/orchestration/src/store.ts`, `testlab/portal/orchestration/src/impact.ts` — bramka `blocked_by_fidelity` (+ `exploratory_fidelity_waiver`), integracja 7 asercji w certyfikacji i reewaluacji parytetu, pełna walidacja `lookupOracleCache` na dysku, zawężone `watch_paths` i blokada zaślepek w `syncDeclarativeCatalog`.
  - Create/Modify: `testlab/catalog/repo-suites.json` oraz pakiety `testlab/adapters/fullmag-scenarios/{mx3-demagcube,demag-sphere-analytic,mumag-sp4}/**`.
  - Create: `testlab/portal/verification/test/four-lane-receipts.test.ts`, `testlab/portal/verification/test/physics-validators-v4.test.ts`, `testlab/portal/orchestration/test/fidelity-gate-and-oracle-cache.test.ts`, `testlab/portal/orchestration/test/catalog-release-gate-physics.test.ts`.

---

### Task 1: Kontrakty v4 Fizyki, 4 Torów, Pokwitowań GPU i 7 Asercji w `@testlab/contracts`

**Files:**
- Modify: `testlab/contracts/src/types.ts:95-190, 1440-1690`
- Modify: `testlab/contracts/src/validation.ts:375-470`
- Create: `testlab/contracts/test/physics-v4-contracts.test.ts`

**Interfaces:**
- Consumes: istniejące `ScenarioManifestV1`, `NumericCloseAssertion`, `ParityCloseAssertion`, `SolverExecutionSpec`, `ImporterDiagnosticItem` z `testlab/contracts/src/types.ts`.
- Produces:
  - `FidelityStatusKind = "verified" | "warning" | "diverged" | "blocked_by_fidelity" | "not_applicable"`
  - `RelaxationAlgorithmKind = "llg_overdamped" | "projected_gradient_bb" | "nonlinear_cg" | "tangent_plane_implicit"`
  - `ToleranceProfileId = "same_disc_fp64_cpu_gpu" | "fdm_fp64_vs_fp32" | "fdm_vs_mumax3_fp32" | "fdm_vs_fem_converged"`
  - `FemGpuExecutionReceiptV1`, `FdmGpuExecutionReceiptV2`, `StageProvenanceRecord`, `Mx3ValidBridgeOutput`
  - `Field3dInvarianceKind = "none" | "collective_shift" | "discrete_group" | "zero_mean_gauge" | "u1_complex_phase"`
  - Unii `ScenarioAssertion` rozszerzonej o `SeriesCloseAssertion`, `Field3dCloseAssertion`, `ConvergenceOrderAssertion`, `SpectrumPeaksAssertion`, `HysteresisMetricsAssertion`, `StochasticEnsembleAssertion`, `PerfRegressionAssertion`.

- [ ] **Step 1: Write the failing test**

```typescript
// testlab/contracts/test/physics-v4-contracts.test.ts
import assert from "node:assert/strict";
import test from "node:test";
import { parseScenarioManifestYaml, type FidelityStatusKind } from "../src/index.js";

test("validates all 7 v4 physics assertion kinds and blocked_by_fidelity status", () => {
  const status: FidelityStatusKind = "blocked_by_fidelity";
  assert.equal(status, "blocked_by_fidelity");

  const yaml = `
schema_version: testlab/scenario-v1
scenario_id: sp4-v4-contract-check
title: SP4 4-Lane Contract Check
mode: solver
entrypoint: scenario.py
assertions:
  - assertion_id: m_norm_l2
    kind: numeric.close
    norm: l2
    tolerance_profile: same_disc_fp64_cpu_gpu
    actual: { artifact: observables.json, field: m_final_vec }
    expected_value: [0.0, 0.0, 1.0]
    unit: "1"
    atol: 1.0e-11
  - assertion_id: mx_trajectory
    kind: series.close
    metric: mx
    unit: "1"
    baseline_source: oracle_mumax3
    max_rel_l2: 0.015
    max_linf: 0.05
    max_lag_s: 1.5e-11
    max_switch_time_err_s: 2.0e-11
  - assertion_id: s_state_field3d
    kind: field3d.close
    quantity: m
    baseline_source: oracle_mumax3
    invariance: collective_shift
    max_rel_l2_global: 0.02
    max_rel_l2_interior: 0.008
    max_linf_interior: 0.03
    max_core_shift_nm: 1.5
  - assertion_id: spatial_order
    kind: convergence.order
    metric: l2_error
    min_order_p: 1.8
    min_r2: 0.98
    require_monotonic_tail: true
  - assertion_id: fmr_kittel
    kind: spectrum.peaks
    artifact: spectrum.json
    max_freq_err_ghz: 0.05
    max_fwhm_rel_err: 0.08
  - assertion_id: loop_coercivity
    kind: hysteresis.metrics
    artifact: hysteresis.json
    hc_expected_t: 0.045
    hc_atol_t: 0.002
    mr_expected: 0.92
    mr_atol: 0.02
  - assertion_id: thermal_boltzmann
    kind: stochastic.ensemble
    artifact: ensemble_summary.json
    confidence_level: 0.99
    max_ks_stat: 0.06
  - assertion_id: step_throughput
    kind: perf.regression
    ms_per_step_max_ratio: 1.20
    vram_max_ratio: 1.20
`;
  const manifest = parseScenarioManifestYaml(yaml);
  assert.equal(manifest.assertions.length, 8);
  assert.equal(manifest.assertions[2]?.kind, "field3d.close");
  assert.equal(manifest.assertions[3]?.kind, "convergence.order");
});
```

- [ ] **Step 2: Run test to verify it fails**

Run: `npm test -w @testlab/contracts`
Expected: FAIL z błędem kompilacji TS (`Type '"blocked_by_fidelity"' is not assignable to type 'FidelityStatusKind'`) oraz odrzuceniem nieznanych `assertion.kind` w `validation.ts`.

- [ ] **Step 3: Implement v4 physics types and YAML validators in `testlab/contracts/src/types.ts` and `testlab/contracts/src/validation.ts`**

Dodaj w `testlab/contracts/src/types.ts` zamrożone interfejsy ze Spec §5.1–5.5:
- `FemGpuExecutionReceiptV1` z polami dokładnymi z `crates/fullmag-runner/src/types.rs:4548-4573`: `execution_class: "device_resident" | "gpu_operator_host_solver" | "hybrid_cpu_poisson" | "cpu"`, `resolved_host_operator_mask: number`, `executed_host_operator_mask: number`, `fallback_count: number`, `hot_loop_compute_h2d_bytes: number`, `hot_loop_compute_d2h_bytes: number`, `accounting_valid: boolean`.
- `FdmGpuExecutionReceiptV2` z `precision_contract: "full_double.v1" | "single_storage_fp64_reduction.v1"`.
- `StageProvenanceRecord` (`stage_index: number`, `stage_id: string`, `study_kind: string`, `discretization: SolverDiscretization`, `device: SolverDevice`, `precision: SolverPrecision`, `execution_mode?: string | null`, `fem_demag?: FemDemagFormulation | null`, `integrator?: string | null`, `relaxation?: RelaxationAlgorithmKind | null`, `fallback_occurred: boolean`, `gpu_uuid?: string | null`, `fem_gpu_receipt?: FemGpuExecutionReceiptV1 | null`, `fdm_gpu_receipt?: FdmGpuExecutionReceiptV2 | null`).
- `Mx3ValidBridgeOutput` zgodny ze Spec §5.1 (`canonical_python_script`, `extracted_expects`, `fidelity_diagnostics`, `geometry_summary`, `characteristic_lengths_nm: { l_ex_nm: number | null; delta_w_nm: number | null }`, `heterogeneous_ms: boolean`, `translator_source: "fullmag_importer" | "static_analyzer"`).
- Rozszerz `expected_value` w `NumericCloseAssertion` o `number | readonly number[]`, dodaj `tolerance_profile?: ToleranceProfileId`, `apply_on_sweep?: "all" | "finest_only"`, oraz walidację wszystkich 7 nowych wariantów `ScenarioAssertion` w `testlab/contracts/src/validation.ts` (odrzucając ujemne tolerancje, `min_r2` spoza `(0, 1]` i nieznane `Field3dInvarianceKind`).

- [ ] **Step 4: Run test to verify it passes**

Run: `npm test -w @testlab/contracts`
Expected: PASS (wszystkie dotychczasowe testy kontraktów + `physics-v4-contracts.test.ts` zielone).

- [ ] **Step 5: Commit**

```bash
git add testlab/contracts/src/types.ts testlab/contracts/src/validation.ts testlab/contracts/test/physics-v4-contracts.test.ts
git commit -m "feat(testlab-contracts): add v4 4-lane GPU receipts and 7 physics assertion schemas"
```

---

### Task 2: Mostek CLI Natywnego Importera AST `.mx3` (`valid_bridge.py`), Integracja `fast_rpc` i Naprawa Stałych Fizycznych Fallbacku

**Files:**
- Create: `packages/fullmag-py/src/fullmag/importers/mx3/valid_bridge.py`
- Create: `packages/fullmag-py/tests/test_mx3_valid_bridge.py`
- Modify: `testlab/adapters/fullmag-provisioner/server.mjs` (handler `rpc_kind === "translate_mx3"` na pasie `fast_rpc`)
- Modify: `testlab/portal/orchestration/src/study-codegen.ts:1303-1985`
- Modify: `testlab/portal/api/src/server.ts:1520-1533`
- Create: `testlab/portal/orchestration/test/mx3-bridge-translation.test.ts`

**Interfaces:**
- Consumes: `translate_mx3`, `parse_mx3`, `interpret_mx3` z `packages/fullmag-py/src/fullmag/importers/mx3/__init__.py:20-50`; `Mx3ValidBridgeOutput` z Task 1; kolejkę `provision_jobs(lane = 'fast_rpc')` i helper `dispatchFastRpcToProvisioner` ze Spec §2.1, §6.1 oraz `docs/superpowers/plans/2026-12-12-fullmagvalid-hub-infra-and-ops-plan.md` (Task 2).
- Produces:
  - CLI `python3 -m fullmag.importers.mx3.valid_bridge [--study-name <slug>]` (wejście `stdin` UTF-8 `.mx3`, wyjście `stdout` JSON `Mx3ValidBridgeOutput`)
  - Funkcję Pythona `build_valid_bridge_payload(mx3_source: str, *, study_name: str = "mx3_import") -> dict[str, Any]`
  - Funkcję TS `translateMx3WithAstBridge(mx3Source: string, opts: { studyName?: string; dispatchFastRpc?: (payload: { rpc_kind: "translate_mx3"; mx3_source: string; study_name?: string }) => Promise<Mx3ValidBridgeOutput | null> }): Promise<Mx3ValidBridgeOutput>` w `testlab/portal/orchestration/src/study-codegen.ts`.

- [ ] **Step 1: Write the failing Python and TypeScript tests (including Review Focus #1 and #5)**

```python
# packages/fullmag-py/tests/test_mx3_valid_bridge.py
import json
import subprocess
import sys

def test_zero_aex_and_default_zero_alpha_without_permalloy_fabrication():
    mx3 = """
    SetGridsize(16, 16, 16)
    SetCellsize(5e-9, 5e-9, 5e-9)
    Msat = 800e3
    Aex = 0
    m = Uniform(1, 0.1, 0)
    Run(5e-11)
    """
    proc = subprocess.run(
        [sys.executable, "-m", "fullmag.importers.mx3.valid_bridge", "--study-name", "demagcube"],
        input=mx3,
        text=True,
        capture_output=True,
        check=True,
    )
    payload = json.loads(proc.stdout)
    assert payload["translator_source"] == "fullmag_importer"
    script = payload["canonical_python_script"]
    assert "disable_exchange" in script
    assert "13e-12" not in script and "1.3e-11" not in script
    assert "alpha=0.0" in script or "alpha = 0.0" in script
    assert "1.7595e11" in script
    assert payload["heterogeneous_ms"] is False

def test_valid_bridge_flags_heterogeneous_ms_and_characteristic_lengths():
    mx3 = """
    SetGridsize(32, 16, 2)
    SetCellsize(2e-9, 2e-9, 2e-9)
    SetGeom(Cylinder(60e-9, 4e-9))
    DefRegion(1, Layer(0))
    DefRegion(2, Layer(1))
    Msat.SetRegion(1, 800e3)
    Msat.SetRegion(2, 1100e3)
    Aex.SetRegion(1, 13e-12)
    Aex.SetRegion(2, 16e-12)
    Ku1.SetRegion(1, 5e5)
    anisU = vector(0, 0, 1)
    Relax()
    """
    proc = subprocess.run(
        [sys.executable, "-m", "fullmag.importers.mx3.valid_bridge"],
        input=mx3,
        text=True,
        capture_output=True,
        check=True,
    )
    payload = json.loads(proc.stdout)
    assert payload["heterogeneous_ms"] is True
    assert payload["characteristic_lengths_nm"]["l_ex_nm"] is not None
    assert 4.0 < payload["characteristic_lengths_nm"]["l_ex_nm"] < 6.0
    assert payload["characteristic_lengths_nm"]["delta_w_nm"] is not None
    assert "Cylinder" in payload["canonical_python_script"]
```

Dodaj równolegle w `testlab/portal/orchestration/test/mx3-bridge-translation.test.ts` test potwierdzający, że gdy ani lokalny `python3`, ani `dispatchFastRpc` nie są dostępne, fallback `analyzeMx3Source` (`translator_source === "static_analyzer"`) ustawia `alpha = 0.0`, wywołuje `study.disable_exchange()` dla `Aex = 0`, emituje `gamma=1.7595e11 * 4e-7 * math.pi` dla każdego skryptu `.mx3` (nie tylko `anisenergy`!) i dołącza diagnostykę `{ code: "STATIC_FALLBACK_UNVERIFIED", severity: "unsupported" }`, a dla niejednorodnego $M_s$ z mostka generuje asercje na `mx_volume_weighted`, `my_volume_weighted`, `mz_volume_weighted` zamiast `mx_final`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `PYTHONPATH=packages/fullmag-py/src python3 -m pytest packages/fullmag-py/tests/test_mx3_valid_bridge.py -v` oraz `npm test -w @testlab/orchestration`
Expected: FAIL (`No module named fullmag.importers.mx3.valid_bridge` oraz brak `translateMx3WithAstBridge`).

- [ ] **Step 3: Implement `valid_bridge.py`, `fast_rpc` handler, and `translateMx3WithAstBridge`**

- W `packages/fullmag-py/src/fullmag/importers/mx3/valid_bridge.py` zaimplementuj `build_valid_bridge_payload(mx3_source: str, *, study_name: str = "mx3_import") -> dict[str, Any]` wywołującą `parse_mx3` → `interpret_mx3` → `emit_fullmag_script`. Ze stanu `Mx3ModelState` wylicz:
  - $l_{\text{ex}} = \min_{r:\, M_{s,r} > 0,\, A_{\text{ex},r} > 0} \sqrt{\frac{2 A_{\text{ex},r}}{\mu_0 M_{s,r}^2}}$ oraz $\delta_w = \min_{r:\, |K_{u1,r}| > 0,\, A_{\text{ex},r} > 0} \sqrt{\frac{A_{\text{ex},r}}{|K_{u1,r}|}}$ w nanometrach (`1e9`),
  - `heterogeneous_ms = len({round(ms, 6) for ms in active_region_ms_values if ms > 0}) > 1`,
  - `fidelity_diagnostics`: mapowanie `result.unsupported`, `result.blockers` i `result.unknown_symbols` na `severity: "unsupported"`, a `result.warnings` na `severity: "approximated"`,
  - `extracted_expects`: parsowanie wywołań ` Expect("label", expr, expected, tol)` z AST.
- W `testlab/adapters/fullmag-provisioner/server.mjs` dodaj w gałęzi `fast_rpc` uruchomienie `execFile("python3", ["-B", "-m", "fullmag.importers.mx3.valid_bridge", "--study-name", studyName], { env: { ...process.env, PYTHONPATH: path.join(mainRepoRoot, "packages/fullmag-py/src") }, timeout: 12_000, maxBuffer: 4 * 1024 * 1024 })` z przekazaniem `mx3_source` na `stdin`.
- W `testlab/portal/orchestration/src/study-codegen.ts` dodaj `translateMx3WithAstBridge` (próbującą najpierw lokalnego `python3 -m fullmag.importers.mx3.valid_bridge`, następnie `dispatchFastRpc`, a na końcu poprawionego `analyzeMx3Source` z `initialAlpha = 0.0`, brakiem fabrykacji `Aex = 13e-12`, bezwarunkowym `gamma = 1.7595e11 * 4e-7 * math.pi`, domyślnym `rk45` oraz diagnostyką `STATIC_FALLBACK_UNVERIFIED`) i podepnij ją w `testlab/portal/api/src/server.ts:1520-1533`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `PYTHONPATH=packages/fullmag-py/src python3 -m pytest packages/fullmag-py/tests/test_mx3_valid_bridge.py -v && npm test -w @testlab/orchestration`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add packages/fullmag-py/src/fullmag/importers/mx3/valid_bridge.py packages/fullmag-py/tests/test_mx3_valid_bridge.py testlab/adapters/fullmag-provisioner/server.mjs testlab/portal/orchestration/src/study-codegen.ts testlab/portal/api/src/server.ts testlab/portal/orchestration/test/mx3-bridge-translation.test.ts
git commit -m "feat(testlab-mx3): integrate native AST mx3 valid_bridge and fix fallback constants"
```

---

### Task 3: Weryfikacja `FemGpuExecutionReceipt.v1`, `FdmGpuExecutionReceipt.v2` oraz Wieloetapowej Proweniencji `stages_provenance[1..N]`

**Files:**
- Modify: `testlab/workers/solver/python/fullmagvalid_harness.py:495-595, 1364-1662`
- Modify: `testlab/workers/solver/python/test_fullmagvalid_harness.py`
- Modify: `testlab/portal/verification/src/convergence.ts:582-699`
- Create: `testlab/portal/verification/test/four-lane-receipts.test.ts`

**Interfaces:**
- Consumes: `FemGpuExecutionReceiptV1`, `FdmGpuExecutionReceiptV2`, `StageProvenanceRecord` z Task 1; kolumny `run_attempts.stages_provenance_json` oraz `run_attempts.fem_gpu_receipt_json` z migracji `012` (Spec §6.1).
- Produces:
  - `_validate_stage_gpu_receipts(metadata: Mapping[str, Any], *, backend: str, device: str, precision: str, requested_mode: str | None) -> tuple[dict[str, Any] | None, dict[str, Any] | None, list[dict[str, Any]]]` w `fullmagvalid_harness.py`
  - Pole `stages_provenance: list[StageProvenanceRecord]` oraz `fem_gpu_receipt: FemGpuExecutionReceiptV1 | None` w `execution_manifest.json`
  - Rozszerzone `evaluateThreePartVerdict` w `testlab/portal/verification/src/convergence.ts` sprawdzające wszystkie etapy `stages_provenance[1..N]`, `integrator`, `relaxation`, `execution_mode` oraz `FEM_GPU_HYBRID_FALLBACK_FORBIDDEN`.

- [ ] **Step 1: Write the failing Python and TypeScript tests (including Review Focus #3)**

```python
# W testlab/workers/solver/python/test_fullmagvalid_harness.py
def test_multistage_provenance_rejects_stage1_hybrid_cpu_poisson():
    stage1_meta = make_fem_gpu_metadata(
        execution_class="hybrid_cpu_poisson",
        executed_host_operator_mask=4,
        fallback_count=1,
        hot_loop_compute_h2d_bytes=8192,
        hot_loop_compute_d2h_bytes=8192,
    )
    stage2_meta = make_fem_gpu_metadata(
        execution_class="device_resident",
        executed_host_operator_mask=0,
        fallback_count=0,
        hot_loop_compute_h2d_bytes=0,
        hot_loop_compute_d2h_bytes=0,
    )
    checks = verify_multistage_provenance(
        [stage1_meta, stage2_meta],
        requested_spec={"discretization": "fem", "device": "gpu", "precision": "double"},
    )
    failed_codes = [c["check_id"] for c in checks if not c["passed"]]
    assert "FEM_GPU_HYBRID_FALLBACK_FORBIDDEN" in failed_codes
```

W `testlab/portal/verification/test/four-lane-receipts.test.ts` dodaj testy dla `evaluateThreePartVerdict`:
1. Odrzucenie (`fidelityStatus === "diverged"`, `executionStatus === "failed"` lub `physicsVerdict === "blocked_by_fidelity"`) gdy etap 1 w `stagesProvenance` ma `fem_gpu_receipt.execution_class === "hybrid_cpu_poisson"` bez jawnego `requestedSpec.execution_mode === "hybrid_cpu_poisson"`, albo gdy `hot_loop_compute_h2d_bytes > 0` / `fallback_count > 0`.
2. Odrzucenie niezgodnego `precision_contract` na `fdm_gpu` (`single_storage_fp64_reduction.v1` gdy żądano `precision: "double"`).
3. Odrzucenie niezgodności `requestedSpec.integrator` vs `stage.integrator` oraz `requestedSpec.relaxation` vs `stage.relaxation` na dowolnym etapie `1..N`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `PYTHONPATH=testlab/workers/solver/python python3 -m pytest testlab/workers/solver/python/test_fullmagvalid_harness.py -k multistage_provenance -v` oraz `npm test -w @testlab/verification`
Expected: FAIL.

- [ ] **Step 3: Implement GPU receipt extraction and multi-stage provenance enforcement**

- W `testlab/workers/solver/python/fullmagvalid_harness.py` w `_read_native_stage_provenance` odczytaj `fem_gpu_execution_receipt` (lub `fem_gpu_minimizer_execution_receipt.accounting` dla etapu minimizera!) oraz `fdm_gpu_execution_receipt` z `metadata.json`. Zapisz pełną tablicę `stages_provenance` dla wszystkich etapów `1..N` w `execution_manifest.json` (zamiast nadpisywać wszystko `last_native_prov`), wystawiając `FidelityCheckRecord` z kodem `FEM_GPU_HYBRID_FALLBACK_FORBIDDEN`, gdy `device == "gpu"` i `backend == "fem"`, a brak pokwitowania lub `execution_class != "device_resident"`, `executed_host_operator_mask != 0`, `fallback_count != 0`, `hot_loop_compute_h2d_bytes != 0`, `hot_loop_compute_d2h_bytes != 0` lub `not accounting_valid` (o ile `requested_mode != "hybrid_cpu_poisson"`).
- W `testlab/portal/verification/src/convergence.ts` rozszerz `ThreePartVerdictInput` o `stagesProvenance?: readonly StageProvenanceRecord[]` i sprawdzaj w pętli po wszystkich etapach: `discretization`, `device`, `precision`, `fem_demag`, `integrator` (dla etapów `TimeEvolution`), `relaxation` (dla etapów `Relaxation`) oraz `execution_mode` i pokwitowania GPU.

- [ ] **Step 4: Run tests to verify they pass**

Run: `PYTHONPATH=testlab/workers/solver/python python3 -m pytest testlab/workers/solver/python/test_fullmagvalid_harness.py -v && npm test -w @testlab/verification`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add testlab/workers/solver/python/fullmagvalid_harness.py testlab/workers/solver/python/test_fullmagvalid_harness.py testlab/portal/verification/src/convergence.ts testlab/portal/verification/test/four-lane-receipts.test.ts
git commit -m "feat(testlab-4lane): enforce FemGpuExecutionReceipt.v1 and all-stage provenance"
```

---

### Task 4: Naprawa `fdm_multilayer`, Emisja Algorytmu `relaxation`, Sprzężone Skalowanie Airboxa $R_{\text{air}}(s_k) = R_{\text{air},0}s_k^\beta$ i Kontrola $l_{\text{ex}}$

**Files:**
- Modify: `testlab/portal/orchestration/src/study-codegen.ts:90-210, 2650-3024`
- Modify: `testlab/workers/solver/python/fullmagvalid_harness.py:540-595`
- Create: `testlab/portal/orchestration/test/variant-airbox-multilayer.test.ts`

**Interfaces:**
- Consumes: `RelaxationAlgorithmKind`, `SolverExecutionSpec` z Task 1; długości charakterystyczne `l_ex_nm`, `delta_w_nm` z Task 2.
- Produces:
  - Komórki legalności `fdm_multilayer` (`CPU FP64`, `GPU FP64`, `GPU FP32` dozwolone; `CPU FP32` zablokowane) w `getPlannerCapabilityMatrix()`
  - Sprzężone skalowanie przestrzenne `computeCoupledAirboxSweepParams(baseCfg: FemAirboxConfig, refinementFactor: number, boundary: "robin" | "dirichlet"): { hBodyM: number; hAirM: number; paddingFactor: number }` w `study-codegen.ts`
  - Emisję `study.relax(algorithm=...)` / `study.stages.add_relax(algorithm=...)` dla `spec.relaxation` oraz zachowanie `discretization = "fdm_multilayer"` przy obecności `multilayer_layout` w `metadata.json`.

- [ ] **Step 1: Write the failing test (including Review Focus #4 part 1)**

```typescript
// testlab/portal/orchestration/test/variant-airbox-multilayer.test.ts
import assert from "node:assert/strict";
import test from "node:test";
import {
  computeCoupledAirboxSweepParams,
  generateVariantScript,
  getPlannerCapabilityMatrix,
} from "../src/study-codegen.js";

test("scales FEM airbox radius with beta 1/2 for robin and 2/3 for dirichlet without h_air floor", () => {
  const base = { mode: "manual" as const, h_min_nm: 4.0, h_max_nm: 24.0, padding_factor: 3.0 };
  const robinS4 = computeCoupledAirboxSweepParams(base, 4.0, "robin");
  assert.ok(Math.abs(robinS4.hBodyM - 1.0e-9) < 1e-18);
  assert.ok(Math.abs(robinS4.hAirM - 6.0e-9) < 1e-18);
  assert.ok(Math.abs(robinS4.paddingFactor - 3.0 * Math.pow(4.0, 0.5)) < 1e-12); // 6.0

  const dirichletS8 = computeCoupledAirboxSweepParams(base, 8.0, "dirichlet");
  assert.ok(Math.abs(dirichletS8.paddingFactor - 3.0 * Math.pow(8.0, 2 / 3)) < 1e-12); // 12.0
});

test("supports fdm_multilayer legality and rewrites relaxation algorithm in variant script", () => {
  const matrix = getPlannerCapabilityMatrix();
  const mlGpu32 = matrix.find(
    (c) => c.discretization === "fdm_multilayer" && c.device === "gpu" && c.precision === "single",
  );
  assert.equal(mlGpu32?.supported, true);

  const basePy = `import fullmag as fm\nstudy = fm.study("s")\nstudy.relax()\n`;
  const out = generateVariantScript(basePy, {
    engine: "fullmag",
    discretization: "fem",
    device: "cpu",
    precision: "double",
    fem_demag: "poisson_robin",
    relaxation: "nonlinear_cg",
  });
  assert.match(out, /nonlinear_cg/);
});
```

- [ ] **Step 2: Run test to verify it fails**

Run: `npm test -w @testlab/orchestration`
Expected: FAIL (`computeCoupledAirboxSweepParams is not exported`, brak `nonlinear_cg` w wygenerowanym skrypcie).

- [ ] **Step 3: Implement coupled Airbox scaling, `relaxation` rewrite, exchange-length check, and `fdm_multilayer` provenance**

- W `testlab/portal/orchestration/src/study-codegen.ts`:
  - Zaimplementuj `computeCoupledAirboxSweepParams`: dla współczynnika zagęszczenia $s_k = h_0 / h_k \ge 1$ wylicz $h_{\text{body}}(s_k) = h_{\text{body},0} / s_k$, $h_{\text{air}}(s_k) = h_{\text{air},0} / s_k$ (usuń dolną podłogę `30 nm` / `0.25 * min(airboxDims)`) oraz `paddingFactor = basePadding * Math.pow(s_k, boundary === "dirichlet" ? 2 / 3 : 0.5)`, skalując izotropowo $(h_x, h_y, h_z)$ w 3D dla `Box`, `Cylinder`, `Sphere`, `Ellipsoid` i zachowując warstwy cienkowarstwowe `prism6` / `tet4`.
  - Przepisuj wywołania `study.relax(...)` / `study.stages.add_relax(...)` zgodnie ze `spec.relaxation` (`llg_overdamped | projected_gradient_bb | nonlinear_cg | tangent_plane_implicit`).
  - Dla `discretization === "fdm_multilayer"` emituj konfigurację układu warstwowego, a w `testlab/workers/solver/python/fullmagvalid_harness.py` raportuj `discretization = "fdm_multilayer"`, gdy `backend == "fdm"` i `execution_plan.backend_plan` zawiera aktywny `multilayer_layout` (oraz emituj ostrzeżenie `fidelity_checks` `UNDER_RESOLVED_EXCHANGE_LENGTH`, gdy $h_{\max,\text{body}} > \min(l_{\text{ex}}, \delta_w)$).

- [ ] **Step 4: Run test to verify it passes**

Run: `npm test -w @testlab/orchestration && PYTHONPATH=testlab/workers/solver/python python3 -m pytest testlab/workers/solver/python/test_fullmagvalid_harness.py -v`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add testlab/portal/orchestration/src/study-codegen.ts testlab/workers/solver/python/fullmagvalid_harness.py testlab/portal/orchestration/test/variant-airbox-multilayer.test.ts
git commit -m "feat(testlab-codegen): add coupled FEM airbox sweep scaling, relaxation rewrite, and fdm_multilayer support"
```

---

### Task 5: Bramka Fail-Closed `blocked_by_fidelity` w `completeWorkerAttempt` oraz Uszczelnienie `lookupOracleCache`

**Files:**
- Modify: `testlab/portal/orchestration/src/store.ts:6296-6345, 11240-11320`
- Modify: `testlab/workers/solver/src/mumax3-oracle.ts:475-495, 995-1020`
- Create: `testlab/portal/orchestration/test/fidelity-gate-and-oracle-cache.test.ts`

**Interfaces:**
- Consumes: `FidelityStatusKind` (`"blocked_by_fidelity"`), `ImporterDiagnosticItem` z Task 1; tabele `scientific_reviews` (`review_kind = 'exploratory_fidelity_waiver'`), `scenarios.catalog_tier` oraz `oracle_result_cache` (ze ścieżką dyskową do `series.json` zamiast kolumny `TEXT` — Spec §6.1–6.2).
- Produces:
  - Regułę certyfikacji `blocked_by_fidelity` w `completeWorkerAttempt` (`testlab/portal/orchestration/src/store.ts`)
  - Uszczelnione `lookupOracleCache(params: { scriptSha256: string; oracleVersion: string; gpuArch: string | null; epilogueVersion: string; requiredFields: readonly string[] })` weryfikujące fizyczną obecność i `sha256` plików `observables.json`, `series.json` oraz `final_m.ovf` na dysku.

- [ ] **Step 1: Write the failing test (including Review Focus #5 qualification block)**

```typescript
// testlab/portal/orchestration/test/fidelity-gate-and-oracle-cache.test.ts
import assert from "node:assert/strict";
import { rmSync } from "node:fs";
import test from "node:test";

test("blocks physics_verdict and sets fidelity_status=blocked_by_fidelity when version has unsupported diagnostics or STATIC_FALLBACK_UNVERIFIED", async () => {
  const { store, attemptId, runId } = await seedSolverAttemptWithFidelityDiagnostics([
    { code: "STATIC_FALLBACK_UNVERIFIED", severity: "unsupported", message: "Offline regex fallback" },
  ]);
  const done = store.completeWorkerAttempt(attemptId, makePassingSolverCompletionPayload());
  assert.equal(done.run.fidelity_status, "blocked_by_fidelity");
  assert.notEqual(done.run.physics_verdict, "passed");
  assert.equal(done.run.verdict, "incomplete");
  assert.ok(
    done.result?.verification_reasons.some((r) =>
      r.startsWith("BLOCKED_BY_FIDELITY_DIAGNOSTIC:STATIC_FALLBACK_UNVERIFIED"),
    ),
  );
});

test("invalidates oracle cache entry when oracle_version changes or on-disk final_m.ovf is missing", async () => {
  const { store, ovfDiskPath, scriptSha } = await seedCachedMumax3OracleRun({
    oracleVersion: "mumax3.10-cuda12.4@sha256:aaa111",
    gpuArch: "sm_86",
    epilogueVersion: "fmv-epilogue-v2",
  });
  assert.equal(
    store.lookupOracleCache({
      scriptSha256: scriptSha,
      oracleVersion: "mumax3.11-cuda12.6@sha256:bbb222",
      gpuArch: "sm_86",
      epilogueVersion: "fmv-epilogue-v2",
      requiredFields: ["mx_final"],
    }),
    null,
  );
  rmSync(ovfDiskPath);
  assert.equal(
    store.lookupOracleCache({
      scriptSha256: scriptSha,
      oracleVersion: "mumax3.10-cuda12.4@sha256:aaa111",
      gpuArch: "sm_86",
      epilogueVersion: "fmv-epilogue-v2",
      requiredFields: ["mx_final"],
    }),
    null,
  );
});
```

- [ ] **Step 2: Run test to verify it fails**

Run: `npm test -w @testlab/orchestration`
Expected: FAIL (`done.run.fidelity_status` wynosi `"not_applicable"`, a `lookupOracleCache` zwraca trafienie mimo usuniętego pliku OVF i innej wersji `oracleVersion`).

- [ ] **Step 3: Implement `blocked_by_fidelity` gate and on-disk `lookupOracleCache` verification**

- W `testlab/portal/orchestration/src/store.ts` (`completeWorkerAttempt`, okolice linii `6296-6335` oraz `reevaluatePendingParityForCampaignsInternal`): pobierz `version.fidelity_diagnostics`. Jeżeli istnieje jakikolwiek element o `severity === "unsupported"` (lub `"diverged"`):
  - sprawdź, czy scenariusz ma `catalog_tier === "exploratory"` i podpisany rekord `scientific_reviews` (`review_kind = 'exploratory_fidelity_waiver'`, `reviewer_user_id <> author_user_id`) dla tego `version_id`; tylko wtedy dopuść podgląd z powodem `WAIVED_EXPLORATORY` (nigdy dla `pr_gate` / `release_gate`!),
  - w przeciwnym razie ustaw `fidelityStatus = "blocked_by_fidelity"`, `physicsVerdict = "blocked_by_fidelity"`, `finalVerdict = "incomplete"` i dopisz `BLOCKED_BY_FIDELITY_DIAGNOSTIC:${codes.join(",")}` do `evaluationReasons`. Zapisz także `req.stages_provenance` i `req.fem_gpu_receipt` do `run_attempts.stages_provenance_json` i `fem_gpu_receipt_json`.
- W `testlab/workers/solver/src/mumax3-oracle.ts`: rozszerz `detectVersion()` o pobieranie pełnego identyfikatora `mumax3 -v` + digestu obrazu Dockera (`docker image inspect --format '{{index .RepoDigests 0}}'`) oraz architektury `sm_XX` z `nvidia-smi --query-gpu=compute_cap`, przekazując je zamiast literalnego `"mumax3"`.
- W `store.ts:lookupOracleCache`: filtruj po `(script_sha256, oracle_version, epilogue_version)` (oraz `gpu_arch`, gdy podane), nie kopiuj surowego `series_json` do SQLite (trzymaj ścieżkę pliku na dysku) i przed zwróceniem trafienia zweryfikuj `existsSync` oraz `sha256` bajtów `observables.json`, `series.json` i `final_m.ovf` (przy niezgodności usuń osierocony wiersz cache'u).

- [ ] **Step 4: Run test to verify it passes**

Run: `npm test -w @testlab/orchestration && npm test -w @testlab/worker-solver`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add testlab/portal/orchestration/src/store.ts testlab/workers/solver/src/mumax3-oracle.ts testlab/portal/orchestration/test/fidelity-gate-and-oracle-cache.test.ts
git commit -m "feat(testlab-store): enforce blocked_by_fidelity gate and strict oracle cache attestation"
```

---

### Task 6: Odblokowanie Wszystkich 13 Rodzin `StudyIR` (`until = 0.0`), Ekstrakcja `e_dmi`, Uogólnione `energy_conservation_spec` i Strażnik Wielomateriałowego $M_s$

**Files:**
- Modify: `testlab/workers/solver/python/fullmagvalid_harness.py:597-615, 1160-1560`
- Modify: `testlab/portal/verification/src/anisenergy.ts:1-180`
- Create: `testlab/workers/solver/python/test_study_families_and_observables.py`

**Interfaces:**
- Consumes: `_fullmag_core.run_problem_json(ir_json, 0.0, out_dir)` przez `Simulation.run(until=0.0)` (`packages/fullmag-py/src/fullmag/runtime/simulation.py:187-230`); `_fullmag_core.extract_fem_mesh_ir_json(ir_json)` (`crates/fullmag-py-core/src/lib.rs:480-495`).
- Produces:
  - `_resolve_stage_until_seconds(problem: Any) -> float` zwracające czas $T > 0$ dla `TimeEvolution` oraz **`0.0`** dla wszystkich pozostałych 12 rodzin `StudyIR` (nigdy `None`!)
  - Ekstraktory artefaktów per rodzina w `fullmagvalid_harness.py`: `hysteresis.json` (`Hysteresis`), `spectrum.json` (`Eigenmodes`, `FrequencyResponse`, `NonlinearDispersion`, `FloquetStability`, `DispersiveNep`), `field_solve.json` (`FieldOnly`, `AntennaFieldSolve`), `transport_sweep.json` (`IvSweep`, `BiasCurrentSweep`, `RfFrequencySweep`)
  - Pełne skalary `StepStats` w `observables.json` i `series.json` (w tym `e_dmi`, `e_rotated_dmi`, `max_dm_dt`, `max_torque_T`, `poisson_iterations`, `poisson_final_residual`)
  - Pola `mx_moment_weighted`, `my_moment_weighted`, `mz_moment_weighted` oraz `mx_volume_weighted`, `my_volume_weighted`, `mz_volume_weighted` + strażnik `HETEROGENEOUS_MS_AVERAGING_AMBIGUITY`
  - Parametryczny weryfikator zachowania energii `evaluateParametricEnergyConservation(spec: EnergyConservationSpec, stages: StageEnergyBoundary[])` zastępujący sztywne wymiary `32×20×6 nm` w `fullmagvalid_harness.py` i `verification/src/anisenergy.ts`.

- [ ] **Step 1: Write the failing Python tests (including Review Focus #1 part 2)**

```python
# testlab/workers/solver/python/test_study_families_and_observables.py
import pytest
from fullmagvalid_harness import (
    _resolve_stage_until_seconds,
    compute_magnetization_averages,
    extract_parametric_energy_conservation,
)

@pytest.mark.parametrize(
    "study_kind",
    [
        "relaxation", "hysteresis", "field_only", "eigenmodes", "frequency_response",
        "nonlinear_dispersion", "floquet_stability", "dispersive_nep",
        "antenna_field_solve", "iv_sweep", "bias_current_sweep", "rf_frequency_sweep",
    ],
)
def test_all_12_non_time_study_families_resolve_to_zero_until_not_none(study_kind):
    until = _resolve_stage_until_seconds(make_dummy_problem_ir(study_kind=study_kind))
    assert until == 0.0

def test_heterogeneous_ms_emits_both_averages_and_blocks_ambiguous_alias():
    # Two equal-volume regions: Ms1 = 500e3 with m=(+1,0,0), Ms2 = 1500e3 with m=(-1,0,0)
    # Volume average (MuMax3 m.Average()) = 0.0; Moment average (Fullmag StepStats) = -0.5
    obs, checks = compute_magnetization_averages(
        region_volumes=[1.0e-24, 1.0e-24],
        region_ms=[500e3, 1500e3],
        region_mean_m=[(1.0, 0.0, 0.0), (-1.0, 0.0, 0.0)],
        requested_fields=["mx_final"],
    )
    assert abs(obs["mx_volume_weighted"] - 0.0) < 1e-12
    assert abs(obs["mx_moment_weighted"] - (-0.5)) < 1e-12
    assert any(c["check_id"] == "HETEROGENEOUS_MS_AVERAGING_AMBIGUITY" and not c["passed"] for c in checks)

def test_parametric_energy_conservation_accepts_arbitrary_geometry_with_demag_and_dmi():
    ev = extract_parametric_energy_conservation(
        stage_model={"alpha": 0.0, "time_dependent_drive": False, "spin_driven": False, "temperature_K": 0.0},
        e_start=2.400000e-18,
        e_end=2.400001e-18,
        ms_max=800e3,
        v_mag=64e-24,
    )
    assert ev["energy_drift_rel"] < 1e-6
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `PYTHONPATH=packages/fullmag-py/src:testlab/workers/solver/python python3 -m pytest testlab/workers/solver/python/test_study_families_and_observables.py -v`
Expected: FAIL (`_resolve_stage_until_seconds` zwraca `None` dla `hysteresis` i pozostałych 9 rodzin; brak `compute_magnetization_averages` i `extract_parametric_energy_conservation`).

- [ ] **Step 3: Implement 13-family dispatch, DMI/StepStats extraction, dual $M_s$ averaging, and parametric energy conservation**

- W `testlab/workers/solver/python/fullmagvalid_harness.py`:
  - W `_resolve_stage_until_seconds` zwracaj `0.0` dla wszystkich 12 rodzin `StudyIR` poza `TimeEvolution`.
  - W `execute_captured_study` usuń błędny warunek `or not steps` dla rodzin niebędących `TimeEvolution`; dodaj dyspozytor `_extract_study_family_artifacts(study_kind, stage_out_dir, res)` zapisujący kanoniczne pliki JSON (`hysteresis.json`, `spectrum.json`, `field_solve.json`, `transport_sweep.json`) oraz podsumowujące skalary w `observables.json`.
  - W pętli `StepStats` dodaj odczyt `e_dmi`, `e_rotated_dmi`, `max_dm_dt`, `max_torque_T`, `poisson_iterations`, `poisson_final_residual`.
  - Zastąp sztywne `ANISENERGY_GRID = (32, 10, 2)` parametrycznym kontraktem `energy_conservation_spec` (aktywowanym dla każdego autonomicznego etapu z $\alpha = 0$, $T = 0$ i brakiem wymuszeń zmiennych w czasie/STT — na wszystkich 4 torach, w tym `FEM`!) oraz zaktualizuj `testlab/portal/verification/src/anisenergy.ts`, zachowując wsteczną kompatybilność aliasu `energy_ratio_R`.
  - Dla modeli z więcej niż jedną niezerową wartością $M_s$ obliczaj z końcowego pola Zarr (i `fem_mesh_ir.json` na torze FEM) `mx/my/mz_volume_weighted` obok `mx/my/mz_moment_weighted`; gdy manifest odwołuje się do niejednoznacznego `mx_final`/`my_final`/`mz_final` w `parity.close` z wyrocznią MuMax3 przy niejednorodnym $M_s$, emituj niezaliczony `FidelityCheckRecord` `HETEROGENEOUS_MS_AVERAGING_AMBIGUITY`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `PYTHONPATH=packages/fullmag-py/src:testlab/workers/solver/python python3 -m pytest testlab/workers/solver/python/test_study_families_and_observables.py testlab/workers/solver/python/test_fullmagvalid_harness.py -v && npm test -w @testlab/verification`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add testlab/workers/solver/python/fullmagvalid_harness.py testlab/portal/verification/src/anisenergy.ts testlab/workers/solver/python/test_study_families_and_observables.py
git commit -m "feat(testlab-harness): unlock all 13 StudyIR families, DMI energies, parametric conservation, and dual Ms averaging"
```

---

### Task 7: Izolacja Katalogów `.zarr` w `TESTLAB_SCRATCH_DIR`, Eksport `fem_mesh_ir.json` przez PyO3 i Pełna Ramka Świata w `ovf-parser.ts`

**Files:**
- Modify: `testlab/workers/solver/src/ovf-parser.ts:52-150`
- Modify: `testlab/workers/solver/src/mumax3-oracle.ts:35-45, 900-935`
- Modify: `testlab/workers/solver/src/index.ts:605-635, 915-930`
- Modify: `testlab/workers/solver/python/fullmagvalid_harness.py:1375-1455`
- Create: `testlab/workers/solver/test/ovf-world-bounds-and-zarr-isolation.test.ts`

**Interfaces:**
- Consumes: `_fullmag_core.extract_fem_mesh_ir_json(ir_json)` (`crates/fullmag-py-core/src/lib.rs:480-495`); endpoint `PUT /api/workers/attempts/:id/artifacts-stream` ze Spec §6.2.4.
- Produces:
  - Rozszerzony `ParsedOvf2Grid` w `ovf-parser.ts` zawierający `xmin, ymin, zmin, xmax, ymax, zmax, xbase, ybase, zbase` (w metrach)
  - Katalog `TESTLAB_SCRATCH_DIR` przekazywany w środowisku procesu `fullmagvalid_harness.py` (poza `ctx.outputDir`) + automatyczny zapis `TESTLAB_SCRATCH_DIR/<stage_id>/fem_mesh_ir.json` zweryfikowany z `metadata.json["mesh"]["topology_fingerprint"]`
  - Filtr uploadu w `testlab/workers/solver/src/index.ts` wykluczający surowe drzewa `*.zarr/**` z pętli Base64 JSON i używający strumieniowego `.tar.zst` wyłącznie zgodnie z `retain_raw_field_archive: "on_failure" | "always" | "never"` (domyślnie `"never"`).

- [ ] **Step 1: Write the failing test (including Review Focus #2 part 1)**

```typescript
// testlab/workers/solver/test/ovf-world-bounds-and-zarr-isolation.test.ts
import assert from "node:assert/strict";
import test from "node:test";
import { parseOvf2Buffer } from "../src/ovf-parser.js";
import { filterUploadableOutputFiles } from "../src/index.js";

test("parses world bounds xmin..zmax and base coordinates from OVF 2.0 header", () => {
  const buf = makeSyntheticOvf2Binary4({
    xnodes: 4, ynodes: 2, znodes: 1,
    xmin: -20e-9, ymin: -10e-9, zmin: -2.5e-9,
    xmax: 20e-9, ymax: 10e-9, zmax: 2.5e-9,
    xbase: -15e-9, ybase: -5e-9, zbase: 0.0,
    xstepsize: 10e-9, ystepsize: 10e-9, zstepsize: 5e-9,
  });
  const parsed = parseOvf2Buffer(buf);
  assert.equal(parsed.xmin, -20e-9);
  assert.equal(parsed.xmax, 20e-9);
  assert.equal(parsed.xbase, -15e-9);
});

test("excludes raw .zarr chunk directories from Base64 artifact upload walk", () => {
  const files = [
    "observables.json",
    "series.json",
    "field3d_comparison.json",
    "field3d_slice_xy.png",
    "results.zarr/.zgroup",
    "results.zarr/stages/stage_0000/fields/m/0.0.0",
  ];
  assert.deepEqual(filterUploadableOutputFiles(files), [
    "observables.json",
    "series.json",
    "field3d_comparison.json",
    "field3d_slice_xy.png",
  ]);
});
```

- [ ] **Step 2: Run test to verify it fails**

Run: `npm test -w @testlab/worker-solver`
Expected: FAIL (`parsed.xmin` jest `undefined`; `filterUploadableOutputFiles` nie istnieje).

- [ ] **Step 3: Implement OVF world bounds, `TESTLAB_SCRATCH_DIR` isolation, and `fem_mesh_ir.json` export**

- W `testlab/workers/solver/src/ovf-parser.ts`: odczytaj i zwaliduj skończone wartości `xmin, ymin, zmin, xmax, ymax, zmax, xbase, ybase, zbase` (z wyprowadzeniem `xbase = xmin + 0.5 * xstepsize`, gdy nagłówek podaje wyłącznie `xmin/xstepsize`). W `mumax3-oracle.ts` zapisuj `final_m.ovf` w lokalnym `oracle-ovf-cache/<script_sha256>/final_m.ovf` i przesyłaj powyżej `4 MiB` przez strumieniowy `PUT .../artifacts-stream` zamiast sztywnego odrzucenia przy `16 MiB`.
- W `testlab/workers/solver/src/index.ts`: utwórz `scratchDir = path.join(ctx.workDir, "scratch_stages")`, przekaż `TESTLAB_SCRATCH_DIR: scratchDir` do procesu Pythona, wyeksportuj `filterUploadableOutputFiles` odrzucającą każdy plik wewnątrz `*.zarr/`, a przy `retain_raw_field_archive === "always"` lub `("on_failure" && exitCode !== 0)` spakuj końcowe pole do `final_field.zarr.tar.zst` i wyślij strumieniowo.
- W `testlab/workers/solver/python/fullmagvalid_harness.py`: kieruj `stage_out_dir` do `Path(os.environ["TESTLAB_SCRATCH_DIR"]) / f"stage_{idx:04d}"` (z fallbackiem do podkatalogu tymczasowego poza `out_dir`), a dla każdego etapu FEM wywołaj `_fullmag_core.extract_fem_mesh_ir_json(ir_json)`, weryfikując `topology_fingerprint`, `n_nodes` oraz `n_elements` względem `metadata.json` przed zapisem `fem_mesh_ir.json`.

- [ ] **Step 4: Run test to verify it passes**

Run: `npm test -w @testlab/worker-solver && PYTHONPATH=packages/fullmag-py/src:testlab/workers/solver/python python3 -m pytest testlab/workers/solver/python/test_fullmagvalid_harness.py -v`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add testlab/workers/solver/src/ovf-parser.ts testlab/workers/solver/src/mumax3-oracle.ts testlab/workers/solver/src/index.ts testlab/workers/solver/python/fullmagvalid_harness.py testlab/workers/solver/test/ovf-world-bounds-and-zarr-isolation.test.ts
git commit -m "feat(testlab-solver): isolate scratch Zarr trees, export fem_mesh_ir.json, and parse OVF world bounds"
```

---

### Task 8: Komparator Przestrzenny 3D `OVF 2.0 ↔ Zarr` po Stronie Workera (`fullmagvalid_field3d.py`)

**Files:**
- Create: `testlab/workers/solver/python/fullmagvalid_field3d.py`
- Create: `testlab/workers/solver/python/test_fullmagvalid_field3d.py`
- Modify: `testlab/workers/solver/src/index.ts:890-935`

**Interfaces:**
- Consumes: `fem_mesh_ir.json` i końcowy Zarr etapu z `TESTLAB_SCRATCH_DIR` (Task 7); referencyjny `final_m.ovf` (lub Zarr przebiegu bazowego Fullmaga); `Field3dCloseAssertion` i `Field3dInvarianceKind` z Task 1.
- Produces:
  - Moduł i CLI `python3 -m fullmagvalid_field3d --candidate-scratch <dir> --reference <ovf_or_scratch> --spec-json <json> --out-dir <ctx.outputDir>`
  - Funkcję `compare_field3d(candidate: Field3dDataset, reference: Field3dDataset, *, invariance: str = "none", interior_margin_cells: float = 2.0) -> Field3dComparisonResult`
  - Lekkie artefakty w `ctx.outputDir` (`< 500 KiB` łącznie): `field3d_comparison.json` (`rel_l2_global`, `linf_global`, `rel_l2_interior`, `linf_interior`, `rel_l2_boundary`, `core_shift_nm`, `skyrmion_charge_q`, `skyrmion_charge_err`, `max_unit_norm_defect`, `volume_overlap_ratio`) oraz 3 mapy przekrojów `field3d_slice_{xy,xz,yz}.png`.

- [ ] **Step 1: Write the failing Python tests (including Review Focus #2 part 2)**

```python
# testlab/workers/solver/python/test_fullmagvalid_field3d.py
import numpy as np
from fullmagvalid_field3d import (
    Field3dComparisonResult,
    compare_field3d,
    load_fem_zarr_dataset,
    load_ovf2_dataset,
)

def test_affine_world_alignment_and_airbox_excision(tmp_path):
    # OVF anchored at [0, 40nm] x [0, 20nm] x [0, 5nm] with a vortex-like profile
    ovf_path = write_synthetic_vortex_ovf(tmp_path / "ref.ovf", origin=(0.0, 0.0, 0.0))
    # FEM mesh centered at [-20nm, +20nm] x [-10nm, +10nm] x [-2.5nm, +2.5nm]
    # PLUS surrounding non-magnetic Airbox elements (element_markers == 0) filled with zeros
    fem_scratch = write_synthetic_fem_with_airbox(
        tmp_path / "fem_scratch",
        center=(0.0, 0.0, 0.0),
        airbox_padding=3.0,
    )
    res: Field3dComparisonResult = compare_field3d(
        load_fem_zarr_dataset(fem_scratch),
        load_ovf2_dataset(ovf_path),
        invariance="none",
    )
    assert res.volume_overlap_ratio > 0.999
    assert res.rel_l2_global < 1.5e-2
    assert res.rel_l2_interior < 5.0e-3
    assert res.linf_interior < 1.5e-2

def test_staircase_boundary_split_and_collective_shift_invariance():
    # Domain wall shifted by 1.2 nm along +x and with staircase artifacts on outer disk rim
    cand, ref = make_shifted_domain_wall_pair(shift_nm=1.2, rim_perturbation=0.35)
    res = compare_field3d(cand, ref, invariance="collective_shift", interior_margin_cells=2.0)
    assert abs(res.core_shift_nm - 1.2) < 0.15
    assert res.linf_global > 0.25          # Rim staircase error captured globally
    assert res.linf_interior < 1.0e-2      # Interior after shift alignment is clean
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `PYTHONPATH=testlab/workers/solver/python python3 -m pytest testlab/workers/solver/python/test_fullmagvalid_field3d.py -v`
Expected: FAIL (`ModuleNotFoundError: No module named 'fullmagvalid_field3d'`).

- [ ] **Step 3: Implement `fullmagvalid_field3d.py` and invoke it in `testlab/workers/solver/src/index.ts`**

Zaimplementuj w `testlab/workers/solver/python/fullmagvalid_field3d.py` dokładną matematykę ze Spec §5.5:
1. **Affine World Alignment:** wyznacz pudełka ograniczające części magnetycznej $\Omega_{\text{mag}}$ obu zbiorów; zweryfikuj zgodność rozpiętości $(L_x, L_y, L_z)$ do $10^{-13}\ \text{m}$ i wyrównaj środki pudełek $\Delta\mathbf{c} = \mathbf{c}_{\text{ref}} - \mathbf{c}_{\text{cand}}$.
2. **Airbox Excision & Quadrature:** odrzuć elementy `element_markers == 0` ($M_s = 0$); dla `FEM ↔ OVF` ewaluuj funkcje bazowe $P_1/P_2$ na 4-punktowej symetrycznej kwadraturze Gaussa czworościanu (`tet4`) i 6-punktowej graniastosłupa (`prism6`), próbkując OVF w $O(1)$ po indeksach kraty (oraz ważąc opcjonalnie $M_s(\mathbf{x})\,dV$); dla `FDM ↔ OVF` o różnych rozdzielczościach uśredniaj dokładnie po przecięciach wokseli.
3. **Interior vs Staircase Split:** wyznacz transformatę odległości Euklidesowej na kracie maski magnetycznej (`scipy.ndimage.distance_transform_edt`) i oddziel $\mathcal{N}_{2h} = \{d(\mathbf{x}, \partial\Omega_{\text{mag}}) < 2 h_{\text{ovf}}\}$ od wnętrza $\Omega_{\text{int}}$.
4. **Invariance & Topological Charge:** obsłuż `none`, `collective_shift` (centroid $\mathbf{X}_{\text{core}}$ izopowierzchni ściany lub gęstości ładunku skyrmionu $q(\mathbf{x}) = \frac{1}{4\pi}\mathbf{m}\cdot(\partial_x\mathbf{m}\times\partial_y\mathbf{m})$, $Q = \iint q\,dx\,dy$), `discrete_group` (odbicie chiralności/polaryzacji $s \in \{\pm 1\}$ wyłącznie gdy model nie ma DMI), `zero_mean_gauge` ($\tilde{\phi} = \phi - \langle\phi\rangle$) oraz `u1_complex_phase` ($\theta^\star = -\arg\int \boldsymbol{\psi}_{\text{ref}}^\dagger \boldsymbol{\psi}\,dV$).
5. Zapisz `field3d_comparison.json` oraz 3 lekkie obrazy PNG przekrojów środkowych `xy, xz, yz` (`< 500 KiB`), wywołując moduł z `testlab/workers/solver/src/index.ts` zawsze, gdy manifest scenariusza zawiera asercję `field3d.close`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `PYTHONPATH=testlab/workers/solver/python python3 -m pytest testlab/workers/solver/python/test_fullmagvalid_field3d.py -v && npm test -w @testlab/worker-solver`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add testlab/workers/solver/python/fullmagvalid_field3d.py testlab/workers/solver/python/test_fullmagvalid_field3d.py testlab/workers/solver/src/index.ts
git commit -m "feat(testlab-field3d): add worker-side OVF 2.0 <-> Zarr 3D spatial field comparator"
```

---

### Task 9: Siedem Pierwszoklasowych Silników Asercji Fizycznych w `@testlab/verification` i Certyfikacja w `store.ts`

**Files:**
- Modify: `testlab/portal/verification/src/index.ts:26-132`
- Modify: `testlab/portal/verification/src/convergence.ts:343-562`
- Create: `testlab/portal/verification/src/physics-validators.ts`
- Modify: `testlab/portal/orchestration/src/store.ts:600-617, 5140-5536, 11598-12025, 13100-13210`
- Create: `testlab/portal/verification/test/physics-validators-v4.test.ts`

**Interfaces:**
- Consumes: wszystkie 7 schematów asercji fizycznych i `ToleranceProfileId` z Task 1; `field3d_comparison.json`, `spectrum.json`, `hysteresis.json`, `ensemble_summary.json`, `series.json` z Tasks 6 & 8.
- Produces:
  - Naprawione `evaluateNumericClose` z działającym `norm: "abs" | "rel" | "l2" | "linf"` i hierarchią profili `TOLERANCE_PROFILES`: `same_disc_fp64_cpu_gpu` (`1e-11`), `fdm_fp64_vs_fp32` (`1e-5`), `fdm_vs_mumax3_fp32` (`5e-4`), `fdm_vs_fem_converged` (`5e-3`)
  - Funkcje weryfikujące w `testlab/portal/verification/src/physics-validators.ts`:
    - `evaluateSeriesClose(baseline: SeriesCurve, candidate: SeriesCurve, rule: SeriesCloseAssertion): SeriesAssertionOutcome`
    - `evaluateField3dClose(report: Field3dComparisonReport, rule: Field3dCloseAssertion): AssertionOutcome`
    - `evaluateConvergenceOrder(points: readonly ConvergencePoint[], rule: ConvergenceOrderAssertion): ConvergenceOrderOutcome` (wraz ze wskaźnikiem Roache'a `gciFine` i ekstrapolacją Richardsona `richardsonExtrap`)
    - `evaluateSpectrumPeaks(payload: SpectrumArtifact, rule: SpectrumPeaksAssertion): AssertionOutcome`
    - `evaluateHysteresisMetrics(payload: HysteresisArtifact, rule: HysteresisMetricsAssertion): AssertionOutcome`
    - `evaluateStochasticEnsemble(payload: EnsembleArtifact, rule: StochasticEnsembleAssertion): AssertionOutcome`
    - `evaluatePerfRegression(telemetry: AttemptTelemetrySummary, baselineMsPerStep: number | null, baselineVramBytes: number | null, rule: PerfRegressionAssertion): AssertionOutcome`
  - Wpięcie wszystkich 7 silników w `completeWorkerAttempt` i `reevaluatePendingParityForCampaignsInternal` w `store.ts` oraz usunięcie hardcodingu `study_family === "exchange_convergence"` z `metricError`.

- [ ] **Step 1: Write the failing test (including Review Focus #4 part 2)**

```typescript
// testlab/portal/verification/test/physics-validators-v4.test.ts
import assert from "node:assert/strict";
import test from "node:test";
import { evaluateNumericClose } from "../src/index.js";
import {
  evaluateConvergenceOrder,
  evaluateSeriesClose,
} from "../src/physics-validators.js";

test("evaluateNumericClose honors l2 vs linf vector norms", () => {
  // delta = [3e-4, 4e-4, 0] -> linf = 4e-4 <= 4.5e-4 (passes linf), l2 = 5e-4 > 4.5e-4 (fails l2)
  const linfRes = evaluateNumericClose({
    actual: [3e-4, 4e-4, 1.0],
    expected: [0.0, 0.0, 1.0],
    atol: 4.5e-4,
    rtol: 0,
    norm: "linf",
  });
  const l2Res = evaluateNumericClose({
    actual: [3e-4, 4e-4, 1.0],
    expected: [0.0, 0.0, 1.0],
    atol: 4.5e-4,
    rtol: 0,
    norm: "l2",
  });
  assert.equal(linfRes.passed, true);
  assert.equal(l2Res.passed, false);
});

test("evaluateSeriesClose rejects opposite precession chirality that relaxes to identical final state", () => {
  const t = Array.from({ length: 201 }, (_, i) => i * 5e-12); // 0..1 ns
  const refY = t.map((x) => Math.exp(-5e9 * x) * Math.sin(2 * Math.PI * 8e9 * x));
  const badChiralityY = t.map((x) => -Math.exp(-5e9 * x) * Math.sin(2 * Math.PI * 8e9 * x));
  const res = evaluateSeriesClose(
    { x: t, y: refY },
    { x: t, y: badChiralityY },
    {
      assertion_id: "sp4_my_series",
      kind: "series.close",
      metric: "my",
      unit: "1",
      baseline_source: "oracle_mumax3",
      max_rel_l2: 0.05,
      max_linf: 0.1,
    },
  );
  assert.equal(res.passed, false);
  assert.ok(res.relL2Error > 1.5);
});

test("enforces min_order_p, R2 >= 0.98, and noise-floor tail handling in evaluateConvergenceOrder", () => {
  // 3 asymptotic 2nd-order grids + 4th finest grid hitting FP64 machine noise floor (8e-16)
  const cleanOrder2 = evaluateConvergenceOrder(
    [
      { h: 4e-9, error: 1.6e-3 },
      { h: 2e-9, error: 4.0e-4 },
      { h: 1e-9, error: 1.0e-4 },
      { h: 0.5e-9, error: 8.0e-16 },
    ],
    {
      assertion_id: "conv_p2",
      kind: "convergence.order",
      metric: "l2_error",
      min_order_p: 1.8,
      min_r2: 0.98,
      require_monotonic_tail: true,
    },
  );
  assert.equal(cleanOrder2.passed, true);
  assert.ok(cleanOrder2.observedOrderP >= 1.99);

  const plateau = evaluateConvergenceOrder(
    [
      { h: 4e-9, error: 1.6e-3 },
      { h: 2e-9, error: 1.5e-3 },
      { h: 1e-9, error: 1.48e-3 },
    ],
    {
      assertion_id: "conv_plateau",
      kind: "convergence.order",
      metric: "l2_error",
      min_order_p: 1.8,
      min_r2: 0.98,
      require_monotonic_tail: true,
    },
  );
  assert.equal(plateau.passed, false);
});
```

- [ ] **Step 2: Run test to verify it fails**

Run: `npm test -w @testlab/verification`
Expected: FAIL (`physics-validators.js` nie istnieje; `l2Res.passed` w `evaluateNumericClose` zwraca `true` zamiast `false`).

- [ ] **Step 3: Implement `norm` in `evaluateNumericClose`, all 7 validators in `physics-validators.ts`, and Hub verdict wiring**

- W `testlab/portal/verification/src/index.ts` zaimplementuj wszystkie 4 gałęzie `norm`: `"abs"` ($|a - e| \le \text{atol}$), `"rel"` ($|a - e| \le \text{rtol}\cdot\max(|e|, f_{\text{scale}})$), `"l2"` ($\|\mathbf{a} - \mathbf{e}\|_2 \le \text{atol} + \text{rtol}\cdot\|\mathbf{e}\|_2$) oraz `"linf"` ($\|\mathbf{a} - \mathbf{e}\|_\infty \le \text{atol} + \text{rtol}\cdot\|\mathbf{e}\|_\infty$) wraz z domyślnymi wartościami `TOLERANCE_PROFILES`.
- W `testlab/portal/verification/src/physics-validators.ts` zaimplementuj 6 wyspecjalizowanych ewaluatorów (`evaluateSeriesClose` z kontrolą pokrycia dziedziny $\ge 0.98$, korelacją krzyżową opóźnienia $|\Delta t_{\text{lag}}|$ i interpolacją miejsc zerowych $|\Delta t_{\text{switch}}|$; `evaluateField3dClose`; `evaluateConvergenceOrder` z filtrem `noiseFloor = 1e-14`, testem monotoniczności 3 ostatnich aktywnych punktów, ekstrapolacją Richardsona i Roache GCI; `evaluateSpectrumPeaks`; `evaluateHysteresisMetrics`; `evaluateStochasticEnsemble` oraz `evaluatePerfRegression` porównujący `ms_per_step` wyłącznie w obrębie tego samego `(host_node_id, gpu_uuid)`).
- W `testlab/portal/orchestration/src/store.ts`: podepnij wszystkie 7 rodzajów asercji w `completeWorkerAttempt` oraz `reevaluatePendingParityForCampaignsInternal` (w tym `apply_on_sweep === "finest_only"` i ewaluację `convergence.order` po skompletowaniu punktów sweepu kampanii), ustawiaj `target_order_p` w `getStudyConvergence` z asercji `convergence.order`, oraz uogólnij `metricError` na każdą dodatnią metrykę błędu wskazaną w `convergence.order` (usuwając warunek `study_family === "exchange_convergence"`).

- [ ] **Step 4: Run test to verify it passes**

Run: `npm test -w @testlab/verification && npm test -w @testlab/orchestration`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add testlab/portal/verification/src/index.ts testlab/portal/verification/src/convergence.ts testlab/portal/verification/src/physics-validators.ts testlab/portal/orchestration/src/store.ts testlab/portal/verification/test/physics-validators-v4.test.ts
git commit -m "feat(testlab-verification): implement vector norms and 7 first-class physics verdict validators"
```

---

### Task 10: Precyzyjne `watch_paths`, Blokada Auto-Kwalifikacji Atrap i Kanoniczne Pakiety Badań Fizycznych `Release Gate v1` w Git

**Files:**
- Modify: `testlab/portal/orchestration/src/impact.ts:13-105`
- Modify: `testlab/portal/orchestration/src/catalog-loader.ts:1-224`
- Modify: `testlab/portal/orchestration/src/store.ts:13605-13739`
- Modify: `testlab/catalog/repo-suites.json`
- Create: `testlab/adapters/fullmag-scenarios/mx3-demagcube/scenario.yaml`
- Create: `testlab/adapters/fullmag-scenarios/mx3-demagcube/reference.mx3`
- Create: `testlab/adapters/fullmag-scenarios/mx3-demagcube/scenario.py`
- Create: `testlab/adapters/fullmag-scenarios/demag-sphere-analytic/scenario.yaml`
- Create: `testlab/adapters/fullmag-scenarios/demag-sphere-analytic/scenario.py`
- Create: `testlab/adapters/fullmag-scenarios/demag-sphere-analytic/observables.py`
- Create: `testlab/adapters/fullmag-scenarios/demag-sphere-analytic/references/analytic_sphere.json`
- Create: `testlab/adapters/fullmag-scenarios/mumag-sp4/scenario.yaml`
- Create: `testlab/adapters/fullmag-scenarios/mumag-sp4/reference.mx3`
- Create: `testlab/adapters/fullmag-scenarios/mumag-sp4/scenario.py`
- Create: `testlab/adapters/fullmag-scenarios/mumag-sp4/references/sp4_reference.json`
- Create: `testlab/portal/orchestration/test/catalog-release-gate-physics.test.ts`

**Interfaces:**
- Consumes: walidator manifestu v4 z Task 1; mostek AST `.mx3` z Task 2; sprzężone skalowanie Airboxa z Task 4; walidatory `series.close`, `field3d.close`, `convergence.order` z Task 9; kolumnę `scenarios.catalog_tier` ze Spec §6.1.
- Produces:
  - Zawężone `DEFAULT_WATCH_PATHS_BY_AREA` w `testlab/portal/orchestration/src/impact.ts` (wyłączenie `crates/fullmag-session/**`, `crates/fullmag-api/**` i niepowiązanych modułów z obszarów `fdm` oraz `fem`)
  - Strażnika fail-closed `verifyCatalogEntryFiles` oraz `loadAndVerifyRepoSuitesCatalog` w `testlab/portal/orchestration/src/catalog-loader.ts` i `syncDeclarativeCatalog` (`store.ts:13605-13739`) rzucającego `CatalogIntegrityError` dla każdego wpisu `repo-suites.json` (`pr_gate` / `release_gate`) bez istniejącego katalogu scenariusza, pliku `entrypoint` lub zweryfikowanego `sha256` pliku referencyjnego
  - 3 pełne, 4-torowe pakiety fizyczne w Git (`mx3-demagcube`, `demag-sphere-analytic`, `mumag-sp4`) zastępujące 3 puste zaślepki `mumag-sp4-*` w `testlab/catalog/repo-suites.json` (razem z `anisenergy-parity-convergence` i `regional-exchange-spatial-convergence` tworzące pakiet fizyczny `Release Gate v1`).

- [ ] **Step 1: Write the failing test**

```typescript
// testlab/portal/orchestration/test/catalog-release-gate-physics.test.ts
import assert from "node:assert/strict";
import test from "node:test";
import { findImpactingFiles, DEFAULT_WATCH_PATHS_BY_AREA } from "../src/impact.js";
import {
  loadAndVerifyRepoSuitesCatalog,
  verifyCatalogEntryFiles,
} from "../src/catalog-loader.js";

test("changes in crates/fullmag-session do not invalidate fdm or fem solver studies", () => {
  const sessionChange = ["crates/fullmag-session/src/store.rs", "apps/control-room/src/app/page.tsx"];
  assert.deepEqual(findImpactingFiles(sessionChange, DEFAULT_WATCH_PATHS_BY_AREA.fdm), []);
  assert.deepEqual(findImpactingFiles(sessionChange, DEFAULT_WATCH_PATHS_BY_AREA.fem), []);
});

test("rejects declarative catalog stub entries lacking scenario.py or reference sha256", () => {
  assert.throws(
    () =>
      verifyCatalogEntryFiles({
        scenario_id: "broken-stub",
        catalog_tier: "release_gate",
        entrypoint: "scenario.py",
      }),
    /CATALOG_MISSING_SCENARIO_PACKAGE/,
  );
});

test("loads all Release Gate v1 4-lane physics scenarios from disk with valid sha256 references", () => {
  const catalog = loadAndVerifyRepoSuitesCatalog();
  for (const id of [
    "anisenergy-parity-convergence",
    "regional-exchange-spatial-convergence",
    "mx3-demagcube",
    "demag-sphere-analytic",
    "mumag-sp4",
  ]) {
    const entry = catalog.scenarios.find((s) => s.scenario_id === id);
    assert.ok(entry, `Missing Release Gate v1 scenario: ${id}`);
    assert.equal(entry.catalog_tier, "release_gate");
  }
  assert.equal(
    catalog.scenarios.some((s) => s.scenario_id === "mumag-sp4-fdm-cpu"),
    false,
  );
});
```

- [ ] **Step 2: Run test to verify it fails**

Run: `npm test -w @testlab/orchestration`
Expected: FAIL (`crates/fullmag-session/src/store.rs` wpada w `DEFAULT_WATCH_PATHS_BY_AREA.fdm`; brak katalogów `mx3-demagcube`, `demag-sphere-analytic`, `mumag-sp4`; obecne stare zaślepki `mumag-sp4-fdm-cpu`).

- [ ] **Step 3: Refine `watch_paths`, enforce fail-closed catalog sync, and author the 3 Git-backed 4-lane physics scenario packages**

- W `testlab/portal/orchestration/src/impact.ts`: usuń `crates/fullmag-session/**` z `fdm` i `fem`, zawężając `packages/fullmag-py/**` do `packages/fullmag-py/src/fullmag/{world,runtime,meshing,importers}/**`.
- W `testlab/portal/orchestration/src/store.ts` (`syncDeclarativeCatalog`) oraz `catalog-loader.ts`: usuń fallback `# Managed by declarative FullMagValid catalog\n`; każdy scenariusz `repo_suite` / `solver` w `repo-suites.json` musi posiadać niepusty plik `entrypoint` na dysku oraz poprawne sumy `sha256` dla wszystkich artefaktów `reference` (rzucając `CATALOG_MISSING_SCENARIO_PACKAGE` / `CATALOG_REFERENCE_SHA_MISMATCH` w trybie fail-closed).
- Utwórz trzy kompletne pakiety w `testlab/adapters/fullmag-scenarios/` i zarejestruj je jako `catalog_tier: "release_gate"` w `testlab/catalog/repo-suites.json` (usuwając martwe `mumag-sp4-fdm-cpu`, `mumag-sp4-fdm-gpu`, `mumag-sp4-fem-cpu`):
  1. **`mx3-demagcube`**: kostka magnetyczna $100\times 100\times 100\ \text{nm}$ ($M_s = 800\ \text{kA/m}$, $A_{\text{ex}} = 13\ \text{pJ/m}$, stan kwiatowy *flower state* z `reference.mx3` i kanonicznym `scenario.py` z `valid_bridge`), 6 wariantów Fullmaga (`fdm_cpu`, `fdm_gpu` FP64/FP32, `fem_cpu` Poisson-Robin & Fredkin-Koehler, `fem_gpu` Poisson-Robin) + `MuMax3 Oracle`, z asercjami `parity.close` na `e_demag_final`, `e_total_final`, `mz_final` oraz `field3d.close` (`max_rel_l2_interior: 0.01`).
  2. **`demag-sphere-analytic`**: jednorodnie namagnesowana kula ferromagnetyczna ($R = 50\ \text{nm}$, $M_s = 800\ \text{kA/m}$, `StudyIR::FieldOnly` + sweep zagęszczenia siatki ze sprzężonym Airboxem), weryfikująca dokładny wynik analityczny $\mathbf{H}_{\text{demag}} = -\frac{1}{3}\mathbf{M}$ oraz $E_{\text{demag}} = \frac{1}{6}\mu_0 M_s^2 V$ (`V = \frac{4}{3}\pi R^3$) z asercją `convergence.order` (`min_order_p: 1.8`).
  3. **`mumag-sp4`**: pełny NIST µMAG Standard Problem #4 ($500\times 125\times 3\ \text{nm}$, Permalloy $M_s = 800\ \text{kA/m}$, $A_{\text{ex}} = 13\ \text{pJ/m}$: Etap 1 relaksacja do stanu S, Etap 2 pole przełączające $\mu_0 \mathbf{H}_1 = (-24.6, 4.3, 0.0)\ \text{mT}$) obejmujący wszystkie **4 tory** (`fdm_cpu`, `fdm_gpu`, `fem_cpu`, `fem_gpu`) + `MuMax3 Oracle`, z asercjami `field3d.close` dla stanu S, `series.close` dla trajektorii $\langle m_x(t) \rangle, \langle m_y(t) \rangle$ (`max_switch_time_err_s: 2.5e-11`) oraz `numeric.close` dla czasu przejścia $\langle m_x \rangle = 0$.

- [ ] **Step 4: Run full workspace tests to verify everything passes**

Run: `npm test --prefix testlab && PYTHONPATH=packages/fullmag-py/src:testlab/workers/solver/python python3 -m pytest packages/fullmag-py/tests/test_mx3_valid_bridge.py testlab/workers/solver/python/ -v`
Expected: PASS (wszystkie pakiety TypeScript w `testlab/` oraz wszystkie testy Pythona mostka `.mx3`, harnessu 13 rodzin `StudyIR` i komparatora 3D `field3d.close` zielone).

- [ ] **Step 5: Commit**

```bash
git add testlab/portal/orchestration/src/impact.ts testlab/portal/orchestration/src/store.ts testlab/portal/orchestration/src/catalog-loader.ts testlab/catalog/repo-suites.json testlab/adapters/fullmag-scenarios/mx3-demagcube testlab/adapters/fullmag-scenarios/demag-sphere-analytic testlab/adapters/fullmag-scenarios/mumag-sp4 testlab/portal/orchestration/test/catalog-release-gate-physics.test.ts
git commit -m "feat(testlab-catalog): enforce fail-closed catalog sync, refine watch_paths, and add 4-lane Release Gate v1 physics studies"
```
