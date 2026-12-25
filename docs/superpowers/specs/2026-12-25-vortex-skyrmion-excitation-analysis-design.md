# Projekt narzędzi analizy wzbudzeń vorteksów i skyrmionów oraz eksportu PPTX w sekcji Analysis

- **Status:** Projekt do zatwierdzenia przez użytkownika (Faza 1 — wyłącznie dokumentacja, brak kodu produkcyjnego)
- **Data:** 2026-12-25
- **Właściciel zadania:** `antigravity`
- **Gałąź / Worktree:** `antigravity/vortex-skyrmion-analysis-20261225` (`/home/kkingstoun/git/fullmag/worktrees/vortex-skyrmion-analysis-20261225`)
- **Bazowy commit:** `d86d2f99127aa41e1b15c2b4da4125e72f31288c`
- **Powiązana nota fizyczna:** [1080 — Spektroskopia wzbudzeń topologicznych tekstur spinowych](../../physics/1080-topological-spin-texture-excitation-spectroscopy.md)
- **Powiązana specyfikacja UI/API/PPTX:** [35 — Analiza wzbudzeń topologicznych i eksport PPTX w Analyze Studio](../../specs/frontend-v2/35-topological-excitation-analysis-and-pptx-export.md)
- **Powiązane kontrakty:** [32 — Moduły analizy wyników (Hybryda A+B)](../../specs/frontend-v2/32-results-analysis-feature-modules.md), [0940 — Ładunek topologiczny](../../physics/0940-topological-charge-observable.md), [1040 — Obserwable MTJ i diagnostyka rdzenia vorteksu](../../physics/1040-mtj-electrical-observables-spin-diode-and-vortex-diagnostics.md), [0843 — Driven-FRC](../../physics/0843-driven-nonlinear-frequency-response-frc.md), [0844 — Stabilność Floqueta](../../physics/0844-fem-periodic-orbit-floquet-stability.md)

---

## 1. Intencja i uzasadnienie naukowe

Fullmag posiada już kluczowe elementy obliczeniowe dla tekstur topologicznych:

- liniową analizę modalną (`add_eigenmodes`, operator `Full2x2` Herring–Kittel w `0600`/`0831`),
- wymuszoną odpowiedź harmoniczną w dziedzinie częstotliwości (`add_frequency_response`, w tym cuDSS na GPU w `1000`),
- ewolucję czasową FDM/FEM z online diagnostyką rdzenia vorteksu `VortexCoreState`, lokalną energią rdzenia `E_core` (`1040`), śledzeniem skyrmionu `track_skyrmion` i ładunkiem topologicznym Berga–Lüschera (`0940`),
- nieliniowe orbity okresowe HBM-S2 (`0842`), wymuszoną nieliniową odpowiedź częstotliwościową Driven-FRC z kontynuacją PALC (`0843`) oraz stabilność Floqueta (`0844`/`0853`),
- infrastrukturę `Analyze Studio` (`docs/specs/frontend-v2/32-results-analysis-feature-modules.md`) z bezsesyjnymi trasami API v2 i współdzielonym widokiem `SpatialModeViewerPane`.

Brakuje jednak **jednej, naukowo rygorystycznej warstwy analizy i prezentacji** w sekcji `Analysis` (`Analyze Studio`) oraz w publicznym Python DSL (`fullmag.analysis`), która zamienia surowe mody własne `FMVP v5`, widma wymuszone `driven_response` i trajektorie `.zarr`/`.h5` w kompletny opis fizyczny wzbudzeń vorteksów, skyrmionów (Néela i Blocha), antyskyrmionów, bimeronów, skyrmioniów i 3D tub topologicznych — wraz z automatycznym rozpoznawaniem modów, interaktywnymi wizualizacjami publikacyjnymi i 1-klikowym eksportem prezentacji `.pptx`.

