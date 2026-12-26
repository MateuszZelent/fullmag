# Magnetic Textures — plan implementacji w Fullmagu

> **Dla zespołu wdrożeniowego** · Pracuj zadaniami według `superpowers:executing-plans` lub `superpowers:subagent-driven-development`. Pola wyboru służą do śledzenia przyszłych prac. Dokument z 25.12.2026 jest planem, bez zmian produktu i bez kwalifikacji wykonania.

**Cel** · Użytkownik zaznacza wir lub skyrmion w działającej symulacji, śledzi go w 2D i 3D, otwiera tę samą historię w Analyze Studio i bada, jak obiekt, sieć i fale spinowe oddziałują na siebie.

**Architektura** · Jeden silnik pomiarowy przetwarza kolejne klatki z symulacji i z archiwum. Warstwa wyświetlania pobiera już wyliczone położenia. Spektroskopia Antigravity korzysta ze wskazanego rdzenia, jego otoczenia i stanu odniesienia.

**Technologie** · Publiczny Python `fullmag.analysis`, NumPy, Zarr i HDF5, opcjonalny SciPy, orkiestracja i API v2 w Rust, Control Room w TypeScript, React, R3F, Canvas2D i ECharts. Raporty OOXML ECMA-376 PresentationML generowane czystą biblioteką standardową Pythona (`zipfile` + `xml.etree.ElementTree` + `matplotlib` + `Pillow`, bez wymagania `lxml` ani Windows COM, przy zachowaniu opcjonalnych grup zależności `textures` i `reports` w `pyproject.toml`).

**Specyfikacja** · Punktem wyjścia są projekt Antigravity, specyfikacja 35 oraz nota 1080 z mapą źródeł. Ich pełne ścieżki i wersje podano w rozdziale 2. Uzgodniony zakres obejmuje pracę na żywo i po symulacji, pojedyncze tekstury, sieci, falowody oraz oba kierunki oddziaływania fal i skyrmionów. Nazwy interfejsów, progi odbioru i kolejność prac poniżej są propozycjami projektowymi.

## 1. Co użytkownik dostanie i w jakiej kolejności

**Pierwszy sprawdzian.** Dwa skyrmiony zbliżają się do siebie. W viewporcie widać dwa numery, dwa ślady i dwie różne prędkości. Kliknięcie jednego rdzenia otwiera jego wykres. Po zakończeniu biegu kliknięcie punktu wykresu przywraca właściwą klatkę i zaznaczenie. Otwarcie pliku na drugim komputerze odtwarza wynik wraz z informacją o brakach danych.

| Wydanie | Zadania | Co można już zbadać | Warunek odbioru |
|---|---|---|---|
| A · Śledzenie od początku do końca | 01–08 | Wir, skyrmion oraz kilka rozdzielonych rdzeni w otwartej warstwie FDM. Live, historia, ponowne otwarcie i eksport tabel | Dwa przeciwne ruchy, raport FeGe, aktualność nakładki i odtworzenie po zamknięciu |
| B · Geometria i zdarzenia | 09–10 | FEM P1, profile grubościowe, periodyczność, przełączenia, zbliżenia i granice próbki | Poprawny obiekt i warstwa, brak skoku na szwie, rozpoznana niejednoznaczność |
| C · Sieci i macierze | 11–12 | Sieci skyrmionów, macierze wirów i łańcuchy, ruch defektów i mody kolektywne | Znane uporządkowanie, zadany dryf i propagacja odtworzone osobno |
| D · Transport i fale | 13–15 | Tor prosty i zakrzywiony, pinning, pomiar fal, ruch pod wpływem fal oraz wpływ ruchu na falę | Przejście od pustego falowodu przez teksturę unieruchomioną do swobodnej |
| E · Spektroskopia | 16–18 | Mody, odpowiedź wymuszona, nieliniowość i stabilność z projektu 1080 | Znane mody oraz dane kontrolne, które algorytm ma odrzucić |
| F · Reprodukcja i kwalifikacja | 19–20 | Raporty PPTX, skrypty, serie obliczeń, przykłady, pełna macierz dowodów | Odtworzenie wyników z archiwum oraz osobny protokół każdej realizacji |

Po ustabilizowaniu podstaw można równolegle prowadzić prace nad sieciami, falowodem i modami. Zadanie 18 korzysta również z wyników zadania 13. Pierwszy użyteczny przebieg nie czeka na komplet spektroskopii. W każdym wydaniu obsługiwane funkcje są widoczne od razu, a niedostępne pokazują konkretną przyczynę.

### Reguły obowiązujące wszystkie zadania

- Odróżniaj fizyczny obiekt sceny `object_id`, wykrycie w jednej klatce `detection_id` i powiązanie w czasie `track_id`. Jeden obiekt sceny może zawierać wiele rdzeni. Macierz może też obejmować wiele osobnych dysków.
- Pomiar korzysta z magnetyzacji o znanej orientacji, skali, masce i rozdzielczości. Liczba wyświetlanych strzałek, powiększenie, clipping i piksele ekranu nie zmieniają pomiaru.
- Wspólny kontrakt SI dla FDM CPU, FDM GPU, FEM CPU i FEM GPU. Oddzielnie zapisuj wykonanie symulacji i analizy. Zachowuj żądanie `auto`, rozwiązanie i faktyczne urządzenie. Wymuszone GPU bez obsługi oznacza jawną odmowę.
- Nie zmieniaj równań LLG, momentów sił ani warunków brzegowych przez włączenie analizy. Przygotowanie próbki, przypięcie i wymuszenie należą do jawnego modelu eksperymentu.
- Jedna powłoka, jeden klient API, jedna warstwa zasobów i najwyżej jeden aktywny kontekst WebGL. Tryby 2D i porównania nie tworzą drugiej sceny WebGL. Dane ciężkie są binarne, status i zdarzenia pozostają małe.
- Wszystkie wyjścia zachowują czas fizyczny, pochodzenie, kryteria ważności i wersję metody. Brak wartości to `null` oraz powód. Zera mają znaczenie fizyczne.
- Raporty i skrypty można odtworzyć bez UI. Zmiana progu analizy tworzy nową wersję wyniku. Nie nadpisuje pól źródłowych ani wcześniejszej interpretacji.

### Pięć przypadków wymagających szczególnego przeglądu

| Ryzyko | Oczekiwane zachowanie | Test |
|---|---|---|
| Dwa ruchome rdzenie mają nieruchomy środek globalny | Dwie trajektorie i osobna statystyka układu | 04 |
| Powolna analiza zwraca poprzednią klatkę po zmianie sesji lub warstwy | Brak obcej nakładki, jawne opóźnienie i odzyskanie stanu | 06–08 |
| Obiekt przekracza szew, dotyka brzegu albo znika podczas przerwy | Rozdzielone przypadki przejścia PBC, ucieczki, niepewności i anihilacji | 10 |
| Sieć przemieszcza się bez deformacji lub ma brzeg z mniejszą liczbą sąsiadów | Ruch względny bliski zeru, brzeg wyłączony z liczenia defektów objętościowych | 11–12 |
| Tekstura porusza się poza obszar pomiaru lub miesza mody | Zmienne w czasie okna z oznaczeniem jakości, blokada pozornych współczynników mocy | 14–15 |

## 2. Co już istnieje i jak scalić projekt Antigravity

**Baza po weryfikacji** · Lokalne `master` i `origin/master` wskazywały `9e3e4c678dc12a3cb1a9d006141341008e2bd154`. Na początku przeglądu `master` wskazywał `8fe04316231ef41385d8cb4521bc9dc61dc9278c`. Sprawdzono różnicę 11 commitów. Zmiany dotyczą m.in. sprzężeń IEC/RKKY, przykładu MTJ, zależności obrazu i schematów. Wskazane punkty integracji w trackerach, aktywnych workerach, analizie fal i viewporcie pozostały bez zmian. Nie pobierano zmian z serwera. Przed implementacją porównać zakres z faktyczną bazą zadania.

Osobny worktree `/home/kkingstoun/git/fullmag/worktrees/vortex-skyrmion-analysis-20261225` zawiera gałąź `antigravity/vortex-skyrmion-analysis-20261225`, bazę `d86d2f99127aa41e1b15c2b4da4125e72f31288c` i commit `3da71d2c3dbc4906f687d699604cb6cba668e044`. Commit zawiera cztery dokumenty. Funkcje opisane jako planowane pozostają do wdrożenia.

1. `docs/superpowers/specs/2026-12-25-vortex-skyrmion-excitation-analysis-design.md` opisuje architekturę, cele i M1–M5.
2. `docs/specs/frontend-v2/35-topological-excitation-analysis-and-pptx-export.md` opisuje moduł, kontrakt API, interakcje i raport.
3. `docs/physics/1080-topological-spin-texture-excitation-spectroscopy.md` definiuje fizykę spektroskopii i testy. Wiersz 240 ogranicza interpretację cylindryczną do pojedynczego rdzenia lub wydzielonego otoczenia.
4. `docs/physics/1080-topological-spin-texture-excitation-spectroscopy.source-map.json` łączy równania z kodem i planowanymi funkcjami. Po zmianie zakresu trzeba zaktualizować kotwice i statusy.

**Sposób integracji.** W przyszłym worktree zadania sprawdzić, czy commit lub odpowiadająca mu treść trafiły już do bazowej gałęzi. Jeżeli nie, włączyć konkretny commit dokumentacji z zachowaniem autorstwa i odniesienia do SHA. Przy częściowej integracji przenieść wyłącznie brakujące różnice. Zachować worktree Antigravity bez zmian. Każdy nowy dokument fizyczny otrzymuje własną mapę źródeł.

| Element Antigravity | Co zachować | Co rozszerzyć | Zadania |
|---|---|---|---|
| M1 · Obliczenia | `topological_modes.py`, `thiele.py`, `nonlinear_spectroscopy.py` | Pozycje i stan tekstury pochodzą ze wspólnej detekcji. Rozdzielić mody izolowane, kolektywne i ruchome | 03–04, 09–18 |
| M2 · Raport | `pptx_report.py`, 16∶9, siedem sekcji, kontrola OOXML i pochodzenia obrazów | Dodać historię, sieć, falowód, jakość próbkowania i porównania | 08, 19 |
| M3 · API | Wersjonowane żądania, OpenAPI, pobieranie pliku po ID, generowany klient | Osobne pomiary live, obliczenia wsadowe i binarne bloki wyników | 02, 05–08, 14–19 |
| M4 · Wtyczka | Układ lewy panel / środek / narzędzia, mapa biegunowa, multiplety, porównanie A/B | Jeden punkt wejścia Magnetic Textures, wspólny model nakładki dla aktywnej sceny i zapisu | 07–08, 11–19 |
| M5 · Kwalifikacja | Jasny i ciemny motyw, stabilność selekcji, dowody WebGL, rzeczywisty eksport | Dodać porównanie live z odtworzeniem, błędy strumienia, PBC i doświadczenia kontrolne | 06–20 |

### Cztery uzgodnione decyzje architektoniczne

1. **Widoczność.** Jeden moduł core `analysis.magnetic-textures` z etykietą `Magnetic Textures`, `core: true`, `order: 58`, będący **ósmym** wbudowanym modułem core w `ANALYZE_MODULE_REGISTRY` (specyfikacja 32: 8 modułów core łącznie), łączący pięć kontekstowych zakładek: `Core`, `Lattice`, `Waveguide`, `Modes` i `Report`. Aktualizujemy `CoreAnalyzeModuleId`, `CORE_ANALYZE_MODULE_MANIFESTS`, `CORE_PLUGIN_DIRS`, `analyzeModuleRegistry.architecture.test.ts` oraz specyfikacje 32 i 35.
2. **PPTX.** Generator OOXML ECMA-376 16∶9 (`13.333333" × 7.5"`) w czystej bibliotece standardowej Pythona (`zipfile` + `xml.etree.ElementTree` + `matplotlib` + `Pillow`), niewymagający binariów `lxml` ani Windows COM. Domyślnie motyw `publication_light`, przełączalny na `presentation_dark` oraz opcjonalny zweryfikowany szablon 16∶9; w `pyproject.toml` zachowujemy grupy opcjonalne `textures` i `reports`.
3. **Kolejność i spójność podglądu.** Najpierw wspólne śledzenie i odtworzenie, później specjalistyczne widoki (`Core` → `Lattice` / `Waveguide` / `Modes` → `Report`), przy zachowaniu pełnego zakresu M1–M5. Wszelka inspekcja klatek i nakładek 2D/3D offline w `Analyze Studio` korzysta wyłącznie ze `SpatialModeViewerPane` (`StandalonePlanarFieldViewer` + `StandaloneFieldViewport3D`); wycofany `SavedResultsPlaybackViewport` jest bezwzględnie zabroniony.
4. **Silnik i komunikacja czasu rzeczywistego.** Python jest pierwszą referencją i współdzielonym wykonawcą obliczeń CPU (`run_texture_worker_stdio`), a Rust odpowiada za `OutputIR::TextureMonitor` (wraz z chirurgiczną synchronizacją `crates/fullmag-script-cst`), nadzór procesów, limity i publikację. Subskrypcje strumienia sesji używają wyłącznie `/v2/sessions/current/analysis/textures/subscriptions` (nigdy `.../previews`), a odświeżanie rewizji i ukończenia zadań działa przez WebSocket `GET /v2/sessions/current/events/ws` (zero pętli `poll` po stronie klienta).


