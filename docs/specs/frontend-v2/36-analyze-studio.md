# 36 — Analyze Studio. Moduły, instancje i wyniki

**Kontrakt etapów 1A–4 w trakcie integracji • 30 grudnia 2026 • [kryteria odbioru i historyczne wyniki weryfikacji](../../architecture/analyze-studio-masterplan.md)**

Użytkownik dodaje analizy do własnego drzewa. Może policzyć widmo całej próbki,
zduplikować analizę dla jednej warstwy, porównać wyniki i dołączyć do obu
ten sam model analityczny. Każda analiza zachowuje własne ustawienia i wynik.
Otwarcie istniejącego wykresu nigdy nie zleca nowych obliczeń.

To główna specyfikacja wieloinstancyjnego `Analyze Studio`. [Plan migracji i macierz dowodów](../../architecture/analyze-studio-masterplan.md)
dokumentuje zakres etapów 1A–4, wcześniejsze wyniki testów (Rust, Python/PyO3, OpenAPI v2,
Vitest, RTX 4070 Live API, Playwright Browser/WebGL E2E) oraz jawne granice
`unsupported` / `NOT VERIFIED` (w szczególności: wymuszone GPU dla ważonego
postprocessingu FEM oraz analizy tekstur v1 pozostają `unsupported` z jawnym
błędem HTTP 422 bez fallbacku CPU). [Specyfikacja 32](32-results-analysis-feature-modules.md)
dokumentuje historyczną bazę Hybrydy A+B, której nawigację, stan i monolityczny
wpis `analysis.postprocess` zastąpił niniejszy kontrakt przy zachowaniu odczytu
starszych identyfikatorów, tras API v2 oraz granic [Live Charts i Quick Chart](16-charts-analysis-module.md).
Wersje zasobów określają [API v2](../resource-first-control-room-api-v2.md) i OpenAPI.
Znaczenie wielkości definiują [noty naukowe](../../physics/).