Niniejszy projekt spina wszystkie trzy reżimy dynamiki spinowej (liniowy `modal_eigen`, wymuszony `driven_response` / `Driven-FRC` oraz nieliniowy `time_trajectory` / `floquet_stability`) w jedną deterministyczną ścieżkę bez duplikacji obliczeń między Pythonem, Rustem i Control Room.

---

## 2. Cele, nie-cele i anty-cele

### 2.1. Cele

1. **Deterministyczna klasyfikacja modów bez „czarnej skrzynki”:** automatyczne przypisanie liczb kwantowych $(n_r, m, n_z)$ oraz skrętności (`CCW` / `CW` / `Standing`) poprzez projekcję zespolonego pola stycznego modu na cylindryczne harmoniczne Fouriera wokół rzeczywistego środka tekstury $\mathbf{R}_0$, z jawną miarą czystości azymutalnej $\Pi_m \in [0, 1]$ i ufnością $\mathcal{C}_{\mathrm{mode}}$.
2. **Jednolity opis FDM i FEM:** identyczna semantyka fizyczna, jednostki SI i struktura wyników dla regularnych siatek FDM (`.zarr`/`.h5`) oraz niestrukturalnych siatek powierzchniowych i objętościowych FEM (`FMMT v2` + `FMVP v5`).
3. **Pełny zestaw analiz znanych z publikacji naukowych:**
   - identyfikacja klasy tekstury równowagi $(Q, P, C, W, \gamma_{\mathrm{hel}}, r_{\mathrm{core}}, E_{\mathrm{core}})$,
   - multipletowy wykres dyspersji azymutalnej $f(n_r, m)$ i rozszczepienie żyroskopowe dubletów $\Delta f_{n_r, |m|}$ (Ivanov–Zaspel / Guslienko–Slavin),
   - reguły wyboru RF i magnetyczny dychroizm kołowy $\chi_\pm''(f)$, $\mathcal{D}_{\mathrm{CD}}(f)$ (Mochizuki 2012),
   - odwrotne dopasowanie masywnego równania Thielego $(G_z, \mathcal{M}, \mathcal{D}, \hat{\boldsymbol{\kappa}}, \theta_{\mathrm{SkHE}})$ (Thiele 1973; Büttner et al. 2015),
   - analiza nieliniowego przesunięcia częstotliwości Slavina–Tiberkevicha $\omega_{\mathrm{NL}}(p) = \omega_0 + Np$, foldoveru Driven-FRC i chwilowej częstotliwości Hilberta $f_{\mathrm{inst}}(u)$,
   - analiza rozpadu trójmagnonowego (3MS / *whispering gallery magnons*, Schultheiss et al. 2019; Körber et al. 2020) przez znormalizowaną bikoherencję $b^2(f_1, f_2)$ oraz detekcja par $(n_0, 0) \to (n_1, +m) + (n_2, -m)$,
   - korelacja lokalnej energii rdzenia $E_{\mathrm{core}}(t)$ z przełączaniem polaryzacji ($V\text{–}AV$ pair) i nakładanie wykładników stabilności Floqueta $\operatorname{Re}(\lambda_k)$ (`0844`/`0853`).
4. **Wizualizacje na poziomie narzędzia naukowego:** mapa rozwinięcia biegunowego $(r, \varphi)$ w Canvas2D, profile radialne $|c_m(r)|$ ze znacznikami węzłów i widmem wag $w_m$, wykres multipletów $f(n_r, m)$ połączony z `Mode A vs B`, dynamiczne nakładki izolinii $m_z(\mathbf{r}, \tau) = 0$ i orbity rdzenia w `SpatialModeViewerPane`.
5. **Wieloplatformowy, weryfikowalny eksport `.pptx`:** 1-klikowy eksport z Control Room oraz API Pythona (`export_topological_excitation_pptx`) generujący samowystarczalną prezentację 16:9 w formacie OOXML, działającą jednakowo na Linux/WSL, w kontenerze Docker `backend` i na Windows, z atomowym zapisem, weryfikacją sum SHA-256 i ścisłą separacją `ui_capture` vs `data_render` w provenance.

