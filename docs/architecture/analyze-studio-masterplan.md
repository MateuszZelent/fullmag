# Analyze Studio — plan przebudowy i kryteria odbioru

**Cel** — zastąpić stały zestaw narzędzi analizami dodawanymi do drzewa,
zachować dostęp do obecnych wyników i umożliwić użycie jednego modelu
analitycznego w wielu miejscach. [Specyfikacja 36](../specs/frontend-v2/36-analyze-studio.md)
definiuje zachowanie produktu, szczególnie mapę migracji w rozdziale 4.
Ten plan określa kolejność zmian, właścicieli i wymagane dowody.

**Stan integracji na 30 grudnia 2026** — trwa weryfikacja wspólnej wersji Analyze.
Punktem wyjścia jest `antigravity/analyze-studio-v2` z commita
`e472f961e7d182454d2cc8feb9487543ea731806`. Druga gałąź,
`antigravity/modular-analyze-stage1` z commita
`9e12f75604b90ef9c6c62a52e8d2abfd9dea0dba`, dostarcza przypadków
zgodności biblioteki i zapisanych konfiguracji. Wspólna implementacja ma jeden
katalog, jedno drzewo, jeden Inspector oraz jeden format metadanych domen
`fullmag.zarr_target_domains.v1`. Brak mapy domen w etapie pozwala użyć mapy
z katalogu głównego. Uszkodzona mapa etapu lub starszy format
`fullmag.target_domains.v1` ogranicza odczyt do zapisanych próbek.
Automatyczna migracja tych archiwów pozostaje otwarta.

Odbiór wymaga wykonania następujących prób na tym samym wydaniu.

1. W dwóch etapach Eigenmodes rozróżnić FMR i ścieżkę k. Z drugiego etapu
   wrócić do Study i porównać ID, tryb oraz liczbę modów z edycją przez Model.
2. Przełączyć kartę archiwum LLG, kartę pustą i aktywne FEM. Po powrocie
   sprawdzić źródło, wybrany produkt, wyniki, rewizję i cel zapisu.
3. Dla zapisanego LLG otworzyć przebiegi, magnetyzację i listę pól.
   Powiązać każdy odczyt z właściwym przebiegiem i etapem. Osobno dodać dwa
   szkice FFT z różnymi parametrami. Nawigacja nie może zlecać obliczeń.
4. W pustej karcie wybrać dwie konfiguracje jednego modelu. Zweryfikować
   wersję, parametry, wielkość fizyczną i eksport Python. Potwierdzić, że
   migracja zachowuje oryginalny rekord i wcześniejszy wynik.