### Co trzeba zachować w bieżącym kodzie

Skróty ścieżek w dalszym tekście oznaczają `PY = packages/fullmag-py/src/fullmag`, `PT = packages/fullmag-py/tests`, `API = crates/fullmag-api/src`, `RUN = crates/fullmag-runner/src` i `UI = apps/control-room/src`. Nazwy nowych plików są docelowe. Podane numery wierszy odnoszą się do sprawdzonych wersji.

| Źródło i punkt zaczepienia | Stan i konsekwencja |
|---|---|
| `PY/analysis/skyrmion.py:1–7,100–159`, `track_skyrmion` | Jeden rdzeń, wybrana warstwa FDM i moment z zachowaniem znaku ładunku. Metoda nie wykrywa sama drugiego rdzenia ani szwu. Zachować `fullmag.skyrmion.v1` i import wyników FeGe. |
| `API/router_v2/handlers/analysis/trajectory_postprocessing.rs:7897–8024`, `run_core_tracking` | W istniejącym trybie CPU najpierw uśrednia się pole po z, waży pozycję przez wartość bezwzględną ładunku płytki i dopuszcza zastępczą wagę m_z⁴. Wynik opisywać własnym identyfikatorem metody. Porównanie z Pythonem wymaga uzgodnienia warstwy i wag. |
| `PY/analysis/vortex.py:174–299` oraz `vortex_fit.py:128–330` | Istnieją ekstrakcja stanu pojedynczego wiru, flaga wielu rdzeni, dopasowanie podpikselowe i parametry orbity. Wykorzystać lokalnie po wydzieleniu każdego rdzenia. |
| `API/analysis/topological_charge.rs:126,258,381` oraz `docs/physics/0940-topological-charge-observable.md` | Istnieją testy obszaru, brzegu i zorientowanego ładunku. Nie przenosić automatycznie kwalifikacji całej próbki na otwarty fragment wokół jednego rdzenia. |
| `API/analysis/skyrmion_trajectory.rs:14–25,177`, `analyze_skyrmion_hall_angle_v1` | Wersjonowane dopasowanie GLS wymaga kowariancji i ruchu ustalonego. Nie wystarczy wyliczyć kierunku odcinka. |
| `PY/init/textures.py:979–1018`, `skyrmion_lattice` | Dostępne są stany początkowe heksagonalne i kwadratowe. Strukturę i równowagę trzeba zmierzyć po relaksacji. |
| `API/accepted_study_worker.rs:80–106,210–232`, `API/accepted_fem_study_worker.rs:187–220`, `RUN/live_field_cadence.rs` | Aktualny podgląd ogranicza częstotliwość oraz wielkość pola i usuwa tymczasowy bufor po zakończeniu. Zachować tę optymalizację. Nie używać historii odświeżeń do wyliczania prędkości. |
| `API/router_v2/handlers/data/observation_frames.rs:63–103`, `RUN/autosave_zarr.rs:432`, `RUN/autosave_hdf5.rs:202` | Katalog trwałych obserwacji sprawdza zakończone zadania. Wykorzystać istniejące identyfikatory oraz mechanizmy zapisu pól. Sam odczyt katalogu nie dostarczy bieżącej trajektorii. |
| `UI/modules/viewport-3d/layers/VortexCoreOverlayLayer.tsx:20–95`, `Viewport3DScene.tsx:3097` | Istnieje nakładka jednego rdzenia z punktów histerezy. Opcjonalny argument sceny nie zapewnia pełnej ścieżki live. Warstwę MTJ zachować jako adapter. |
| `UI/modules/field-map/renderer/PlanarSurface.tsx:62–114`, `UI/modules/analysis-plots/components/SpatialModeViewerPane.tsx:183–195` | W 2D można wykorzystać `fieldOverlayContent`. Wspólny widok analityczny wymaga jawnego wejścia nakładek. |
| `RUN/spin_wave_sampling.rs:114,468,985`, `PY/analysis/spatial_fft.py:103` | Pierwsza ścieżka obejmuje S(k,f) w ograniczonym wariancie FEM. Druga daje mapę częstotliwości w punktach przestrzeni. Żadna sama nie mierzy kierunkowych strumieni mocy. |

## 3. Praca użytkownika

### Przed obliczeniami

1. W konfiguracji próbkowania etapu wybrać **Magnetic Textures**. Wskazać obiekt, warstwę lub fizyczny przekrój, opcjonalną maskę, kierunek obserwacji i rodzinę tekstur. Tryb automatyczny może zwrócić wynik nierozstrzygnięty.
2. Wybrać **Podgląd**, **Zapis trajektorii** lub **Zapis z możliwością ponownej analizy**. Pierwszy korzysta z dostępnych pól. Drugi zachowuje pomiary i jakość. Trzeci zachowuje również dokładne wejścia potrzebne do ponownego wyznaczenia rdzeni.
3. Dla falowodu wskazać oś toru, przekroje pomiarowe po obu stronach, wymuszenie i bieg odniesienia. Dla sieci wskazać kierunki PBC, spodziewaną symetrię albo porównanie kilku symetrii.
4. Przed Compute pokazać liczbę próbek, rozmiar danych, częstotliwość Nyquista, rozdzielczość widmową, szacowany transfer GPU→CPU, dostępność maski oraz możliwości późniejszej analizy. Próbkowanie rdzeni, sond falowych i pełnego pola może mieć różne okresy.

### W trakcie obliczeń

- **3D View i Field Map.** Jedno polecenie **Show texture tracks** włącza lub ukrywa numery, znaczniki, ślady o regulowanej długości, kontur, strzałkę prędkości i niepewność. Nie zmienia częstotliwości zapisu. Gdy włączono sam podgląd w połowie biegu, początek obserwacji jest jawny.
- **Wybór.** Kliknięcie rdzenia lub wiersza tabeli wyróżnia ten sam `track_id`. Dostępne są podążanie kamerą, przypięcie wykresu, porównanie dwóch obiektów, zaznaczenie regionu i powrót do całego układu. Użytkownik może przejść do obiektu sceny bez utraty wyboru rdzenia.
- **Live Charts.** Wspólna oś czasu dla X, Y, składowych prędkości, Q, promienia, polaryzacji i sygnału sond. Przy sieci domyślnie liczba obiektów, dryf i stopień uporządkowania. Obliczenia okienkowe pokazują długość okna i opóźnienie.
- **Historia.** `Follow live` śledzi ostatnią zgodną parę pola i pomiaru. `Inspect frame` zatrzymuje kursor przy zachowaniu obliczeń. Brak zapisanego pola pozwala obejrzeć wykres, a obraz magnetyzacji pozostaje oznaczony jako niedostępny. Powrót do live wymaga jednej akcji.
- **Zdarzenia.** Lista zawiera czas lub przedział, typ, powiązane rdzenie, podstawę rozpoznania i poziom pewności. Kliknięcie wybiera okno przed i po zdarzeniu, jeśli zapis pozwala. Sama analiza nie steruje zatrzymaniem solvera.

### Po obliczeniach

Polecenie **Open in Magnetic Textures** przenosi identyfikator źródła, przekrój, zakres czasu, zaznaczone rdzenie i ustawienia do Analyze Studio. Źródłami są aktywne badanie, zapisany przebieg, folder serii i plik samodzielny. Użytkownik może zachować wynik pierwotny, zmienić parametry i porównać obie interpretacje A/B.

| Widok | Na żywo | Pełna analiza po zapisie |
|---|---|---|
| Overview | Liczba, klasy, wybór i ostrzeżenia | Porównanie przypadków, filtr jakości i kompletność wejść |
| Topology | Centra, znaki, wybrane kontury, Q przy zgodnej klatce | Mapa gęstości, bilans regionów, Q(z), profile i granice |
| Tracking | Ślady, wektory, opóźnienie i zdarzenia | Przewijanie, korekty powiązań, eksport, porównanie trajektorii |
| Morphology | Rozmiar i osie wybranego obiektu | Rozwinięcie kątowe, profil ściany, deformacje, ciągłość przez grubość |
| Dynamics | Orbita, dryf i sygnały czasowe | FFT, STFT, ring-down, Hall, modele ruchu, niepewność |
| Lattice | Sąsiedzi i wybrane defekty, z ograniczoną częstością | Komórki Voronoia, g(r), porządek, odkształcenie i domeny |
| Collective | Wspólny ruch i faza wybranych rdzeni | Dyspersja, korelacje przestrzenne i mody kolektywne |
| Waveguide | Sygnały sond i położenie względem toru | Transmisja, odbicie, konwersja, faza, rozpraszanie niestacjonarne |
| Modes | Dostępne wyniki zakończonego etapu lub jawny podgląd widma | Eigensolve, wymuszenie i dynamika nieliniowa według 1080 |
| Report | Zapis stanu widoku i oznaczony wycinek częściowy | Powtarzalny skrypt, tabele, dane, grafika, PPTX i bibliografia |

Dziesięć funkcji grupujemy w nawigacji kontekstowej. Typowe wejścia to **Rdzeń**, **Sieć**, **Falowód**, **Mody** i **Raport**. Nie wymagamy dziesięciu stale widocznych kart. Nieaktywna funkcja wskazuje brakujący sygnał, zakres lub metadane.


## 4. Jak zapewnić zgodność pomiaru na żywo z odtworzeniem

### Trzy niezależne częstotliwości

1. **Solver** wybiera kroki według integratora. Do pomiaru trafia wyłącznie zaakceptowany stan albo jawnie udokumentowana próbka czasowa. Odrzucony krok nie tworzy zdarzenia.
2. **Pomiar** ma własny harmonogram w sekundach, zakres i budżet. Każda próbka dostaje rzeczywisty czas, indeks kroku, rodzaj próbkowania i identyfikator wejścia. Pomiar prędkości uwzględnia rzeczywiste odstępy. Iteracja minimalizatora i sztuczny czas relaksacji nie są czasem transportu.
3. **Ekran** może pominąć pośrednie odświeżenia. Dostaje spójne pakiety ostatnich wyników z wyborem starszych fragmentów na żądanie. Warunek zgodności dotyczy tożsamości próbki, nie zbliżonych znaczników czasu.

**Dwa tory wejścia.** Live pobiera pełny, zweryfikowany obszar magnetyczny na granicy zaakceptowanego odczytu runnera. Archiwum czyta kolejno bloki zarejestrowanych pól i tej samej geometrii. Obie ścieżki budują `TextureFrame` i wywołują tę samą operację `step`. Redukcja do przekroju pozostaje dokładna względem zapisanej metody. Renderowane bufory uproszczone są wyłączone z obliczeń.

| Polityka | Przeciążenie lub błąd | Co można później odtworzyć |
|---|---|---|
| `preview` | Kolejka co najwyżej dwóch oczekujących klatek, zachowaj najnowszą, policz pominięcia i przerwij ślad przy niejednoznaczności | Zawartość dostępnego bufora. Historia od początku nie jest gwarantowana |
| `tracks` | Utrwalaj kolejne pomiary i braki. Nie gub w ciszy. Niedobór zasobów oznacza wynik częściowy z wykazem przerw | Pomiar i pochodzenie. Zmiana metody detekcji wymaga pól |
| `replayable` | Najpierw zapewnij trwałe, identyczne wejście. Obliczenia mogą nadganiać z zapisu. Brak trwałego wejścia to błąd zapisu z listą utraconych próbek | Ponowne wykonanie tej samej metody oraz nowe analizy w granicach zapisanej rozdzielczości |

Powyższe limity to propozycje do pomiaru. Bufory mają też limit bajtów. Przy ryzyku jego przekroczenia kontrola przed uruchomieniem proponuje mniejszy obszar, rzadszy zapis lub lżejszy profil. Nie obniża sam jakości. W trybie `replayable` nie zakładamy, że częściowo zapisany HDF5 lub Zarr można bezpiecznie otworzyć. Do nadganiania służą wyłącznie zamknięte, opublikowane porcje lub zakończony etap. Po awarii procesu analizy solver kontynuuje zgodnie z polityką zapisu badania. Przed oznaczeniem wyniku jako kompletnego porównujemy rejestr zapisanych próbek z planem pomiarów.

### Minimalny model danych

