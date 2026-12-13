# FullMagValid v4 — Indeks Pakietu Audytowego, Specyfikacji i Map Drogowych Wdrożenia Produkcyjnego (`M1 → M5`)

**Data:** 2026-12-12  
**Status:** Zweryfikowany pakiet wykonawczy gotowy do integracji w izolowanych worktree Git  
**Zakres:** Kompletny przegląd produkcyjny platformy kwalifikacji wydań, walidacji fizycznej 4 torów (`FDM CPU`, `FDM GPU`, `FEM CPU`, `FEM GPU` × `FP32`/`FP64` + wyrocznia `MuMax3`) oraz zautomatyzowanego nagrywania i strażnika jakości UI (`Stage Recorder` + `GuardianSuite`) dla projektu Fullmag.

---

## 1. Mapa Dokumentacji Pakietu FullMagValid v4

Niniejszy indeks spina sześć komplementarnych dokumentów inżynierskich prowadzących od dowodów z kodu i żywej instancji produkcyjnej (`https://valid.fullmag.mzelent.pl:8443`), przez zamrożoną specyfikację architektoniczną v4, aż po trzy wykonywalne plany TDD (łącznie **31 atomowych zadań implementacyjnych**):

| Warstwa | Dokument w repozytorium | Rola i zawartość |
| :--- | :--- | :--- |
| **Audyt 1 — Biznes, Hub, Operacje i Fizyka** | [`docs/audits/2026-12-12-fullmagvalid-business-and-physics-audit.md`](2026-12-12-fullmagvalid-business-and-physics-audit.md) | Diagnoza dojrzałości biznesowej, wąskich gardeł SQLite/RAM/Provisionera, luk protokołu CI/RBAC/DR oraz rygoru fizycznego 4 torów solvera, translatora `.mx3`, skalowania Airboxa FEM i walidacji pól 3D `OVF 2.0 ↔ Zarr`. |
| **Audyt 2 — Live UI/UX, WCAG 2.2 AA i Authoring** | [`docs/audits/2026-12-12-fullmagvalid-ui-ux-and-authoring-audit.md`](2026-12-12-fullmagvalid-ui-ux-and-authoring-audit.md) | Dowody z inspekcji żywego portalu (`750+` przebiegów, badanie `mx3-demagcube`), audyt kontrastu Catppuccin Mocha/Latte, nawigacji klawiaturowej, utraty fokusu i `package_files`, budżetu pionowego `1440×900` oraz martwego toru UI E2E. |
| **Specyfikacja Architektoniczna v4** | [`docs/superpowers/specs/2026-12-12-fullmagvalid-v4-production-and-stage-recorder-design.md`](../superpowers/specs/2026-12-12-fullmagvalid-v4-production-and-stage-recorder-design.md) | Zamrożony kontrakt v4: migracja SQLite `012`, czteropasowa kolejka `provision_jobs`, pula `valid-slot-1..K`, seedowanie OpenAPI v2, rejestrator `Ctrl + Click` (Mode A + Mode B), 5-silnikowy `GuardianSuite`, mostek AST `.mx3`, 13 rodzin `StudyIR`, 7 walidatorów fizycznych i `ReleaseQualificationReceipt.v1`. |
| **Plan 1 — Hub, Provisioner, Bezpieczeństwo i DR** | [`docs/superpowers/plans/2026-12-12-fullmagvalid-hub-infra-and-ops-plan.md`](../superpowers/plans/2026-12-12-fullmagvalid-hub-infra-and-ops-plan.md) | **9 zadań TDD (`Task 1..Task 9`):** migracja `012`, trwałe `provision_jobs`, `SlotPoolManager`, `RefcountedNetworkRegistry` Multi-GPU, paginacja kursorowa `< 15 ms`, strumieniowy `artifacts-stream` `< 4 MiB`, `ReleaseQualificationReceipt.v1` w `release.yml`, 4-poziomowy RBAC + zasada dwóch par oczu oraz rollback SQLite w `update-hub.ps1`. |
| **Plan 2 — Fizyka 4 Torów, AST `.mx3` i Walidatory** | [`docs/superpowers/plans/2026-12-12-fullmagvalid-physics-and-4lane-validators-plan.md`](../superpowers/plans/2026-12-12-fullmagvalid-physics-and-4lane-validators-plan.md) | **10 zadań TDD (`Task 1..Task 10`):** kontrakty 7 asercji fizycznych, `fullmag.importers.mx3.valid_bridge`, atestacja `FemGpuExecutionReceipt.v1` i `stages_provenance[1..N]`, sprzężony Airbox $R_{\text{air}}(s_k)$, bramka `blocked_by_fidelity`, 13 rodzin `StudyIR` (`until = 0.0`), komparator 3D `fullmagvalid_field3d.py` i pakiety `Release Gate v1`. |
| **Plan 3 — UI Stage Recorder, GuardianSuite i UX** | [`docs/superpowers/plans/2026-12-12-fullmagvalid-ui-stage-recorder-and-guardian-plan.md`](../superpowers/plans/2026-12-12-fullmagvalid-ui-stage-recorder-and-guardian-plan.md) | **12 zadań TDD (`Task 1..Task 12`):** naprawa błędów live i WCAG 2.2 AA portalu (`B-01..B-12`, `M-01..M-07`), haki `window.__FULLMAG_TEST_HOOKS__`, seedowanie OpenAPI v2 + Playwright `1.65.2`, `GuardianSuite(Page \| Frame)`, `FullmagRecorderAgent` + `Stage 0 Auto-Seed` (`.py`/`.fms`), kompilator `ui_stages[]`, Mode B WSS Relay, `@testlab/cli` v4 Mode A i pakiety UI w `repo-suites.json`. |

