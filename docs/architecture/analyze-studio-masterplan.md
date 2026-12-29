# Analyze Studio — plan przebudowy i kryteria odbioru

**Cel** — zastąpić stały zestaw narzędzi analizami dodawanymi do drzewa,
zachować dostęp do obecnych wyników i umożliwić użycie jednego modelu
analitycznego w wielu miejscach. [Specyfikacja 36](../specs/frontend-v2/36-analyze-studio.md)
definiuje zachowanie produktu, szczególnie mapę migracji w rozdziale 4.
Ten plan określa kolejność zmian, właścicieli i wymagane dowody.

**Stan na 29 grudnia 2026** — plan docelowy. Punktem odniesienia jest
`795ef9ec9ef1c12cb7b3e18037f5cb0e1f5d039b`. Pola wyboru służą do potwierdzenia odbioru
na wskazanej wersji kodu. Praca równoległa i obecność plików w gałęzi
nie zamykają etapu. Podczas realizacji wykonawca może użyć
`executing-plans` lub `subagent-driven-development`.

**Architektura** — Rust definiuje kontrakty, obliczenia oraz trwałość.
Python i API v2 udostępniają jedną implementację modelu. React i TypeScript
obsługują komendy, wybór i widoki przez wspólne jądro. Nowy moduł rozszerza
katalog, a nowy model o obsługiwanej semantyce rozszerza bibliotekę.
Żadna z tych operacji nie dodaje przycisku na bocznej listwie.

## Co trzeba zmienić

| Stan wyjściowy w kodzie | Konsekwencja dla migracji |
|---|---|
| [Rejestr](../../apps/control-room/src/kernel/analysis/analyzeModuleRegistry.ts) i [stan](../../apps/control-room/src/kernel/analysis/analysisContextStore.ts) wybierają aktywny moduł. Testy utrwalają start od `analysis.runs` i włączoną nakładkę. | Wybór instancji zastępuje wybór typu. Testy przechodzą na dwa niezależne FFT oraz brak domyślnej nakładki. |
| [Otwieranie](../../apps/control-room/src/kernel/analysis/openAnalyzeForSource.ts) dobiera moduł. [RunsCenterWorkspace](../../apps/control-room/src/modules/analysis-runs/components/RunsCenterWorkspace.tsx) dopuszcza dopasowanie po rodzaju źródła. | Pięć intencji zastępuje domysły. Dostępność metody wymaga sprawdzenia konkretnych zbiorów. |
| [Postprocess](../../apps/control-room/src/modules/analysis-postprocess/postprocessAnalysisPlugin.tsx) łączy niezależne narzędzia. [Wybór piku](../../apps/control-room/src/modules/analysis-postprocess/postprocessWorkspaceStore.ts) może ponowić transformację. | Przenieść formularze do Inspectora, oddzielić odczyt pola od ekstrakcji i zliczać wywołania obliczeń w testach. |
| [Typy jądra](../../apps/control-room/src/kernel/analysis/analysisContextTypes.ts) zakładają pojedynczego rodzica. [Scena](../../crates/fullmag-authoring/src/scene.rs) i [plik towarzyszący](../../crates/fullmag-api/src/schemas/analysis_sessionless.rs) mają różne obowiązkowe pola źródła. | Testować oba formaty. Zmiana samego `data_ref` w scenie nie wystarczy do zapisania modelu bez biegu. |
| [Adapter natywny](../../crates/fullmag-api/src/router_v2/handlers/analysis/trajectory_postprocessing_native.rs) przekazuje pusty wskaźnik `active_mask` dla FFT i dyspersji. | Nie ogłaszać obsługi wyboru obiektu na podstawie samego formularza lub pola w FFI. |
| [Magnetic Textures](../../apps/control-room/src/modules/analysis-magnetic-textures/MagneticTexturesPlugin.tsx) skupia pięć kart. [ParametricModeWorkbench](../../apps/control-room/src/modules/analysis-parametric/ParametricModeWorkbench.tsx) obsługuje wspólne dane parametryczne. | Zachować funkcje kart, monitorów, eksportu i odczytu `parametric_cube` podczas podziału. |

## Zasady wspólne

