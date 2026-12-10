# Projekt: MuMax3 Oracle jako źródło wartości referencyjnych (OVF / Zarr + dynamiczny `parity.close` i kalibracja)

**Data:** 2026-12-10
**Obszar:** `testlab/contracts`, `testlab/workers/solver` (`mumax3-oracle.ts`, `ovf-parser.ts`, `fullmagvalid_harness.py`), `testlab/portal/orchestration`, `testlab/portal/api`, `testlab/portal/web`
**Skala:** Projekt przekrojowy (kontrakty + adapter MuMax3 + harness Fullmag + orkiestracja/API + UI Kreatora/Definicji/Kampanii)
**Status:** Zatwierdzony przez użytkownika 2026-12-10

---

## 1. Intencja i cel (Why)

W praktycznej walidacji fizycznej (np. relaksacja w polu zewnętrznym, układy domenowe, wielowarstwy, geometrie z demagnetyzacją) wartości końcowe — takie jak średnia magnetyzacja `m.average()` czy poszczególne składniki energii — często nie mają zamkniętego wzoru analitycznego i w skrypcie `.mx3` nie ma instrukcji `expect()`. W takich scenariuszach punktem odniesienia (wzorcem) dla wszystkich realizacji Fullmaga (FDM CPU/GPU, FEM CPU/GPU, FP32/FP64) jest sam wynik symulacji **MuMax3**.

Docelowo platforma FullMagValid ma wspierać pełne testowanie zgodności (parity) MuMax3 ↔ Fullmag:
- **Etap 1 (ten projekt):** skalarne obserwable końcowe (`m.average()` → `mx_final`, `my_final`, `mz_final`, `m_norm_final` oraz energie `e_total_final`, `e_ex_final`/`e_exch_final`, `e_demag_final`, `e_ani_final`, `e_ext_final`), odczytywane z końcowego `table.txt` i epilogu MuMax3 oraz z metryk solvera Fullmag. Pliki `.ovf`, `final_magnetization` i `.zarr` dostarczają dodatkowej diagnostyki pola.
- **Etap 2 (kolejny krok, fundament przygotowany w Etapie 1):** porównanie przestrzenne 3D całego pola `m(r)` (L2 / L∞ na siatce `.ovf` ↔ `.zarr` / FEM) w oparciu o artefakty `final_m.ovf`, `ovf_summary.json` i `final_m_summary.json`.

---

## 2. Podejścia (Approaches)

Rozważono trzy modele wiązania wyników MuMax3 z kryteriami weryfikacji Fullmaga:

1. **Wyłącznie dynamiczny wzorzec kampanii (`parity.close` z `baseline.source: "oracle_mumax3"`)**
2. **Wyłącznie jednorazowa kalibracja („Uruchom MuMax3 → zapisz liczby jako `numeric.close`”)**
3. **Połączenie 1 + 2 (WYBRANE przez użytkownika)**:
   - Główny mechanizm: dynamiczne kryteria `parity.close` (`baseline.source: "oracle_mumax3"`) z końcowymi metrykami `table.txt` i energiami MuMax3 oraz z metrykami solvera Fullmag, działające zarówno w kampaniach porównawczych, jak i w pojedynczych biegach (z cache MuMax3 po `script_sha256`).
   - Dodatkowo w zakładce Definicja: karta kalibracji **„Wyznacz wartości końcowe w MuMax3”**, która uruchamia pojedynczy bieg MuMax3 Oracle (lub ładuje wynik dla bieżącego `reference.mx3`), wyświetla zmierzone wartości z checkboxami wyboru i pozwala użyć ich dla odpowiadającego im `reference.mx3`. Można ustawić dynamiczne `parity.close` albo zamrozić wartości jako stałe `numeric.close` z pełnym provenance (`oracle_run_id`, `oracle_artifact_path`, `oracle_artifact_sha256`, `source: "mumax3_oracle"`).

---

## 3. Wymagania i kontrakty

