# Projekt: MuMax3 Oracle jako źródło wartości referencyjnych (OVF / Zarr + dynamiczny `parity.close` i kalibracja)

**Data:** 2026-12-10
**Obszar:** `testlab/contracts`, `testlab/workers/solver` (`mumax3-oracle.ts`, `ovf-parser.ts`, `fullmagvalid_harness.py`), `testlab/portal/orchestration`, `testlab/portal/api`, `testlab/portal/web`
**Skala:** Projekt przekrojowy (kontrakty + adapter MuMax3 + harness Fullmag + orkiestracja/API + UI Kreatora/Definicji/Kampanii)
**Status:** Zatwierdzony przez użytkownika 2026-12-10

---

## 1. Intencja i cel (Why)

W praktycznej walidacji fizycznej (np. relaksacja w polu zewnętrznym, układy domenowe, wielowarstwy, geometrie z demagnetyzacją) wartości końcowe — takie jak średnia magnetyzacja `m.average()` czy poszczególne składniki energii — często nie mają zamkniętego wzoru analitycznego i w skrypcie `.mx3` nie ma instrukcji `expect()`. W takich scenariuszach punktem odniesienia (wzorcem) dla wszystkich realizacji Fullmaga (FDM CPU/GPU, FEM CPU/GPU, FP32/FP64) jest sam wynik symulacji **MuMax3**.

Docelowo platforma FullMagValid ma wspierać pełne testowanie zgodności (parity) MuMax3 ↔ Fullmag:
- **Etap 1 (ten projekt):** skalarne obserwable końcowe (`m.average()` → `mx_final`, `my_final`, `mz_final`, `m_norm_final` oraz energie `e_total_final`, `e_ex_final`/`e_exch_final`, `e_demag_final`, `e_ani_final`, `e_ext_final`), odczytywane automatycznie z plików `.ovf`, `table.txt` i bezpiecznego epilogu MuMax3 oraz z `steps` / `final_magnetization` / `.zarr` po stronie Fullmaga.
- **Etap 2 (kolejny krok, fundament przygotowany w Etapie 1):** porównanie przestrzenne 3D całego pola `m(r)` (L2 / L∞ na siatce `.ovf` ↔ `.zarr` / FEM) w oparciu o artefakty `final_m.ovf`, `ovf_summary.json` i `final_m_summary.json`.

---

## 2. Podejścia (Approaches)

Rozważono trzy modele wiązania wyników MuMax3 z kryteriami weryfikacji Fullmaga:

1. **Wyłącznie dynamiczny wzorzec kampanii (`parity.close` z `baseline.source: "oracle_mumax3"`)**
2. **Wyłącznie jednorazowa kalibracja („Uruchom MuMax3 → zapisz liczby jako `numeric.close`”)**
3. **Połączenie 1 + 2 (WYBRANE przez użytkownika)**:
   - Główny mechanizm: dynamiczne kryteria `parity.close` (`baseline.source: "oracle_mumax3"`) z automatycznym odczytem `.ovf` + `table.txt` + energii (MuMax3) oraz `steps` / `final_magnetization` / `.zarr` (Fullmag), działające zarówno w kampaniach porównawczych, jak i w pojedynczych biegach (z cache MuMax3 po `script_sha256`).
   - Dodatkowo w zakładce Definicja: karta kalibracji **„Wyznacz wartości końcowe w MuMax3”**, która uruchamia pojedynczy bieg MuMax3 Oracle (lub ładuje wynik dla bieżącego `reference.mx3`), wyświetla zmierzone wartości z checkboxami wyboru i pozwala ustawić je jako dynamiczne `parity.close` albo zamrozić jako stałe `numeric.close` z pełnym provenance (`oracle_run_id`, `oracle_artifact_path`, `oracle_artifact_sha256`, `source: "mumax3_oracle"`).

---

## 3. Wymagania i kontrakty

### 3.1. Natywny parser OVF 2.0 (`testlab/workers/solver/src/ovf-parser.ts` + `mumax3-oracle.ts`)
- Czysty parser TypeScript / Node `Buffer` obsługujący OVF 2.0 `Binary 4`, `Binary 8`, `Text`, z wykrywaniem LE/BE przez wartość kontrolną (`1234567.0` / `123456789012345.0`) i fail-closed przy niezgodności/ucięciu.
- Bezpieczne odkrywanie końcowego pliku magnetyzacji `.ovf` w `study_oracle.out/` (odrzucanie symlinków, wykluczenie `B_ext*`, `H_*`, `E_*`, `regions*`, wybór ostatniej ramki `m`).
- Metryki z końcowego `.ovf` (`valuedim === 3`):
  - aktywne komórki (`|m_i| > 1e-12`): `ovf_mx_final`, `ovf_my_final`, `ovf_mz_final`, `ovf_m_norm_final`,
  - cała siatka: `ovf_grid_mx_final`, `ovf_grid_my_final`, `ovf_grid_mz_final`,
  - diagnostyka: `ovf_active_cells`, `ovf_total_cells`, `ovf_active_fraction`, `ovf_m_norm_max_err`, `ovf_m_rms_x/y/z`, `ovf_masked_geometry`.