---

## 2. Macierz Śledzenia Blokad Produkcyjnych (`Audyt → Spec v4 → Plan i Zadanie`)

Każdy bloker `P0` zidentyfikowany w obu raportach audytowych posiada jednoznaczne rozwiązanie architektoniczne w Specyfikacji v4 oraz konkretne zadania z testami regresyjnymi w planach wykonawczych:

| ID | Bloker produkcyjny (dowód z kodu / live UI) | Sekcja Spec v4 | Plan i zadania realizujące |
| :--- | :--- | :--- | :--- |
| **BLK-01** | Ulotna kolejka `provisionJobs` w RAM Huba, jednowątkowy `fullmag-provisioner`, nieograniczone worktree `_valid-<sha>` z `git worktree remove --force` i rozłączanie sieci sąsiedniej karty Multi-GPU. | `§2.1–2.3`, `§6.1` | **Plan 1:** `Task 1`, `Task 2`, `Task 3`, `Task 4` |
| **BLK-02** | Blokady pętli zdarzeń Huba (`DatabaseSync` N+1 `hydrateAttemptsForRun` na `750+` runach, synchroniczny zapis `last_used_at`), mutacja katalogu `artifacts/packages/<sha256>/` i buforowanie `512 MiB` Base64 w RAM. | `§1.4`, `§6.2` | **Plan 1:** `Task 5`, `Task 6` · **Plan 3:** `Task 2` |
| **BLK-03** | Martwa integracja CI (`401/403` w `fullmagvalid_report.py`, `404` na `GET /api/ci/runs/:suite_run_id`, brak `target_commit` w `tickSchedules`, ucięcie `300` plików diffu GitHub, brak blokady w `release.yml`, auto-kwalifikacja pustych stubów `repo-suites.json`). | `§6.3` | **Plan 1:** `Task 1`, `Task 7` · **Plan 2:** `Task 10` · **Plan 3:** `Task 12` |
| **BLK-04** | Martwy tor UI Control Room (stare endpointy v1 w `FullmagUiTargetObserverAdapter`, brak seedowania sesji OpenAPI v2, Playwright `1.52.0`, brak `init: true` i `shm_size`, brak pakietu `control-room-workspace-smoke`). | `§2.4–2.6`, `§6.3.2` | **Plan 3:** `Task 4`, `Task 5`, `Task 12` |
| **BLK-05** | Brak ergonomicznego nagrywania testów UI i automatycznej kontroli czytelności (`CSP: frame-ancestors 'self'`, `runner-ui` za NAT, kontrole `staged` w `.fm-inspector`, kontrast tekstu na szkle `.fm-glass` nad WebGL). | `§3.1–3.5`, `§4.1–4.3` | **Plan 3:** `Task 1`, `Task 6`, `Task 7`, `Task 8`, `Task 9`, `Task 10`, `Task 11` |
| **BLK-06** | Regexowy `analyzeMx3Source` fabrykujący Permalloy ($A_{\text{ex}}=13\ \text{pJ/m}$ przy `Aex=0`), $\alpha=0.02$ zamiast $0.0$, błędne $\gamma$, brak blokady przy `unsupported` oraz niejednoznaczność uśredniania `m.Average()` vs ważenia momentem $M_s dV$. | `§5.1`, `§5.3` | **Plan 2:** `Task 1`, `Task 2`, `Task 5`, `Task 6` |
| **BLK-07** | Brak weryfikacji `FemGpuExecutionReceipt.v1` (`hybrid_cpu_poisson` nieodróżniane od `device_resident`), nadpisywanie proweniencji wieloetapowej ostatnim etapem, blokada `fdm_multilayer` i stały promień Airboxa niszczący rząd zbieżności FEM. | `§5.2` | **Plan 2:** `Task 3`, `Task 4` |
| **BLK-08** | Zablokowane 9 z 13 rodzin `StudyIR` (`until=None`, fałszywy wymóg niepustego `steps`), brak `e_dmi`/`e_rotated_dmi`, sztywne `32×20×6 nm` w `anisenergy`, ignorowane `assertion.norm` i brak komparatora pól 3D `OVF 2.0 ↔ Zarr`. | `§5.3–5.5` | **Plan 2:** `Task 6`, `Task 7`, `Task 8`, `Task 9` |
| **BLK-09** | Defekty żywego portalu i `@testlab/cli`: utrata fokusu co znak w tabeli kryteriów (`B-02`), utrata `package_files` przy `Nowa wersja` (`B-01`), błędne oznaczenie GPU jako `CPU` (`B-04`), złamany kontrast WCAG 2.2 AA (`1.80:1`, `B-08/B-09`), pułapka `Tab` i głód przestrzeni na `1440×900` (`B-10..B-12`). | `§6.5.4`, `§6.6` | **Plan 3:** `Task 2`, `Task 3`, `Task 10`, `Task 11` |
| **BLK-10** | Luki bezpieczeństwa i DR: brak ról `viewer`/`scientific_reviewer` i zasady dwóch par oczu, nadpisywanie roli przy OAuth, twarde `DELETE` historii, trwała blokada GPU `held_reconciling` oraz brak rollbacku SQLite w `update-hub.ps1`. | `§6.1`, `§6.4`, `§6.5` | **Plan 1:** `Task 1`, `Task 8`, `Task 9` |