### 2.2. Nie-cele

- Modyfikacja równań i jąder czasowych LLG, operatorów demagnetyzacji ani dyskretyzacji `ProblemIR` solverów FDM/FEM.
- Zastępowanie istniejących wtyczek `analysis.eigensolve`, `analysis.resonance`, `analysis.postprocess` lub `analysis.hysteresis` — nowy moduł konsumuje ich wyjścia (`DerivedDataset` / artefakty runów / `ActiveResultFieldRef`) i integruje je w kontekście tekstur topologicznych.
- Wbudowywanie heurystycznej sieci neuronowej do zgadywania etykiet modów.
- Automatyczny eksport na hosta Windows poza jawnie skonfigurowaną przez użytkownika ścieżką lub `FULLMAG_SCRIPT_OUTPUT_DIRECTORY`.

### 2.3. Anty-cele (warunki uznania rozwiązania za błędne)

- **Zgadywanie etykiet przy hybrydyzacji:** przypisywanie pojedynczej pary $(n_r, m)$ modowi silnie zhybrydyzowanemu (np. w kwadracie, stadium lub blisko antyprzecięcia), gdy $\Pi_m < \Pi_{\min}$ — obowiązkowy jest jawny status `hybrid_unclassified` wraz z pełnym rozkładem top-3 harmonicznych.
- **Drugi kontekst WebGL:** tworzenie własnego `WebGLRenderer` poza `viewport-3d` / współdzielonym `SpatialModeViewerPane`.
- **Zależność od Windows COM (`PowerPoint.Application`):** eksporter `.pptx` musi działać bez instalacji Microsoft PowerPoint i bez Windowsa.
- **Zacieranie provenance wykresów:** opisywanie renderu z zapisanych danych (`data_render`) jako zrzutu widoku UI (`ui_capture`) lub wstawianie obrazów bez sumy SHA-256 i pełnego rekordu JSON w notatkach prezentera.
- **Importy krzyżowe wtyczek:** importowanie plików wewnętrznych `modules/analysis-eigensolve`, `analysis-resonance` lub `analysis-postprocess` z nowej wtyczki `analysis-topological-modes` (łamie `analyzeModuleRegistry.architecture.test.ts`).

---

## 3. Ograniczenia architektoniczne i jakościowe

1. **Kanoniczny Python DSL i round-trip (`AGENTS.md` §13.1):** każda operacja klasyfikacji, dopasowania Thielego, bikoherencji 3MS i generacji `.pptx` ma być wywoływalna z `packages/fullmag-py` (`fullmag.analysis`), a UI musi udostępniać kopiowalny, edytowalny skrypt Pythona odtwarzający wynik.
2. **Kontrakt `Analyze Studio` (`docs/specs/frontend-v2/32-results-analysis-feature-modules.md`):** leniwa rejestracja manifestu w `ANALYZE_MODULE_REGISTRY`, brak importów krzyżowych między modułami `modules/analysis-*`, jeden typowany klient API v2 i warstwa resource hooks (`resource-first-api-check`, zero `fetch()` i ręcznych ścieżek `"/v2/"` w komponentach React).
3. **System wizualny Control Room (`.agents/instructions/frontend.md`):** wyłącznie tokeny `--fm-*` (Catppuccin Mocha i Latte), szkło nad viewportem, zero surowych kolorów hex/rgb w CSS modułu, brak `shadowBlur`/`shadowColor` na Canvas2D, brak `Math.min/max(...arr)` na dużych tablicach, obsługa `prefers-reduced-motion` i `prefers-reduced-transparency`.
4. **Wytyczne Modern Web Guidance:** izolacja przeliczeń layoutu przez `content-visibility: auto` (z fallbackiem `contain: layout style paint`), semantyczna tabela klasyfikacji modów ze `sticky` nagłówkami i `@container` do przejścia w karty na wąskim panelu, semantyczne karty wyboru bez zmian `border-width`/`padding`/`font-weight` oraz wieloprzeglądarkowy eksport z Canvas2D/WebGL bez niestabilnego API `canvas-html`.
5. **Bezpieczeństwo ścieżek po stronie API v2:** kanonizacja ścieżek przez `std::fs::canonicalize`, odrzucanie `..`, zerwanych symlinków oraz zapis `.pptx` wyłącznie do zweryfikowanych katalogów wyjściowych (w Docker DEV `FULLMAG_SCRIPT_OUTPUT_DIRECTORY` lub storage użytkownika).
6. **Fizyka przed implementacją:** wdrożenie nie może ruszyć przed zatwierdzeniem przez użytkownika niniejszego dokumentu, noty fizycznej `1080` (walidowanej przez `validate_scientific_docs.py`) oraz specyfikacji `35`.