**Skróty** · [Praca w interfejsie](#2-jedna-powierzchnia-pracy) · [Otwieranie](#3-pięć-intencji-otwierania) · [Katalog](#4-katalog-i-mapa-migracji) · [Zależności](#5-stan-zależności-i-wykonanie) · [Modele](#6-modele-z-publikacji-we-wszystkich-analizach) · [Target](#7-target-od-zapisu-danych-do-obliczeń) · [Zapis](#8-dokument-api-i-odtwarzanie)

## 1. Co użytkownik aktywuje

| Pojęcie | Co oznacza | Przykład |
|---|---|---|
| `Module` | Definicja dostępna w katalogu. Określa wymagania, metody, wyjścia i widoki. | `FFT Spectrum` |
| `Instance` | Utworzona przez użytkownika konfiguracja z trwałym identyfikatorem, nazwą, wejściami i historią ostatniego wykonania. | `FFT · Free Layer` oraz `FFT · Edge` |
| `Dataset` | Zbiór wejściowy albo konkretna rewizja wyjścia. Kilka instancji może czytać ten sam zbiór. | Trajektoria etapu, widmo warstwy, tabela pików |
| `View` | Sposób oglądania danych wybranej rewizji. | `Spectrum`, `Peaks`, `Mode · 8.88 GHz` |

Dodanie modułu tworzy instancję. Ponowne dodanie tworzy drugą. Wybór w drzewie
zmienia kontekst pracy, a usunięcie instancji zachowuje moduł w katalogu.
`AnalyticalModelInstance` jest konfigurowalnym modelem projektu, który można
wykorzystać w wielu analizach. Katalog publikacji, instancja modelu i obliczona
krzywa mają osobne identyfikatory.

### Struktura drzewa i ekran wejściowy (3 sekcje robocze + wspólny wybór źródła)

Aktualna decyzja produktowa (zaktualizowana 30 grudnia 2026) porządkuje wejście
do `Analyze` jednolicie dla aktywnej symulacji, pustej sesji oraz archiwum:
wspólny przełącznik **`Data Sources`** (`Active Study`, `Saved Runs`,
`Imported Files` + otwieranie `.zarr` / `.zarr.zip` / `.h5`) znajduje się
bezpośrednio nad **trzema widocznymi sekcjami roboczymi**:

```text
Analyze Studio
├─ Data Sources (wspólny przełącznik nad sekcjami: Active Study / Saved Runs / Imported Files)
├─ Solver Results (automatycznie ze Study przed i po Solve oraz z archiwów)
│  ├─ LLG · Ringdown                          Ready
│  │  ├─ Time Traces
│  │  ├─ Magnetization
│  │  └─ Saved Fields
│  └─ Eigensolve · Free Layer                 Pending / Ready
│     ├─ Eigenfrequencies
│     ├─ Eigenmodes
│     ├─ Modal Dispersion (gdy multi-k — zachowuje tożsamość Eigensolve)
│     └─ Mode Visualization (blokowane osobno przy spectrum_only)
├─ Postprocessing (instancje dodawane ręcznie + jawne Compute)
│  ├─ ＋ Add Analysis
│  ├─ FFT · Full                              Ready
│  │  ├─ Spectrum
│  │  ├─ Peaks
│  │  └─ Mode · 31.25 GHz
│  ├─ Space-Time FFT
│  │  ├─ Dispersion · S(k, f)
│  │  ├─ Profile · 31.25 GHz · all k
│  │  ├─ Mode · k = −8 rad/µm · 31.25 GHz · 2D
│  │  └─ Mode · k = −8 rad/µm · 31.25 GHz · 3D
│  ├─ FFT · Free Layer                        Ready
│  │  ├─ Spectrum
│  │  ├─ Peaks
│  │  └─ References
│  │     └─ ↗ Kalinikos–Slavin · YIG          f₀ (Link)
│  └─ Comparison · Full vs Free Layer         Draft
└─ Analytical Studies (niezależne od symulacji i plików)
   ├─ ＋ Add Analytical Study / Analytical Model Library (10+ modeli + My Models)
   └─ Kalinikos–Slavin · YIG                  Ready (v2 contract)
```

1. **Solver Results** wynika bezpośrednio z aktywnych etapów `Study` (`readStudyStageSource` + `useStageExecutionResource` + `useStudyStageResultsResource`), także przed `Solve` (`Pending` z akcją `"Open stage in Study"`), oraz z potwierdzonych produktów otwartych archiwów bez aktywnego `Study`. Dwa etapy tego samego typu mają osobne węzły po stabilnym `stageId`. Dla samego czasowego LLG w drzewie nie powstaje fikcyjny wpis `Eigensolve`, a w wyborze/katalogu `Eigensolve` jest wyłączony z powodem `"Eigensolve requires an eigenmode study stage or saved eigenmode results."`. Brak zapisanych pól modów (`spectrum_only`) blokuje wyłącznie `Mode Visualization` bez blokowania tabeli `Eigenfrequencies`.
2. **Postprocessing** grupuje ręcznie dodawane instancje transformacji nad plikami `.zarr`, `.zarr.zip` i `.h5` (wiele niezależnych instancji `FFT Spectrum`, `STFT`, `Space-Time FFT`, ekstrakcja modów, `Comparison`) z własnym Inspectorem i jawnym `Compute`.
3. **Analytical Studies** działa również w pustej sesji bez solvera i pliku. Wspólna biblioteka `Analytical Model Library` (`useAnalyticalModelLibraryResource`, wszystkie modele z API + `My Models`, 7-zakładkowa karta modelu) zasila wszystkie punkty wejścia. Modele podlegają wersjonowaniu kontraktu `fullmag.analytical_model_contract.v2` oraz bezpiecznemu odtwarzaniu fail-closed (migracja wyłącznie przy wykazanej równoważności numerycznej; w przeciwnym razie zachowanie oryginału i wyników tylko do odczytu z blokadą przeliczenia).
4. Kliknięcie piku wybiera próbkę. Gdy brakuje pola modu, użytkownik widzi `＋ Extract Spatial Mode (Compute)`. Dopiero ta akcja zleca ekstrakcję dla wybranego piku i rewizji. Po sukcesie `Mode · …` otwiera gotowe pole.

### Rozróżnienie wyników modalnych i transformacji trajektorii

| Wybór użytkownika | Źródło i warunek dostępności | Tożsamość wyniku |
|---|---|---|
| `Solver Results → Eigensolve · FMR` | Etap modalny FMR lub odpowiadający mu zapisany wynik | Etap, rewizja, identyfikator modu własnego. |
| `Solver Results → Eigensolve · Multi-k → Modal Dispersion` | Etap dla wielu punktów k lub zapisane widmo modalne na ścieżce k | Etap, rewizja, punkt k i identyfikator modu. Widok pola wymaga zapisanych wektorów. |
| `Postprocessing → FFT Spectrum → Peaks → Extract Spatial Mode` | Widmo czasowe. Do ekstrakcji potrzebna jest trajektoria przestrzenna. | Instancja, rewizja widma i próbka piku. Pole jest zespoloną składową czasową odpowiedzi w wybranej częstotliwości. |
| `Postprocessing → Space-Time FFT → Dispersion → Pick mode` | Pełna mapa S(k, f) lub przekrój S(kₓ, kᵧ, f) o znanej dodatniej częstotliwości. Wymaga oryginalnej trajektorii na regularnej siatce. | Instancja, rewizja, indeks częstotliwości, indeksy k z zachowaniem znaku i widok 2D lub 3D. |
| `Postprocessing → Space-Time FFT → Dispersion → Extract profile · all k` | Trajektoria na regularnej siatce z równomiernym próbkowaniem czasu. Wybór punktu na mapie lub dodatniej częstotliwości bieżącego przekroju. | Instancja, rewizja mapy i indeks częstotliwości. W polu sumują się wkłady wszystkich k dla tej częstotliwości. |

W `Postprocessing` widok `FMR & Resonance` może korzystać z wyniku
`FFT Spectrum`, a `Dispersion & IFC` z wyniku `Space-Time FFT`. Gdy pasuje
kilka widm tego samego źródła, użytkownik wybiera konkretne wejście.
Powiązanie zapamiętuje instancję, wyjście i rewizję. Zmiana rewizji lub utrata
danych po odświeżeniu oznacza `Stale`. Użytkownik jawnie wskazuje bieżący
wynik. Otwarcie widoku nie zleca transformacji. Surowe widmo zachowuje
oznaczenie braku kalibracji. Kontury IFC wymagają dwóch osi k.

O dostępnych osiach decyduje siatka wybranej warstwy po przycięciu zakresu.
Jeśli zmienia się tylko Y, transformacja 1D korzysta z kierunku 90°.
Przy pierwszej ekstrakcji profilu `all k` lub pola widma czasowego
`Mode settings` pokazuje częstotliwość,
rewizję widma, czas, obszar i filtry. Dla siatki FDM użytkownik może
wybrać inną składową oraz przekrój 2D lub objętość 3D. Objętość wymaga
więcej niż jednej warstwy w wybranym zakresie Z. Zmiana składowej nie
nadpisuje widma źródłowego. Identyfikator profilu rozróżnia próbkę, wymiar
i składową w ramach tej samej rewizji. Dla FEM profil używa wektorów
w węzłach. Obliczenia rozpoczyna `Compute mode`. Ponowne otwarcie zachowanego
pola nie wymaga obliczeń. Zmiana obszaru, czasu lub filtrów wymaga
edycji źródłowego widma w Inspectorze i ponownego `Compute`.
Profil `all k` obejmuje wszystkie wektory falowe dla wybranej częstotliwości.

Testy formularzy, Inspectora, obliczeń i widoków uruchamia
`just docker-dev-control-checks "$PWD" frontend-analyze` w działającej grupie
Compose. Testy źródeł uzupełnia próba w przeglądarce z odczytem wyników API
i sprawdzeniem bufora WebGL dla profilu 3D.

Samo LLG z zapisanymi polami wystarcza do dodania obu transformacji.
Przy samym średnim przebiegu czasowym brakuje informacji o rozkładzie przestrzennym.
Pole przy wybranym f pochodzi z ponownego odczytu oryginalnej trajektorii na jawne
żądanie. Z mapy mocy nie odtwarza się fazy. Wybór innego k w tym samym wierszu
mapy daje ten sam profil `all k`.

W `Space-Time FFT` i powiązanym `Dispersion & IFC` kliknięcie standardowo
pokazuje próbkę. `Extract mode` otwiera ustawienia dla zaznaczenia. Po włączeniu
`Pick mode` kliknięcie punktu w wybranym paśmie otwiera to samo okno ze znakiem
wektora falowego, częstotliwością, składową i filtrami. Dopiero `Compute mode`
zleca obliczenie. Gotowy widok można otworzyć bez przeliczania, a dla tej samej
próbki wybrać inną składową w `Mode settings`. W pomniejszonej
mapie obowiązują indeksy maksimum danego bloku przed redukcją. Dla przekroju
liczy się częstotliwość opublikowanego wyniku. Suwak kolejnego obliczenia nie
zmienia wyboru. Widoki strefy złożonej i częstotliwości szczytowej oraz 0 Hz
nie oferują tej komendy.

Jedno żądanie `temporal_fft` zachowuje zakres trajektorii, parametry czasowe
i maskę. Przekazuje `focus_frequency_hz` oraz `mode_wavevector_rad_per_m`
w postaci `[k]` lub `[kx, ky]`. Widok wymaga zgodnych współrzędnych zwróconych
przez API. [Rzut pola zespolonego](../../physics/1090-analysis-target-scope-and-fem-physical-roi-weighting.md)
poprzedza uśrednienie po grubości. Dla wielu warstw 2D i 3D są dostępne
z jednej odpowiedzi. Przy jednej warstwie `3D layer` pokazuje ją w przestrzeni
bez powielania w Z. Powrót do mapy zachowuje wybór, a zmiana widoku nie
zleca obliczeń. Fale o wspólnym k i f pozostają nałożone.

Nad polem wybranego modu `Play wave` uruchamia animację w reprezentacji
`Phasor`. Czas biegnie w tę samą stronę dla obu znaków k. Kierunek ruchu
grzbietów wynika z fazy przestrzennej zapisanego pola. Etykieta k wskazuje
kierunek wektora falowego w układzie próbki. Przy k = 0 pole oscyluje bez
przesunięcia. Tempo 0.5×, 1× lub 2× zmienia wyłącznie odtwarzanie. Przy 1×
cykl trwa nominalnie 2 s, a przy ograniczeniu ruchu w systemie 4 s.

`Pause wave` zatrzymuje pole. Suwak φ, `+90°` i `Reset phase` zatrzymują
animację i ustawiają fazę. Zmiana 2D ↔ 3D tego samego modu zachowuje fazę,
tempo i stan odtwarzania. Ukrycie karty wstrzymuje zegar. Inna próbka (k, f)
zaczyna od 0° i czeka na polecenie użytkownika. Odtwarzanie korzysta z lokalnego
pola zespolonego i nie zleca kolejnego FFT.

## 2. Jedna powierzchnia pracy

`Analyze` pozostaje w `analysis-plots` w `viewport-main`. `Live Charts` śledzi
aktywny bieg. `Quick Chart` pokazuje przypiętą tabelę w dolnym panelu. Przejście
do `Analyze` zachowuje ich ustawienia. Działa z sesją, w `empty-session`,
`project-readonly` oraz `standalone-folder`. Otwieranie projektu nie wywołuje
`Solve` ani nie tworzy sesji ([ADR 0039](../../adr/0039-project-workspace-without-runtime-session.md)).

| Miejsce | Zawartość i działanie |
|---|---|
| Lewa listwa | Tylko strefa kontekstowa zmienia się na dwie stałe ikony Mauve, `Analyze Tree` i `＋ Add Analysis`. Globalne `Model`, `Jobs`, `Diagnostics` i `Errors` zachowują miejsca. Niedostępne akcje podają powód. |
| Lewe drzewo | Nad sekcjami znajduje się wspólny przełącznik `Data Sources` (`Active Study`, `Saved Runs`, `Imported Files` + otwieranie archiwów). Poniżej widoczne są trzy sekcje robocze: `Solver Results` (automatyczne etapy `Study` i produkty archiwów), `Postprocessing` (foldery i ręcznie dodawane instancje z `References`) oraz `Analytical Studies` (modele projektu i samodzielne studia z wejściem do `Analytical Model Library`). |
| Centrum | Bez aktywnego wyboru pokazuje jednolity ekran startowy (dla aktywnej symulacji, pustej sesji i archiwum) ze wspólnym wyborem źródła nad trzema kartami: `Solver Results`, `Postprocessing` i `Analytical Studies`. Bezpośrednie `Open result`, węzeł `solver-result` lub zapisana instancja otwierają od razu właściwy widok i zachowują go przy powrocie do projektu (`A → B → A` po `stageId`). Nowa transformacja trajektorii ma okno ustawień. Istniejącą analizę edytuje się w prawym Inspectorze. |
| Prawy panel | Globalny `Selection` zachowuje stan Model Builder. Aktywny węzeł korzysta ze wspólnego [InspectorTemplate](13-inspector-and-property-editing.md). Ukryty panel jest nieaktywny i poza kolejnością fokusu. |
| Wstążka, menu i skróty | Uruchamiają te same komendy i pokazują te same przyczyny niedostępności co drzewo. Kontekst pochodzi z panelu mającego fokus. |

`AnalyzeStudioHost` obsługuje `Solo`, `+ 2D`, `+ 3D` i `A vs B` dla obsługiwanych
wyników w `SpatialModeViewerPane`. Porównanie wizualne dwóch pól nie oblicza
różnicy. Współdzielenie środka z inną kartą, np. `Script`, obsługuje powłoka
według [ADR 0091](../../adr/0091-bidirectional-python-script-authoring-and-surgical-sync.md).
Wewnętrzny podział dotyczy wyłącznie miejsca przydzielonego `Analyze`. Obowiązuje
jeden viewport WebGL w powłoce, lokalne widoki analizy korzystają z Canvas2D.
Jawna projekcja pola FMVP z `parametric_cube` używa wspólnego viewportu 3D
zgodnie z [ADR 0093](../../adr/0093-parametric-study-loops-and-pcss-dag-orchestration.md).
Odmowa pobrania pola przez politykę retencji lub niezgodną siatkę pozostawia
aktywne widma i wybór punktu z wyjaśnieniem braku pola.
Ukrycie widoku zwalnia subskrypcje, dzierżawy danych i pracę renderera.

### Drzewo, katalog i Inspector

- Wyszukiwanie filtruje drzewo, zachowując ścieżkę do znalezionego węzła.
  `Rename`, `Move up/down`, przeciąganie i przenoszenie między folderami
  zmieniają organizację. Każda akcja ma odpowiednik klawiaturowy.
  Folder nie nadaje źródła, kolejności obliczeń ani zależności.
- Menu instancji zawiera `Compute`, `Revert`, `Duplicate`, `Change source`,
  `Add analysis from result`, `Compare with…`, `Save as template` i `Delete`
  w zależności od stanu. `Add analysis from selection` przekazuje dokładną
  selekcję jako wejście szkicu. Duplikat zachowuje jawne powiązania i własną
  kopię parametrów. Dostaje nowe ID bez aktywnego zadania lub własnego wyniku.
- Katalog wyszukuje po nazwie, wielkości i metodzie. Kategorie pomagają
  znaleźć moduł. Nieaktywna metoda pokazuje konkretny brak, np. brak drugiej
  osi przestrzennej. Zmiana źródła w katalogu nie przepina innych instancji.
  Dostępne są moduły, szablony i biblioteka modeli.
- Inspector źródła pokazuje bieg, etap, metodę FDM/FEM, rewizję, kompletność,
  osie, zakresy, jednostki, próbki i dostępne domeny. Odstęp czasu, granicę
  Nyquista i zakres `k` podaje tylko z potwierdzonych danych. Czas przyjęty
  umownie (np. `assumed_1ps`) wymaga oznaczenia oraz potwierdzenia skali przed
  ilościowym porównaniem.
- Dodanie widma FFT, STFT lub dyspersji z ekranu startowego, katalogu, drzewa
  lub etapu otwiera okno ustawień. `Cancel` i zamknięcie okna niczego nie
  zapisują. `Create analysis` tworzy tylko szkic. Dopiero `Compute` uruchamia
  wybraną operację. Kolejne zmiany w Inspectorze pozostają przy tej instancji
  i wymagają ponownego `Compute`.
- Okno i Inspector używają tych samych pól. Użytkownik wybiera składowe,
  zakres czasu, obszar w przestrzeni, usuwanie trendu, okna, dopełnienie
  zerami, pasmo częstotliwości, usuwanie DC i urządzenie. Granice przedziałów
  indeksów są prawostronnie otwarte. Filtr zeruje próbki poza pasmem po FFT.
  STFT ma długość okna i krok. Przebieg przestrzennie uśredniony przed STFT
  może zniknąć przy przeciwnych fazach, dlatego można ograniczyć obszar.
  STFT udostępnia składowe mx, my, mz i poprzeczną oraz urządzenia Auto i CPU.
  Oś pozioma spektrogramu to środki okien w ns, a pionowa to częstotliwość
  w GHz. W dyspersji dla osi X średnia obejmuje Y i Z,
  dla Y obejmuje X i Z, a w przekroju ukośnym oraz na płaszczyźnie obejmuje Z.
  Średnia sygnału zachowuje względną fazę. Średnia mocy pozwala zobaczyć
  sygnały, które znoszą się w średniej sygnału. Mod z widma wykorzystuje
  częstotliwość wybraną na wyniku i parametry obliczonego widma. Zapisane
  wyniki solvera otwierają się bez tworzenia transformacji.
- Inspector analizy układa w jednym szablonie `Input`, `Target`, `Quantity & Component`,
  `Time / Sweep Window`, `Method`, `Analytical Models`, ustawienia
  widoku i stopkę `Compute / Revert / Copy Python`. To sekcje warunkowe.
  Model bez trajektorii nie ma pustego wyboru pliku. Zaznaczenie ROI na mapie
  uzupełnia szkic tej samej sekcji. Akcja `Cancel` dotyczy konkretnej próby.
  Zmiana węzła zachowuje szkic, błędy walidacji i ostatni dobry wynik.

## 3. Pięć intencji otwierania

`Home`, `Study`, `StageResultLink`, skróty `Results`, katalog, wstążka i paleta
wywołują ten sam mechanizm. Dozwolone są odczyt metadanych i pobranie istniejących
danych. Żadna z poniższych komend nie uruchamia obliczeń.

| Etykieta i komenda | Efekt | Ponowienie lub brak danych |
|---|---|---|
| `Open in Analyze` · `analyze.openSource` | Rejestruje i wybiera źródło, pokazuje metadane i sugestie. | Ten sam bieg, etap i rewizja prowadzą do tego samego źródła. Plik nie wybiera automatycznie metody. |
| `Open in Analyze → <Module>` · `analyze.createDraftInstance` | Tworzy wybrany szkic z jawnymi wejściami. Dopuszcza pusty zestaw dla samodzielnych modeli. | Kolejne świadome dodanie tworzy osobny szkic. Niepełna konfiguracja blokuje wykonanie. |
| `Open saved analysis` · `analyze.openSavedAnalysis` | Przywraca zapisaną instancję po ID z definicją, powiązaniami i ostatnim dostępnym wynikiem. | Ponowne otwarcie wybiera tę samą instancję i chroni lokalny szkic. Brak wejścia wymaga jawnego ponownego wskazania. |
| `Open result` · `analyze.openResult` | Otwiera dokładną rewizję istniejącego wyniku etapu lub instancji i wskazany widok. | Ponowienie jest idempotentne. Brak artefaktu daje komunikat z właściwym ID. Nie wolno wybrać nowszego wyniku ani liczyć go ponownie. |
| `Add from template` · `analyze.instantiateTemplate` | Tworzy w jednej transakcji folder, nowe ID i szkice ze zmapowanymi zależnościami. | Kolejne dodanie tworzy drugi zestaw. Niedostępne wejścia są jawne, a błąd struktury wycofuje całą operację. |

Gotowa pętla histerezy z etapu otwiera się przez `Open result`. Sama trajektoria
etapu jest źródłem dla przyszłego FFT. Zwykła nawigacja, przywrócenie karty,
odświeżenie, cofnięcie i ponowne otwarcie odnośnika odtwarzają wybór po
identyfikatorach. Nie powtarzają tworzenia szkicu, importu ani zapisu. Brak
dostępu, niezgodna rewizja i usunięty wynik mają osobne komunikaty.

Za historię odpowiada `TabRouteSync` według [kontraktu nawigacji](10-shell-menu-and-navigation.md#4-navigation-state).
Przy odtwarzaniu należy rozróżnić dokument, źródło, instancję, wyjście,
rewizję i widok. Sam dawny `plugin` wybiera typ narzędzia. Gdy nie wskazuje
jednej instancji, użytkownik wybiera ją z drzewa. Ścieżki plików, parametry
formularzy i poświadczenia pozostają poza adresem.

### Szablony startowe

| Szablon | Co przygotowuje |
|---|---|
| `FMR Study` | Przebiegi, widmo i analiza rezonansu. Kalibracja i zależność od pola wymagają odpowiednich wejść. |
| `Spin Wave Study` | Transformata przestrzenno-czasowa oraz dyspersja z wyjścia transformaty. IFC wymaga dwóch osi falowych. |
| `Skyrmion Dynamics` | Śledzenie rdzenia i ładunek topologiczny z tej samej trajektorii. |
| `Eigenmode Study` | Analiza modów własnych i porównanie ich nakładania po wybraniu pary. |
| `Hysteresis Study` | Gałęzie, punkty i metryki pętli z uporządkowanego przebiegu pola. |
| `Custom` | Zapisana konfiguracja użytkownika ze wskazanymi miejscami na dane i zależnościami wewnętrznymi. |

Szablon przenosi konfiguracje i role wejść. Nie kopiuje aktywnych zadań, wyników
ani prywatnych ścieżek do plików. Katalog udostępnia zestaw po wdrożeniu
jego modułów. Utworzenie folderu ze szkicami nie planuje automatycznego przebiegu.

## 4. Katalog i mapa migracji

`Data Sources` obsługuje `active-study` (także wyniki częściowe), `saved-run`,
`standalone-file` (`.zarr`, `.zarr.zip` i `.h5`) oraz `folder-batch`.
Import CSV lub JSON wymaga rozpoznania schematu oraz jawnego przypisania
wielkości i jednostek, jeśli plik ich nie określa. Sama nazwa ani rozszerzenie
pliku nie potwierdzają jego zawartości.

Każdy wiersz wskazuje docelowe miejsce funkcji. Nazwy metod transportowych
pozostają czytelne dla starych zapisów. Zdolność do otwarcia wyniku i zdolność
do jego obliczenia są sprawdzane oddzielnie. Etap oznacza zakres planu,
bez deklaracji gotowości konkretnego solvera lub urządzenia.

| Obecny właściciel lub metoda | Cel w Analyze | Warunek i wynik | Etap |
|---|---|---|---|
| `analysis.runs`, inspekcja pliku i skan folderu z `analysis.postprocess` | `Data Sources` | Biegi, pliki, serie, metadane, wyszukiwanie i pochodzenie. Wybór elementu serii zachowuje jego ID. | 1C |
| `temporal_fft` | `FFT Spectrum` | Sygnał czasowy lub obsługiwana trajektoria → widmo, piki, jawna ekstrakcja pola, jeśli dane są przestrzenne. | 1D |
| Biblioteka oraz dawne nakładki | `Analytical Models` i `Analytical Study` | Modele bez sesji, porównanie teorii, przemiatanie parametrów, wykresy 1D, mapy 2D i powierzchnie 3D zgodnie z manifestem. | 1B, 1E, 1F |
| `Compare`, referencje plikowe i krzywe | `Comparison` | Co najmniej dwa jawne wejścia. Wspólne osie, zestawienie, ewentualnie oddzielnie obliczona różnica lub dopasowanie. | 1E |
| `analysis.time-tables`, zapisane tabele i sygnały | `Time Traces & Data Tables` | Wskazany etap i kolumny → wiersze, osie, selekcje, eksport. | 2 |
| `dispersion_1d`, `dispersion_3d` | `Space-Time FFT` | Odpowiednie próbkowanie czasoprzestrzenne → `S(k,f)` albo `S(kx,ky,f)`. | 2 |
| `stft` | `Spectrogram STFT` | Próbki czasu, okno i krok → mapa czasu i częstotliwości. | 2 |
| `analysis.dispersion` | `Dispersion & IFC` | Gotowe dane dyspersji lub wynik `Space-Time FFT` → gałęzie, przekroje, kontury stałej częstotliwości przy dwóch osiach. | 2 |
| `analysis.resonance` | `FMR & Resonance` i `Linewidth & Damping` | Odpowiedź lub widma z jawną normalizacją → piki, fit, szerokości i zależności po serii. Surowe widmo FFT nie jest skalibrowaną podatnością. | 2 |
| Folder Batch, sweep i nakładanie serii | `Run on multiple sources` oraz `Parameter Sweep Map` | Pierwsza akcja stosuje konfigurację do jawnej listy. Druga buduje mapę wyników z osią parametru, jednostką i lukami. | 2 |
| `analysis-parametric`, `ParametricModeWorkbench` | Wspólny widok `parametric_cube` w `Eigenmode Analysis` i `Dispersion` | Zachowuje osie, przełączanie przekroju, wybór przypadku, punktu k i modu, śledzenie gałęzi, ostrzeżenia i politykę retencji pól. | 2, 3 |
| `analysis.eigensolve` | `Eigenmode Analysis` i `Mode Overlap` | Wartości własne → tabela. Pola i zgodna baza → wizualizacja oraz porównanie wybranych modów. | 3 |
| `analysis.hysteresis` | `Hysteresis` | Sekwencja punktów pola ze ścieżką i kierunkiem → gałęzie, pętle mniejsze, metryki i zapisane pola punktów. | 3 |
| Skan MFM w `analysis.postprocess` | `MFM Lift-Scan` | Obliczenie wymaga obsługiwanego stanu magnetyzacji w sesji. Zapisany skan pozostaje odczytywalny po jego jawnej identyfikacji. | 3 |
| `core_tracking`, raport `fullmag.skyrmion.v1`, `Magnetic Textures / Core` | `Core Tracking` oraz `Topological Charge` | Tory, identyfikacja rdzeni, zdarzenia, `Fit Thiele` i `Q(t)`. Import raportu nie zastępuje wymaganych pól wejściowych. | 3 |
| `Magnetic Textures / Lattice` | `Texture Lattice` | Pozycje i relacje między rdzeniami → sieć, defekty, dynamika kolektywna. | 3 |
| `Magnetic Textures / Waveguide` | `Waveguide Transport` | Dane falowodu i odpowiednie monitory → trajektorie, transport i rozpraszanie. | 3 |
| `Magnetic Textures / Modes` | `Topological Modes` | Właściwe pola i próbkowanie → klasyfikacja, spektroskopia oraz dostępne analizy nieliniowe. | 3 |
| `Magnetic Textures / Report` | `Export report` | Wskazane rewizje, podpisy, ostrzeżenia i provenance → `.pptx`. Zachowany eksport Pythona. | 3 |

Każda z pięciu dawnych kart `analysis.magnetic-textures` ma następcę w tabeli.
Zasady danych, monitorów, zdarzeń, walidacji i raportów tekstur pozostają
w [specyfikacji 35](35-topological-excitation-analysis-and-pptx-export.md).
`Switching Analysis`, `Stray Field Analysis`, `Transmission S₂₁`, `Magnon Optics`
i `Nonlinear STO` czekają poza katalogiem na obsługiwany silnik i testy.
Dostęp do istniejącej funkcji pozostaje przez adapter w katalogu do odbioru
jej następcy. Po etapie 4 znika wspólna pozycja `Postprocess` wraz z dawną
listą opcjonalnych wtyczek. Zasoby `/v2/analysis/postprocessing/…` mają
niezależny cykl wersjonowania.

### Warunki aktywacji

`AnalyzeModuleDefinition` w `kernel/analysis` opisuje stabilne `id`, nazwę,
kategorię, wersję konfiguracji, role i liczność wejść (`none`, `single-source`,
`multi-input`, `parent-output`), metody, rodzaje wyjść i widoków, akceptowane
wielkości referencyjne, komendy i leniwy import. Wspólny host i drzewo czytają
metadane. Kod widoku i Inspectora ładuje się dopiero na żądanie. Błąd importu
pozostaje lokalny i umożliwia ponowienie. Moduły wymieniają deskryptory przez
jądro bez wzajemnych importów i osobnych kopii stanu.

`evaluateAvailability` sprawdza każdą rolę na podstawie inspekcji, deskryptorów
zbiorów, wymaganych osi, jednostek, topologii, zakresu, stanu sesji i możliwości
konkretnej metody. Typ źródła służy wyłącznie do wstępnej filtracji. Brak
potwierdzenia, trwająca inspekcja, błąd lub niepełne dane blokują daną czynność
z wyjaśnieniem. Szkic z niezwiązanym wejściem jest dozwolony. Serwer ponawia
walidację na tych samych rewizjach przed wykonaniem. Dla serii pokazuje stan
każdego elementu, pozwala jawnie zawęzić listę i zachowuje powody braków.
Błąd jednego elementu nie przesuwa współrzędnych pozostałych.

**Jakość zbioru jest niezależna od stanu instancji.** Dane `partial` zachowują
zakres, luki i rewizję nawet po udanym obliczeniu. Metoda wymagająca pełnego
wejścia pozostaje zablokowana. Podgląd `synthetic_fallback` lub `isSynthetic`
jest jednoznacznie oznaczony także w serii. Nie wolno użyć go jako wyniku
symulacji w `Comparison`, dopasowaniu, walidacji, eksporcie ani jako podstawy
przypiętej referencji.

## 5. Stan, zależności i wykonanie

`AnalyzeWorkspaceStore` przechowuje wybór i graf w granicach dokumentu
oraz karty. `activeInstanceId` wskazuje konkretny węzeł. `moduleId` określa
jego typ. Zaznaczenie źródła, modelu, folderu, instancji lub widoku jest
rozłączne. Właściciel danych pozostaje ten sam przy przełączeniu kart.
Otwarcie innego projektu, sesji albo połączenia API odcina stary kontekst.

Każda instancja ma stabilne `instanceId`, `moduleId`, etykietę, folder,
kolejność, rewizję definicji, wejścia i `targetScope`. Szkic (`draftParams`)
obejmuje wszystkie ustawienia zmieniające liczby. Ostatnie udane obliczenie
przechowuje osobny zestaw (`committedParams`) ze stanem wejść, zakresem,
metodą, wersjami, wykonaniem i referencjami do wyjść. Zapis szkicu nie zatwierdza
wyniku. Ustawienia prezentacji należą do widoku.

| Zdarzenie | Stan i skutek |
|---|---|
| Dodanie, duplikacja, edycja przed pierwszym sukcesem | `Draft`. Brak wyniku nie jest błędem. |
| Jawne `Compute`, `Evaluate`, `Fit`, `Validate` lub ekstrakcja | `Running` dla danej próby. Żądanie utrwala parametry i rewizje. Ostatni wynik pozostaje opisany jako poprzedni. |
| Sukces zgodny z aktualną próbą | Atomowa publikacja wyjść i ich pochodzenia. `Ready`, o ile szkic i wejścia nadal odpowiadają obliczeniu. |
| Zmiana liczb, źródła, zakresu lub śledzonego wejścia | `Stale` dla instancji z wynikiem i jej zależnych obliczeń. Stary wykres zachowuje opis i jednostki swojej rewizji. |
| Błąd bieżącej próby | `Failed` z powodem i możliwością poprawy albo ponowienia. Poprzedni wynik zachowuje własną rewizję. |
| Anulowanie | Unieważnienie próby. Powrót do `Draft`, `Ready` albo `Stale` według aktualnego szkicu i dostępnych wyników. |
| `Revert` | Przywraca ostatnią udaną konfigurację lub początkowy szkic, przelicza jedynie stan zależności. Nie przywraca usuniętych danych ani dawnych wersji cudzych wejść. |

Każda odpowiedź musi pasować do dokumentu, instancji, operacji, identyfikatora
próby i migawki wejść. Edycja podczas wykonania zachowuje nowy szkic. Wynik
nadal bieżącej próby można opublikować jako poprzednią konfigurację ze statusem
`Stale`. Spóźniona odpowiedź po anulowaniu, zastąpieniu próby, usunięciu węzła
lub zmianie dokumentu nie może zmienić wyboru ani nadpisać wyniku. Odświeżenie
odtwarza stan zadania po ID, bez ponownego zlecenia.

### Co traci aktualność

Graf obliczeń jest acykliczny. Wyjście identyfikuje co najmniej właściciel,
`producerInstanceId`, `outputId` i rewizja. Każda krawędź wskazuje rolę,
producenta i konkretne wyjście. Wynik zapisuje dokładną rewizję użytego
wejścia. Zmiana szkicu producenta ostrzega śledzących konsumentów od razu.
`Revert` bez nowego wyniku usuwa to ostrzeżenie, jeśli inne zależności są
zgodne. Po publikacji nowej rewizji wykonanie potomka wymaga jawnego
`Compute` z pokazanymi wejściami. Przypięta rewizja zachowuje swoją tożsamość.

| Zmiana | Traci aktualność | Zachowuje aktualność |
|---|---|---|
| Okno `FFT · Free Layer` | To widmo, powiązana ekstrakcja i porównanie liczone z widma | `FFT · Full`, niezależny model |
| Parametr modelu użytego jako `Link` | Model, zależna nakładka oraz różnica lub fit używające jego wartości | Widmo gospodarza, kopia, przypięty wynik |
| Zmiana próbkowania krzywej dla jednego wykresu | Ta krzywa i zależne od niej obliczenia | Model fizyczny i pozostałe zastosowania |
| Kolor, zoom, jednostka wyświetlania, widoczność, nazwa, folder | Żadne obliczenie | Wszystkie wyniki |
| Nowe próbki aktywnego biegu | Tylko instancje jawnie związane ze zmienionym wejściem | Wybór przypiętej rewizji, zapisane wyniki innych biegów |

Tworzenie cyklu lub odwołania do własnego wyjścia jest odrzucane przed
zapisem. Przy usuwaniu źródła, producenta lub modelu UI wylicza konsumentów.
Usunięcie wymaga uprzedniego odłączenia, przepięcia lub utrwalenia zależności.
Usunięcie wpisu z drzewa nigdy nie kasuje pliku źródłowego. Usunięcie folderu
przenosi jego zawartość o poziom wyżej.

## 6. Modele z publikacji we wszystkich analizach

W `Analytical Model Library` użytkownik wybiera rodzinę, sformułowanie,
dozwolone efekty i ewentualny `Publication Preset`. `My Models` przechowuje
własne konfiguracje z kontrolą rewizji. Utworzenie modelu w projekcie
zapisuje niezależny zestaw wartości SI z pochodzeniem, analogicznie do
[ADR 0083](../../adr/0083-material-library-and-self-contained-model-copies.md).
Zmiana presetu lub usunięcie bazy użytkownika nie zmienia projektu.
`Import parameters from Ferromagnet/Region` pokazuje źródło, jednostki,
braki i różnice przed zastosowaniem. Brak parametrów wymaga decyzji użytkownika.
Nie ma automatycznej nakładki ani ukrytego materiału domyślnego.

- **Karta modelu** zawiera `Overview`, `Parameters`, `Equations`, `Assumptions`,
  `Publications`, `Validation` i `Python`. Jedna publikacja może dostarczać
  kilka wariantów. Jeden wariant może mieć wiele źródeł i zestawów odniesienia.
  Model identyfikują stabilny klucz, wersja i wariant, niezależnie od tytułu pracy.
- **Manifest** opisuje wejścia i wyjścia, jednostki, zakresy, osie, warianty,
  dopuszczalne kombinacje efektów, wymagania `Evaluate`, `Fit` i `Validate`,
  ograniczenia i źródła. Inspector powstaje z manifestu. Brak metody, warunków
  lub dowodu dostępności blokuje akcję z powodem.
- **Samodzielna praca** zaczyna się w `Analytical Models` lub
  `Analytical Study` (`analysis.analytical-study`). Ewaluacja teorii nie wymaga
  biegu. Dopasowanie wymaga danych, mapowania kolumn i jednostek, zakresu,
  wskazania parametrów swobodnych oraz sposobu ważenia. Wynik dopasowania
  podaje diagnostykę i nie nadpisuje modelu bez jawnej akcji.
- **Porównanie** przyjmuje wyniki instancji, modele, dane symulacyjne i importy
  CSV/JSON zgodne ze schematem. Dla każdej serii pokazuje pochodzenie i skalę.
  Różnica, interpolacja, transformacja osi i dopasowanie wymagają zgodnych
  wielkości oraz jawnej reguły wyrównania, zakresu wspólnego i obsługi luk.
  Brak zgodności blokuje operację numeryczną.

### Jak nowy model trafia do istniejących widoków

Moduł deklaruje `acceptedReferenceQuantities` i obsługiwane formy prezentacji.
Katalog paruje je z wyjściami modelu. Następnie sprawdza semantykę wielkości,
wymiar i jednostki SI, kolejność i kierunek osi, układ współrzędnych, gałąź,
konwencję znaku oraz normalizację. Dopiero wtedy wspólna sekcja `Analytical Models`
proponuje właściwe użycie. Nie powstaje lista wyjątków według nazw
publikacji w każdym module.

| Wyjście modelu | Przykład użycia | Ograniczenie |
|---|---|---|
| `f₀` | Znacznik częstotliwości w `FFT Spectrum` | Nie dostarcza amplitudy widma. |
| `f(H)` | Krzywa w `FMR & Resonance` i `Comparison` | Wymaga zgodnej definicji pola i współrzędnej przemiatania. |
| `f(k)` lub `f(kx,ky)` | Gałąź w `Dispersion` albo mapa i kontur w `IFC` | Należy uzgodnić kierunek, jednostkę wektora falowego i przekrój. |
| `Δf(f)` | `Linewidth & Damping` | Obie serie muszą stosować zgodną definicję szerokości. |
| `x(t), y(t)` | Tor w `Core Tracking` | Wymaga zgodnego początku czasu i układu przestrzennego. |

| Akcja | Trwałość i zależność |
|---|---|
| `Link existing model` (`link`) | Wskazuje `target_model_instance_id` tego dokumentu. Gospodarz przechowuje swoją oś, próbkowanie i styl. Zmiany modelu propagują się według rozdziału 5. |
| `Create independent copy` (`copy`) | `copied_config` przechowuje pełną, edytowalną konfigurację z własną tożsamością. Zmiany oryginału nie przenoszą się na kopię. |
| `Pin current result` (`pin`) | `pinned_snapshot` utrwala istniejące wartości, osie, jednostki, wersję, parametry i `ScientificModelProvenance` albo trwały artefakt z kontrolą integralności. Brak gotowych wartości lub trwałego zapisu blokuje przypięcie. |

`Validation Status` dotyczy dowodów dla konkretnej implementacji i wersji.
`Applicability Status` dotyczy pary model–dane dla wybranego obiektu, geometrii,
warunków brzegowych i zakresu. `Compatible` wymaga potwierdzonych założeń.
`Approximation` i `Outside validity range` podają przyczynę i wymagają widocznego
ostrzeżenia również w eksporcie. `Incompatible` blokuje nałożenie.
`Unknown` wymienia brakujące informacje. Tylko potwierdzoną zgodność można
przedstawić jako zgodność ilościową. Walidacja implementacji sama nie potwierdza
przydatności modelu do konkretnego eksperymentu.

Wspólna biblioteka obliczeniowa udostępnia manifest i wykonanie przez API v2
oraz `fm.analysis.models`. UI korzysta z wyników i generuje edytowalny Python.
Dodanie modelu o już obsługiwanych wielkościach wymaga noty w `docs/physics/`,
opisu założeń i wersji, mapy publikacji do równań, implementacji, presetu
z parametrami SI, niezależnych danych odniesienia i testu z tolerancją.
Dla nowego rodzaju wyjścia najpierw rozszerza się wspólny kontrakt i renderer.
Zmiana GUI nie może zastąpić walidacji modelu.

## 7. Target od zapisu danych do obliczeń

`AnalysisTargetScopeSection` odczytuje `target_catalog` z inspekcji
konkretnego zbioru i rewizji. Pokazuje dostępne obiekty, regiony, zasięg,
topologię oraz dozwolone selekcje dla metody. `target_scope` staje się częścią
szkicu, żądania, klucza wyniku, eksportu i provenance. Etykieta obiektu służy
do wyświetlenia. Zmiana nazwy nie może zmienić domeny obliczeń.

| Wybór | Wymagany dowód i zachowanie |
|---|---|
| `Entire magnetic domain` | Potwierdzona przynależność do domeny magnetycznej. Jeśli archiwum zawiera jedynie próbki, dozwolone jest wyłącznie jawnie opisane `All recorded samples` dla metod, które ich używają bez maski. |
| `Ferromagnet` / `Region` | `object_id` lub `region_id` w obrębie jednoznacznego obiektu, odwzorowane na elementy próbkowanego zbioru. |
| `Spatial ROI` / `Z-slice` | Fizyczne granice w metrach wraz z układem odniesienia albo dla regularnej siatki indeksy `[x0,x1) × [y0,y1) × [z0,z1)`. Wykluczone indeksowe `roi_box` dla `fem_nodal`. |
| `Custom selection` oraz przecięcie z ROI | Tylko przy deklarowanym wsparciu. Trwała selekcja odwołuje się do konkretnej topologii i rewizji. Puste przecięcie jest błędem. |

1. **Zapis.** Dla FDM i FDM Multilayer zapis etapu Zarr przenosi z `ProblemIR`
   i `ExecutionPlanIR` mapowanie obiektów, warstw i regionów do
   `target_domains.json` oraz tablic przynależności `[nz,ny,nx]`. Katalog
   objaśnia indeksy, puste komórki i porządek próbek. W FEM `fem_mesh.json`
   wiąże topologię, markery elementów i części siatki z ID domen. Sam numer
   markera lub nazwa materiału nie wyznaczają tożsamości obiektu.
2. **Inspekcja.** Backend sprawdza kształt, osie, kolejność i odcisk topologii.
   Dla starszych archiwów dopuszcza metadane tej samej potwierdzonej próby.
   Przypadkowy plik obok archiwum i aktualna scena nie są wystarczającym
   dowodem. Bez geometrii nadal można udostępnić obsługiwane widmo czasowe.
3. **Wykonanie.** FDM stosuje tę samą `active_mask` po uwzględnieniu ROI,
   warstw i transformacji danych w implementacjach Rust, natywnej CPU oraz
   CUDA, zgodnie ze wsparciem metody. Maska obowiązuje także w normalizacji,
   bazie poprzecznej i ekstrakcji pola. FEM filtruje właściwe stopnie swobody
   według udokumentowanej reguły wag i współdzielonych węzłów. Brak takiej
   reguły dla danej metody blokuje publikację jej obsługi. Zmiana metody numerycznej
   wymaga wcześniejszej noty naukowej i bramek właściwych dla realizacji.
4. **Odbiór.** Wynik ujawnia efektywny zakres i liczność aktywnych próbek.
   Pole przestrzenne musi zgadzać się z topologią oraz maską widma. Brak
   wymaganej mapy, inna rewizja, pusta selekcja lub nieobsługiwana kombinacja kończą
   żądanie z przyczyną. Nie wolno rozszerzyć wyboru do całej domeny.

Pochodzenie symulacji (FDM CPU, FDM GPU, FEM CPU, FEM GPU) oraz wykonanie
analizy są dwoma osobnymi zapisami. Każdy zachowuje żądany i rozstrzygnięty
tryb, w tym `auto`, urządzenie i precyzję, gdy dotyczą operacji. Wymuszone
GPU przy braku wsparcia zwraca błąd. Dowód działania jednej realizacji nie
kwalifikuje pozostałych.

## 8. Dokument, API i odtwarzanie

Etap 1A wprowadza wspólny zapis dla wszystkich wierszy katalogu.
Etap 4 przenosi starsze definicje po weryfikacji ich odpowiedników.

**Własność zapisu.** Dokument należy do sceny w sesji lub do jawnie wybranego
folderu z `.fullmag-analysis.json`. Bez biegu można utworzyć model w pamięci
i wybrać folder przy zapisie. W trybie tylko do odczytu dostępna jest odrębna
kopia. Jeden dokument może używać danych z wielu folderów. Zmiana zaznaczenia
nie zmienia miejsca zapisu. Karta, `sessionStorage`, lokalne preferencje i cache
danych nie stanowią trwałego zapisu. Konflikt rewizji, brak praw i błąd zapisu
pozostawiają widoczny niezapisany szkic z możliwością ponowienia lub zapisu kopii.

### Logiczny kontrakt v2

| Zawartość | Wymagania dla sceny i pliku towarzyszącego |
|---|---|
| Dokument | Wersja schematu, identyfikator i rewizja, rejestr źródeł, definicje, referencje do utrwalonych wyników. Zapis atomowy z kontrolą rewizji bazowej. |
| Definicja | Stabilne ID, `record_role` (`analysis_instance`, `analytical_model_instance` albo `analysis_folder`), typ i wersja konfiguracji, etykieta, `folder_id`, `sort_order`. Identyfikator definicji wiąże instancję po ponownym otwarciu. |
| `input_refs[]` | Zero, jedno lub wiele wejść według ról modułu. `source_dataset` wiąże źródło ze zbiorem i rewizją, `instance_output` wskazuje producenta, wyjście i rewizję, `analytical_model` wskazuje model jako wejście obliczeń, `imported_reference` wskazuje utrwalony import. |
| `analytical_refs[]` | Jawne referencje z `reference_id`, `binding_mode`, dokładnie jednym z danych `link`, `copy`, `pin` i ustawieniami prezentacji. Referencja wykresu nie tworzy sama zależności obliczeniowej. |
| Konfiguracja i wynik | Szkic, ostatnia udana konfiguracja, zakres i mapowanie osi, wersja algorytmu, pełna lista wejść i rewizji, deskryptory wyjść i ich dostępność. Duże dane przechowuje się poza dokumentem. |

Dla `source_dataset` zapisać tożsamość biegu i etapu albo stabilną tożsamość
pliku i wskazanego w nim zbioru, zawsze z potwierdzoną rewizją. Zachować
`sample_id`, `item_id`, `branch_id` i `field_id`, jeśli występują,
a dla modów także tożsamość `mode_id` w ramach selekcji. Ścieżka pliku
pomaga go odnaleźć. Sama ścieżka nie potwierdza rewizji ani wyboru.

Szkic odwołujący się do jeszcze nieobliczonego rodzica przechowuje powiązanie
roli z planowanym wyjściem w konfiguracji szkicu. Pełne wejście obliczeń powstaje
po uzyskaniu rewizji. Nie wolno tworzyć fikcyjnej rewizji, biegu ani źródła dla
modelu lub folderu. Walidator sprawdza unikalność ID, typy i liczność wejść,
istnienie i role odwołań, osobno cykle obliczeń i zagnieżdżenie folderów.
Uszkodzony graf nie zastępuje poprawnego dokumentu.

**Dane i pamięć.** `DerivedDatasetRegistry` przechowuje lekkie deskryptory
z pełną listą rodziców. Dzierżawa `DerivedPayloadCache` może wygasnąć.
Po usunięciu danych z pamięci podręcznej odczyt pobiera dokładny artefakt
lub oznacza wynik jako niedostępny.
Przypięta referencja musi przetrwać utratę cache i biblioteki użytkownika.
Obecny limit pliku towarzyszącego wynosi 8 MiB. Przy dużych wynikach zapis
najpierw utrwala artefakt i weryfikuje jego integralność, potem zatwierdza
dokument. Eksport przenośny zawiera wymagane artefakty i manifest zależności.

**Transport.** Zmiana kontraktu zaczyna się w schemacie backendu i OpenAPI v2.
Po wygenerowaniu typów i klienta widoki stosują `ControlRoomApi` i wspólne
hooki zasobów. JSON niesie metadane, rewizje, status i identyfikatory.
Duże tabele, pola i topologie korzystają z ograniczonych wycinków binarnych
zgodnie z [ADR 0040](../../adr/0040-bounded-materialized-dataset-binary-slices.md).
Klucz odczytu obejmuje właściciela, bieg i etap, gdy występują, zbiór, rewizję,
próbkę, element, gałąź lub pole i zakres według [ADR 0029](../../adr/0029-analysis-result-dataset-and-slice-selection.md).
Etykieta, zaokrąglona wartość osi i pozycja w tabeli nie identyfikują próbki.
Zdarzenia unieważniają właściwe zasoby. Widoki nie budują URL-i, nie odpytują
cyklicznie serwera i nie przechowują buforów w stanie React.

### Otwieranie wcześniejszych dokumentów

1. Rozpoznać wersję sceny i pliku osobno. Pojedyncze `data_ref` sceny oraz
   `source_id` z `SavedAnalysisRecordDto` pliku mają różne reprezentacje.
   Adapter rozwiązuje je do odpowiednich `input_refs`. Jeśli zapis zawiera też
   nowe pole, oba opisy muszą być zgodne. Rozbieżność zatrzymuje migrację.
   Zachować pełną selekcję. Sam `source_id` lub niepotwierdzona domyślna
   rewizja `"1"` z dawnego adaptera pozostawiają niezwiązany szkic do weryfikacji.
2. Wykryć dawne rekordy `workspace-local` (`fm:analysis-records:v1:`) w zakresie
   bieżącego właściciela. Zaproponować podgląd, jawny import lub eksport.
   Rozpoznać duplikaty po ID i treści, pokazać konflikty. Zachować oryginał
   i nie przełączać po cichu kolejnych zapisów na `localStorage`.
3. Przenieść `postprocess-recipe` według rzeczywistej operacji z rozdziału 4,
   `pinned-view` według tożsamości wyniku i `reference-overlay` według jawnie
   zapisanej konfiguracji. Nie odtwarzać ukrytych parametrów domyślnych.
   Przy nieznanym module lub wersji zachować oryginalny rekord tylko do
   odczytu z diagnostyką i eksportem. Brak pliku wymaga świadomego ponownego powiązania.
4. Najpierw pokazać podgląd w pamięci. Otwarcie nie zmienia oryginału.
   Pierwszy zapis v2 zachowuje wersję wejściową do odzyskania. Kolejny import
   tego samego dokumentu zachowuje ID i liczbę rekordów. Zapis v2 korzysta
   z `input_refs` jako źródła prawdy. Powrót do starego klienta używa
   zachowanej kopii v1 bez redukcji dokumentu wielowejściowego do jednego pliku.