---

## 3. Sekwencja Kamieni Milowych `M1 → M5` i Graf Zależności Międzyplanowych

Kolejność wdrożenia minimalizuje konflikty w plikach współdzielonych (`testlab/contracts/src/types.ts`, `testlab/portal/orchestration/src/store.ts`, `testlab/portal/api/src/server.ts`, `testlab/catalog/repo-suites.json`). Po domknięciu fundamentu **`M1`** na gałęzi `master`, ścieżki fizyczna i UI mogą być rozwijane równolegle w osobnych, zarejestrowanych worktree Git.

```mermaid
flowchart TD
    M1["M1: Fundament Danych, Kolejki, Slotów i Bezpieczeństwa<br/>(Plan 1: Tasks 1–6, 8–9)"]
    M2A["M2-UI-A: Remont Portalu Live & WCAG 2.2 AA<br/>(Plan 3: Tasks 1–3)"]
    M2B["M2-UI-B: OpenAPI v2 Runner, Playwright 1.65.2 & GuardianSuite<br/>(Plan 3: Tasks 4–7)"]
    M3["M3: Stage Recorder (Mode A + Mode B), Kompilator & CLI v4<br/>(Plan 3: Tasks 8–11)"]
    M4A["M4-PHYS-A: Kontrakty Fizyki, AST .mx3, 4-Lane Receipts & 13 Rodzin StudyIR<br/>(Plan 2: Tasks 1–6)"]
    M4B["M4-PHYS-B: Izolacja Zarr, field3d.close & 7 Silników Asercji<br/>(Plan 2: Tasks 7–9)"]
    M5["M5: Katalog Bramek Git, ReleaseQualificationReceipt.v1 & Kwalifikacja Wydania<br/>(Plan 2: Task 10 + Plan 3: Task 12 + Plan 1: Task 7)"]

    M1 --> M2A
    M1 --> M2B
    M1 --> M4A
    M2A --> M3
    M2B --> M3
    M4A --> M4B
    M3 --> M5
    M4B --> M5
```

