# ADR 0096: Modularne Analyze Studio i niezależna biblioteka modeli analitycznych (`Analytical Model Library`)

- **Status:** Zatwierdzony do realizacji etapowej (Etap 1A–1F); wdrożenie w toku.
- **Data:** 2026-12-29
- **Powiązane:** ADR 0011, ADR 0013, ADR 0016, ADR 0022, ADR 0029, ADR 0054, ADR 0083; `docs/specs/frontend-v2/11-explorer-view.md`, `13-inspector-and-property-editing.md`, `16-charts-analysis-module.md`, `32-results-analysis-feature-modules.md`.

## 1. Kontekst

Dotychczasowy moduł `analysis-postprocess` łączył w jednym widoku pionowym niezależne narzędzia (inspekcję metadanych `.zarr`/`.h5`, raport JSON skyrmionów, 5 różnych transformat LLG, statyczny skan MFM oraz batch runner folderowy), powielając parametry preprocessingu w centrum i w prawym panelu. Jednocześnie fizyka modeli analitycznych była utrzymywana równolegle w wielu warstwach (`magnonicsPhysics.ts`, `spectroscopyFitting.ts`, generowane napisy Pythona w `dispersionModel.ts`, `analytic_references.rs` oraz `topological_modes.py`), a nakładki analityczne potrafiły renderować się automatycznie bez jawnej konfiguracji użytkownika.

## 2. Decyzja

### 2.1. Cztery rozłączne byty w `Analyze Studio` (`Module → Instance → Dataset → View`)

`Analyze` przyjmuje ten sam model pracy co `Model Builder` i `Study`:

| Model Builder | Study | Analyze |
|---|---|---|
| Add Object | Add Stage | Add Analysis / Add Analytical Model |
| Obiekt | Etap | Instancja analizy lub modelu analitycznego |
| Moduły fizyki | Parametry solvera | Metody analizy / warianty i efekty fizyczne |
| Inspector | Inspector | Wspólny prawy Inspector (8-slotowy szablon) |
| Apply | Compute | Compute / Evaluate / Fit / Validate |

1. **`Module`** — definicja w przeszukiwalnym katalogu `＋ Add Analysis` (kategorie służą wyłącznie do odkrywania). Dostępność jest oceniana fail-closed na podstawie potwierdzonych deskryptorów `Dataset` i topologii źródła (bez optymistycznego fallbacku po samym `source.kind`).
2. **`Instance`** — niezależny węzeł utworzony przez użytkownika w drzewie `Analyses` (wiele równoległych instancji tego samego modułu z własną nazwą, folderem, kolejnością, źródłem, zakresem `Target`, parametrami `draftParams` / `committedParams`, stanem `draft | running | ready | stale | failed` i wynikiem `resultDatasetId`).
3. **`Dataset`** — surowe źródło w `Data Sources` lub wynik obliczony przez instancję zarejestrowany w `DerivedDatasetRegistry` z jawnym pochodzeniem (`producerInstanceId`, `revision`).
4. **`View`** — pod-węzły obliczonego wyniku (`Spectrum`, `Peaks`, `Mode · f₀`), renderowane na pełnej powierzchni centralnej. Kliknięcie `View` jest natychmiastowe i nigdy nie uruchamia ukrytych obliczeń (`Compute` jest zawsze jawne).

### 2.2. Dwuikonowa lewa listwa i pięć jawnych intencji otwierania

- W trybie `Analyze` strefa kontekstowa lewej listwy (`WorkspaceSideRail`) ma dokładnie **2 stałe ikony Mauve**: **`Analyze Tree`** (`Data Sources`, `Analytical Models`, `Analyses`, foldery użytkownika, sortowanie, wyszukiwanie) oraz **`＋ Add Analysis`** (katalog modułów, szablony zestawów i biblioteka modeli analitycznych).
- Rozróżniamy pięć intencji otwierania, z których **żadna nie uruchamia nowych obliczeń**:
  - `Open in Analyze` — rejestruje i zaznacza źródło w `Data Sources`;
  - `Open in Analyze → <Module>` — rejestruje źródło i tworzy skonfigurowaną instancję w stanie `Draft`;
  - `Open saved analysis` — przywraca istniejącą instancję;
  - `Open result` — otwiera natychmiast gotowy, obliczony wynik (`Ready`);
  - `Add from template` — tworzy folder skonfigurowanych instancji w stanie `Draft`.