- Numery 1.1–1.6 oznaczają pierwotne zadania. Etapy 1A–1F porządkują ich
  zależności. 1A i rdzeń 1B mogą powstawać równolegle. 1C wymaga 1A,
  1D wymaga 1C, 1E łączy 1A–1D, a 1F weryfikuje rozszerzalność 1E.
  Etapy 2 i 3 mogą migrować niezależne moduły po spełnieniu ich wymagań.
  Etap 4 czeka na odbiór wszystkich zastępstw.
- W każdym kroku najpierw utrwalić przypadek niepowodzenia i sprawdzić, że
  test wykrywa problem. Po zmianie zapisać wynik testu, pełny SHA, zakres
  dowodu i ograniczenia. Commit obejmuje spójny krok wraz z testami.
- Zmiany API prowadzić od schematu i walidacji przez OpenAPI, generację
  typów i klienta do hooków i widoków. Nie zostawiać równoległych DTO w UI.
  Wspólny interfejs wiąże definicję, rewizje, zakres i wynik. Biblioteka
  odpowiada za równania i ich wersje, jądro za powiązania, moduł za
  interpretację obsługiwanych wejść i prezentację.
- Przed zmianą fizyki lub metody uzupełnić odpowiednią [notę naukową](../physics/),
  jednostki, mapę źródeł i przypadki walidacyjne. Oddzielić dowody dla
  FDM CPU, FDM GPU, FEM CPU i FEM GPU oraz dla urządzenia analizy zgodnie
  z [architekturą backendów](backend-golden-masterplan.md).

## Etap 1 — pierwsza pełna ścieżka

### 1A. Zapis i odczyt dokumentu (1.2)

- [ ] Rozszerzyć [testy definicji](../../crates/fullmag-api/src/router_v2/tests/postprocessing_definitions.rs)
  oraz [testy adaptera](../../apps/control-room/src/kernel/analysis/analysisPersistenceAdapter.test.ts).
  Przypadki obejmują scenę v1 z `data_ref`, plik v1 z `source_id`, szkic bez
  źródła, model, folder i porównanie dwóch wyników z różnych biegów.
- [ ] Uzgodnić `ScenePostprocessingDefinition`, walidację autorstwa i sesji,
  `PostprocessingDefinition`, `SavedAnalysisRecordDto` i `AnalysisSidecarDocument`
  z rozdziałem 8. Zaktualizować [obsługę pliku](../../crates/fullmag-api/src/router_v2/handlers/analysis/sessionless_data.rs)
  i `AnalysisPersistenceAdapter`. Zostawić oryginał v1 do odzyskania.
- [ ] Udowodnić odczyt → zapis → ponowny odczyt z zachowaniem ID i ról.
  Odrzucić cykl, wiszące odwołanie, konflikt rewizji, sprzeczne pola v1/v2
  i niepoprawne `pin`. Sprawdzić `403`, limit 8 MiB i brak częściowego zapisu.

### 1B. Biblioteka modeli i pierwszy przypadek odniesienia (część 1.6)

- [ ] W ramach implementacji biblioteki przygotować notę, manifest, jawne
  założenia, preset i dane odniesienia dla rodziny Kittel / Smit–Beljers.
  Sprawdzić osobno `f₀` i `f(H)`, jednostki oraz odmowę niedozwolonej kombinacji.
- [ ] Udostępnić wspólny rdzeń `crates/fullmag-analytical-models` bez zależności
  od solverów, sesji i HTTP. Wystawić przez zasoby katalogu i `My Models`
  w `fullmag-workspace` oraz wykonanie w `fullmag-api`. Wersje zasobów
  `/v2/workspace/analytical-models` i `/v2/analysis/analytical-models/…`
  potwierdzić w OpenAPI przed użyciem w Control Room.
- [ ] Sprawdzić odrębny most PyO3 `fullmag-analytical-py`, instalację
  `fullmag[analytical]` i `fm.analysis.models` offline. Porównać Python,
  API v2 i niezależną referencję w ustalonych tolerancjach. Sprawdzić
  czytelny błąd bez rozszerzenia oraz zachowanie bazowego koła
  `py3-none-any` z [procesu publikacji](../../.github/workflows/pypi-build.yml).

### 1C. Jądro, komendy i powłoka (1.3–1.4)