---

## 4. Porównanie podejść architektonicznych (Approaches)

| Kryterium | Podejście 1: Rozproszenie widżetów po istniejących wtyczkach | Podejście 2: Czysty frontend (TS + kliencki generator PPTX) | Podejście 3 (Wybrane): Wspólne jądro Python/Rust + wtyczka `analysis.topological-modes` + serwerowo-skryptowy OOXML PPTX |
|---|---|---|---|
| **Spójność naukowa i brak dryfu** | Niska — oddzielna logika dla eigensolve, FMR i postprocessu | Niska — brak kanonicznego Python API; ryzyko rozbieżności wzorów między TS i Python | **Wysoka** — jedno kanoniczne jądro w `fullmag.analysis` i API v2; TS liczy tylko interaktywny podgląd fazowy na załadowanych buforach |
| **Obsługa dużych trajektorii `.zarr`/`.h5` (bikoherencja 3MS)** | Średnia — wymagałaby powielania żądań w 3 modułach | **Zła** — limit pamięci przeglądarki przy wielogigabajtowych kostkach 4D `(t, z, y, x, 3)` | **Wysoka** — ciężkie transformacje po stronie backendu (`fullmag-postprocess-sys` / Python worker) z pamięcią cache SHA-256 |
| **Zgodność z `analyzeModuleRegistry.architecture.test.ts`** | Trudna — pokusa importów krzyżowych | Dobra | **Pełna** — jedna samodzielna wtyczka `modules/analysis-topological-modes` komunikująca się przez `AnalysisContextStore` i `DerivedDatasetRegistry` |
| **Eksport `.pptx` (Linux/WSL/Docker/CLI/UI)** | Rozmyty między 3 dialogami | Częściowy — brak spójnego eksportu z CLI/HPC i brak dostępu do surowych danych Zarr poza sesją | **Pełna** — jeden generator OOXML (`fullmag.analysis.pptx_report`) wywoływany przez API v2 oraz bezpośrednio ze skryptów headless/HPC |
| **Koszt utrzymania i testowania** | Wysoki | Średni (podwójna implementacja przy późniejszym dodaniu Pythona) | **Najniższy w cyklu życia** — jeden zestaw testów referencyjnych fizyki (vortex/skyrmion analitycznie) i lekkie testy UI/kontraktów |

**Decyzja projektowa (propozycja do zatwierdzenia przez użytkownika):** przyjęcie **Podejścia 3**.
- *Powód odrzucenia Podejścia 1:* użytkownik oczekuje dedykowanego zestawu narzędzi łączącego mody własne, odpowiedź wymuszoną, nieliniowości, wizualizacje i `.pptx` w jednym spójnym przepływie pracy w sekcji `Analysis`. Rozproszenie na trzy istniejące wtyczki wymusiłoby skakanie między kartami i duplikację widoku biegunowego.
- *Powód odrzucenia Podejścia 2:* narusza inwariant Fullmaga (`AGENTS.md` §13.1 — publiczny Python DSL jako kanoniczna ścieżka odtwarzalna na HPC/CLI) i nie skaluje się pamięciowo do bikoherencji 3MS z wielogigabajtowych plików `.zarr`.

---

## 5. Architektura warstwowa rozwiązania