### 2.3. Rozdzielenie zależności obliczeniowych i prezentacyjnych (`Stale` DAG)

- Zmiana parametrów obliczeniowych instancji oznacza jako `Stale` tę instancję oraz analizy potomne konsumujące jej wynik, ale **nie** oznacza podpiętych modeli analitycznych.
- Zmiana parametrów fizycznych współdzielonego `AnalyticalModelInstance` (`Link`) oznacza jako `Stale` ten model, jego podpiętą referencję oraz zależne `Comparison`, lecz **pozostawia widmo/wynik analizy gospodarza (np. `FFT Spectrum`) w stanie `Ready`**.
- Zmiany prezentacyjne (kolor, styl linii, widoczność, zakres wyświetlania, jednostki) nigdy nie oznaczają niczego jako `Stale`.
- Referencja typu `Pin` (`binding_mode = "pin"`) zamraża wynik z pełnym `ScientificModelProvenance` i jest odporna na późniejsze zmiany definicji lub wersji modelu.

### 2.4. Niezależna `Analytical Model Library` (Rust + lekki PyO3 + API v2 + SQLite)

1. Jednym źródłem matematyki analitycznej jest czysty crate **`crates/fullmag-analytical-models`** (zero zależności od solverów FDM/FEM, CUDA ani HTTP).
2. Każdy model wspiera komponowalność (`formulations` + `extensions` / efekty fizyczne z jawną macierzą dopuszczalnych i zabronionych kombinacji matematycznych), trzy tryby wykorzystania (`Evaluate`, `Fit`, `Validate`), `Publication Presets`, pełne `ScientificModelProvenance` oraz oddzielne statusy: `ValidationStatus` implementacji i `ApplicabilityStatus` zgodności założeń z symulacją (`Compatible | Approximation | OutsideValidityRange | Incompatible | Unknown`).
3. Ekspozycja biblioteki:
   - **OpenAPI v2 (`crates/fullmag-api`)**: bezsesyjne `/v2/workspace/analytical-models` (z trwałymi `My Models` w `analytical-model-library.sqlite3` przez `crates/fullmag-workspace` na wzór ADR 0083) oraz `/v2/analysis/analytical-models/{model_id}/{evaluate,fit,validate}`.
   - **Lekki mostek Python PyO3 (`crates/fullmag-analytical-py` → `fullmag-analytical` / `_fullmag_analytical`)**: niezależny od `fullmag-py-core` i solverów, dostępny przez `pip install "fullmag[analytical]"` pod wspólną przestrzenią publiczną `fm.analysis.models`, przy zachowaniu czystego koła `py3-none-any.whl` dla bazowego pakietu `fullmag` (`.github/workflows/pypi-build.yml`).
4. **Zasada modularności:** dodanie nowego modelu z publikacji wymaga wyłącznie implementacji jego matematyki, manifestu, noty naukowej i testów w bibliotece — kompatybilne moduły `Analyze` automatycznie zyskują jego obsługę po parowaniu deklarowanych wielkości fizycznych (`Outputs ↔ Accepted Reference Quantities`) bez zmian w kodzie UI.

### 2.5. Kontrakt zakresu `Target` i trwałości v2

- Zapis `.zarr` (`fullmag-runner`) przechowuje `target_domains.json` oraz mapy przynależności komórek FDM (obok `fem_mesh.json` dla FEM), a `TrajectoryPipelineSpec` + FFI `active_mask` + węzłowy filtr FEM obsługują wybór `Entire magnetic domain | Ferromagnet | Region | Spatial ROI | Custom selection`.
- `ScenePostprocessingDefinition` i `PostprocessingDefinition` rozszerzają się wstecznie kompatybilnie o opcjonalne `data_ref: Option<...>`, wielowejściowe `input_refs[]`, referencje `analytical_refs[]` (`link | copy | pin`), `record_role`, `folder_id` i `sort_order`.

## 2.6. Aktualizacja integracyjna 2026-12-30 (3 sekcje robocze, automatyczne `Solver Results`, kontrakt modeli `v2`)