- [ ] W [testach otwierania](../../apps/control-room/src/kernel/analysis/openAnalyzeForSource.test.ts)
  sprawdzić pięć intencji z rozdziału 3 na tych samych danych. Licznik żądań
  wykonania pozostaje zerowy dla każdej intencji oraz dla powrotu do zapisanej
  karty. Spóźniona inspekcja po zmianie projektu nie może podmienić wyboru.
- [ ] W `apps/control-room/src/kernel/analysis/` wprowadzić `AnalyzeWorkspaceStore`
  i kontrakt `AnalyzeModuleDefinition`. Przenieść wybór z `activeModuleId`
  na instancję. Rozszerzyć `derivedDatasetRegistry.ts` o rewizje wyjść i wielu
  rodziców. W `kernel/layout/analyzeSessionTabs.ts` izolować dokumenty kart.
- [ ] Połączyć `WorkspaceSideRail.model.ts`, `AnalyzeStudioHost`, wspólny
  Inspector, `ribbonCommands.ts` i wejścia z Home oraz Study. W katalogu
  utrzymać dostęp do jeszcze nieprzeniesionych funkcji przez adapter. Adapter
  prowadzi do jednej implementacji i nie kopiuje parametrów między instancjami.
- [ ] W [testach granic modułów](../../apps/control-room/src/kernel/analysis/analyzeModuleRegistry.architecture.test.ts)
  i [testach powłoki](../../apps/control-room/src/kernel/layout/WorkspaceSideRail.model.test.ts)
  sprawdzić dwa przyciski kontekstowe, brak importów między wtyczkami,
  leniwe ładowanie, odizolowany błąd wtyczki oraz folder, duplikację i zmianę
  kolejności klawiaturą. Potwierdzić, że niedostępna metoda podaje przyczynę.

### 1D. Target i FFT Spectrum (1.1, 1.5)

- [ ] Przygotować dane z dwiema warstwami o różnych sygnałach. Test powinien
  wykrywać obliczenie dla całej próbki po wyborze jednej warstwy. Dodać region
  przecięty ROI, pustą maskę, zamienioną kolejność osi oraz starsze archiwum.
- [ ] Powiązać [zapis Zarr](../../crates/fullmag-runner/src/autosave_zarr.rs)
  ze źródłem domen i [inspekcją trajektorii](../../crates/fullmag-api/src/schemas/trajectory_postprocessing.rs).
  Udostępnić `target_catalog`, przenieść `target_scope` do
  [wykonania](../../crates/fullmag-api/src/router_v2/handlers/analysis/trajectory_postprocessing.rs),
  klucza cache i ścieżek natywnych. Wspólny Inspector korzysta z tych możliwości.
- [ ] Porównać aktywne komórki, amplitudę, normalizację i pole modu z danymi
  odniesienia osobno dla obsługiwanych urządzeń. Dla FEM sprawdzić granicę
  regionów, współdzielone węzły, brak siatki, odmienny odcisk i odrzucenie
  indeksowego ROI. Wymuszone urządzenie bez wsparcia ma dać jawny błąd.
- [ ] Przenieść `temporal_fft` do `FFT Spectrum`. Zmierzyć liczbę wywołań
  dla dwóch niezależnych widm, przełączania `Spectrum / Peaks` i wyboru piku.
  Dwie akcje `Compute` dają dwa wykonania. Kliknięcia widoków nie dodają
  żadnego. Jedno `Extract Spatial Mode` zleca jedną ekstrakcję. Zmiana
  źródła, anulowanie i późna odpowiedź nie podmieniają innego widma.

### 1E. Współdzielenie modeli i Comparison (część 1.6)

- [ ] Z manifestu 1B uzyskać siedem zakładek karty modelu i sekcję Inspectora
  w kompatybilnych modułach. W pustym workspace wykonać `Analytical Study`,
  zapisać model w projekcie oraz ponownie otworzyć go bez dostępu do `My Models`.
- [ ] W `Comparison` sprawdzić dwie krzywe i odniesienie CSV. Zablokować
  niezgodne osie lub nieokreśloną normalizację. Pokazać `f₀` jako znacznik.
  Sprawdzić `Link / Copy / Pin` z rozdziału 6 po zmianie modelu, ponownym
  otwarciu, wyparciu cache i utracie pliku zewnętrznego.