| Rekord | Pola obowiązkowe lub warunkowe |
|---|---|
| `TextureSourceV1` | `source_id, run_id, case_id, stage_id, task_id, attempt_id, ownership_epoch, session_generation, dataset_id, dataset_revision`. Dla niezależnego pliku zastępcza tożsamość z manifestu i skrótu treści, bez udawania aktywnej sesji |
| `TextureFrameV1` | `frame_id, sequence, source_step, source_time_s, time_kind, field_revision, mesh_revision, space_fingerprint, sample_hash`, mapowanie do indeksu zapisu, jawne maski i jednostki |
| `TextureSupportV1` | Obiekt, część siatki, warstwa, region, orientacja `u,v,n`, początek układu, geometria FDM lub FEM, wektory okresów, maska, sposób cięcia, identyfikator metody |
| `TextureDetectionV1` | `detection_id, object_id, class, center_m, center_method, q_local, winding, polarity, circulation, helicity_rad, radius_m, axes_m, orientation_rad`, kontur, niepewność i jakość każdej wielkości |
| `TextureTrackSampleV1` | `analysis_id, track_id, segment_id, frame_id, detection_id, wrapped_m, unwrapped_m, image_shift, velocity_m_s, association_cost, ambiguity_margin` i odniesienie do poprzednika |
| `TextureEventV1` | `event_id, kind, status, t_begin_s, t_end_s, before_ids, after_ids, evidence_refs, reason_codes`. Rozróżnienie kandydata, potwierdzenia i przypadku nierozstrzygniętego |
| `TextureResultV1` | Wersja schematu i algorytmu, konfiguracja z wartościami domyślnymi, pochodzenie, urządzenia, precyzja, pokrycie, lista luk, osie, jednostki, skróty danych oraz odnośniki do tabel i map |

**Tożsamość.** Różne próby uruchomienia, zmiana siatki, maski lub definicji detektora rozpoczynają nowy segment. Przejście między etapami wymaga potwierdzonej ciągłości stanu, czasu, układu i obiektu. Powtórzony punkt na granicy etapów zachowujemy tylko raz, jeżeli potwierdzono zgodność stanu fizycznego i czasu. W pliku archiwalnym przechowujemy powiązanie z pierwotną próbą. Po imporcie aktywny kontekst sesji jest nowy.

**Tożsamość trajektorii.** Identyfikatory są deterministyczne w obrębie źródła, konfiguracji i sekwencji wejściowej. Wznowienie wykorzystuje wersjonowany stan śledzenia z ostatniej zatwierdzonej próbki lub odtworzenie prefiksu. Start analizy od połowy pliku bez takiego stanu tworzy odrębną historię. Powtórzenie niezmienionego strumienia powinno dać te same przypisania. Gęstszy zapis, korekta ręczna lub wygładzanie z przyszłymi klatkami daje osobną interpretację z mapą powiązań i różnic.

**Jakość.** Przykładowe kody to `ok`, `under_resolved`, `ambiguous`, `edge_clipped`, `missing_frame`, `unsupported_geometry`, `insufficient_sampling`, `insufficient_reference` i `not_identifiable`. Niepewność dopasowania, jakość topologii i ciągłość identyfikacji są oddzielne. Punktacja detekcji nie jest skalibrowanym prawdopodobieństwem.

### Definicje, które mają pozostać wspólne

- Dla trójkąta k w zorientowanej płaszczyźnie przyjąć `ΔQₖ = Ωₖ/(4π)` według 0940. Dla rozdzielonego obiektu i obliczać `Qᵢ = Σₖ wᵢₖ ΔQₖ` oraz `Rᵢ = Σₖ wᵢₖ ΔQₖ rₖ / Qᵢ`. Wagi przynależności są nieujemne i sumują się do co najwyżej 1 na trójkąt, a rₖ oznacza jego środek geometryczny. Zapisać definicję granicy obszaru i ładunek poza przypisaniem. Nie zaokrąglać lokalnego Q do liczby całkowitej. Przy małym mianowniku pomiar środka tą metodą jest niedostępny.
- Dla wiru na zamkniętym konturze z dobrze określoną składową w płaszczyźnie obliczać `W = Σ Arg(exp(iΔφ))/(2π)`, sumując główne przyrosty kąta po zorientowanej pętli. Sprawdzić stabilność po zmianie promienia pętli. Polaryzacja jest znakiem składowej normalnej w rdzeniu, cyrkulacja opisuje kierunek obiegu magnetyzacji, a śrubowość wynika z fazy względem azymutu. Są to oddzielne wielkości. Znak Q nie zastępuje polaryzacji.
- Prędkość bieżąca `vᵢ = (Rᵢ(t₂) − Rᵢ(t₁))/(t₂ − t₁)` wymaga dwóch kolejnych, jednoznacznie przypisanych próbek w tym samym układzie. Użyć rozwiniętych współrzędnych okresowych. Dla sprzężonych orbit podawać zwrot ruchu rdzenia niezależnie od kierunku magnetyzacji i fazy modu.
- Rozdzielić `Q_total`, liczbę wykryć, liczbę pewnych trajektorii i liczbę składników w złożonej teksturze. Dwa składniki jednego bimeronu nie powinny automatycznie podwajać liczby obiektów w analizie sieci.

### Zapis i wydajność

- Przechowywać rekordy w blokach z indeksem przedziałów czasu i identyfikatorów. Osobne tablice wykryć, trajektorii i zdarzeń, kontury przez indeksy i przesunięcia, topologia raz na rewizję. Zapis przyrostowy z punktem zatwierdzenia, sumą kontrolną i końcowym manifestem.
- Domyślny wynik analizy to wersjonowany artefakt `fullmag.magnetic_textures.v1` w katalogu wyników biegu lub sąsiedni, jawnie wybrany `<stem>.textures.zarr` dla pliku tylko do odczytu. Nie modyfikować źródłowego HDF5/Zarr. Zachować `<stem>.py` i oryginalny `<stem>.zarr` na hoście. Pamięć podręczna przeglądarki jest odtwarzalna.
- Oszacować rozmiar przed włączeniem. Dla 512 × 512 punktów i trzech składowych FP64 jedna płaszczyzna zajmuje 6 MiB, a 10 000 klatek około 58,6 GiB przed kompresją. Sondy falowe zapisywać częściej niż duże pełne pola, o ile zadanie nie wymaga całego filmu.
- Zapis dokładnych wejść obejmuje potrzebne wartości źródłowe, triangulację lub mapę odtworzenia cięcia, maskę, czasy, orientację i precyzję. Same współrzędne rdzeni nie wystarczą do powtórzenia detekcji, klasyfikacji modów ani rozpraszania.
- W kluczu pamięci podręcznej uwzględnić właściciela, rewizje, skróty wejść i odniesienia, wersję kodu, sposób dyskretyzacji, urządzenie analizy, zadane parametry, konwencję fazy i wybrane okno. Zmiana palety nie unieważnia obliczeń.


## 5. Umowy między Pythonem, solverem, API i interfejsem

### Python i ProblemIR

Zapis poniżej to pseudokod proponowanych interfejsów. Nie stanowi wykonywalnego przykładu obecnego API.

```text
study.monitors.add_textures(*, name, stage_id, support, every_s,
                            storage="replayable", config, analysis_device="cpu")
fm.analysis.detect_textures(frame, *, config) -> TextureFrameResult
fm.analysis.track_textures(frames, *, config, state=None) -> TextureResult
fm.analysis.open_textures(source, *, stage_id=None, dataset_id=None) -> TextureResult
fm.analysis.analyze_lattice(tracks, *, config) -> LatticeResult
fm.analysis.analyze_waveguide(tracks, probes, *, reference, config) -> WaveguideResult
fm.analysis.classify_topological_modes(modes, *, equilibrium, selection, config) -> ModeResult
fm.analysis.fit_thiele_trajectory(track, *, drives, config) -> ThieleFit
fm.analysis.compute_three_magnon_bicoherence(signals, *, config) -> BicoherenceResult
fm.analysis.export_topological_excitation_pptx(result, *, output, theme="publication_light")
```

- **Bez ingerencji w symulację.** Otwieranie wyniku, widoczność warstwy, filtr, analiza starego biegu i eksport pozostają definicją postprocessingu. Nie wymagają nowej fizyki w `ProblemIR`. Interaktywne włączenie podglądu wykorzystuje tylko dostępne pola.
- **Jawny pomiar planowany przed startem.** Proponowany `TextureMonitorIR` jest logicznym wyjściem wybranego etapu, np. wariantem `OutputIR::TextureMonitor` w `SamplingIR.outputs`. Odwołuje się do zorientowanego obszaru i zawiera okres, wersję przepisu pomiaru, politykę zapisu i żądane urządzenie analizy. Nie zawiera ustawień kamery. Stare skrypty bez monitora zachowują poprzedni koszt i serializację.
- **Zależności.** Planner waliduje istnienie celu i okres, dostępność maski oraz koszt. Może ponownie użyć istniejącego zapisu `m` tylko przy zgodnej siatce, próbkach i precyzji. Widoczna różnica między żądanym a rzeczywistym planem trafia do interfejsu i skryptu. Nie dopisywać w tle gęstych zapisów całej objętości.
- **Odtwarzalność.** UI eksportuje edytowalny skrypt badania z `fm.study(...)` i kompletny przepis analizy. Python wywołuje ten sam kod bez uruchamiania przeglądarki. Dane wejściowe mogą być strumieniem. `TextureResult` to uchwyt z iteracją i odczytem zakresów, bez trzymania całej historii w RAM.

### Zasoby API v2

Nowe trasy są propozycją do specyfikacji i OpenAPI. Używać publicznej rodziny sesyjnej dla żywego badania oraz istniejącego w repo wzorca bezsesyjnego `/v2/analysis` dla plików. Współdzielić logikę po rozwiązaniu właściciela. Nie kopiować wszystkich operacji w dwa niezależne zestawy kontrolerów.

| Metoda i uzgodniony zasób | Rola |
|---|---|
| `GET /v2/sessions/current/analysis/textures` | Identyfikatory monitorów, zgodny stan, ostatnia rewizja, czas, opóźnienie, luki i możliwości |
| `POST /v2/sessions/current/analysis/textures/subscriptions` i `DELETE …/subscriptions/{subscription_id}` | Uruchomienie lub zwolnienie subskrypcji strumienia na istniejącym polu sesji (nigdy `.../previews`). Nie modyfikuje aktywnego harmonogramu solvera |
| `GET /v2/sessions/current/analysis/textures/{monitor_id}/frames/{frame_id}` | Opis zgodnej klatki z odnośnikami do binarnych danych nakładki i pola, jeżeli istnieje |
| `GET /v2/sessions/current/events/ws` | Kanał WebSocket inwalidacji rewizji monitorów oraz ukończenia zadań analizy (zero pętli odpytywania `poll` w kliencie) |
| `POST /v2/analysis/textures/jobs` | Przeliczenie wskazanego zasobu lub pliku. Zwraca `202`, `job_id` i opis wejść. Operacje: `detect`, `track`, `lattice`, `collective`, `waveguide`, `classify_modes`, `thiele_fit`, `bicoherence_3ms` |
| `GET /v2/analysis/textures/jobs/{job_id}` i `POST …/{job_id}/cancel` | Postęp, diagnostyka, zakończenie, anulowanie wyłącznie analizy. Akceptacja wniosku nie oznacza zakończenia |
| `GET /v2/analysis/textures/results/{result_id}` | Manifest wersji, kompletność, parametry, spis osi, zakresy, ostrzeżenia i porównania |
| `GET …/results/{result_id}/tracks`, `…/events`, `…/blocks/{block_id}` | Stronicowane indeksy, filtrowane okna i binarne bloki pozycji, geometrii, map oraz widm |
| `POST /v2/analysis/reports/pptx` i `GET /v2/analysis/reports/pptx/{report_id}` | Zlecenie z manifestem danych, atomowa generacja ECMA-376 OOXML bez `lxml`/COM oraz pobranie zweryfikowanego pliku |

Z projektu 35 zachować typowane żądania `classify`, `thiele-fit` i `bicoherence` jako operacje wspólnego mechanizmu zadań. Jeżeli do czasu wdrożenia będą istnieć opublikowane trasy `topological-modes/*`, dołączyć adapter zgodności oraz test starego klienta. Klient nie podaje dowolnej ścieżki serwera. Korzysta z zatwierdzonych zasobów, bezpiecznego wyboru pliku i identyfikatorów załączników. Walidować również odczyt, rozmiar, właściciela i docelową lokalizację eksportu.

**Dane i błędy.** WebSocket przekazuje identyfikator, rewizję i unieważnienie. HTTP odtwarza stan po ponownym połączeniu. Duże dane mają wersję kodeka, typ, kształt, jednostki, rozmiar i sumę kontrolną. Wektory, macierz bikoherencji i PNG nie podróżują jako duże listy JSON lub base64. Odrzucić inny kontekst źródła, przekroczony limit, niespójny rozmiar oraz niezgodną rewizję oczekiwaną. Rozróżniać błąd składni, konflikt rewizji, brak danych fizycznych i niedostępną funkcję. Nie powtarzać komendy zmieniającej stan bez klucza idempotencji.

### Wspólny model UI

**Rozmieszczenie.** Lewa kolumna wybiera źródło, próbkę odniesienia, obiekt i grupę rdzeni. Środek pokazuje wspólny obszar pracy z trybami Solo, +2D, +3D i A/B. Prawa kolumna zawiera narzędzia pomiarowe, parametry widoczności i eksport. Komendy wyboru rdzenia, powrotu do live, porównania dubletu, klasyfikacji, dopasowania i raportu są rejestrowane w kernelu. Nie dodawać osobnych akcji o różnym działaniu w menu i w palecie poleceń.