```mermaid
flowchart TD
  subgraph Sources["Źródła danych (istniejące)"]
    EIG["modal_eigen (FMVP v5 + FMMT v2)"]
    DRV["driven_response / Driven-FRC (0700, 0843, 1000)"]
    TD["time_trajectory (.zarr / .h5) + Floquet (0844, 0853)"]
  end

  subgraph Core["Warstwa kanoniczna (Python + Rust)"]
    PY_TM["fullmag.analysis.topological_modes"]
    PY_TH["fullmag.analysis.thiele"]
    PY_NL["fullmag.analysis.nonlinear_spectroscopy"]
    PY_PX["fullmag.analysis.pptx_report (OOXML)"]
    RS_API["crates/fullmag-api (/v2/analysis/topological-modes/*, /reports/pptx)"]
    RS_PP["fullmag-postprocess-sys (istniejące FFT / STFT; 3MS później)"]
  end

  subgraph UI["Control Room — Analyze Studio"]
    DOM["shared/domain/analysis/topologicalModes.ts (interaktywny podgląd fazy)"]
    MOD["modules/analysis-topological-modes (wtyczka Analyze Studio)"]
    VIEW["Wspólny SpatialModeViewerPane (Solo | +2D | +3D | A vs B)"]
  end

  EIG --> PY_TM
  DRV --> PY_TM
  TD --> RS_PP --> RS_API
  TD --> PY_NL
  TD --> PY_TH
  PY_TM --> RS_API
  PY_TH --> RS_API
  PY_NL --> RS_API
  PY_PX --> RS_API
  RS_API --> MOD
  EIG --> DOM --> MOD
  MOD --> VIEW
  MOD -->|"Export Presentation (.pptx)"| RS_API
```

### 5.1. Granice odpowiedzialności modułów

- `packages/fullmag-py/src/fullmag/analysis/topological_modes.py`: inwarianty tekstury równowagi $(Q, P, C, W, \gamma_{\mathrm{hel}}, r_{\mathrm{core}})$, transformacja biegunowa na lokalnej bazie stycznej $(\mathbf{e}_1, \mathbf{e}_2, \mathbf{m}_0)$, projekcja na harmoniczne cylindryczne $c_m(r, z)$ (siatka regularna FDM i kwadratura pierścieniowa FEM), klasyfikacja $(n_r, m, n_z)$, asymetria rotacyjna $\mathcal{A}_{\mathrm{rot}}$, rozszczepienie dubletów $\Delta f_{n_r, |m|}$, reguły wyboru RF i dychroizm kołowy $\chi_\pm''(f)$.
- `packages/fullmag-py/src/fullmag/analysis/thiele.py`: estymacja prędkości/przyspieszeń rdzenia (filtr Savitzky–Golay z kontrolą jittera $\Delta t_s$), dopasowanie odwrotne masywnego równania Thielego $(G_z, \mathcal{M}, \mathcal{D}, \hat{\boldsymbol{\kappa}})$, kąt Halla skyrmionu $\theta_{\mathrm{SkHE}}$, macierz niepewności (kowariancja dopasowania).
- `packages/fullmag-py/src/fullmag/analysis/nonlinear_spectroscopy.py`: ekstrakcja chwilowej częstotliwości i obwiedni metodą Hilberta, dopasowanie krzywej grzbietowej Slavina–Tiberkevicha $\omega_{\mathrm{NL}}(p) = \omega_0 + Np$, estymator bikoherencji trójmagnonowej $b^2(f_1, f_2)$ z detektorem zasad zachowania $(n_0, 0) \to (n_1, +m) + (n_2, -m)$, korelacja $E_{\mathrm{core}}(t)$ z przełączaniem polaryzacji ($V\text{–}AV$) oraz agregacja przekroczeń Floqueta (`floquet_stability_crossings`).
- `packages/fullmag-py/src/fullmag/analysis/pptx_report.py`: deterministyczny builder OOXML `.pptx` (`16:9`, 7 sekcji slajdów), walidator manifestu wejściowego i sum SHA-256, atomowa publikacja przez plik stagingowy oraz kontrola integralności ZIP/XML/notatek prezentera.
- `crates/fullmag-api`: typed schematy OpenAPI v2 (`topological_modes.rs`), trasy bezsesyjne `/v2/analysis/...` i sesyjne aliasy `/v2/sessions/current/analysis/...`, delegacja obliczeń do nowego helpera podprocesu Pythona (`fullmag.analysis.*`, wzorowanego na `crates/fullmag-api/src/script.rs::run_python_helper_with_policy`) z kontrolą budżetu pamięci, rewizji i kanonizacji ścieżek; ewentualne przyspieszenie C/CUDA bikoherencji 3MS i projekcji biegunowej w `crates/fullmag-postprocess-sys` jest opcjonalnym etapem późniejszym po walidacji referencji Pythona.
- `apps/control-room/src/modules/analysis-topological-modes/`: samodzielna wtyczka `Analyze Studio` (`id: "analysis.topological-modes"`), leniwie ładowana przez `ANALYZE_MODULE_REGISTRY` (decyzja: rejestracja w slocie `+` jako wtyczka opcjonalna albo w grupie modułów core — zob. sekcja 7).

