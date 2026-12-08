# FullMagValid v2 — Specyfikacja architektury platformy walidacji i monitoringu regresji

- **Data:** 2026-12-07
- **Status:** Zatwierdzona do wdrożenia (`Wariant A` + decyzje `1a, 2a, 3a` + monitoring świeżości/wpływu zmian)
- **Podstawa audytowa:** czysty `master @ 8e77f2f5c26ca0b24fcbee253c97b120581dcd21` (połączone audyty architektury i wiarygodności werdyktu)

---

## 1. Intencja i nadrzędne wymagania

FullMagValid ewoluuje z dwukanałowego prototypu (`solver_headless` / `ui`) w **centralny rejestr dowodów walidacyjnych Fullmaga** (Wariant A), który:

1. **Gwarantuje fail-closed wiarygodność werdyktów** (Faza 0):
   - Rozbieżność między `requested_commit_sha` a `executed_commit_sha` blokuje `passed` (`infra_error` + `COMMIT_SHA_MISMATCH`) i blokuje zapis do współdzielonego cache (`validation_key = NULL`).
   - Każdy wymagany przypadek w zamrożonej kampanii (`suite_runs` / `pipeline_runs`) musi mieć wynik `passed`; brak/usunięcie/pominięcie wymaganego etapu lub scenariusza daje `failed` (`EMPTY_REQUIRED_STAGE` / `MISSING_REQUIRED_SCENARIO`), nigdy `passed`.
   - `numeric.close` egzekwuje trójstronną zgodność jednostek: obserwacja (`actual`), wzorzec (`reference`) i manifest (`assertion.unit`).
2. **Na bieżąco monitoruje zdalną wersję `remote` (`origin/master` + gałęzie/PR) oraz aktualność i wpływ zmian na każdy test** (wymaganie priorytetowe):
   - Hub cyklicznie (oraz na żądanie i przez fallback węzłów wykonawczych) śledzi bieżący `origin/master` (SHA, data commita, autor, tytuł) oraz aktywne gałęzie/PR-y.
   - Dla każdego scenariusza wylicza stan aktualności i wpływu zmian od ostatniego czystego zweryfikowanego przebiegu (`last_verified_commit_sha` → `remote_head_sha`) na podstawie faktycznych zmienionych plików (`git diff --name-only` / GitHub Compare API) i reguł ścieżek (`watch_paths` / `product_area`, zgodnych ze strukturą `.github/ci-required-paths.json`):
     - **`current` (zielony):** przetestowano dokładnie na bieżącym `remote HEAD` i aktualnej wersji scenariusza.
     - **`stale_unrelated` (żółty/informacyjny):** `remote HEAD` posunął się o N commitów / X czasu, ale zmienione pliki **nie dotykają** obszaru tego testu (np. zmiany w dokumentacji dla testu solvera FDM).
     - **`needs_rerun` (CZERWONY):** zmieniono kod bezpośrednio wpływający na ten test (np. silnik `crates/fullmag-engine/`, `crates/fullmag-fdm-*`, `apps/control-room/` albo zmieniła się sama definicja scenariusza) — test **wymaga bezpośredniego powtórzenia**.
     - **`never_run` / `unknown` (szary):** brak czystego zweryfikowanego przebiegu albo brak dostępu do porównania commitów.
   - Zapewnia akcję 1-kliknięcia: **„Uruchom wszystkie wymagające powtórzenia”** (tylko czerwone testy dotknięte zmianami).
3. **Udostępnia pełną kontrolę wersji SUT, stopniowany dowód i historię na karcie scenariusza** (Wydanie 1):
   - Zawsze widoczny wybór celu: `Najnowszy origin/master` | `Gałąź / PR` | `Dokładny SHA` | `Worktree (stacja)`.
   - Gałąź/`origin/master` rozwiązuje się raz przy zleceniu do 40-znakowego SHA i dziedziczy przez dzieci zestawu/pipeline'u.
   - Stopniowany kontrakt dowodowy (`evidence_tier`):
     - `source_unit`: zgodny SHA źródeł + `worktree_state` (`source_snapshot_sha256` dla `dirty`) + ustrukturyzowane przypadki testowe `cases[]`.
     - `runtime_api`: dodatkowo odczyt `GET /v2/platform/openapi.json` → `x-fullmag-build-identity` (`built_at_utc`, `git_commit`, `worktree_state`, `source_snapshot_sha256`); wartość `"unknown"` dla migawki jawnie oznacza rekord jako `provenance_completeness = "incomplete_snapshot"`.
     - `runtime_solver`: dodatkowo `target_execution_id` nadany przez Fullmag oraz potwierdzony tor `resolved_lane` ∈ `{fdm_cpu, fdm_gpu, fem_cpu, fem_gpu}` z blokadą cichego fallbacku GPU → CPU (`LANE_MISMATCH`).
   - Uruchamianie z portalu istniejących zestawów jednostkowych/kontraktowych (`contract-guard-storage`, `ci-required-unit`, `control-room-api-hygiene`) przez izolowany kontener Docker (`runner-repo`, RO mount, `--network none`, zaufana allowlista z `master`/Huba).
   - Import wyników z CI (`POST /api/ingest/runs` + bezpieczny Hub-side **GitHub Actions Artifact Syncer** z osobnym tokenem `FULLMAGVALID_GITHUB_READ_TOKEN`, bez otwierania portu `8443` poza sieć `150.254.0.0/16`), idempotencja powtórnego raportu vs odrębna próba dla kolejnego `run_attempt`, raportowanie `pull_request.head.sha` w `.github/workflows/contract-guard.yml`.
   - Na karcie scenariusza: zakładka **Historia wyników** (dostępna tabela sortowalna wg W3C APG / Modern Web Guidance), panel regresji (*ostatni porównywalny PASS* → *pierwsza porażka* → *konkretna asercja/przypadek testowy, który zmienił wynik*), osobne akcje **„Powtórz tę kompilację”** i **„Uruchom na aktualnej gałęzi”**, oraz jawne oznaczenie starszych raportów `legacy`.