- `TextureSelection` przechowuje właściciela, identyfikator wyniku i jego rewizję, przekrój, czas lub indeks klatki, zaznaczone obiekty i tryb `follow_live` lub `inspect_frame`. Powiązać wybór z `ActiveResultFieldRef` w `analysisContextTypes.ts` przez `runId, generationId, datasetRevision, fieldRevision, snapshotId, frameIndex` w zakresie dostępnych danych. Kursor fizyczny, faza rekonstrukcji modu i indeks pola statycznego są różnymi pojęciami.
- `TextureOverlaySpec` wskazuje źródło, klatkę, transformację i zasoby warstw. `TextureOverlayModel` zawiera gotowe do narysowania obiekty w jednostkach świata, z przerwami śladu. Renderery nie rozstrzygają tożsamości rdzenia ani topologii.
- `DerivedDatasetRegistry` otrzymuje wynik z kluczem właściciela, odnośnikiem do przepisu i ograniczonym buforem danych. Proponowane rodzaje to `texture_tracks`, `texture_lattice`, `texture_scattering` i `texture_modes`. Zachować `core_trajectory` oraz `eigen_spectrum`. `floquet_spectrum` dodawać razem z czytnikiem i źródłem.
- `ScenePostprocessingDefinition` i `AnalysisPersistenceAdapter` przechowują definicję oraz odniesienia do rewizji. Projekt bez wyników zachowuje konfigurację. Sesja z wynikami zachowuje dane potrzebne do ponownego oglądania. Dla źródła bez sesji zachować istniejące reguły pliku `.fullmag-analysis.json` i trybu tylko do odczytu.


## 6. Wydanie A — od symulacji do odtworzenia trajektorii

Każdy numer poniżej jest niezależnie odbieranym pakietem prac. Dla każdego pakietu obowiązuje ten sam cykl. Najpierw zapisać przypadek kontrolny i potwierdzić oczekiwany błąd lub brak funkcji, potem wdrożyć minimalny zakres i uruchomić odpowiednią bramkę z rozdziału 12. Po przeglądzie diffu i testów zapisać spójny commit z angielskim opisem. Współzależne zmiany kontraktu i kodu trafiają razem. Status naukowy dotyczy wyłącznie sprawdzonych wejść.

### 01. Uzgodnić definicje i przygotować przypadki kontrolne

**Zależność** · Sprawdzona baza projektu. **Wynik** · Jednoznaczne warunki pomiaru dla każdego typu tekstury.

- [ ] Włączyć cztery dokumenty z rozdziału 2. Dopisać zakres live i odtwarzania do projektu, zmienić specyfikację 35, skorygować liczebność rejestru w 32 i pozostawić 1080 właścicielem spektroskopii.
- [ ] Zaproponować `docs/physics/1081-magnetic-texture-detection-and-tracking.md` z mapą źródeł. Odwołać się do 0940 dla Q i do 1040 dla wirów oraz energii. Zdefiniować orientację, jednostki, składniki pomiaru, aktywny materiał, region otwarty i rozróżnienie stanu początkowego, zrelaksowanego i chwilowego.
- [ ] Dodać `PT/fixtures/magnetic_textures/generate.py` i mały manifest oczekiwanych wartości z jawnie ustalonym środkiem, znakiem i ruchem. Uwzględnić pole jednorodne, domenę paskową, wir ±P i ±C, antywir, Néela, Blocha, antyskyrmion, skyrmionium, bimeron, parę i klatkę niepoprawną.
- [ ] Uruchomić bramkę D. Dowieść, że obrót osi i zmiana orientacji przekroju mają opisany wpływ na znaki. Odróżnić fizyczne odwrócenie magnetyzacji od zmiany sposobu patrzenia.

### 02. Zdefiniować zapis, próbkowanie i wspólne wejście

**Zależność** · 01. **Wynik** · `TextureMonitorIR`, `TextureFrame` i deterministyczny odczyt danych.

- [ ] Dodać testy `PT/test_texture_monitor_roundtrip.py` oraz `crates/fullmag-plan/tests/texture_monitor.rs` dla starego modelu, błędnej maski, brakującego celu, ujemnego okresu, niewłaściwego etapu i wymuszonego urządzenia.
- [ ] Rozszerzyć `PY/model/planar_monitor.py::StudyMonitorRegistry`, `PY/model/outputs.py`, `PY/world.py` oraz `PY/runtime/script_builder/domains/outputs_monitors.py`. Wprowadzić typowane ustawienia w `PY/model/texture_monitor.py`. Odtworzenie UI → Python → IR ma zachować zamierzoną selekcję, okres i plan wyjściowy.
- [ ] Wprowadzić typ w `crates/fullmag-ir/src/texture_monitor.rs` oraz wiązanie z `study.rs::OutputIR::TextureMonitor`. Wykonać chirurgiczną synchronizację wyczerpujących dopasowań i round-tripu skryptu w `crates/fullmag-script-cst`, rozszerzyć walidację, mapowanie do planu wykonania i reguły próbkowania w `crates/fullmag-plan/src/{sampling,study_lowering}.rs` oraz udokumentować wpis `OutputIR::TextureMonitor` w `docs/specs/capability-matrix-v0.md`. Sprawdzić również serializację starszych scen. Oddzielić plan pomiarowy od przepisu wyświetlania.
- [ ] W `PY/analysis/textures/{models,sources}.py` ujednolicić ułożenie składowych, położenie początku siatki, maskę, indeks oryginalnej warstwy, osie i czas. Przetestować `PT/test_texture_sources.py` na tych samych danych w pamięci, Zarr i HDF5. Brak czasu dopuszcza statykę. `assumed_1ps` nie może dać prędkości ani widma w Hz.

### 03. Zmierzyć pojedynczy rdzeń i jego kształt

**Zależność** · 01–02. **Wynik** · `detect_textures(frame, config)`, informacje o jakości, mapa i kontury.

- [ ] W `PT/test_texture_detection.py` sprawdzić znaki Q, W, P, cyrkulacji i helicity, znane środki, elipsę, pole jednorodne, pas domenowy oraz brak jednoznacznego środka.
- [ ] W `PY/analysis/textures/{topology,detectors,morphology}.py` policzyć wkłady zorientowanych trójkątów z zachowaniem znaku i wykryć lokalne ekstrema oraz kontury względem lokalnego tła i normalnej n. Zachować kontrolę niedostatecznie rozdzielonych krawędzi, par antypodalnych, zer i NaN. Dla wiru użyć nawinięcia fazy w płaszczyźnie wokół rdzenia, polaryzacji i lokalnej cyrkulacji. Sam pik składowej normalnej nie rozstrzyga klasy.
- [ ] Stosować środek momentu ze znakiem tylko przy stabilnym mianowniku i właściwym obszarze. Udostępnić równolegle środek geometryczny konturu i lokalne dopasowanie wiru jako różne pomiary. `Q≈0` wymaga sprawdzenia pierścieni lub struktury wieloczęściowej. Dla bimeronu przewidzieć grupowanie dwóch składników i kierunek osi, dla skyrmionium kontur wewnętrzny i zewnętrzny. Bez dowodu zwrócić klasę nierozstrzygniętą.
- [ ] Mierzyć pole A, promień równoważny `sqrt(A/π)`, półosie, orientację, obwód, kolistość `4πA/L²`, profil radialny lub kierunkowy i szerokość ściany z podaną metodą. Dla wiru i skyrmionu obowiązują osobne definicje promienia. Nie dopasowywać zamkniętej elipsy do uciętego konturu bez ostrzeżenia.
- [ ] Sprawdzić zbieżność po dwukrotnym i czterokrotnym zagęszczeniu. Proponowany próg na rozdzielonym przypadku syntetycznym to błąd środka poniżej 0,5 lokalnego rozmiaru komórki, promienia poniżej 2% i właściwa klasa. Ocenić osobno przesunięcie podpikselowe i wpływ tła.

### 04. Oddzielić obiekty i połączyć położenia między klatkami

**Zależność** · 03. **Wynik** · `TextureTracker.step(frame, state) → detections, tracks, events, next_state`.

- [ ] W `PT/test_texture_tracking.py` utworzyć regresję dwóch rdzeni. Dla t = 0, 1, 2 ns oczekiwać pozycji x = 50, 60, 70 nm oraz x = 150, 140, 130 nm. Oczekiwane prędkości to +10 i −10 m/s. W wykonanej próbie starego `track_skyrmion` jedna globalna pozycja wyniosła stale 100 nm przy Q = −2. Nowy test sprawdza dwie historie także przy odwróceniu kolejności wejściowych detekcji.
- [ ] W `PY/analysis/textures/segmentation.py` wyznaczać spójne obszary na grafie sąsiedztwa. Dla stykających się konturów użyć rozdzielenia od znaczników rdzeni. Nie dublować powierzchni. Zapisywać obszar nieprzypisany i resztę bilansu `Q_total − ΣQ_local`. Sprzeczne wskazania prowadzą do `ambiguous`.
- [ ] W `tracking.py` ograniczyć kandydatów przestrzennie na podstawie odstępu czasu, rozmiaru oraz oszacowania prędkości. Rozwiązać przypisanie jeden do jednego w małych spójnych grupach kandydatów. Oprócz odległości uwzględnić zgodność kształtu, klasy i lokalnego ładunku, dopuszczając brak przypisania. Zachować dwie najlepsze hipotezy lub koszt alternatywny. Nie wymuszać ID przy remisie.
- [ ] Pozycje i pochodne liczyć względem czasu próbki. Różnice wsteczne są wariantem przyczynowym live. Symetryczne filtry i korekta przyszłymi klatkami są odrębnymi wynikami. Testy obejmują nieregularny czas, równoległy ruch, zatrzymanie, ponowne pojawienie i przerwę. Pierwsza prędkość po przerwie pozostaje pusta.
- [ ] Dla przypisań i geometrii sieci wydzielić zależność SciPy w grupie `textures` w `packages/fullmag-py/pyproject.toml` i przetestować jawny błąd braku zależności. Obie sprawdzone definicje obrazów FEM już wymieniają SciPy. Sprawdzić dostępność w środowisku wykonawcy i uniknąć powtórnej instalacji. Nie uzależniać analizy od instalacji całej grupy meshing.

### 05. Przeprowadzić analizę zapisanego biegu od pliku do wyniku

**Zależność** · 02–04. **Wynik** · Zadanie asynchroniczne, czytelny wynik i publiczne API Python.

- [ ] W `PT/test_texture_result_io.py` sprawdzić różne rozmiary bloków, wieloetapowe przebiegi, uszkodzony blok, brak czasu, zmianę właściciela, przerwanie i wznowienie. Wynik wyliczony wyłącznie z bieżących i wcześniejszych klatek ma być niezależny od granicy bloku.
- [ ] W `PY/analysis/textures/{pipeline,storage,worker}.py` i `PY/analysis/__init__.py` udostępnić strumieniowe wejście i zapis. Korzystać z istniejących inspekcji trajektorii oraz wiązania siatki przebiegu. Uzgodnić layout Zarr v2/v3, Zarr ZIP i HDF5 osobnymi testami. Nie zakładać równoważności formatów niezweryfikowanych.
- [ ] Dodać `API/schemas/magnetic_textures.rs`, `API/router_v2/handlers/analysis/magnetic_textures.rs` i `API/analysis/texture_jobs.rs`. Powiązać `API/router_v2/mod.rs` oraz `API/openapi_v2.rs`. Wzorować nadzór procesu na `API/script.rs::run_python_helper_with_policy`. Długotrwały kanał do analizy live wymaga własnego cyklu życia i testów. Zlecenie przyjmuje wyłącznie parametry i źródło z dozwolonego zakresu.
- [ ] W `API/router_v2/tests/magnetic_textures.rs` sprawdzić kontrakt 202 → wynik, ponowne pobranie przy tym samym kluczu, anulowanie, odrzucenie obcych odwołań, błędne rozmiary, limit RAM i atomową publikację. Sprawdzić, że częściowy rezultat nie nadpisze istniejącego kompletnego.
- [ ] Wykonać kontrolę zgodności formatów i wcześniejszych algorytmów. Na wejściu o przeciwnych polaryzacjach warstw wymusić odrębne wyniki dla pojedynczej warstwy i uśrednienia po grubości. Wynik `run_core_tracking` oznaczyć jako starszy pomiar, a wynik `track_skyrmion` jako pomiar ze znakiem na pojedynczej warstwie. Nie mieszać ich w zbiorze bez jawnego wyboru metody i przeliczenia ze źródła.

### 06. Uruchomić detekcję podczas obliczeń i zapisywać zgodny strumień

**Zależność** · 02, 04–05. **Wynik** · Pomiar z własnym harmonogramem i bezpieczną obsługą zaległości.