### Szczegółowy rozkład zadań na kamienie milowe

1. **`M1` — Fundament Huba, Pula `valid-slot-1..K`, Wydajność SQLite/RAM, RBAC i DR** *(ścieżka krytyczna — scalić jako pierwszą)*:
   - **Plan 1 `Task 1`:** Addytywna migracja SQLite `012_fullmagvalid_v4_platform_and_stage_recorder`, wspólne typy `@testlab/contracts` (`VALID_TOKEN_SCOPES` z `ci:ingest` i `ui:recorder`, `RbacRole`, `CatalogTier`, `VisualHygieneVerdict`, `ProvisionJobLane`), zachowanie `rbac_role` przy OAuth oraz `expires_at` tokenów.
   - **Plan 1 `Task 2–4`:** Trwała 4-pasowa kolejka `provision_jobs` w SQLite (`fast_rpc`, `cleanup`, `reconcile`, `build_up`) + helper `dispatchFastRpcToProvisioner`, bezwyciekowy `SlotPoolManager` (`valid-slot-1..K`, `WARM_IDLE -> PROMOTING_FRONTEND`, strażnik `< 20 GiB`) oraz `RefcountedNetworkRegistry` Multi-GPU.
   - **Plan 1 `Task 5–6`:** Paginacja kursorowa `listRunsPage` (`< 15 ms` przy `10 000` runach), `ActivityTouchBuffer`, plikowe `series.json` w `oracle_result_cache`, niemutowalne `artifacts/campaigns/<id>/`, strumieniowy `PUT /api/workers/attempts/:id/artifacts-stream` (`< 4 MiB` RAM) i `RetentionGcLoop`.
   - **Plan 1 `Task 8–9`:** 4-poziomowy RBAC, zasada dwóch par oczu (`scientific_reviews`), miękka archiwizacja, `security_audit_log`, `TokenBucketRateLimiter`, auto-reconciler GPU `held_reconciling`, alerty Webhook, rollback SQLite w `update-hub.ps1` oraz atomowy `backup-restore.mjs`.
2. **`M2` — Naprawa Portalu Live/WCAG 2.2 AA, Odblokowanie UI E2E na OpenAPI v2 i `GuardianSuite`** *(równolegle z `M4` po scaleniu `M1`)*:
   - **Plan 3 `Task 1–3`:** Schematy `ui_seed` / `ui_stages[]` / `composeUiAttemptVerdict`, dziedziczenie `package_files`, naprawa odczytu GPU/regresji/świeżości/stronicowania w portalu, usunięcie `CommandRibbon.tsx`, pełny remont kontrastu WCAG 2.2 AA (`>= 4.8:1`), stabilny `rowKey`, `<NumericDraftInput />`, dostępność klawiaturowa/ARIA oraz budżet pionowy `>= 580 px` na `1440×900`.
   - **Plan 3 `Task 4–7`:** Opt-in `window.__FULLMAG_TEST_HOOKS__` w Control Room, `seedControlRoomSession` + `SessionScopeTracker`, Playwright `1.65.2` (`init: true`, `shm_size: "2gb"`, `swiftshader`/`nvidia_egl`), 5-Gate Readiness, `FullmagV2UiTargetObserverAdapter`, 5-silnikowy `GuardianSuite(Page | Frame)` z mapami ciepła PNG oraz 6 deterministycznych barier rewizji API v2 (zero `waitForTimeout`).
3. **`M3` — Zunifikowany Stage Recorder (`Ctrl + Click` Mode A + Mode B), Kompilator i `@testlab/cli` v4**:
   - **Plan 3 `Task 8–11`:** `FullmagRecorderAgent` + `FullmagRecorderSessionHost` (`Stage 0 Auto-Seed` `.py`/`.fms` + zaufany klik `modifiers: 0`, `ModelDriftGuard`), kompilator `compileUiStagesToPlaywrightSpec()` z zachowaniem bloków `// @testlab-custom-start`, Mode B Outbound WSS Relay (`runner-ui` za NAT ↔ Hub), `<StageRecorderRail>`, `<UiStageStudioTab>` z kolorowaniem TypeScript oraz `@testlab/cli` v4 (`Bearer fmv_...`, pełny `pull`/`publish`, Mode A Same-Origin Loopback Multiplexer).