---

## 6. Etapy wdrożenia po zatwierdzeniu (Milestones M1–M5)

Każdy etap kończy się osobnym zestawem testów i commitów zgodnie z `AGENTS.md`:

- **M1 — Kanoniczne jądro Python (`fullmag.analysis`):** `topological_modes.py`, `thiele.py`, `nonlinear_spectroscopy.py` + testy jednostkowe na analitycznych teksturach syntetycznych (vortex $P=\pm 1, C=\pm 1$, skyrmion Néela/Blocha, czyste mody $(n_r, m)$ z wymuszoną rotacją `CCW`/`CW`/`Standing`, dublet żyroskopowy, sygnał z kontrolowanym rozpadem trójmagnonowym $f_p = f_1 + f_2$, orbita masywnego Thielego) oraz walidacja na istniejących artefaktach testowych Fullmaga.
- **M2 — Generator OOXML `.pptx` i walidator integralności:** `pptx_report.py` + renderery Matplotlib/Pillow dla `data_render` + testy weryfikujące strukturę ZIP, XML slajdów, osadzone obrazy SHA-256, obecność notatek JSON i odrzucanie niekompletnych danych oraz path-traversal.
- **M3 — API v2 + OpenAPI + generacja klienta:** schematy Rust w `crates/fullmag-api`, endpointy `/v2/analysis/topological-modes/*` i `/v2/analysis/reports/pptx`, regeneracja `openapi-v2.json` / `openapi-v2-types.ts` / `openapi-v2-client.ts`, testy `router_v2` i `check:api-hygiene`.
- **M4 — Wtyczka `analysis-topological-modes` w `Analyze Studio`:** model TS `topologicalModes.ts`, rozszerzenie publicznego kontraktu `SpatialModeViewerPaneProps` / `AnalysisContextState` o opcjonalną nakładkę `spatialOverlay` (w `modules/analysis-plots/public.ts` bez łamania zakazu importów krzyżowych), mapa biegunowa Canvas2D, profil radialny $|c_m(r)|$ i widmo $w_m$, wykres multipletów $f(n_r, m)$, trzy karty reżimów (Eigensolve / Frequency-Driven & FRC / Nonlinear, Thiele & 3MS), dialog `Export Presentation (.pptx)` z pobieraniem przez `GET /v2/analysis/reports/pptx/{report_id}`, testy jednostkowe, `analyzeModuleRegistry.architecture.test.ts`, `typecheck`, `lint --max-warnings=0`.
- **M5 — Kwalifikacja przeglądarkowa i naukowa w Docker DEV:** sprawdzenie w motywach Catppuccin Mocha i Latte (`1440×900`, `1280×800`, `900×800`), kontrola budżetu `<= 1` kontekstu WebGL, test stabilności `Selection` oraz end-to-end eksport `.pptx` z rzeczywistego biegu vorteksu/skyrmionu.