- [ ] W `crates/fullmag-runner/tests/texture_monitor_stream.rs` zasymulować odrzucony krok, opóźnionego odbiorcę, 1000 zaakceptowanych kroków przy 10 odświeżeniach, pauzę, anulowanie, awarię analizy i ostatnią niepełną porcję. Liczba pomiarów w zapisie ma odpowiadać harmonogramowi niezależnie od odświeżania.
- [ ] W `RUN/texture_monitor.rs` dodać obserwatora zaakceptowanych próbek. Współdzielić odczyt pola z autosave, jeżeli pasuje. Oddzielić go od `LiveFieldCadence`. Na GPU zmierzyć kopiowanie, preferować już materializowaną warstwę lub jawny odczyt potrzebnego obszaru. Nie kopiować całej objętości na każdym kroku integratora.
- [ ] W `API/accepted_study_worker.rs` i `API/accepted_fem_study_worker.rs` podłączyć obserwatora do życia konkretnej próby. Nadzorowany proces analizy otrzymuje wersjonowane metadane i bufor binarny przez kanał lokalny. Ustalić limit pamięci i wątków, timeout, potwierdzenie odbioru, zakończenie procesu i odzyskanie stanu. Wykluczyć pracę po utracie właściciela.
- [ ] W `API/live_accepted_projection.rs` i kanale zdarzeń publikować rewizję, źródłowy krok, czas, ostatnią kompletną próbkę, liczbę opóźnionych i pominiętych próbek. Uzgodnić zamknięcie etapu z `RUN/autosave_zarr.rs`, `RUN/autosave_hdf5.rs` i katalogiem artefaktów. Usunięcie bufora podglądu nie może usuwać trwałych wyników.
- [ ] Przetestować przekroczenie limitu zwykłego pola live wynoszącego obecnie 2²¹ próbek. Obsługiwany pomiar mniejszego, zweryfikowanego przekroju może działać oddzielnie. Przy braku takiej ścieżki zwraca przyczynę. Porównać przebieg z monitorem wyłączonym i włączonym pod względem wyniku solvera, czasu, pamięci i transferów.

### 07. Podłączyć aktywny viewport 2D i 3D

**Zależność** · 05–06. **Wynik** · Znaczniki i historia na istniejącym obrazie pola.

- [ ] Po generacji klienta dodać fasadę w `UI/kernel/api/ControlRoomApi.ts` i `UI/kernel/resources/textureResources.ts` (subskrypcje przez `/v2/sessions/current/analysis/textures/subscriptions`, reaktywna inwalidacja rewizji i ukończenia zadań przez WebSocket `GET /v2/sessions/current/events/ws`, zero pętli `poll` i zero tras `.../previews`). W `textureResources.test.ts` wymusić odwróconą kolejność odpowiedzi, powtórzenie rewizji, odłączenie i zmianę sesji. Zasób ma odrzucić starą odpowiedź, a po ponownym połączeniu odczytać bieżący stan przez HTTP.
- [ ] Dodać `UI/shared/domain/analysis/textureOverlay.ts`. Przekształcenia z przekroju do świata i ekranu mają uwzględnić początek, osie, rozmiar komórek, offset warstwy, maskę, crop i obrót. Kontrakt powinien działać także dla układu innego niż xy.
- [ ] Podłączyć `UI/modules/viewport-3d/Viewport3DModule.tsx` → `layers/Viewport3DScene.tsx` → nowa `layers/TextureTracksLayer.tsx`. Wykorzystać wzorzec tworzenia i zwalniania zasobów `VortexCoreOverlayLayer.tsx`. Bufory linii aktualizować przyrostowo, znaczniki grupować w instancje. Zmiana klatki nie przebudowuje siatki.
- [ ] W `UI/modules/field-map/FieldMapModule.tsx` i `renderer/PlanarSurface.tsx` dodać warstwę przez `fieldOverlayContent` we wspólnych granicach pola. Obsłużyć trafienie kursora w fizyczne położenie, bez przejmowania gestów kamery lub narzędzi przekroju.
- [ ] W `TextureTracksLayer.test.ts` i `renderer/PlanarOverlaySurface.test.tsx` sprawdzić usuwanie zasobów, segmenty z luką, gęste etykiety, ślad poza kadrem, zmianę warstwy i zgodność z punktem testowym. W przeglądarce wskazanie znacznika ma być zgodne z rzutem punktu w granicach 1 piksela CSS na znanej scenie. Dodać test klawiatury, legendy i alternatywy dla kodowania barwą.
- [ ] Sprawdzić dostępność przy dużej liczbie obiektów. Używać `--fm-*`, tych samych kontrolek i szablonu Inspectora. Wąski panel zmienia układ przez zapytania kontenerowe. Zapewnić stały nagłówek tabeli, wyraźny fokus i etykiety, brak przesunięć przy zaznaczaniu, respektowanie ograniczeń ruchu i przezroczystości. Na niewidocznych panelach wstrzymać rysowanie, zachowując obliczenia i dane. Sprawdzić, że wykres po odmontowaniu zwalnia obserwatory i zasoby.

### 08. Połączyć Analyze Studio, historię, eksport i ponowne otwarcie

**Zależność** · 05–07. **Wynik** · Pierwsze wydanie gotowe do sprawdzenia na przebiegu użytkownika.

- [ ] W `UI/kernel/analysis/{analysisContextTypes,analysisContextStore,analyzeModuleRegistry}.ts` i `analyzeModuleRegistry.architecture.test.ts` dodać ósmy manifest core `analysis.magnetic-textures` (`label: "Magnetic Textures"`, `core: true`, `order: 58`, unifikujący karty `Core`, `Lattice`, `Waveguide`, `Modes` i `Report`) oraz własność selekcji. Utworzyć `UI/modules/analysis-magnetic-textures/{public.ts,MagneticTexturesPlugin.tsx}`. Zachować leniwe ładowanie i brak importów wewnętrznych innych wtyczek.
- [ ] Rozszerzyć `UI/modules/analysis-plots/components/{AnalyzeStudioHost,SpatialModeViewerPane}.tsx` o jawny opis nakładki `TextureOverlaySpec` i przekazać go do publicznych `StandalonePlanarFieldViewer` oraz `StandaloneFieldViewport3D`. Nigdy nie używać ani nie importować wycofanego `SavedResultsPlaybackViewport` (`WorkspaceSideRail.zones.test.ts`); cała inspekcja klatek i nakładek 2D/3D offline w `Analyze Studio` odbywa się wyłącznie w `SpatialModeViewerPane` powiązanym z `ActiveResultFieldRef` i wspólną tożsamością źródła, bez przejmowania aktywnej symulacji. W trybie A/B zapewnić dwie niezależne referencje oraz najwyżej jeden kontekst WebGL w całej aplikacji.
- [ ] Dodać wykres, tabelę, synchronizację w obie strony i CSV z jednostkami oraz JSON z metadanymi. Przenieść współdzielone dekodowanie `fullmag.skyrmion.v1` do neutralnego miejsca, pozostawiając dotychczasowe `SkyrmionReportPanel` i `core_trajectory` czytelne. Sam JSON bez klatek nie daje rekonstrukcji pola.
- [ ] Przetestować `UI/kernel/analysis/{derivedDatasetRegistry,analysisPersistenceAdapter}.test.ts` i `MagneticTexturesPlugin.dom.test.tsx`. Zakres obejmuje zapis przepisu, odczyt sesji, projekt bez wyników, samodzielny plik, częściowy bieg oraz usunięcie z pamięci podręcznej. Bez pola z właściwą rewizją nie rysować śladu na innym obrazie.
- [ ] Użyć `public_docs/site/_static/tutorials/skyrmion-fege/fig3_5.skyrmion.json`. W sprawdzonym pliku jest 151 próbek warstwy 15. Po 5 ns x ≈ 463,7005 nm, po 15 ns x ≈ 431,7653 nm. Import ma zachować wszystkie wartości i statusy. Osobno wykonać nowy bieg `examples/skyrmion_fege.py` i porównać jego własne klatki live i offline. Dane z innej siatki nie są oczekiwanym wynikiem liczbowym.

## 7. Wydanie B — siatki FEM, grubość i historia zdarzeń

### 09. Uogólnić przekrój, uwzględnić grubość i wiele obiektów

**Zależność** · 03–08. **Wynik** · To samo znaczenie pomiaru dla FDM i FEM P1.

- [ ] Dodać `PT/test_texture_fem_sections.py` i `crates/fullmag-runner/tests/texture_support.rs`. Użyć dwóch sąsiadujących dysków, pustki, otworu, nierównomiernej siatki, odwróconej orientacji, lokalnej numeracji węzłów i zmiany wersji siatki.
- [ ] W `PY/analysis/textures/support.py` i `API/analysis/texture_support.rs` wiązać maskę z konkretnym `object_id`. Dla FDM wymagać właściciela wszystkich narożników płytki. Dla FEM P1 przeciąć rzeczywiste tetraedry, użyć współczynników barycentrycznych, uzgodnić współdzielone krawędzie, orientację i wagi powierzchni. Porównać Q z `compute_oriented_charge`. Uproszczony obraz płaszczyzny nie jest pomiarem topologii.
- [ ] W `PY/analysis/textures/depth.py` połączyć detekcje z poziomów z, zachowując położenie, Q, promień i helicity w każdej płaszczyźnie. Raportować pochylenie, ugięcie, skręt i ciągłość tuby lub linii wiru. Przerwa w przekrojach nie dowodzi punktu Blocha. W stanie jednowarstwowym zmienne grubościowe są niedostępne.
- [ ] Rozdzielić kwalifikację Tet4 P1, Prism6 oraz rzędów wyższych. Nie rozszerzać wsparcia na podstawie samego renderowania przekroju. Dla innych nośników wymagać osobnej metody i testu zbieżności lub zwrócić konkretny powód. Wiele osobnych dysków analizować oddzielnie, a dopiero wyniki łączyć w macierz.
- [ ] Przeprowadzić kontrolę zbieżności na znanym polu analitycznym i osobno na rozwiązaniach FDM/FEM. Weryfikować granicę zbieżności przy porównywalnym obszarze fizycznym. Dla różnych dyskretyzacji porównujemy obserwable fizyczne oraz ich błędy względem rozwiązania odniesienia.

### 10. Obsłużyć PBC, zmiany tożsamości i zdarzenia

**Zależność** · 04, 06, 09. **Wynik** · Trwałe ślady z oceną wiarygodności i osobnym dziennikiem zdarzeń.