4. **`M4` — Rygor Naukowy 4 Torów, Importer AST `.mx3`, 13 Rodzin `StudyIR` i `field3d.close`** *(równolegle z `M2–M3` po scaleniu `M1`)*:
   - **Plan 2 `Task 1–6`:** Schematy 7 asercji fizycznych i pokwitowań GPU, `fullmag.importers.mx3.valid_bridge` na pasie `fast_rpc` + naprawa stałych fallbacku, twarda kontrola `FemGpuExecutionReceipt.v1` i `stages_provenance[1..N]`, wsparcie `fdm_multilayer`, sprzężone skalowanie Airboxa $R_{\text{air}}(s_k) = R_{\text{air},0}s_k^\beta$, bramka fail-closed `blocked_by_fidelity`, uszczelnienie `lookupOracleCache`, odblokowanie wszystkich 13 rodzin `StudyIR` (`until = 0.0`), `e_dmi`/`e_rotated_dmi`, parametryczne zachowanie energii i podwójne uśrednianie `M_s`.
   - **Plan 2 `Task 7–9`:** Izolacja surowych katalogów `.zarr` w `TESTLAB_SCRATCH_DIR`, eksport `fem_mesh_ir.json` przez `_fullmag_core.extract_fem_mesh_ir_json`, ramka świata `xmin..zmax` w `ovf-parser.ts`, lokalny komparator 3D `fullmagvalid_field3d.py` (`OVF 2.0 ↔ Zarr`) oraz wpięcie wszystkich 7 silników asercji fizycznych w `@testlab/verification` i `TestLabStore`.
5. **`M5` — Kanoniczny Katalog Bramek Git, Autorytatywne CI i `ReleaseQualificationReceipt.v1`**:
   - **Plan 2 `Task 10` + Plan 3 `Task 12`:** Zawężenie `DEFAULT_WATCH_PATHS_BY_AREA`, fail-closed `verifyCatalogEntryFiles` / `syncDeclarativeCatalog` odrzucający puste atrapy oraz zastąpienie wszystkich martwych stubów w `testlab/catalog/repo-suites.json` kompletnymi pakietami fizycznymi (`mx3-demagcube`, `demag-sphere-analytic`, `mumag-sp4` obok `anisenergy-parity-convergence` i `regional-exchange-spatial-convergence`) oraz UI (`fullmag-control-room-smoke`, `control-room-workspace-e2e`).
   - **Plan 1 `Task 7`:** Ingest `fullmagvalid_report.py` z tokenem `ci:ingest`, obsługa `SuiteRun` w `GET /api/ci/runs/:id`, przypięcie `latest_remote_master` w `tickSchedules`, fallback `git_diff_files` po `fast_rpc`, `Eksportuj jako PR do Git`, archiwum `dossier.zip` oraz blokujący krok `verify_fullmagvalid_release_gate.py` (`ReleaseQualificationReceipt.v1`) w `.github/workflows/release.yml`.

### Zasady bezkolizyjnej pracy równoległej w worktree (`AGENTS.md`)

- Każdy strumień wykonawczy pracuje wyłącznie we własnym zarejestrowanym worktree `<project-root>/worktrees/<task-id>` (`python3 -B scripts/fullmag_storage.py register`) z własną grupą Docker Compose `fullmag-worktree-<worktree_id>`.
- Weryfikacja zmian w `apps/control-room` (Plan 3 `Task 4`) odbywa się wyłącznie wewnątrz kontenera `frontend` grupy Compose tego worktree; weryfikacja Rust/PyO3 nie może nigdy zapisywać do in-tree `<worktree>/target`.
- Przy równoległej realizacji `M2/M3` (Plan 3) i `M4` (Plan 2) po scaleniu `M1` zalecana kolejność integracji zmian w `testlab/contracts/src/types.ts` i `testlab/portal/orchestration/src/store.ts`: najpierw scalić kontrakty typów obu ścieżek (`Plan 2 Task 1` + `Plan 3 Task 1`), a aktualizację `testlab/catalog/repo-suites.json` zamknąć wspólnie w kamieniu `M5` (`Plan 2 Task 10` + `Plan 3 Task 12`), tak aby strażnik `verifyCatalogEntryFiles` od pierwszej chwili widział zero pustych atrap zarówno dla fizyki, jak i dla UI.
- Po każdym scalonym PR obowiązuje pełne sprzątanie zasobów grupy przez `just worktree-close <task_id> <owner> <purpose>` oraz `git worktree remove` (bez `--force`).