---

## 7. Decyzje pozostawione implementatorowi oraz pytania otwarte dla użytkownika

### 7.1. Rozstrzygnięcia techniczne przyjęte domyślnie (własna decyzja projektowa do wglądu użytkownika)

- **Biblioteka OOXML `.pptx`:** `python-pptx` jako opcjonalna zależność w `packages/fullmag-py/pyproject.toml` (`[project.optional-dependencies] reports = ["python-pptx>=1.0,<2", "Pillow>=10,<13", "matplotlib>=3.7,<4"]`) z czystym modułem weryfikacji ZIP/XML bez zależności systemowych; brak `python-pptx` na hoście zwraca jawny błąd zależności (`dependency_missing`), bez cichego fallbacku.
- **Domyślne progi klasyfikacji:** czystość azymutalna $\Pi_{\min} = 0.70$, próg asymetrii rotacyjnej dla klasyfikacji `Standing` $|\mathcal{A}_{\mathrm{rot}}| < 0.20$, maksymalna liczba harmonicznych azymutalnych $M_{\max} = 8$ (rozszerzalna do $24$ dla modów *whispering gallery*), domyślna rozdzielczość siatki biegunowej $(N_r, N_\varphi) = (128, 256)$.
- **Rola `derived` w pamięci podręcznej:** wyniki klasyfikacji, dopasowania Thielego i bikoherencji 3MS rejestrują się w `DerivedDatasetRegistry` pod kluczem SHA-256 wejścia + parametrów, zgodnie z istniejącym wzorcem `analysis-postprocess`.

### 7.2. Pytania do decyzji użytkownika przy zatwierdzaniu (przed Fazą 2)

1. **Widoczność wtyczki w `Analyze Studio`:** czy `analysis.topological-modes` ma być domyślnie w slocie `+` (`core: false`, zero zmian w liście 7 modułów core w `analyzeModuleRegistry.architecture.test.ts`), czy jako główny moduł (`core: true`, `order: 58`, z aktualizacją `CoreAnalyzeModuleId`, `CORE_ANALYZE_MODULE_MANIFESTS`, `CORE_PLUGIN_DIRS` i asercji testu)?
2. **Szablon prezentacji `.pptx`:** czy domyślny motyw slajdów `.pptx` ma być jasny publikacyjny (`publication_light`, białe tło + Catppuccin Latte), ciemny prezentacyjny (`presentation_dark`, Catppuccin Mocha), czy przełączalny w dialogu eksportu z opcjonalnym szablonem `template_pptx_path`?
3. **Zakres wdrożenia M1–M4:** czy realizujemy pełny zakres w jednym cyklu (klasyfikator + Driven/CD + Thiele + 3MS bikoherencja + FRC/Floquet + `.pptx`), czy dzielimy na etap **MVP** (klasyfikator $(n_r, m, n_z)$ + mapa biegunowa + multiplety $f(n_r, m)$ + eksport `.pptx` z pobieraniem HTTP) i etap **Rozszerzony** (odwrotny Thiele + bikoherencja 3MS + nowy wariant `"floquet_spectrum"` w `AnalysisDatasetKind` i endpoint krzywych Driven-FRC/Floquet)?
4. **Silnik wykonania w v1 i zależności obrazu Docker `backend`:** czy potwierdzasz uruchomienie nowych endpointów v2 przez podproces Pythona (`fullmag.analysis.*`, wzorzec `script.rs`) z nową grupą zależności `reports = ["python-pptx>=1.0,<2", "Pillow>=10,<13", "matplotlib>=3.7,<4"]` w `packages/fullmag-py/pyproject.toml` (oraz doinstalowaniem ich w obrazie `backend`), odkładając ewentualne jądro CUDA/C++ bikoherencji w `fullmag-postprocess-sys` do osobnego etapu wydajnościowego?