- Reguła mapowania `mx_final/my_final/mz_final/m_norm_final`:
  - dla pełnego boxa (`ovf_masked_geometry === false`): `table.txt` (lub `.ovf` gdy brak `table.txt`),
  - dla geometrii z maską (`ovf_masked_geometry === true`): średnia po aktywnych komórkach z `.ovf` (zgodna z Fullmagiem), a średnia z `table.txt` zachowana pod `table_mx_final/table_my_final/table_mz_final`.
- Upload `ovf_summary.json` oraz `final_m.ovf` (jeśli rozmiar ≤ 16 MiB).

### 3.2. Bezpieczny epilog przechwytywania w `mumax3-oracle.ts`
- Analiza wyłącznie kopii roboczej `study_oracle.mx3` po ostatnim `Run`/`Relax`/`Minimize` (niezależnie od `TableAutoSave`/`AutoSave`):
  - dopisz `TableSave()` jeśli brak po ostatnim kroku,
  - dopisz `SaveAs(m, "__fmv_final_m")` jeśli brak `Save(m)`/`SaveAs(m, ...)` po ostatnim kroku,
  - dopisz bezpieczne `print("__FMV_SCALAR__:e_total=", E_total.Get())` (i analogicznie `e_exch`, `e_demag`, `e_anis`, `e_ext` = `E_Zeeman.Get()`) — bez `TableAdd` i z zachowaniem reguły DMI (`e_ex_final` tylko bez DMI).
- `script_sha256` pozostaje hashem oryginalnego `reference.mx3`; `oracle_execution.json` zapisuje `auto_capture_epilogue`, `executed_script_sha256` i `oracle_capture_version: "ovf_epilogue_v2"`.

### 3.3. Fullmag harness (`testlab/workers/solver/python/fullmagvalid_harness.py`)
- Zawsze emituj `m_norm_final` w `observables.json`.
- Fallback średniej magnetyzacji z `res.final_magnetization` (aktywne punkty `|m_i| > 1e-12`) oraz z ostatniej klatki `.zarr` w `stage_out_dir`, gdy brak `mx/my/mz` w `final_step`.
- Emituj lekki artefakt `final_m_summary.json`.

### 3.4. Kontrakty, Orkiestracja i API (`contracts`, `store.ts`, `server.ts`)
- Opcjonalne pola `oracle_run_id`, `oracle_artifact_path`, `oracle_artifact_sha256` w `NumericCloseAssertion.reference` (bez kolizji z `reference.sha256`), plus `hasOracleParityAssertions(assertions)`.
- Uprawnienie biegu MuMax3 jako bazy Oracle: `solver_engine === "mumax3" && execution_status === "completed" && fidelity_status !== "diverged"` (i zaliczone `solver.completed`, jeśli obecne) — umożliwia rekalibrację i scenariusze mieszane przy zachowaniu zakazu cache dla `diverged`.
- Naprawa `isCurrentBaseline` w `store.ts` (odczyt `baseline.field` z fallbackiem na `actual.field`).
- Pomijanie pustych wpisów `oracle_result_cache` (`observables_json == "{}"`) oraz oznaczanie nowych wpisów `capture_version: "ovf_epilogue_v2"`.
- Obsługa `parity.close (oracle_mumax3)` przy `campaignId === null` przez lookup pasującego `script_sha256` w `oracle_result_cache`.
- Fail-closed w `createComparisonCampaign`: `include_mumax3_oracle === false` przy `parity.close (oracle_mumax3)` zwraca `ValidationError`; brak `reference.mx3` zwraca `ValidationError`; `undefined` domyślnie staje się `true`.
- Nowy endpoint `GET /api/studies/:scenarioId/oracle-reference?version_id=<optional>`.

### 3.5. UI (`StudyDefinitionTab.tsx`, `StudyWizard.tsx`, `StudyVariantsCampaignTab.tsx`, `studyDefinitionDraft.ts`)
- Przełącznik `Stała wartość (numeric.close)` ↔ `Wzorzec MuMax3 (parity.close)` w tabeli kryteriów, podgląd zmierzonej wartości `Oracle: ...`, edycja `baseline.field` i usuwanie wierszy `parity.close`.
- Presety `+ m.average() z MuMax3` (`atol=1e-3, rtol=0`) i `+ Energie z MuMax3` (`atol=1e-24, rtol=1e-2`, świadome DMI).
- Karta kalibracji MuMax3 Oracle w `StudyDefinitionTab` z checkboxami wyboru (domyślnie `mx/my/mz_final` + niezerowe energie; zerowe odznaczone), przyciskiem uruchomienia MuMax3 oraz akcjami „Ustaw jako dynamiczne kryteria MuMax3” i „Zamroź jako stałe”.
- Automatyczne włączenie i blokada odznaczenia MuMax3 Oracle w zakładce Warianty i Kreatorze Krok 3, gdy scenariusz zawiera kryteria `oracle_mumax3`.