---

## 4. Twarde Kryteria Wyjścia Wdrożenia Produkcyjnego (Production Exit Criteria)

Platforma FullMagValid v4 uzyskuje status produkcyjnego strażnika wydań Fullmaga po łącznym potwierdzeniu następujących mierzalnych bramek akceptacyjnych:

1. **Wydajność i stabilność Huba:** `store.listRunsPage({ limit: 50, view: "summary" })` wykonuje się w **`< 15 ms`** przy `10 000` zasianych rekordach `lab_runs`; strumieniowy upload `256 MiB` przez `PUT /api/workers/attempts/:id/artifacts-stream` utrzymuje bufor strumienia **`< 4 MiB`** (przyrost RSS `< 16 MiB`) i czyści pliki `.tmp` przy błędnym `X-Content-Sha256`.
2. **Zero wycieków slotów i izolacja Multi-GPU:** 20 kolejnych przebiegów na różnych SHA w puli `valid-slot-1..K` pozostawia dokładnie `<= K` worktree i grup `fullmag-worktree-valid-slot-*` (zero osieroconych `_valid-*` / `_eval-*`, zero wywołań `--force`); przejście `WARM_IDLE (--headless) -> UI` automatycznie promuje usługę `frontend:8080`, a zakończenie jednej z dwóch równoległych prób Multi-GPU nie rozłącza sieci drugiej karty (również po restarcie `fullmag-provisioner`).
3. **Higiena wizualna i dostępność Portalu oraz Control Room:** Portal FullMagValid osiąga kontrast **`>= 4.8:1`** (WCAG 2.2 AA) w motywach Mocha i Latte, zero pułapek klawiatury `Tab`, `>= 580 px` wysokości sceny roboczej na `1440×900` i nieniszczącą edycję wersji/kryteriów; pakiety `fullmag-control-room-smoke` oraz `control-room-workspace-e2e` przechodzą **`3× PASS`** z rzędu bez ani jednego `waitForTimeout` i z werdyktem `GuardianSuite` `visual_hygiene: "clean"` w macierzy `1440×900` / `1024×768` × `dark` / `light`.
4. **Kwalifikacja naukowa 4 torów i wyroczni MuMax3:** Wszystkie 5 kanonicznych badań fizycznych `Release Gate v1` (`anisenergy-parity-convergence`, `regional-exchange-spatial-convergence`, `mx3-demagcube`, `demag-sphere-analytic`, `mumag-sp4`) przechodzi pełną kampanię **`4 tory Fullmaga + MuMax3 Oracle`** z potwierdzonym `FemGpuExecutionReceipt.v1` (`execution_class == "device_resident"`, `fallback_count == 0`, `hot_loop_compute_h2d_bytes == 0`), kompletnym `stages_provenance[1..N]`, zielonymi asercjami `series.close`, `field3d.close` i `convergence.order` oraz automatyczną blokadą `blocked_by_fidelity` dla każdej nieobsłużonej konstrukcji `.mx3`.
5. **Bezpieczeństwo, DR i autorytatywna bramka wydania:** Czteropoziomowy RBAC zachowuje `rbac_role` przy logowaniu OAuth, zasada dwóch par oczu blokuje samodzielne poluzowanie tolerancji bramek `pr_gate`/`release_gate`, symulowana awaria migracji w `update-hub.ps1` odtwarza przedaktualizacyjny plik SQLite z `PRAGMA integrity_check = ok`, a workflow `.github/workflows/release.yml` odmawia publikacji wydania bez kryptograficznie zweryfikowanego `ReleaseQualificationReceipt.v1`.