- [ ] Dodać `PT/test_texture_pbc_events.py`. Testy obejmują przekroczenie x i xy, ukośne wektory okresów, pół okresu na próbkę, dwa jednakowe rdzenie, wyjście z ROI, granicę materiału, zanik wewnętrzny, brakującą klatkę i odwrócenie polaryzacji.
- [ ] W `PY/analysis/textures/{periodic,events}.py` łączyć fragmenty obiektu na szwie przed wyznaczeniem środka, liczyć odległość do właściwego obrazu okresowego i zapisywać całkowite przesunięcie komórki. Wykres może użyć trajektorii rozwiniętej, viewport przecina linię na szwie. PBC wynika z metadanych modelu i par granic. Nie wnioskować o nim z prostokątnego obrazu lub samej liczby obrazów demag.
- [ ] Nierozstrzygalny skok powyżej granicy jednoznacznego przypisania przerywa segment. Zmiana liczby detekcji uruchamia weryfikację sąsiednich klatek, Q, nawinięcia, odległości od brzegu i rozdzielczości. Rozróżnić `birth`, `exit_roi`, `edge_escape`, `annihilation_candidate`, `polarity_switch`, `pair_creation`, `pair_annihilation`, `merged_detection` i `lost`.
- [ ] W widoku Events dodać korektę przypisania z historią decyzji, bez modyfikacji danych surowych. Potwierdzenie mechanizmu wir–antywir wymaga czasowo rozdzielonej pary i zgodnych lokalnych znaków. Wzorzec fizyczny daje [Multiple vortex-antivortex pair generation in magnetic nanodots](https://journals.aps.org/prb/abstract/10.1103/PhysRevB.81.094431).


## 8. Wydanie C — sieci skyrmionów, macierze wirów i łańcuchy

### 11. Zmierzyć strukturę oraz defekty

**Zależność** · 04, 08–10. **Wynik** · `LatticeResult` z mapą sąsiedztwa, orientacją i jakością.

- [ ] Przygotować `docs/physics/1082-magnetic-texture-lattices.md` z mapą źródeł. W `PT/test_texture_lattice.py` użyć sieci trójkątnej, kwadratowej, obróconej, łańcucha, wakansu, pary 5–7 i macierzy dysków o różnych polaryzacjach. Oddzielić pozycje geometryczne dysków od położeń ich rdzeni.
- [ ] W `PY/analysis/textures/lattice.py` wyznaczyć odległości do sąsiadów, rozkład stałej sieci, orientację domen, komórki Voronoia i triangulację Delaunaya. Dla PBC uwzględnić kopie sąsiadów i zredukować je do pierwotnych ID. Dla brzegu wykazać jakość komórki i wykluczyć niekompletne otoczenie z klasyfikacji defektów.
- [ ] Wyznaczyć `ψₙ(i) = Σⱼ exp(i n θᵢⱼ) / Nᵢ` dla n = 4 i 6. Rozróżniać moduł średniej od średniej modułów. Dla kwadratu nie wybierać arbitralnej przekątnej jako fizycznego sąsiada. Raportować kryterium pierwszej powłoki. Łańcuch ma osobną metrykę odstępów i kolejności wzdłuż osi.
- [ ] Liczyć g(r) z normalizacją dostępną powierzchnią pierścienia, czynnik struktury centrów `S_R(k) = |Σⱼ exp(−i k·Rⱼ)|²/N` i rozkład kątów wiązań. Odkształcenie dopasować względem jawnej konfiguracji odniesienia z resztą dopasowania. Oddzielić braki obsadzenia od niepewnej detekcji.
- [ ] W `UI/modules/analysis-magnetic-textures/lattice/` dodać wybór warstw i powiązanie mapy, sąsiadów oraz histogramów. Oczekiwać dla idealnego wnętrza `|ψ₆|≈1` w sieci trójkątnej i `|ψ₄|≈1` w kwadratowej. Zmiana orientacji powinna zmienić fazę, zachowując moduł. Para 5–7 jest kandydatem defektu w otoczeniu sześciokrotnym. Testować również trwałość i obwód Burgersa. Punktem odniesienia jest [obserwacja dynamiki defektów w sieci skyrmionów](https://www.nature.com/articles/s41565-025-01977-2).

### 12. Rozdzielić dryf, deformację i wzbudzenia kolektywne

**Zależność** · 11. **Wynik** · Widok Collective i wersjonowane widma położeń, promieni, faz oraz magnetyzacji.

- [ ] W `PT/test_texture_collective.py` zbudować sztywną translację, obrót, ścinanie, przeciwfazowe orbity dwóch wirów, falę o zadanym k i f w łańcuchu, modulację promienia bez ruchu i szereg z utratą jednego ID.
- [ ] W `PY/analysis/textures/collective.py` obliczać dryf całej populacji, obrót, dopasowanie afiniczne i przemieszczenia resztkowe. Podawać metodę usuwania ruchu i liczbę wspólnych ID. Zachować także sygnał laboratoryjny, aby odjęcie dryfu nie usunęło badanego modu translacyjnego.
- [ ] Wyliczyć MSD w obu układach, korelacje orientacyjne i translacyjne, prędkość ruchu defektów, rozkład faz, koherencję i różnicę faz między sąsiadami. Współczynnik dyfuzji podać tylko po sprawdzeniu zakresu liniowego, wymiaru, liczby niezależnych próbek i niepewności. Nie przypisywać fazy termodynamicznej na podstawie pojedynczej klatki lub jednej średniej ψ₆.
- [ ] Zbudować osobne widma fluktuacji gęstości centrów, przemieszczeń podłużnych i poprzecznych, promieni oraz δm. Dla macierzy wirów uwzględnić lokalne osie i znaki polaryzacji. Dla periodycznego kryształu zapisać komórkę, bazę odwrotną, wektor Blocha i ścieżkę w strefie Brillouina, jeżeli są zdefiniowane. Widmo skończonego układu opisywać jako widmo odpowiedzi.
- [ ] Kliknięcie piku odtwarza fazę i amplitudę na wybranych rdzeniach. Testy mają wykazać zerowy względny ruch sztywnej translacji, prawidłowy kierunek propagacji oraz maksimum w granicach jednego fizycznego przedziału częstotliwości i wektora falowego. Wzorce obejmują [kolektywne wzbudzenia w łańcuchu skyrmionów](https://journals.aps.org/prb/abstract/10.1103/PhysRevB.93.174429) i [mody kryształu skyrmionów](https://journals.aps.org/prl/abstract/10.1103/PhysRevLett.108.017601).

## 9. Wydanie D — transport i dwukierunkowe sprzężenie z falą spinową

### 13. Zmierzyć ruch względem toru i dopasować model ruchu

**Zależność** · 04, 08–10. **Wynik** · Transport wzdłuż falowodu, niepewność i warunkowe dopasowanie Thielego.

- [ ] Zdefiniować w `docs/physics/1083-waveguide-texture-transport-and-scattering.md` i mapie źródeł oś toru, kierunek dodatni, szerokość, zmienną krzywiznę, przewężenia i przekroje. W `PT/test_texture_transport.py` użyć prostej, łuku o znanym promieniu, przewężenia i skrzyżowania z niejednoznacznym rzutowaniem.
- [ ] W `PY/analysis/textures/transport.py` przeliczać położenie na odległość wzdłuż osi s, podpisane odchylenie poprzeczne u, składowe wektora prędkości w lokalnej bazie stycznej i normalnej, odległość środka oraz konturu od rzeczywistej krawędzi. Zachować pozycję kartezjańską. Na łuku sprawdzić różnicę między ds/dt a prędkością równoległą przy odsunięciu od osi.
- [ ] Wprowadzić okna impulsu, powrotu i ruchu ustalonego. Mierzyć opóźnienie startu, przemieszczenie po wyłączeniu, czas przejścia, względną prędkość, zatrzymanie i odpięcie. Próg odpięcia raportować jako przedział pomiędzy przypadkami serii ze stałym protokołem obserwacji. Sam wolny ruch nie dowodzi pinningu.
- [ ] Oddzielić kąt kinematyczny względem wybranej osi napędu od kwalifikowanego kąta Halla. Dla `skyrmion_hall_angle.v1` użyć istniejących bramek z 0940, w tym minimum 21 próbek, 100 ps, odsunięcia 16 nm od brzegu i skalibrowanej kowariancji. Przy ruchu ograniczanym brzegiem pokazać odchylenie od osi, bez przypisywania mu wewnętrznego kąta Halla.
- [ ] W `PY/analysis/thiele.py` i `PT/test_texture_thiele.py` rozpocząć od prostego modelu bezmasowego. Model z masą i tensorami wymaga znanej siły lub niezależnej kalibracji skali, dostatecznie wielu wymuszeń, pełnego rzędu i kontroli uwarunkowania. Raportować przedziały ufności, reszty i przewidywanie niezależnego biegu. Odrzucić okno dopasowania obejmujące kolizję, silną deformację lub zmianę liczby rdzeni. Bez rozpoznawalności podać wyłącznie określone kombinacje parametrów. Sprawdzić zależność od [definicji środka skyrmionu w równaniu Thielego](https://arxiv.org/abs/2208.01835).

### 14. Zmierzyć wpływ tekstury na falę

**Zależność** · 02, 05, 09, 13. **Wynik** · Przekroje pomiarowe, zespolona odpowiedź i warunkowo współczynniki mocy.

- [ ] W `PT/test_texture_waveguide.py` wygenerować zespolone fale biegnące w obu kierunkach, odbicie o znanej fazie, dwie gałęzie poprzeczne, tłumienie, brak wzbudzenia i przypadek bliski odcięciu. Osobno sprawdzić próbkę bez skyrmionu.
- [ ] Rozszerzyć `PY/model/study.py::FiniteKResponseAnalysis` przez osobny kontrakt wielu przekrojów. Wykorzystać `RUN/spin_wave_sampling.rs::build_p1_x_cross_section_operator` w obsługiwanej geometrii. Dodać operator FDM oraz przekroje ogólne FEM z zachowaniem profili poprzecznych. Nie uśredniać ich przed rozdzieleniem modów. Dla każdego przekroju zapisać położenie, orientację, punkty, wagi i wspólny zegar z `m` i `H_drive`.
- [ ] W `PY/analysis/textures/{probes,scattering}.py` odjąć zgodny stan równowagi i rozdzielić składowe kierunkowe po obu stronach tekstury. Użyć kilku płaszczyzn na stronę lub potwierdzonej bazy modów prowadzących. Zapisać płaszczyzny odniesienia, korekcję fazy propagacji, tłumienie tła, uwarunkowanie rozdzielenia i wkład modów zanikających. Kierunek przepływu ustalić ze strumienia energii. Sam znak k nie wystarcza.
- [ ] Mierzyć zespolone amplitudy odbite i transmitowane, przesunięcie fazy względem biegu bez tekstury oraz opóźnienie grupowe tylko w spójnym paśmie. Dla każdego kanału z wyznaczonym strumieniem raportować `T_ba = P_out,b/P_in,a` i `R_ba = P_refl,b/P_in,a` z dodatnimi wartościami mocy kierunkowej. Bez normalizacji energii udostępnić tylko stosunek amplitud i fazę. Nie utożsamiać pola pojedynczej sondy z mocą.
- [ ] Pokazać osobno rozproszenie między modami, stratę propagacji, niezebrane kanały i resztę bilansu. `1−T−R` można przypisać absorpcji dopiero przy domkniętym bilansie stanów ustalonych. Zweryfikować zbieżność względem odległości sond, rozmiaru siatki, czasu i obszarów tłumiących. Porównanie z [badaniem falowodu wielomodowego](https://doi.org/10.1063/5.0100594) musi uwzględnić, że tam skyrmion znajduje się w nanodysku nad falowodem.

### 15. Zmierzyć ruch wywołany falą i jego wpływ zwrotny

**Zależność** · 13–14. **Wynik** · Wspólna oś czasu fal, ruchu i kształtu z kontrolami przyczynowymi.

| Przypadek | Konfiguracja | Co sprawdza |
|---|---|---|
| W0 | Pusty tor bez fali | Dryf numeryczny i poziom tła |
| W1 | Pusty tor z falą | Fala padająca, opóźnienie, tłumienie i odbicia końców |
| W2 | Skyrmion bez fali | Dryf własny, wpływ brzegu i jakość relaksacji |
| W3 | Skyrmion utrzymywany w miejscu z falą | Rozpraszanie przy ograniczonym ruchu. Powtórzyć W1 z takim samym defektem lub pułapką, jeśli zmienia propagację |
| W4 | Swobodny skyrmion z falą | Ruch, deformacja, zmienność transmisji i dodatkowe częstotliwości |
| W5 | Odwrócenie kierunku wymuszenia oraz serie częstotliwości i amplitudy | Kierunkowość, rezonans, zmiana reżimu i niepewność |

- [ ] W `PY/analysis/textures/backaction.py` i `PT/test_texture_backaction.py` wyrównać czasy względem dotarcia pakietu do rdzenia. Zestawić falę padającą, odbitą i transmitowaną z `s(t), u(t), v(t), R(t), Q(t)`, orientacją elipsy i energią lokalną, gdy dostępna. Uwzględnić przebieg bez fali i bezpośrednie działanie pola źródła na położenie rdzenia.
- [ ] Poza obiektem zachować układ laboratoryjny. Wokół rdzenia wyznaczyć osobno ruch, deformację i resztę w układzie współporuszającym się. W teście sama translacja sztywnej tekstury nie może wygenerować sztucznego breathing. Zapisać interpolację i obszar ważności.
- [ ] Dla obiektu w ruchu stosować okna czasowe, spektrogramy, macierz częstotliwości wejściowej i wyjściowej oraz moc w pasmach bocznych. Odrzucać okna obejmujące kontakt rdzenia z obszarem sondy lub niedostateczne rozdzielenie fali. Stacjonarne `T(f)` pokazywać tylko po sprawdzeniu stacjonarności.
- [ ] Zmiana ruchu względem W2 jest obserwacją. Przypisanie ilościowej siły magnonowej wymaga niezależnie zweryfikowanego bilansu strumienia pędu lub modelu z kontrolą innych sił. Inspiracje do walidacji dają [rozpraszanie magnonów i transfer pędu](https://journals.aps.org/prb/abstract/10.1103/PhysRevB.90.094423) oraz [przejściowe odwrócenie ruchu w torze](https://journals.aps.org/prb/abstract/10.1103/PhysRevB.107.224418). Nie zakładać jednego znaku prędkości w całym eksperymencie.
- [ ] W `UI/modules/analysis-magnetic-textures/waveguide/` połączyć mapę x–t, lokalne widmo, wykres s–u i wykresy sond wspólnym kursorem. Kliknięcie okna ma odtworzyć położenie rdzenia względem wszystkich przekrojów. Wariant wielu skyrmionów rozróżnia transmisję całego szeregu i mierzalne lokalne odpowiedzi.


## 10. Wydanie E — spektroskopia według 1080

### 16. Rozpoznać mody lokalne i przygotować porównania

**Zależność** · 03, 08–09 dla pól statycznych oraz 04 i 10 dla ruchu. **Wynik** · Mapa biegunowa, profile, klasyfikacja i multiplety.

- [ ] Przed implementacją uściślić w sekcjach 2.2–2.3 noty 1080 definicję ciągłej sferyczno-stereograficznej lokalnej bazy stycznej związanej z kierunkiem równowagi $\mathbf{m}_0(\mathbf{r})$ z jawnym maskowaniem osobliwości biegunowych przy $\theta_0 \in \{0, \pi\}$, tak aby relacja przesunięcia $m_{\mathrm{lab},\pm} = m \pm W$ była ściśle określona, wraz z warunkiem identyfikowalności równania Thielego ($G_z$ z ładunku $Q$ lub skalibrowanej siły $\mathbf{F}_{\mathrm{ext}}$) i ochroną estymatora 3MS przed pozorną koherencją wspólnego wymuszenia RF.
- [ ] W `PY/analysis/topological_modes.py` i `PT/test_topological_modes.py` obsłużyć statyczne pole odniesienia i zespolony mod. Rozróżnić mod własny, wymuszoną odpowiedź, przestrzenną składową FFT oraz rekonstrukcję fazową. W FDM stosować współrzędne fizyczne, w FEM interpolację i kwadraturę na zgodnej siatce. Dla FEM sprawdzić `FMMT v2`, `FMVP v5` i indeksy węzłów. Nie stosować transformaty po kolejności numerów węzłów.
- [ ] Wybrać `track_id`, czas odniesienia i pierścień wolny od innych rdzeni lub ręczne centrum z zapisem pochodzenia. Bez rozdzielonego obszaru nie przypisywać globalnemu modowi lokalnych liczb kwantowych. Dla sieci przechowywać wektor lokalnych amplitud i faz oraz osobne oznaczenia kolektywne.
- [ ] Zachować propozycje 35 i 1080. Domyślnie `N_r=128` w zakresie 16–512, `N_φ=256` w zakresie 32–1024, `M_max=8` w zakresie 1–24, `N_φ > 2 M_max`, próg czystości 0,70, asymetrii 0,20 i względnego szumu węzłów 0,05. Oddzielić rozdzielczość `N_r` od indeksu `n_r`. Liczyć pokrycie pierścieni i energię poza zakresem rozwinięcia. Nadpróbkowanie nie zwiększa fizycznej rozdzielczości.
- [ ] Wyznaczyć `c_m(r,z)`, wagi, czystość, asymetrię, udział rdzenia i indeksy `(n_r,m,n_z)`. Dla zespolonego profilu węzeł wymaga sprawdzenia minimum obwiedni, fazy oraz odporności na zmianę siatki. Odróżnić składową radialną m = 0, spójną parę stojącą ±m i mieszaninę modów. W 2D `n_z=null`. Przy słabej czystości podać `hybrid_unclassified` i co najmniej trzy wiodące harmoniczne.
- [ ] Dla fazora `exp(+iωt)` i obserwacji od strony +n przyjąć `m<0 → CCW` i `m>0 → CW` dla wzorca fazowego z 1080. Użyć `UI/shared/domain/analysis/phasorConventionAdapter.ts`. Zweryfikować zmianę konwencji przez sprzężenie zespolone, bez podwójnego odwrócenia oraz bez utożsamiania kierunku fali z cyrkulacją równowagi.
- [ ] W `UI/modules/analysis-magnetic-textures/modes/` dodać Canvas2D r–φ, profile z węzłami, wagi, multiplety f(n_r,m), rozszczepienie dubletów, porównanie A/B i nakładkę orbity lub izolinii. Punkty testowe obejmują mody Bessela z czystością ponad 0,99, falę stojącą o asymetrii poniżej 0,05 i równomocową mieszaninę m = 1, 2 odrzuconą przez klasyfikator.

### 17. Obliczyć odpowiedź wymuszoną, selekcję RF i dychroizm

**Zależność** · 16. **Wynik** · Widoki Eigensolve i Driven z prezentacją jakości źródeł.

- [ ] W `PY/analysis/textures_driven.py` i `PT/test_texture_driven.py` dodać test pełnego tensora, odwróconej konwencji, zerowego mianownika, różnych stanów odniesienia i brakującego drugiego wymuszenia. Wymagać wspólnego stanu równowagi zgodnego z `docs/physics/0700-frequency-domain-linearized-llg.md` oraz zgodności bazy, fazy, częstotliwości i normalizacji.
- [ ] Wykorzystać parę niezależnych wymuszeń x i y lub gotowy pełny tensor. W konwencji 1080 zachować `χ± = [χxx + χyy ± i(χxy − χyx)]/2`, `χ″± = −Im χ±` i `D_CD = (χ″− − χ″+)/(χ″− + χ″+)`. Sprawdzić znak na znanej polaryzacji kołowej. Nie przycinać niewiarygodnych wyników do oczekiwanego przedziału. Jedno wymuszenie liniowe nie daje pełnego dychroizmu.
- [ ] Dodać przekrycie z profilami pól x, y, z, ± oraz rozkładem anteny. Dla dostępnych danych Full2x2 pokazać iloczyn symplektyczny Kreina, energię modu, efektywne tłumienie, dobroć, czas zaniku i objętość efektywną. Wyraźnie rozdzielić `Q_top` i `Q_factor`. Brak normalizacji energii blokuje zależne obserwable.
- [ ] Śledzić gałęzie przez przekrycia lub podprzestrzenie przy degeneracji, z kontrolą fazy i zgodności siatki. Wyznaczać rozszczepienia dubletów oraz antyprzecięcia 2g po przypisaniu partnerów. Test przetasowuje indeksy eigensolvera. Widmo skanu nie może zmienić gałęzi od samej permutacji.

### 18. Dodać nieliniowość i diagnostykę stabilności

**Zależność** · 13, 16–17. **Wynik** · Widok Nonlinear z zakresem ważności każdej miary.

- [ ] W `PY/analysis/nonlinear_spectroscopy.py` i `PT/test_nonlinear_spectroscopy.py` wyznaczyć obwiednię i częstotliwość chwilową Hilberta z maską małych amplitud i brzegów okna. Przed FFT, STFT i bikoherencją sprawdzić monotoniczność, równomierność, luki, czas obserwacji oraz Nyquista. Domyślna tolerancja względna 10⁻⁶ jak w `spatial_fft.py`. Jawne przepróbkowanie tworzy nowy zbiór i nie odzyskuje utraconego pasma.
- [ ] Dla danych z 0843 odtworzyć odpowiedź Driven-FRC, kierunek sweepu, foldover i punkty graniczne. Dopasować `ω(p) = ω₀ + Np` dopiero przy udokumentowanej definicji mocy p, z zakresem ważności i resztami. Nie wnioskować o niestabilnej gałęzi tylko z przeskoku w pojedynczym sweepie.
- [ ] Wykorzystać `PY/analysis/parametric_stability.py` do odczytu zgodnych danych 0844/0853. Wykładniki Floqueta wiązać z konkretną orbitą, okresem i rewizją. W granicach `growth_sign_resolution_per_s` raportować znak nierozstrzygnięty. Brak danych stabilności ma własny styl prezentacji. Typ `floquet_spectrum` wprowadzić wraz z odczytem artefaktu i testem widoku. Wykorzystać funkcję `floquet_stability_crossings`.
- [ ] Bikoherencję estymować z wielu segmentów. Zapisać okno, nakładanie, efektywną liczbę realizacji, ziarno i kontrolę zerową przez losowanie faz. Wyszukiwanie wielu par wymaga kontroli wielokrotnych porównań. Silne sprzężenie fazowe oznaczać jako kandydata 3MS. Weryfikować zgodność częstotliwości, kształtów modów i symetrii. Reguła sumy m dotyczy odpowiedniej symetrii osiowej. W sieci sprawdzić wektory falowe z uwzględnieniem sieci odwrotnej.
- [ ] Zestawić `E_core(t)` z Q, polaryzacją i zdarzeniami V–AV. Zachować definicję apertury, składników energii i podziału energii nielokalnej z 1040. Energia całej próbki z raportu FeGe nie jest energią rdzenia.
- [ ] Zrealizować regresje Antigravity. Dla zidentyfikowanego, bezszumowego modelu Thielego błąd względny niezerowych parametrów poniżej 10⁻³. Dla ustalonej serii segmentów b² > 0,90 dla sprzężonej trójki i b² < 0,15 dla deterministycznego zbioru kontrolnego z niezależnymi fazami. Dodać osobno test wspólnego wymuszenia, który nie powinien automatycznie potwierdzić 3MS.


## 11. Wydanie F — raporty i kwalifikacja

### 19. Udostępnić powtarzalne raporty, porównania i analizę serii

**Zależność** · 08 i dostępne wyniki 11–18. Raport podstawowy można rozwijać zaraz po 08.

- [ ] W `PY/analysis/pptx_report.py` i `PT/test_texture_report_pptx.py` zrealizować niezależny od systemu generator ECMA-376 PresentationML OOXML 16∶9 oparty na czystej bibliotece standardowej Pythona (`zipfile` + `xml.etree.ElementTree`) oraz `matplotlib` i `Pillow` (bez wymagania `lxml` ani Windows COM). Zadeklarować grupy opcjonalne `textures = ["scipy>=1.10,<2"]` oraz `reports = ["python-pptx>=1.0,<2", "Pillow>=10,<13", "matplotlib>=3.7,<4"]` w `packages/fullmag-py/pyproject.toml`. Brak zależności opcjonalnej blokuje wyłącznie odpowiadającą funkcję z jawnym kodem błędu.
- [ ] Zachować siedem sekcji projektu 35. Są to badanie i pochodzenie, równowaga i topologia, widma i multiplety, tabela klasyfikacji, karty wybranych obiektów lub modów, analiza dynamiki oraz ograniczenia i literatura. Do sekcji kart i dynamiki dodać warianty sieci, toru i falowodu. Paginować po najwyżej 14 wierszy w tabeli modów. Puste sekcje opcjonalne pominąć z podaniem powodu w manifeście.
- [ ] Zachować rozróżnienie `ui_capture` i `data_render`. W notatkach umieścić komentarz fizyczny i odtwarzalne metadane, w tym ID, rewizje, metodę, parametry, skróty danych oraz skrypt. Zweryfikować ZIP, XML, relacje, notatki, wymiary, sumy PNG i czytelność wykresów po renderowaniu. Dopiero wtedy publikować atomowo i pobierać po `report_id`. Bez niejawnego nadpisywania i bez Windows COM.
- [ ] Rozszerzyć `UI/modules/analysis-magnetic-textures/report/` o wybór sekcji, wykresów, biegu odniesienia i motywu oraz podgląd ograniczeń. Udostępnić CSV, JSON, dane dużych map w Zarr, PNG, SVG dla wykresów wektorowych oraz edytowalny Python. Zachować jednostki SI w danych i czytelne jednostki na osiach.
- [ ] Dodać serię według prądu, pola, DMI, częstotliwości, amplitudy, szerokości toru, odległości między rdzeniami i ziarna termicznego. Sprawdzać zgodność definicji, wymiarów i zakresów. Wyniki porządkować według jawnych parametrów z manifestu. Błąd jednego przypadku nie może usuwać pozostałych. ID rdzeni są lokalne dla biegu, a porównanie wymaga reguły korespondencji.

### 20. Zakwalifikować moduł na rzeczywistych przykładach

**Zależność** · Wszystkie funkcje objęte konkretnym wydaniem. **Wynik** · Macierz dowodów, scenariusze użytkowe i świadomie oznaczone ograniczenia.

- [ ] Utworzyć `docs/validation/magnetic-textures/README.md` z macierzą funkcja × typ wejścia × realizacja × tryb. Do każdej próby dołączyć pełny SHA, skrypt, parametry, dane wejściowe lub ich trwałą lokalizację, sprzęt, urządzenie, wersję, wyniki, wykres różnic i przyczynę ewentualnej odmowy.
- [ ] Wykorzystać `examples/skyrmion_fege.py`, `examples/analyze_skyrmion_fege.py`, `examples/vortex_mtj_inl_vpw34_workflow.py`, `examples/fdm_gpu_solved_current_skyrmion_racetrack.py` i `examples/fem_antidot_waveguide_time_domain_finite_k.py` zgodnie z ich rzeczywistym zakresem. Sprawdzić wymagane pola, ich pochodzenie i harmonogram jeszcze przed uruchomieniem. W przykładzie MTJ zachować aktualne `execution="iec_v1"`. Samo wywołanie jego `main()` drukuje podsumowanie definicji badania. Pomiar orbity wymaga wykonania właściwego etapu i zapisanych danych.
- [ ] Przygotować w `examples/magnetic_textures/` przykłady `two_cores.py`, `vortex_array.py`, `skyrmion_lattice.py`, `pbc_crossing.py`, `waveguide_controls.py` i `fem_tube.py`. Dla każdej symulacji zapewnić oddzielną parę skryptu i wyniku. Wzorcami są kolejno rozdzielenie ruchów, synchronizacja, defekt i dryf, przejście przez szew, seria W0–W5 oraz profil grubościowy.
- [ ] Przeprowadzić procedurę z rozdziału 12. Dostarczyć samodzielny projekt `.fms` bez wyników i odrębne kompletne archiwum z danymi. Przetestować Compute po otwarciu projektu oraz przywrócenie selekcji i historii w sesji. Zapis sesji nie stanowi gwarancji wznowienia solvera.
- [ ] Przygotować w `public_docs/site/tutorials/` przewodnik z rzeczywistymi zrzutami GUI, plikami Python i przykładowym raportem. Udokumentować przejście od konfiguracji pomiaru do analizy wielu rdzeni i przypadek, w którym danych nie wystarczy do wyznaczenia transmisji. Oddzielnie sprawdzić przykłady, Sphinx i wyrenderowaną stronę.

## 12. Jak zweryfikować wykonanie

### Macierz urządzeń i geometrii

Każdy wiersz wymaga osobnego dowodu działania w trybie live, w zapisie i po ponownej analizie. Pierwsza wersja korzysta z analizy CPU również wtedy, gdy dane pochodzą z GPU i użytkownik wybrał taki sposób przetwarzania. Praca solvera oraz przetwarzanie danych mają dwa oddzielne zapisy urządzenia i precyzji. Żądanie GPU dla samej analizy bez implementacji GPU należy odrzucić przed startem zadania.

| Źródło | Zakres początkowy | Co trzeba wykazać |
|---|---|---|
| FDM CPU | Obecna ścieżka `CpuReference`, środek komórki i rzeczywista maska | Pole analityczne, przypadek wielu obiektów, wznowienie śledzenia, PBC i porównanie z raportem |
| FDM GPU | Natywny `CudaFdm`, dokładne indeksowanie komórek i warstw | Faktyczny GPU, ilość przesłanych danych, zgodność pomiaru tego samego pola, osobno zbieżność solvera |
| FEM CPU | MFEM/hypre/libCEED, pierwszy zakres Tet4 P1 | Zgodność cięcia, orientacji, lokalnej numeracji, właściciela, wag i granic |
| FEM GPU | MFEM/hypre/libCEED/CUDA | Dowód wykonania urządzenia, mapa węzłów i koszt odczytu. Bez cichego przejścia na wykonanie CPU |

**Znane granice.** W `docs/specs/capability-matrix-v0.md` sekcja o monitorach planarnych opisuje ryzyko niepoprawnego wyboru obiektu na wspólnej siatce FDM. Wymaga ono testu z obcym rdzeniem. Nota `0950-quasistatic-microwave-antenna-field-basis-and-k-selective-excitation.md` w wierszach 10906–10914 ogranicza istniejące finite-k do częściowej ścieżki FEM x/Tet4/f64. Zapisana w kodzie transformata nie kwalifikuje ogólnego falowodu ani wykonania na GPU. Dla FDM pomiary falowe trzeba dopiero dostarczyć i sprawdzić.

### Bramki odbioru

| Bramka | Zakres i kryterium |
|---|---|
| D · Dokumentacja | Nota i mapa źródeł dla każdego nowego modelu, walidator, testy kontraktu i kontrola zmienionych stron. Zgodność struktury nie rozstrzyga poprawności naukowej |
| P · Python | Wszystkie nowe przypadki `test_texture_*.py` i testy 1080 oraz dotychczasowe regresje FeGe i MTJ. Zmiana wielkości porcji danych nie zmienia przyczynowego wyniku |
| R · Rust i zasoby | Walidacja IR, planowanie, rzeczywiste czasy, granice etapów, brak śladu przez luki, wykonanie przy presji na pamięć, OpenAPI i testy błędnego właściciela |
| U · Interfejs | Typy, lint bez ostrzeżeń, higiena modułów i API, testy zasobów, widoków, eksportu i przełączania źródeł |
| B · Przeglądarka | Motywy jasny i ciemny, 1440 × 900, 1280 × 800 i 900 × 800, wąski panel, mysz oraz klawiatura. Widoczny canvas, `gl.isContextLost() === false`, oba wymiary bufora dodatnie. Sprawdzić nagranie przebiegu, zaznaczenie, współrzędne, powrót do live i eksport |
| N · Nauka | Rozwiązania analityczne, przypadki negatywne, zbieżność miejsca i czasu, niepewność, porównanie na identycznych próbkach i niezależne przypadki fizyczne |
| E · Wydajność | Porównać monitor wyłączony, podgląd i zapis. Zmierzyć przepustowość, opóźnienie p50/p95, CPU, GPU, transfery, pamięć, liczbę utraconych klatek, rozmiar wyników i bezczynne odświeżenia |
| A · Archiwum | Przeniesienie na drugi profil z odłączoną oryginalną sesją, odczyt kompletnego wyniku, wykrycie brakującego obiektu, zmiana recepty bez nadpisania archiwum oraz walidacja prezentacji |

### Przypisanie bramek do zadań

| Zakres | Minimalne sprawdzenie poza nowym testem jednostkowym |
|---|---|
| 01–02 | D, P, R oraz odtworzenie przykładu z edytora |
| 03–04 | P, N oraz zgodność z referencją 0940 i 1040 |
| 05–06 | P, R, E, A oraz porównanie pól i śladów pomiędzy trybami |
| 07–08 | U, B, E, A oraz demonstracja dwóch przeciwnych ruchów |
| 09–10 | D, P, R, N, B oraz macierz geometrii i błędów periodycznych |
| 11–12 | D, P, N, U, B, E oraz test sieci o znanej symetrii |
| 13–15 | D, P, R, N, U, B, E oraz seria W0–W5 |
| 16–18 | D, P, R, N, U, B oraz regresje znaku fazora i braku rozpoznawalności |
| 19–20 | D, P, R, U, B, N, E, A w zakresie deklarowanego wydania |

### Liczbowe próby odbioru

- **Identyczne wejście.** Dla tego samego zestawu binarnego, kodu, konfiguracji i precyzji oczekiwać tych samych segmentów, zdarzeń i przypisań. Proponowane tolerancje FP64 przy powtórzeniu na tej samej platformie to odpowiednio `10⁻¹⁰` dla Q i `10⁻⁶ h` dla położenia, gdzie h jest lokalnym rozmiarem komórki lub elementu. Zmianę platformy, precyzji lub siatki oceniać osobno według zbieżności, z raportem różnic.
- **Przepływ live.** Zestaw mały obejmuje jeden rdzeń i parę, średni 100, a obciążeniowy co najmniej 1000 rdzeni. Zmieniać gęstość, długość historii i liczbę sąsiadów. Wykonać 30 przełączeń sceny i analizy, sprawdzić uwalnianie zasobów oraz brak rosnącej stale pamięci po rozgrzaniu.
- **Cele wydajności do kalibracji.** Dla referencyjnej płaszczyzny FDM 512 × 512 i do 100 rdzeni przy 5 dostarczonych pełnych próbkach na sekundę czasu ściennego proponuję p95 od przekazania próbki do widocznego znacznika ≤ 250 ms, dodatkowy koszt podglądu ≤ 5% czasu przebiegu bez monitora i brak ciągłego renderowania przy bezczynności. Raportować sprzęt i szybkość źródła. Osobno mierzyć koszt zapisu i opóźnienie nadrabiania. Są to cele, nie osiągnięte wyniki.
- **Częstotliwości.** Raport FeGe ma medianę kroku około 100 ps, czyli nominalną granicę Nyquista około 5 GHz, z niewielkim rozrzutem czasów. To dobry wzorzec transportu. Do analizy 10 GHz proponuję osobny, regularny zapis sond co 10 ps lub gęściej oraz dostatecznie długie okno. Przykładowo 20 ns daje odstęp prążków około 50 MHz. Dopełnianie sygnału zerami nie poprawia fizycznej rozdzielczości widma.
- **Odporność.** Brak metadanych, zbyt krótki szereg, niewłaściwa faza, brak odniesienia, niezgodny profil GPU lub niepełne dane po awarii muszą skutkować przewidywalną diagnostyką. Brakująca obowiązkowa próba pozostaje `NOT VERIFIED`.


### Konkretne kontrole do wykonania podczas wdrożenia

Poniższe polecenia są częścią planu. Nowe testy powstają w odpowiednich zadaniach. Zastosować aktywne reguły checkoutu i jego narzędzia. Dla każdej kontroli zapisać komendę, środowisko, wersję danych, liczbę testów, pominięcia i kod wyjścia.

**D — przykład walidacji noty 1080 po włączeniu dokumentacji.** Powtórzyć pierwsze polecenie dla map 1081–1083 i pozostałych zmienionych not. Zmienna `BASE_SHA` wskazuje pełny SHA bazy integracji.

```bash
python3 -B .agents/skills/scientific-documentation-contract/scripts/validate_scientific_docs.py docs/physics/1080-topological-spin-texture-excitation-spectroscopy.source-map.json --repo-root .
python3 -B -m unittest discover -s .agents/skills/scientific-documentation-contract/scripts -p 'test_*.py'
python3 -B .agents/skills/scientific-documentation-contract/scripts/validate_changed_scientific_docs.py --base "$BASE_SHA" --head HEAD --repo-root .
python3 -B scripts/check_public_doc_examples.py --root public_docs/site
```

**P — zakresy testów analizy.** Użyć środowiska testowego projektu z właściwym pakietem i grupami zależności.

```bash
python3 -B -m pytest -q packages/fullmag-py/tests/test_skyrmion_tracking.py packages/fullmag-py/tests/test_skyrmion_fege_report.py packages/fullmag-py/tests/test_mtj_observables.py
python3 -B -m pytest -q packages/fullmag-py/tests/test_texture_*.py
python3 -B -m pytest -q packages/fullmag-py/tests/test_topological_modes.py packages/fullmag-py/tests/test_nonlinear_spectroscopy.py
```

**R, U i B — środowisko kontrolowane.** Przed przyszłą implementacją sprawdzić rejestr i wolne miejsce, utworzyć jeden worktree zadania, przypisać grupę Compose i własny port. Po sprawdzeniu konfiguracji, wejść, przydziałów, urządzenia oraz mountów użyć właściwego launchera z tego worktree. Zmienna `PORT` oznacza jego ustalony port.

```bash
python3 -B scripts/setup_docker.py --check
just docker-dev-toolchain
just docker-dev "$PWD" "$PORT"
just docker-dev-codegen "$PWD"
just docker-dev-browser-qa "$PWD" "$PORT"
```

- **Rust.** W zarządzanej bramce testowej wykonać zestawy `fullmag-plan --test texture_monitor`, `fullmag-runner --test texture_monitor_stream`, `fullmag-runner --test texture_support` i filtry `fullmag-api` dla `magnetic_textures`, `topological_charge`, `skyrmion_trajectory` oraz `core_tracking`. Sprawdzić generację klienta i testy zgodności typów. Przykładowy dotychczasowy test ochronny to `core_tracking_rejects_forced_gpu_and_skips_fft_on_nonuniform_time_axis`.
- **Frontend.** W usłudze frontendowej lub właściwej bramce CI uruchomić `pnpm --dir apps/control-room` z kolejno wybranymi skryptami `typecheck`, `lint --max-warnings=0`, `check:architecture-hygiene`, `check:api-hygiene` i `test -- magnetic-textures textureResources analyzeModuleRegistry SpatialModeViewerPane PlanarOverlaySurface MtjViewportOverlays`. Zweryfikować, że nowe pliki testowe faktycznie są w wynikach.
- **Przeglądarka.** Rozszerzyć zarządzane QA o scenariusz modułu i obserwację konkretnego biegu. Uwzględnić zakresy `smoke:viewport-3d`, `smoke:viewport-2d`, `smoke:analysis-plots`, `audit:idle-performance`, `audit:compute-performance` i `audit:chart-performance`. Sprawdzić stabilność Inspectora dla Object i Airbox przy zapisie i odświeżaniu. Sam ogólny smoke viewportu nie przechodzi scenariusza dwóch rdzeni. Jeżeli brakuje zgodnej recepty, dodać ją w grupie zadania.
- **Rejestr dowodów.** Statusy odróżniają plan, testy źródłowe, wykonany runtime, przeglądarkę oraz kwalifikację fizyki. Zablokowane funkcje pozostają wyłączone z powodem. Wycofanie nowego modułu powinno pozostawić czytelnymi poprzednie raporty, archiwa i zdolność uruchomienia starych modeli. Nie migrować destrukcyjnie wyników.

### Definicja ukończenia

Dla każdego wydania dołączyć scenariusz od otwarcia modelu do odtworzenia wyniku, plik wejściowy, kontrolę numeryczną i dowody interfejsu. Dla całego modułu wymagane są sprawdzone ścieżki A–F, w tym przynajmniej jedna analiza wielordzeniowa w obu trybach, sieć z defektem, macierz wirów, przejście PBC, kontrolowany eksperyment falowy, klasyfikacja modów oraz odtwarzalny raport. Każda zadeklarowana kombinacja solvera i urządzenia wymaga własnego dowodu. Wdrożenie i integracja przebiegają według procedury repozytorium po odrębnym zleceniu implementacji.

**Pierwszy pokaz dla użytkownika** powinien kończyć zadanie 08. Otwieramy dwa rdzenie, śledzimy je na żywo, wskazujemy jeden z nich, cofamy wykres do poprzedniej klatki, wracamy do podglądu, kończymy bieg i otwieramy wynik z dysku. Kryterium powodzenia jest to, że użytkownik potrafi wskazać, który rdzeń poruszał się w którą stronę, i samodzielnie odtworzyć ten pomiar.