4. **Rozszerza platformę o macierz regresji i Git-aware GitHub Issues** (Faza 2):
   - Macierz `Scenariusz × Kompilacja/Commit` w podziale na warstwy, cele i 4 tory solverowe.
   - Automat GitHub Issues oznacza regresję dopiero po wcześniejszym porównywalnym `PASS` i zamyka zgłoszenie wyłącznie po potwierdzeniu relacji przodka w historii Git (`compare` → `ahead`), nigdy przez powtórzenie starszego SHA.

---

## 2. Zatwierdzone decyzje architektoniczne

| Obszar | Zatwierdzona decyzja |
|---|---|
| **Architektura ogólna** | Wariant A: Hub = katalog, wersjonowanie, historia, freshness/impact i werdykt; wykonawcy i CI dostarczają wyniki wspólnym kontraktem. |
| **Uprawnienia GitHub na Hubie (1a)** | Rozdzielony dostęp read-only `FULLMAGVALID_GITHUB_READ_TOKEN` (`actions: read`, `contents: read`, `pull_requests: read`) oddzielny od `FULLMAGVALID_GITHUB_ISSUES_TOKEN` (`issues: write`) + fallback snapshotu z węzłów wykonawczych (`runner_nodes`). Zero otwierania zapory na Internet. |
| **Migracja istniejących 86 scenariuszy (2a)** | Scenariusze celujące w `fullmag-*` otrzymują docelowe fail-closed `runtime_api` / `runtime_solver`; neutralne autotesty Huba otrzymują jawny tryb `legacy_compat`; starsze wiersze historii otrzymują `provenance_completeness = "legacy"` bez usuwania danych. |
| **Tożsamość commita PR w CI (3a)** | `.github/workflows/contract-guard.yml` testuje i raportuje `pull_request.head.sha` (zgodne z `ci-required.yml`), dzięki czemu „Powtórz tę kompilację” i cache działają 1:1; podsumowanie regresji jest przypięte do wybranej gałęzi (domyślnie `master`). |
| **Piaskownica `runner-repo` (ustalenie bezpieczeństwa)** | Zestawy `repo_command` wykonują się w efemerycznym kontenerze Docker (`--network none`, RO bind checkoutu, brak `docker.sock`); allowlista `testlab/catalog/repo-suites.json` pochodzi wyłącznie z zaufanego `master`/Huba. |
| **Własność katalogu dla `ci:ingest` (ustalenie architektury)** | Katalog deklaratywny synchronizowany z zaufanego `testlab/catalog/repo-suites.json`; `ci:ingest` nie mutuje definicji katalogu (odrzuca nieznane `scenario_id`), a pakiety z Git są automatycznie `active`. |

---

## 3. Fazy wdrożenia

1. **Faza 0:** Naprawa 3 błędów krytycznych (SHA/cache, fail-closed kampanie, trójstronna weryfikacja jednostek) + propagacja SHA przez `/api/ci/runs` + testy regresyjne.
2. **Wydanie 1:** Migracja SQLite `008`, `TargetRevision` + `runner_nodes`, stopniowane dowody (`source_unit` / `runtime_api` / `runtime_solver`), ciągły monitoring `remote HEAD` i silnik świeżości/wpływu zmian (`current` / `stale_unrelated` / `needs_rerun` RED), `suite_runs`, `attempt_test_cases`, deklaratywny katalog `repo-suites.json`, `runner-repo`, `POST /api/ingest/runs` + GitHub Actions Artifact Syncer + `.github/workflows/contract-guard.yml`, oraz przebudowa UI zgodna z Modern Web Guidance (karta scenariusza z historią, tabelą sortowalną W3C APG, panelem regresji, `<dialog>`, Popover API i URL state).
3. **Faza 2:** Widok **Macierzy regresji**, naprawa Git-aware GitHub Issues (porównywalny PASS + `compare` przodka w Git) oraz rejestracja scenariuszy walidacji fizycznych w katalogu.