5. Otworzyć samą trajektorię LLG z falą o znanych f i k. Oddzielnie dodać
   widmo czasowe oraz mapę czasoprzestrzenną. Sprawdzić położenie maksimum,
   [pochodzenie pól](../specs/frontend-v2/36-analyze-studio.md#rozróżnienie-wyników-modalnych-i-transformacji-trajektorii)
   i ponowne otwarcie dwóch profili bez kolejnego żądania obliczeń. Brak etapu
   Eigensolve nie blokuje tych transformacji.
6. W trajektorii wielowarstwowej umieścić dwie fale z różnymi k przy tym
   samym f. Po włączeniu `Pick mode` wskazać kolejno oba piki. Porównać
   zespolone pola i ich średnie po grubości z rozwiązaniem wzorcowym.
   Profil `all k` ma zachować sumę obu fal. Sprawdzić zmianę 2D ↔ 3D bez
   kolejnego żądania, powrót do mapy, zmianę rewizji, odrzucenie odpowiedzi
   bez potwierdzenia k i dostęp z powiązanego `Dispersion & IFC`.

[Macierz dowodów odbioru](#macierz-dowodów-odbioru) rejestruje wcześniejsze
pomiary z portu 3255. Wyniki dla obecnej integracji należy oznaczać osobno.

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

- [x] Rozszerzyć [testy definicji](../../crates/fullmag-api/src/router_v2/tests/postprocessing_definitions.rs)
  oraz [testy adaptera](../../apps/control-room/src/kernel/analysis/analysisPersistenceAdapter.test.ts).
  Przypadki obejmują scenę v1 z `data_ref`, plik v1 z `source_id`, szkic bez
  źródła, model, folder i porównanie dwóch wyników z różnych biegów.
- [x] Uzgodnić `ScenePostprocessingDefinition`, walidację autorstwa i sesji,
  `PostprocessingDefinition`, `SavedAnalysisRecordDto` i `AnalysisSidecarDocument`
  z rozdziałem 8. Zaktualizować [obsługę pliku](../../crates/fullmag-api/src/router_v2/handlers/analysis/sessionless_data.rs)
  i `AnalysisPersistenceAdapter`. Zostawić oryginał v1 do odzyskania.
- [x] Udowodnić odczyt → zapis → ponowny odczyt z zachowaniem ID i ról.
  Odrzucić cykl, wiszące odwołanie, konflikt rewizji, sprzeczne pola v1/v2
  i niepoprawne `pin`. Sprawdzić `403`, limit 8 MiB i brak częściowego zapisu.

### 1B. Biblioteka modeli i pierwszy przypadek odniesienia (część 1.6)

- [x] W ramach implementacji biblioteki przygotować notę, manifest, jawne
  założenia, preset i dane odniesienia dla rodziny Kittel / Smit–Beljers.
  Sprawdzić osobno `f₀` i `f(H)`, jednostki oraz odmowę niedozwolonej kombinacji.
- [x] Udostępnić wspólny rdzeń `crates/fullmag-analytical-models` bez zależności
  od solverów, sesji i HTTP. Wystawić przez zasoby katalogu i `My Models`
  w `fullmag-workspace` oraz wykonanie w `fullmag-api`. Wersje zasobów
  `/v2/workspace/analytical-models` i `/v2/analysis/analytical-models/…`
  potwierdzić w OpenAPI przed użyciem w Control Room.
- [x] Sprawdzić odrębny most PyO3 `fullmag-analytical-py`, instalację
  `fullmag[analytical]` i `fm.analysis.models` offline. Porównać Python,
  API v2 i niezależną referencję w ustalonych tolerancjach. Sprawdzić
  czytelny błąd bez rozszerzenia oraz zachowanie bazowego koła
  `py3-none-any` z [procesu publikacji](../../.github/workflows/pypi-build.yml).

### 1C. Jądro, komendy i powłoka (1.3–1.4)

- [x] W [testach otwierania](../../apps/control-room/src/kernel/analysis/openAnalyzeForSource.test.ts)
  sprawdzić pięć intencji z rozdziału 3 na tych samych danych. Licznik żądań
  wykonania pozostaje zerowy dla każdej intencji oraz dla powrotu do zapisanej
  karty. Spóźniona inspekcja po zmianie projektu nie może podmienić wyboru.
- [x] W `apps/control-room/src/kernel/analysis/` wprowadzić `AnalyzeWorkspaceStore`
  i kontrakt `AnalyzeModuleDefinition`. Przenieść wybór z `activeModuleId`
  na instancję. Rozszerzyć `derivedDatasetRegistry.ts` o rewizje wyjść i wielu
  rodziców. W `kernel/layout/analyzeSessionTabs.ts` izolować dokumenty kart.
- [x] Połączyć `WorkspaceSideRail.model.ts`, `AnalyzeStudioHost`, wspólny
  Inspector, `ribbonCommands.ts` i wejścia z Home oraz Study. W katalogu
  utrzymać dostęp do jeszcze nieprzeniesionych funkcji przez adapter. Adapter
  prowadzi do jednej implementacji i nie kopiuje parametrów między instancjami.
- [x] W [testach granic modułów](../../apps/control-room/src/kernel/analysis/analyzeModuleRegistry.architecture.test.ts)
  i [testach powłoki](../../apps/control-room/src/kernel/layout/WorkspaceSideRail.model.test.ts)
  sprawdzić dwa przyciski kontekstowe, brak importów między wtyczkami,
  leniwe ładowanie, odizolowany błąd wtyczki oraz folder, duplikację i zmianę
  kolejności klawiaturą. Potwierdzić, że niedostępna metoda podaje przyczynę.

### 1D. Target i FFT Spectrum (1.1, 1.5)

- [x] Przygotować dane z dwiema warstwami o różnych sygnałach. Test powinien
  wykrywać obliczenie dla całej próbki po wyborze jednej warstwy. Dodać region
  przecięty ROI, pustą maskę, zamienioną kolejność osi oraz starsze archiwum.
- [x] Powiązać [zapis Zarr](../../crates/fullmag-runner/src/autosave_zarr.rs)
  ze źródłem domen i [inspekcją trajektorii](../../crates/fullmag-api/src/schemas/trajectory_postprocessing.rs).
  Udostępnić `target_catalog`, przenieść `target_scope` do
  [wykonania](../../crates/fullmag-api/src/router_v2/handlers/analysis/trajectory_postprocessing.rs),
  klucza cache i ścieżek natywnych. Wspólny Inspector korzysta z tych możliwości.
- [x] Porównać aktywne komórki, amplitudę, normalizację i pole modu z danymi
  odniesienia osobno dla obsługiwanych urządzeń. Dla FEM sprawdzić granicę
  regionów, współdzielone węzły, brak siatki, odmienny odcisk i odrzucenie
  indeksowego ROI. Wymuszone urządzenie bez wsparcia ma dać jawny błąd.
- [x] Przenieść `temporal_fft` do `FFT Spectrum`. Zmierzyć liczbę wywołań
  dla dwóch niezależnych widm, przełączania `Spectrum / Peaks` i wyboru piku.
  Dwie akcje `Compute` dają dwa wykonania. Kliknięcia widoków nie dodają
  żadnego. Jedno `Extract Spatial Mode` zleca jedną ekstrakcję. Zmiana
  źródła, anulowanie i późna odpowiedź nie podmieniają innego widma.

### 1E. Współdzielenie modeli i Comparison (część 1.6)

- [x] Z manifestu 1B uzyskać siedem zakładek karty modelu i sekcję Inspectora
  w kompatybilnych modułach. W pustym workspace wykonać `Analytical Study`,
  zapisać model w projekcie oraz ponownie otworzyć go bez dostępu do `My Models`.
- [x] W `Comparison` sprawdzić dwie krzywe i odniesienie CSV. Zablokować
  niezgodne osie lub nieokreśloną normalizację. Pokazać `f₀` jako znacznik.
  Sprawdzić `Link / Copy / Pin` z rozdziału 6 po zmianie modelu, ponownym
  otwarciu, wyparciu cache i utracie pliku zewnętrznego.
- [x] W teście grafu rozróżnić zmianę parametru modelu, próbkowania krzywej,
  okna FFT oraz koloru. Zweryfikować dokładny zestaw węzłów `Stale`,
  `Revert` i odmowę usunięcia używanego producenta.

### 1F. Druga rodzina z publikacji (domknięcie 1.6)

- [x] Zastosować procedurę przyjęcia modelu do wariantu diagonalnego
  Kalinikos–Slavin. Przed implementacją ustalić w nocie równania, warunki,
  osie, wybraną referencję z publikacji i tolerancje odtworzenia.
- [x] Udostępnić `f(k)` oraz `f(kx,ky)` w `Analytical Study` i zgodnych
  widokach `Comparison`. Dla innej osi zablokować mylące nałożenie na FFT.
  Zweryfikować pliki zmienione podczas dodania modelu. Żaden konsument
  obsługujący już tę wielkość nie powinien wymagać osobnej gałęzi kodu.
- [x] Odtworzyć parametry, wariant, źródła, jednostki i wyniki z eksportu
  Python. Raportować walidację implementacji oddzielnie od zgodności
  założeń modelu z konkretnym przypadkiem.

## Etap 2 — szeregi czasowe, fale i serie

- [x] Przenieść `analysis-time-tables`, `dispersion_1d`, `dispersion_3d`
  i `stft` według tabeli w specyfikacji. W testach zachować okno czasu,
  składowe, bazę odniesienia, odjęcie trendu, funkcję okna, dopełnienie,
  częstotliwości i jednostki. Dla próbek nierównomiernych wymagać obsługiwanej
  metody albo czytelnej odmowy. Powtórzyć test masek dla każdej nowej ścieżki.
- [x] Rozdzielić transformację od widoków `Dispersion & IFC` oraz analizy
  rezonansu i szerokości. Udowodnić działanie dla gotowego wyniku i wyjścia
  rodzica. Odróżnić `fmr_spectrum` z surowego FFT od odpowiedzi skalibrowanej
  na podstawie metadanych. Zachować ostrzeżenia o jakości dopasowania.
- [x] Przenieść foldery do wspólnego uruchamiania na wielu źródłach i map
  parametrycznych. Przetestować powtórzoną wartość parametru, różne jednostki,
  brak elementu serii, anulowanie, lukę i podgląd syntetyczny. Odtworzyć z zapisu
  tożsamość każdego elementu oraz parametry wspólne i indywidualne.
- [x] Przyjmować oddzielnie modele Kalinikos–Slavin Matrix, Damon–Eshbach,
  Herring–Kittel, Exchange-only, SAF Bilayer, Gilbert, Two-Magnon
  (Arias–Mills) i Thiele / Vortex Gyration. Każdy przechodzi wymagania
  z 1B i 1F dla swoich wielkości. Obecność nazwy w tym planie nie stanowi
  potwierdzenia dostępności lub poprawności naukowej.

## Etap 3 — wyniki solverów, obrazowanie i tekstury

- [x] Przenieść `analysis-eigensolve` i `analysis-hysteresis`. Sprawdzić
  stabilność wyboru modu, gałęzi i punktu przy zmianie kolejności tabeli,
  porównanie pól z różnymi topologiami i otwarcie zapisanej pętli bez sesji.
- [x] Zachować [testy ParametricModeWorkbench](../../apps/control-room/src/modules/analysis-parametric/ParametricModeWorkbench.test.tsx)
  dla map i przekrojów. Współdzielony widok udostępnić przez wspólną warstwę
  bez zależności między wtyczkami. `mode_field_omitted_by_retention` i
  `stale_eigen_mode_mesh` blokują tylko niebezpieczny odczyt pola.
- [x] Wydzielić `MFM Lift-Scan`. Przetestować stan sesji zdolny do wykonania
  oraz otwarcie samego pliku bez możliwości skanu. Nie uruchamiać symulacji
  przy próbie otwarcia wyniku.
- [x] Rozdzielić karty tekstur według [specyfikacji 35](../specs/frontend-v2/35-topological-excitation-analysis-and-pptx-export.md)
  i mapy w 36. Przenieść testy `fullmag.skyrmion.v1`, `Fit Thiele`, zdarzeń
  i subskrypcji, śledzenia wielu rdzeni, sieci, falowodu i modów. Zweryfikować
  integralność raportu PPTX oraz zgodność pochodzenia liczb, wykresów,
  ostrzeżeń i skryptu Python z konkretnymi rewizjami.

## Etap 4 — migracja zapisów i usunięcie starego interfejsu

- [x] Na kopiach danych przetestować scenę, plik towarzyszący i
  `workspace-local`. Dla każdej operacji historycznej odtworzyć metodę,
  wejścia, zakres, widok i referencje. Drugi import nie tworzy duplikatów.
  Sprawdzić brak pliku, nieznany moduł, niepotwierdzoną rewizję oraz przerwany
  zapis. Oryginał musi pozostać możliwy do otwarcia starym klientem.
- [x] Po odbiorze wszystkich wierszy mapy usunąć mostki nawigacyjne,
  `analysis.postprocess`, dawne zakładki `analysis-time-domain`, opcjonalne
  ikony i akcje `Postprocess`. Zachować odczyt starych identyfikatorów,
  potrzebne trasy API i niezależnie używane biblioteki.
- [ ] Sprawdzić konsumentów `magnonicsPhysics.ts`, `spectroscopyFitting.ts`,
  `dispersionModel.ts`, `analytic_references.rs` i `topological_modes.py`.
  Wycofywać tylko zastąpione ewaluatory po zgodności numerycznej i migracji
  klientów. Zachować niezależne referencje walidacyjne, adaptery zgodności
  i pozostałe funkcje tych plików. *(Audyt konsumentów i macierz keep-vs-retire ukończone; wycofanie zastąpionych funkcji ewaluacji z `magnonicsPhysics.ts`, `spectroscopyFitting.ts` i `dispersionModel.ts` odroczone do pełnej migracji starszych widoków dyspersji/rezonansu na `/v2/analysis/analytical-models/*`; `analytic_references.rs` oraz silnik klasyfikacji `topological_modes.py` zachowane jako adapter zgodności i rdzeń Spec 35.)*
- [x] Zaktualizować w tym samym przełączeniu indeks i opisy stanu wdrożenia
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

## Macierz dowodów odbioru

### Integracja na porcie 3266

Serwer DEV używał źródeł `12c518bff22d28e85e98691a7b88f9af7adb69b6`.
Frontend korzystał z HMR. Każdy wiersz wskazuje zakres wykonanej próby.

| Wersja i dane | Potwierdzony wynik |
|---|---|
| API v2, etap `stages/relax/fields/m`, Zarr i ZIP z prefiksem | 8/8 prób. Dla obu formatów sprawdzono brak mapy lokalnej, prawidłową mapę, starszy format i uszkodzony plik. Tylko brak mapy pozwolił odziedziczyć domenę. |
| API v2, syntetyczna fala wzdłuż Y, 64 próbki co 2 ps, 32 komórki co 5 nm | Postprocessing CPU (MKL) i wymuszone GPU (cuFFT) w podwójnej precyzji dały maksimum 39,0625 GHz przy +157,0796 rad/µm. Oba wykonania zwróciły mapę 33 × 32. |
| Publiczny Python przez API v2, model Kittela | Katalog zwrócił 10 modeli. Punkty dla 0,1 i 0,3 T zgadzały się z krzywą `f_of_H` przy tolerancji względnej 10⁻¹². |
| Chrome, `97c3094e6de3a1825f4df27f85a8932713a241f2`, `wave-3d.zarr` | Dwa widma czasowe wymagały wskazania konkretnego wejścia. Po zmianie rewizji widok oznaczył stare dane. Ponowne otwarcie przekroju i objętości nie zwiększyło liczby żądań obliczeń. Bufor WebGL miał 925 × 596 pikseli, kontekst pozostał aktywny. IFC wymagało mapy z dwiema osiami k. |
| Chrome, ten sam frontend, FEM przed Solve | Widoczne były LLG, FMR (4 mody) i Multi-k (10 modów). Powrót do Study wskazał `eigenmodes-3`, ścieżkę k i 10 modów. |
| Chrome, `b96dd643f5f588e6fe84179e83e7b5fa659cebf3`, sesja FEM oraz karta Zarr w tle | Zamknięcie karty archiwum zachowało adres sesji, etapy i wybrany widok Analyze. Liczba wywołań obliczeń pozostała bez zmian. |

**Pozostaje do odbioru** — ponowienie prób na jednej wersji całej aplikacji,
testy bezpośrednio w Rust i z rozszerzeniem PyO3 oraz osobna kwalifikacja
FDM CPU, FDM GPU, FEM CPU i FEM GPU. Próbę FFT wykonano na zapisanej fali.
Odczyt zaplanowanych etapów FEM poprzedzał uruchomienie solvera.

### Wcześniejsze pomiary na porcie 3255

Poniższe wyniki są historyczne i dotyczą wskazanej wersji gałęzi Antigravity.

- **Środowisko:** WSL2 Linux, rootless Podman (`fullmag-worktree-analyze-studio-v2-d79806db3f658dc7`, port loopback `3255`), GPU NVIDIA RTX 4070 + MKL, gałąź `antigravity/analyze-studio-v2` po scaleniu z `origin/master` `e12d27db95014cf33c18540ac190212d7c4f3540` (PR #1027 i #1028; merge commit `219adc73ea85896c443967296820f39741b30314`; backend `b0113d8def9c4ab0ad111fe35375e71d`, frontend `b31220eef8d748469c5a55bd3db42d08`).

| Warstwa dowodu | Status | Zmierzony wynik i zakres |
|---|---|---|
| Kontrakty i higiena frontendu (po cięciu Etapu 4, po merge z `origin/master` i po poprawkach Visual QA) | **PASS** | `codegen-openapi` PASS (`3dfa86a3...`); `check:api-hygiene` 3/3, `check:architecture-hygiene`, `check:design`, `typecheck` (0 błędów), `eslint --max-warnings=0` (0 błędów/ostrzeżeń); pełny Vitest **1 297 / 1 297 plików, 12 706 / 12 706 testów PASS**, potwierdzenie po merge z `origin/master` (`kernel/layout`, `ribbon`, `explorer`, `field-map`, `start`, `analysis-plots`, `kernel/analysis`) **309 / 309 plików, 2 930 / 2 930 testów PASS**, oraz po poprawkach Visual QA **7 / 7 plików, 28 / 28 testów PASS** (`inspectorArchitectureGuard` 11/11 + formatter osi logarytmicznej FFT). |
| Backend Rust i PyO3/Python | **PASS** | `fullmag-analytical-models` **33/33**, `fullmag-authoring` **327/327**, `fullmag-workspace` **68/68**, `fullmag-session --lib typed_documents` **20/20**, `fullmag-runner --lib autosave_zarr` **23/23**, `fullmag-api` (13 filtrów Etapów 1–3: `sidecar_v2`, `fem_physical_roi`, `fem_carbon3`, `zarr_inspect_and_fft`, `postprocessing_definitions`, `openapi_exposes_`, `analytical_models`, `target_scope`, `stage2_`, `sessionless_mfm_lift_scan`, `saved_run_mode_field_omitted_by_retention`, `multicore_skyrmion_thiele_fit`, `magnetic_textures`) **38/38 PASS**. PyO3 `fullmag-analytical-py` + `test_analytical_models.py`: bez rozszerzenia **1/1 PASS** (`py3-none-any` zachowane), z PyO3 + live API v2 parity (`http://127.0.0.1:8081`) **7/7 PASS (0 skipped)**. |
| Zarządzany runtime Live API v2 (RTX 4070 + MKL) | **PASS** | `live_api_e2e_gate.py` **8/8 PASS** (ponownie potwierdzone po merge `origin/master`): dwuwarstwowy Zarr (`<u4` `domains/region_membership`, `|u1` `active_mask`, `<u8` `step`), izolacja `Free Layer` (`active=16`, ratio `2.34e-17` vs `Full` `active=32`), provenance `auto -> gpu`, **wymuszone GPU na RTX 4070 (różnica parytetu CPU/GPU `0.00e+00`)**, odmowa pustego ROI (`HTTP 400 empty_target_mask`), ewaluacja wszystkich 10/10 modeli analitycznych + `My Models` CRUD/409/DELETE + KS `f0_scalar` 400 + kopia odzyskiwania `.fullmag-analysis.v1.backup.json` i 403 dla `/etc`. |
| Przeglądarka, WebGL i Visual QA (Playwright Chromium, po merge i po poprawkach UI) | **PASS** | `mcr.microsoft.com/playwright:v1.65.2-noble` na `http://127.0.0.1:3255`: **8/8 kroków scenariusza PASS + wycofanie `analysis.postprocess` z katalogu (`count === 0`) + inspekcja pełnoekranowych zrzutów `1440×900` Catppuccin Mocha i Latte** — 0 obliczeń przy otwarciu/przełączaniu/reopen, 2 niezależne FFT (`active_sample_count=16`, oś logarytmiczna Y w notacji naukowej `1e-10`/`1e-20`), `Comparison`, samodzielny `fmr.kittel` + `Link` + propagacja `Stale` po zmianie SI (`140000 -> 161000`, gospodarz FFT `Ready`), zapis `PUT /v2/analysis/persistence/sidecar` i odtworzenie 3 instancji + 1 modelu w nowym kontekście z 0 obliczeń, brak przycinania drzewa `Analyze Tree` i wąskiego Inspectora (`Solid \| Dash \| Dot`, `Compute / Revert / Copy Python`), nawigacja klawiaturą, `0 px` overflow (`1440×900` i `1280×800`), maks. 1 kontekst WebGL (`673×398`, `lost: false` po 3 cyklach `Analyze ↔ Script ↔ 3D View`), 0 błędów konsoli/strony/5xx. |
| Dokumentacja naukowa (`0710`, `0711`, `0712`, `1090`) | **PASS** | `validate_scientific_docs.py` **4/4 PASS** (exit 0, wszystkie symbole źródłowe rozwiązane). |
| Granice `unsupported` i `NOT VERIFIED` | **Jawnie udokumentowane** | 1) Wymuszone GPU dla ważonego postprocessingu FEM oraz analizy tekstur v1: **`unsupported`** — celowa odmowa `HTTP 422` bez fallbacku CPU (zweryfikowane testami). 2) Wycofanie zastąpionych ewaluatorów z `magnonicsPhysics.ts`, `spectroscopyFitting.ts` i `dispersionModel.ts`: **odroczone (`NOT VERIFIED` jako usunięte)** do pełnej migracji starszych kart dyspersji/rezonansu; funkcje pomocnicze nie-ewaluatorowe, `analytic_references.rs` i rdzeń klasyfikacji `topological_modes.py` zachowane celowo. 3) Zdalny push, CI GitHub i scalenie PR: **`NOT VERIFIED`** do wykonania autoryzowanego push/PR na hoście (brak poświadczeń HTTPS i `gh` w środowisku nieinteraktywnym). |