- [ ] W teście grafu rozróżnić zmianę parametru modelu, próbkowania krzywej,
  okna FFT oraz koloru. Zweryfikować dokładny zestaw węzłów `Stale`,
  `Revert` i odmowę usunięcia używanego producenta.

### 1F. Druga rodzina z publikacji (domknięcie 1.6)

- [ ] Zastosować procedurę przyjęcia modelu do wariantu diagonalnego
  Kalinikos–Slavin. Przed implementacją ustalić w nocie równania, warunki,
  osie, wybraną referencję z publikacji i tolerancje odtworzenia.
- [ ] Udostępnić `f(k)` oraz `f(kx,ky)` w `Analytical Study` i zgodnych
  widokach `Comparison`. Dla innej osi zablokować mylące nałożenie na FFT.
  Zweryfikować pliki zmienione podczas dodania modelu. Żaden konsument
  obsługujący już tę wielkość nie powinien wymagać osobnej gałęzi kodu.
- [ ] Odtworzyć parametry, wariant, źródła, jednostki i wyniki z eksportu
  Python. Raportować walidację implementacji oddzielnie od zgodności
  założeń modelu z konkretnym przypadkiem.

## Etap 2 — szeregi czasowe, fale i serie

- [ ] Przenieść `analysis-time-tables`, `dispersion_1d`, `dispersion_3d`
  i `stft` według tabeli w specyfikacji. W testach zachować okno czasu,
  składowe, bazę odniesienia, odjęcie trendu, funkcję okna, dopełnienie,
  częstotliwości i jednostki. Dla próbek nierównomiernych wymagać obsługiwanej
  metody albo czytelnej odmowy. Powtórzyć test masek dla każdej nowej ścieżki.
- [ ] Rozdzielić transformację od widoków `Dispersion & IFC` oraz analizy
  rezonansu i szerokości. Udowodnić działanie dla gotowego wyniku i wyjścia
  rodzica. Odróżnić `fmr_spectrum` z surowego FFT od odpowiedzi skalibrowanej
  na podstawie metadanych. Zachować ostrzeżenia o jakości dopasowania.
- [ ] Przenieść foldery do wspólnego uruchamiania na wielu źródłach i map
  parametrycznych. Przetestować powtórzoną wartość parametru, różne jednostki,
  brak elementu serii, anulowanie, lukę i podgląd syntetyczny. Odtworzyć z zapisu
  tożsamość każdego elementu oraz parametry wspólne i indywidualne.
- [ ] Przyjmować oddzielnie modele Kalinikos–Slavin Matrix, Damon–Eshbach,
  Herring–Kittel, Exchange-only, SAF Bilayer, Gilbert, Two-Magnon
  (Arias–Mills) i Thiele / Vortex Gyration. Każdy przechodzi wymagania
  z 1B i 1F dla swoich wielkości. Obecność nazwy w tym planie nie stanowi
  potwierdzenia dostępności lub poprawności naukowej.

## Etap 3 — wyniki solverów, obrazowanie i tekstury

- [ ] Przenieść `analysis-eigensolve` i `analysis-hysteresis`. Sprawdzić
  stabilność wyboru modu, gałęzi i punktu przy zmianie kolejności tabeli,
  porównanie pól z różnymi topologiami i otwarcie zapisanej pętli bez sesji.
- [ ] Zachować [testy ParametricModeWorkbench](../../apps/control-room/src/modules/analysis-parametric/ParametricModeWorkbench.test.tsx)
  dla map i przekrojów. Współdzielony widok udostępnić przez wspólną warstwę
  bez zależności między wtyczkami. `mode_field_omitted_by_retention` i
  `stale_eigen_mode_mesh` blokują tylko niebezpieczny odczyt pola.
- [ ] Wydzielić `MFM Lift-Scan`. Przetestować stan sesji zdolny do wykonania
  oraz otwarcie samego pliku bez możliwości skanu. Nie uruchamiać symulacji
  przy próbie otwarcia wyniku.
- [ ] Rozdzielić karty tekstur według [specyfikacji 35](../specs/frontend-v2/35-topological-excitation-analysis-and-pptx-export.md)
  i mapy w 36. Przenieść testy `fullmag.skyrmion.v1`, `Fit Thiele`, zdarzeń
  i subskrypcji, śledzenia wielu rdzeni, sieci, falowodu i modów. Zweryfikować
  integralność raportu PPTX oraz zgodność pochodzenia liczb, wykresów,
  ostrzeżeń i skryptu Python z konkretnymi rewizjami.