### 3.1. Natywny parser OVF 2.0 (`testlab/workers/solver/src/ovf-parser.ts` + `mumax3-oracle.ts`)
- Parser TypeScript / Node `Buffer` obsługuje prostokątny OVF 2.0 `Binary 4`, `Binary 8` i `Text`. Format binarny OVF 2.0 używa little endian. Obsługa big endian jest rozszerzeniem zgodności rozpoznawanym przez wartość kontrolną. Kroki siatki są przeliczane z `meshunit` na metry. [Specyfikacja NIST OVF 2.0](https://math.nist.gov/oommf/doc/userguide21a1/userguide-xml/sec_ovf20format.html)
- Epilog zapisuje magnetyzację do dedykowanego pliku w katalogu wyników próby. Adapter weryfikuje tożsamość końcowego pliku i odrzuca dowiązania symboliczne.
- Metryki z końcowego `.ovf` (`valuedim === 3`):
  - aktywne komórki (`|m_i| > 1e-12`): `ovf_mx_final`, `ovf_my_final`, `ovf_mz_final`, `ovf_m_norm_final`,
  - cała siatka: `ovf_grid_mx_final`, `ovf_grid_my_final`, `ovf_grid_mz_final`,
  - diagnostyka: `ovf_active_cells`, `ovf_total_cells`, `ovf_active_fraction`, `ovf_m_norm_max_err`, `ovf_m_rms_x/y/z`, `ovf_masked_geometry`.
- `mx_final`, `my_final` i `mz_final` przyjmują składowe `m.Average()` z końcowego `table.txt` także dla geometrii z maską. MuMax3 uwzględnia ułamek wypełnienia komórki $g_i$ w przedziale od $0$ do $1$, obliczając $\bar{\mathbf m} = \frac{\sum_i g_i \mathbf m_i}{\sum_i g_i}$ dla bezwymiarowych wektorów $\mathbf m_i$. `m_norm_final` jest normą tego wektora. Gdy tabela nie dostarcza kompletu składowych, epilog odczytuje wszystkie trzy z `m.Comp(i).Average()`. Gdy również tego pomiaru brakuje, średnie bez wag pozostają dostępne jako diagnostyka `ovf_*`. [Dokumentacja uśredniania MuMax3](https://mumax.github.io/api.html#averaging-behavior)
- `oracle_execution.json` zapisuje rozpoznany format końcowego pliku. Dla zweryfikowanego OVF adapter wysyła `ovf_summary.json`, a plik `final_m.ovf` dołącza przy rozmiarze do 16 MiB.

### 3.2. Bezpieczny epilog przechwytywania w `mumax3-oracle.ts`
- Analiza wyłącznie kopii roboczej `study_oracle.mx3` po ostatnim `Run`/`Relax`/`Minimize` (niezależnie od `TableAutoSave`/`AutoSave`):
  - dopisz `TableSave()`, gdy skrypt nie zapisuje tabeli po ostatniej zmianie stanu,
  - zapisz `m` do dedykowanego pliku po wszystkich instrukcjach użytkownika i odczytaj komplet trzech składowych `m.Comp(i).Average()`, aby powiązać pole i pomiar z końcowym stanem,
  - dopisz bezpieczne `print("__FMV_SCALAR__:e_total=", E_total.Get())` (i analogicznie `e_exch`, `e_demag`, `e_anis`, `e_ext` = `E_Zeeman.Get()`) — bez `TableAdd` i z zachowaniem reguły DMI (`e_ex_final` tylko bez DMI).
- `script_sha256` pozostaje hashem oryginalnego `reference.mx3`; `oracle_execution.json` zapisuje `auto_capture_epilogue`, `executed_script_sha256` i `oracle_capture_version: "ovf_epilogue_v2"`.

### 3.3. Fullmag harness (`testlab/workers/solver/python/fullmagvalid_harness.py`)
- Emituj `m_norm_final` w `observables.json`, gdy dostępne są trzy wiarygodne składowe końcowe solvera.
- Odczytuj `res.final_magnetization` lub ostatnią klatkę natywnego Zarr według zapisanych osi. `final_m_summary.json` opisuje źródło pola i diagnostykę. Bez jawnych wag średnia próbek pozostaje diagnostyką i nie wypełnia `mx_final`, `my_final` ani `mz_final`.
- Fullmag może ważyć próbki przez $M_{s,i} V_i$, gdzie $M_{s,i}$ jest magnetyzacją nasycenia w $\mathrm{A/m}$, a $V_i$ jest objętością reprezentowaną przez próbkę w $\mathrm{m^3}$. Interpretacja porównania z MuMax3 wymaga zgodnych wag, na przykład jednorodnego $M_s$ i tej samej definicji geometrii. Zobacz `average_magnetization_components` w [metrykach FEM](../../../backends/fem/cpu/mfem/runtime/step_metrics.cpp) oraz `moment_weighted_average_magnetization` w [metrykach FDM](../../../crates/fullmag-runner/src/scalar_metrics.rs).

### 3.4. Kontrakty, Orkiestracja i API (`contracts`, `store.ts`, `server.ts`)
- Opcjonalne pola `oracle_run_id`, `oracle_artifact_path`, `oracle_artifact_sha256` w `NumericCloseAssertion.reference` (bez kolizji z `reference.sha256`), plus `hasOracleParityAssertions(assertions)`.
- Uprawnienie biegu MuMax3 jako bazy Oracle: `solver_engine === "mumax3" && execution_status === "completed" && fidelity_status !== "diverged"` (oraz dowód zaliczenia każdego zadeklarowanego `solver.completed`) — umożliwia rekalibrację i scenariusze mieszane przy zachowaniu zakazu cache dla `diverged`.
- Porównanie korzysta z dokładnego `baseline.field`. Próbka odczytana awaryjnie z `actual.field` zachowuje oryginalną nazwę i nie zastępuje brakującego pola odniesienia.
- `oracle_result_cache` wymaga spójnych bajtów `observables.json` i wybiera najnowszą zweryfikowaną próbę zawierającą wymagane składowe. Nowe wpisy otrzymują `capture_version: "ovf_epilogue_v2"`.
- Obsługa `parity.close (oracle_mumax3)` przy `campaignId === null` przez lookup pasującego `script_sha256` w `oracle_result_cache`.
- Fail-closed w `createComparisonCampaign`: `include_mumax3_oracle === false` przy `parity.close (oracle_mumax3)` zwraca `ValidationError`; brak `reference.mx3` zwraca `ValidationError`; `undefined` domyślnie staje się `true`.
- Endpoint `GET /api/studies/:scenarioId/oracle-reference?version_id=<optional>` zwraca `observable_artifact` z nazwą i SHA-256 zweryfikowanego `observables.json` tej samej próby. To źródło wartości zamrażanych w `numeric.close`, w tym energii. Wartość `null` oznacza brak zweryfikowanego artefaktu do zamrożenia.

### 3.5. UI (`StudyDefinitionTab.tsx`, `StudyWizard.tsx`, `StudyVariantsCampaignTab.tsx`, `studyDefinitionDraft.ts`)
- Przełącznik `Stała wartość (numeric.close)` ↔ `Wzorzec MuMax3 (parity.close)` w tabeli kryteriów, podgląd zmierzonej wartości `Oracle: ...`, edycja `baseline.field` i usuwanie wierszy `parity.close`.
- Presety `+ m.average() z MuMax3` (`atol=1e-3, rtol=0`) i `+ Energie z MuMax3` (`atol=1e-24, rtol=1e-2`, świadome DMI).
- Karta kalibracji MuMax3 Oracle w `StudyDefinitionTab` z checkboxami wyboru (domyślnie `mx/my/mz_final` + niezerowe energie; zerowe odznaczone), przyciskiem uruchomienia MuMax3 oraz akcjami „Ustaw jako dynamiczne kryteria MuMax3” i „Zamroź jako stałe”.
- Automatyczne włączenie i blokada odznaczenia MuMax3 Oracle w zakładce Warianty i Kreatorze Krok 3, gdy scenariusz zawiera kryteria `oracle_mumax3`.