1. **Jednolite wejście i 3 sekcje robocze nad wspólnym przełącznikiem `Data Sources`:**
   - W miejsce starszego podziału (`Data Sources / Analytical Models / Analyses`) i przejęcia sesji przez `LiveSessionAnalysisWorkbench` przy pustej selekcji, Analyze prezentuje wspólny wybór źródła (`Active Study`, `Saved Runs`, `Imported Files`) bezpośrednio nad trzema sekcjami: **`Solver Results`**, **`Postprocessing`** oraz **`Analytical Studies`**.
   - `Solver Results` wynika reaktywnie 1:1 z `readStudyStageSource(scene.study)` + `useStageExecutionResource` + `useStudyStageResultsResource` (także przed `Solve` w stanie `Pending` z przejściem do etapu w Study) oraz z potwierdzonych zbiorów danych archiwów bez aktywnego `Study`. Wielo-`k` `Eigensolve` zachowuje tożsamość `analysis.eigensolve` (widok `Modal Dispersion`), a `spectrum_only` blokuje wyłącznie `Mode Visualization` bez blokowania `Eigenfrequencies`.
2. **Wersjonowanie kontraktu i fail-closed odtwarzanie modeli (`fullmag.analytical_model_contract.v2`):**
   - `fmr.kittel@2.0.0` jednoznacznie utrwala konwencję eliptyczności LLG Verby–Körbera `(B1+B2)/(2*sqrt(B1*B2))`, a `dispersion.kalinikos_slavin@2.0.0` rozgranicza schemat parametrów SI `thickness_m` / `diagonal_*` od niezgodnych starszych zapisów `1.0.0`.
   - Odtwarzanie (SQLite `My Models`, projekt/scena, sidecar, Python `fm.analysis.models.inspect_saved_record` / `restore_saved_record`, UI) nigdy nie podstawia pierwszego modelu z katalogu ani domyślnego wariantu/efektów: migruje wyłącznie przypadki z udowodnioną równoważnością numeryczną (`< 1e-11`), a wszystkie pozostałe zachowuje w oryginale tylko do odczytu z blokadą `Evaluate / Fit / Validate`, rozdzielając `SavedModelCompatibilityStatus` od `ValidationStatus` i `ApplicabilityStatus`.
3. **Jedna wspólna biblioteka modeli we wszystkich wejściach:**
   - Wszystkie punkty wejścia (`Add Analysis → Models`, `New Analytical Model`, `＋` w `Analytical Studies`, sekcja `Analytical Models` w Inspectorze) korzystają z `useAnalyticalModelLibraryResource` i jednego okna 7-zakładkowej karty modelu (`AnalyticalModelLibraryDialog`), z filtrowaniem referencji po wyjściach i jednostkach SI.

## 3. Konsekwencje i migracja

- W Etapie 1 (`1A–1F`) istniejące niezmigrowane moduły `Analyze` pozostają osiągalne z katalogu `＋ Add Analysis` przez mostek zgodności, aby nie zrywać istniejących przepływów.
- W Etapach 2–4 pozostałe moduły przechodzą na model instancyjny, zapisane definicje `analysis.postprocess` podlegają konwersji, a `modules/analysis-postprocess` oraz frontendowa fizyka w `magnonicsPhysics.ts` zostają wycofane po pełnej weryfikacji.

## 4. Bramki weryfikacji

- Rust: `fullmag-authoring`, `fullmag-session`, `fullmag-workspace`, `fullmag-analytical-models`, `fullmag-runner`, `fullmag-api` (trwałość v1/v2, `active_mask` FDM i wybór obiektu/regionu FEM, `Evaluate/Fit/Validate` i presety publikacyjne).
- Python: budowa czystego koła `fullmag-*-py3-none-any.whl` oraz zgodność numeryczna API v2 ↔ `fm.analysis.models` w zadeklarowanych tolerancjach.
- Frontend i przeglądarka: `check:api-hygiene`, `check:architecture-hygiene`, `typecheck`, `lint`, `vitest`, test modularności (dodanie `Kalinikos–Slavin` bez zmian w modułach UI) oraz kwalifikacja w Docker DEV (Mocha/Latte, `<= 1` kontekst WebGL, `0 px` overflow).