## Etap 4 — migracja zapisów i usunięcie starego interfejsu

- [ ] Na kopiach danych przetestować scenę, plik towarzyszący i
  `workspace-local`. Dla każdej operacji historycznej odtworzyć metodę,
  wejścia, zakres, widok i referencje. Drugi import nie tworzy duplikatów.
  Sprawdzić brak pliku, nieznany moduł, niepotwierdzoną rewizję oraz przerwany
  zapis. Oryginał musi pozostać możliwy do otwarcia starym klientem.
- [ ] Po odbiorze wszystkich wierszy mapy usunąć mostki nawigacyjne,
  `analysis.postprocess`, dawne zakładki `analysis-time-domain`, opcjonalne
  ikony i akcje `Postprocess`. Zachować odczyt starych identyfikatorów,
  potrzebne trasy API i niezależnie używane biblioteki.
- [ ] Sprawdzić konsumentów `magnonicsPhysics.ts`, `spectroscopyFitting.ts`,
  `dispersionModel.ts`, `analytic_references.rs` i `topological_modes.py`.
  Wycofywać tylko zastąpione ewaluatory po zgodności numerycznej i migracji
  klientów. Zachować niezależne referencje walidacyjne, adaptery zgodności
  i pozostałe funkcje tych plików.
- [ ] Zaktualizować w tym samym przełączeniu indeks i opisy stanu wdrożenia
  w 11, 13, 16, 32, 35 i 36. Dołączyć macierz dowodów poniżej.

**Wycofanie zmiany** — do odbioru następcy przywrócić rejestrację poprzedniego
widoku dla danej funkcji. Wyłączyć nowy zapis przy wykryciu utraty danych.
Zachować nowy dokument i jego artefakty do diagnostyki, otworzyć kopię v1
w zgodnym czytniku. Dokumenty dostępne wyłącznie w v2 wymagają czytnika v2
albo eksportu. Nie wolno ich automatycznie spłaszczać.

## Kryteria końcowe

| Warstwa dowodu | Wymagany wynik |
|---|---|
| Kontrakty i testy źródeł | Zgodne schematy Rust, OpenAPI i wygenerowany klient. W Control Room przechodzą `check:api-hygiene`, `check:architecture-hygiene`, `typecheck`, `lint` i testy Vitest dla zmienionych ścieżek. Brak ręcznych endpointów i zależności między modułami. |
| Zarządzany runtime | Testy Rust i Python oraz rzeczywisty zapis i odczyt przez API z sesją i bez niej. Właściwa grupa Docker DEV i dowód wykonania dla danego commita. Każde wymuszone GPU potwierdzone lub zakończone jawną odmową. |
| Przeglądarka | Scenariusz z rozdziału 1, wszystkie intencje, przełączenie dokumentu podczas zadania, zmiana rozmiaru, powrót z Home i ponowne otwarcie. Mocha i Latte, obsługa klawiaturą, brak przepełnienia powłoki, stabilny Inspector przy mutacjach, zachowane Object/Airbox. |
| Viewport i pamięć | Wielokrotne przejścia między Analyze, Live, Script i podziałem. Co najwyżej jeden kontekst WebGL. Widoczny viewport 3D ma canvas, zachowany kontekst i niezerowy bufor rysowania. Brak wycieku subskrypcji i dzierżaw po zamknięciu. |
| Nauka | Dla każdej deklarowanej metody, topologii i realizacji osobny przypadek odniesienia z wersją, tolerancją, jednostkami i wynikiem. Brak równoważności na podstawie zbieżnych wykresów lub samego wykrycia urządzenia. |
| Odzyskiwanie i zgodność | Przetestowany odczyt starych danych, utrata cache, brak biblioteki użytkownika, import bez duplikatów i wycofanie migracji bez utraty oryginału. |

Do wyniku odbioru dołączyć pełny SHA, metodę, identyfikatory danych i opis
środowiska. Brak wykonania oznaczyć `NOT VERIFIED`. Możliwość celowo
niewspieraną oznaczyć `unsupported` z uzasadnieniem oraz testem odmowy.
