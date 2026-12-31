# Analiza tekstur magnetycznych w zadaniach

Zadania korzystają z jednego źródła danych wskazanego przez `source_path` albo
`inline_payload`. Źródłem może być archiwum pól, zapisany wynik analizy,
raport `fullmag.skyrmion.v1` lub zweryfikowany snapshot aktywnej sesji.
Raport trajektorii nie zawiera pola magnetyzacji, więc nie obsługuje detekcji
pola. Dane wejściowe powinny mieć fizyczne czasy w sekundach. Czas przyjęty
umownie nie służy do obliczania prędkości ani widm.

## Wybór danych

W `support` można wskazać `plane`, `layer_index` albo
`slice_coordinate_m`, `flip_normal` i `roi_bounds_m` z granicami
`u_min_m`, `u_max_m`, `v_min_m`, `v_max_m`. Współrzędna musi
odpowiadać płaszczyźnie siatki. Uśrednianie warstwy, profile głębokości i
nazwane maski wymagają osobnego operatora i są odrzucane. Snapshot jest już
wycięty i musi mieć zgodną geometrię. Zapisany wynik musi odpowiadać żądanej
geometrii. Pole `object_id` wskazuje obiekt źródłowy.

W `parameters` wybiera się `track_id` i, jeśli ślad składa się z kilku
ciągłych odcinków, `segment_id`. Bez wyboru śladu zadanie wymagające
trajektorii działa tylko wtedy, gdy istnieje jeden ślad. Przy analizie sieci
`frame_id` wskazuje klatkę. Opcjonalne `overrides` zawierają
`from_track_id`, `to_track_id`, `from_sequence`, `reason` i
`operator`. Zmiana tworzy pochodny wynik z zachowaną historią decyzji.

## Parametry operacji

| Operacja | Dane w `parameters` |
|---|---|
| `detect`, `track` | Opcjonalna konfiguracja detektora w `config`. Detekcja obejmuje pierwszą klatkę, śledzenie cały dostępny przebieg. |
| `lattice` | Opcjonalny `frame_id`. `k_vectors_rad_m` podaje jawne pary `[kx, ky]` w rad/m i włącza obliczenie `S_R(k)`. Wynik zawiera położenia, sąsiedztwo, lokalne parametry wiązań, oznaczenia brzegu, poligony Voronoia i `g(r)`, jeśli są dostępne. |
| `collective` | `removal_method` przyjmuje `none`, `drift`, `rigid` lub `affine`. `k_vectors_rad_m` włącza widmo, a `peak` wskazuje `channel`, `k_index` i `frequency_index`. Opcjonalne `delta_m` zawiera dane wektorowe w kolejności śladów i klatek. |
| `waveguide` | `track_id`, `waveguide` i opcjonalne `controls`, `scattering`, `moving_scattering`. Geometria `straight` wymaga `origin_m`, `direction`, `length_m`, `width_m`. `polyline` wymaga `centerline_points_m`, `width_m`. |
| `classify_modes` | `equilibrium`, `x_coords_m`, `y_coords_m`, `modes` z `mode_id`, `frequency_hz`, `source_kind`, `real`, `imag`. Opcjonalnie `driven_response` i `rf_diagnostics`. |
| `thiele_fit` | `track_id`, opcjonalne `fit_config` i `allow_resample`. Współczynniki bez niezależnej kalibracji siły mogą pozostać nieidentyfikowalne. |
| `bicoherence_3ms` | `signal` lub `coordinate` równe `x` albo `y`, opcjonalne `drive_signal`, `drive_frequencies_hz`, `mode_m_by_frequency_hz`, `axisymmetric_symmetry_verified`, `segment_samples`, `overlap_fraction`, `surrogate_trials`. `hilbert` włącza analizę obwiedni. `driven_frc` analizuje krzywą odpowiedzi. `compute_bicoherence: false` pozwala uruchomić te analizy osobno. |
| `export_pptx` | Wskazuje istniejący wynik analizy i ścieżkę raportu. Sekcje wybiera `include_sections`. |

Dla fali prowadzonej `scattering` zawiera zmierzone
`left_planes_m`, `right_planes_m`, `left_branch_signals`,
`right_branch_signals`, `times_s` i opis `branches`. Referencję pustego
falowodu można przekazać w `empty_reference` w tym samym formacie.
Normalizacja mocy wymaga kalibracji strumienia i jawnego potwierdzenia
kompletności zebranych kanałów. Dane `controls` mapują nazwy biegów
`W0`–`W5` i `W1_trap` na pomiary z własną osią `times_s`.
Różnica trajektorii nie wystarcza do przypisania siły magnonowej.
`moving_scattering` przyjmuje sygnały, położenie i promień rdzenia,
położenia sond oraz długość okna w jednostkach SI.

Widmo odpowiedzi kołowej można wyznaczyć z `driven_response` zawierającego
`frequencies_hz` i `susceptibility_tensor` z tablicami `real` oraz
`imag`. Alternatywnie należy podać parę `drive_x`, `drive_y` ze
wspólną siatką częstotliwości, polem wzbudzającym i zespoloną średnią
magnetyzacją. Każda składowa pary musi mieć tę samą
równowagę, wskazaną przez zgodne `equilibrium_id`,
`equilibrium_sha256` lub identyczne `equilibrium_m0`, oraz zgodną
konwencję fazy i normalizację. `rf_diagnostics` mapuje identyfikatory modów na ustawienia
takie jak `alpha`, `q_top`, `antenna_profile` i `weights`.

`driven_frc` wymaga `frequencies_hz`, `power_p` i jawnego
`power_definition`. Bez danych Floqueta stabilność pozostaje niezweryfikowana.
Dla obliczonej stabilności przekaż `floquet_artifact` z manifestem
i widmami `spectra` oraz `orbit_identity` z polem
`source_orbit_manifest_sha256` i listą `points`. Każdy punkt zawiera
`point_index`, `frequency_hz`, `point_certificate_sha256` oraz
`phase_samples_sha256`. Analiza wymaga zgodności etapu, fizyki, okresu,
próbek fazowych i certyfikatów z widmami. Dla tej odpowiedzi obsługiwany
jest sektor Q = 0. Identyfikację orbity deklaruje operator. Worker sprawdza
zgodność dostarczonych artefaktów i zaznacza pochodzenie w wyniku. Sama
lista `floquet_overlay.points` bez widma jest odrzucana.

Dopuszczalne wartości `source_kind` to `modal_eigen`,
`driven_response`, `spatial_fft` i `phase_reconstruction`. Każdy mod
wymaga jawnego rodzaju źródła. Pary przeciwbieżne są tworzone w obrębie
tego samego rodzaju.

### Który sygnał trafia do bikoherencji

W Analyze Studio wybierz Nonlinear i źródło w polu **Signal for bicoherence**.
Domyślnie analizowana jest współrzędna x wybranego rdzenia w metrach.
Możesz wskazać y, magnetyzację w jednej komórce, ważoną sumę magnetyzacji
albo zestaw hipotez przestrzennych. Opis wykresu wynika z odpowiedzi
serwera. Zmiana formularza nie zmienia opisu wcześniejszego pomiaru.

Przykład dla W4, siatki 200 × 40 × 1 i etapu `propagate` wykorzystuje
składową x w stałej komórce o środku (−2, 2) nm. Wybierz **Magnetization
at one cell**, ustaw x na 99, y na 20 i wybierz m_x. Dla tej samej
obserwacji w API wyślij w `parameters` operacji `bicoherence_3ms` poniższe
pola i dodaj `track_id` z analizy tego biegu.

```json
{
  "recorded_readout": {
    "cell_indices_yx": [[20, 99]],
    "readout_weights": [[1, 0, 0]]
  },
  "segment_samples": 128,
  "overlap_fraction": 0.5
}
```

Kolejność indeksów w JSON to y, x. Indeksy zaczynają się od zera.
Wpisz 1–256 różnych aktywnych komórek, każdej przypisz trzy skończone
wagi x, y, z. Dla każdej chwili serwer sumuje iloczyny skalarne wektorów
magnetyzacji i wag. Sygnał w układzie laboratorium obejmuje również
zmianę położenia tekstury. Napęd pochodzi z `H_drive` na tym samym zegarze
co `m`. Brak zapisu pola napędu nie oznacza zerowego wymuszenia.

W trybie **Magnetization with spatial hypotheses** podaj w polu JSON wnętrze
obiektu `recorded_3ms`. Wskaż 4–256 komórek, odpowiadające im wagi, indeks
`equilibrium_frame_index`, znak `helicity` równy −1 lub 1 i listę `modes`.
Każda hipoteza ma dodatnią `frequency_hz`, całkowite `m` od −8 do 8 oraz
tablice `real` i `imag` z trzema składowymi na komórkę. Wymagania symetrii
tego trybu wykluczają prostokątny falowód W4.

Obie opcje odczytu pola są rozłączne i nie przyjmują zewnętrznych szeregów
ani deklaracji symetrii. Serwer odróżnia pomiary w `signal_kind`.
`conditional_criteria_satisfied` opisuje wynik testów warunkowych.
Wynik zadania pozostawia `confirmed_3ms` wyłączone. Zgodność faz,
surogatów, profili i napędu wymaga nadal niezależnego sprawdzenia
symetrii układu i mechanizmu sprzężenia.

### Dodatkowe dane do testów warunkowych

Opcjonalne `mode_evidence` zawiera `source_id`, `mesh_id`, `symmetry`
równe `axisymmetric` lub `periodic`, rzeczywiste `spatial_signal` o wymiarach
[T,N,3], `readout_weights` [N,3] i listę `modes`. Odczyt ważony musi
odtwarzać analizowany sygnał skalarny z tolerancją względną 10⁻⁶.
Pole ma limit 1 000 000 wartości. Opcjonalne dodatnie `spatial_weights` [N]
określają kwadraturę. Bez nich stosowane są równe wagi. Każdy mod zawiera
`frequency_hz`, `real` i `imag` [N,3] na tej samej siatce. Jeden prążek
może odpowiadać jednemu modowi. Wymagany udział projekcji każdego z trzech
modów wynosi 0,90.

Dla `axisymmetric` każdy mod wymaga całkowitego `m`. Dane
`azimuth_rad` [N], `angular_projection_real` i
`angular_projection_imag` [N,3] definiują kąty i lokalną składową
kształtu. Opcjonalne `angular_ring_ids` [N] grupuje próbki w pierścienie.
Każdy pierścień musi pokrywać pełen kąt z odpowiednią gęstością.
Dodatkowo ustaw `axisymmetric_symmetry_verified` na `true` po niezależnym
sprawdzeniu symetrii układu. Dla `periodic` każdy mod wymaga
`k_rad_m` w wymiarze bazy, a obiekt `mode_evidence` wymaga kwadratowej
`reciprocal_basis_rad_m` z wektorami bazowymi w wierszach oraz dodatniej
`k_tolerance_rad_m`. Wektory Blocha muszą pochodzić z rozwiązania modalnego.
Dla potwierdzenia podaj `positions_m` dla każdego punktu profilu,
`translation_pairs` jako pary indeksów początku i końca translacji
oraz `bloch_relative_tolerance` w przedziale (0, 0,1]. Pary muszą
odtwarzać wszystkie okresy pierwotne. Dopiero po sprawdzeniu symetrii
badanego obszaru ustaw `periodic_symmetry_verified` na `true`.
Sprawdzana jest faza translacji kształtów modów i pól. Bez tego dowodu
zgodność sumy wektorów falowych wystarcza do wskazania kandydata.

`drive_evidence` zawiera `source_id` oraz `kind` równe `measured` albo
`verified_off`. Przekaż również `drive_signal` na tych samych czasach.
Pomiar napędu musi być zmienny. Kontrola wyłączonego napędu wymaga
zarejestrowanego sygnału zerowego i pustej listy częstotliwości napędu.
Wynik zapisuje pochodzenie, udziały projekcji i wynik kontroli symetrii
kątowej. Dane przestrzenne wymagają oryginalnej równomiernej osi czasu.

## Pomiary w falowodzie z zapisanych pól

Źródło i referencję wybiera się w żądaniu API przez `source` i
`reference_source`. Serwer rozwiązuje je do zweryfikowanych ścieżek
`source_path` i `reference_path` przekazywanych workerowi. Nie podawaj
ścieżek do plików w `parameters`. Poniższe wartości opisują przykładową
geometrię. Zastąp ścieżki, współrzędne i indeksy danymi swojego biegu.

```json
{
  "operation": "waveguide",
  "source": {"kind": "artifact_path", "path": "/results/W4.zarr", "stage_id": "propagate"},
  "reference_source": {"kind": "artifact_path", "path": "/results/W2.zarr", "stage_id": "propagate"},
  "support": {"plane": "xy", "slice_mode": "layer_index", "layer_index": 0},
  "parameters": {
    "waveguide": {
      "kind": "straight",
      "origin_m": [0, 4e-8],
      "direction": [1, 0],
      "length_m": 2.4e-7,
      "width_m": 6.8e-8
    },
    "protocol": {"source_case": "W4", "reference_case": "W2"},
    "waveguide_probes": {
      "left_s_m": [2e-8, 3.5e-8, 5e-8],
      "right_s_m": [1.9e-7, 2.05e-7, 2.2e-7],
      "transverse_samples": 30,
      "equilibrium_frame_index": 0,
      "reference_equilibrium_frame_index": 0,
      "component": "x",
      "full_grid_is_waveguide": true
    }
  }
}
```

`track_id` i `reference_track_id` wybierają odpowiednie ślady, jeśli jest ich
więcej. `segment_id` i `reference_segment_id` wybierają ciągłe odcinki.
`full_grid_is_waveguide` potwierdza, że cała siatka jest falowodem. Gdy
przekroje leżą w wybranym obiekcie, można zamiast tego ustawić
`sections_in_selected_object`. Próbkowanie wymaga płaszczyzny FDM `xy`
bez odwróconej normalnej, jawnego początku i rozmiaru komórek oraz fizycznych
czasów. Klatki równowagi trzeba wskazać osobno dla obu źródeł. Profil
poprzeczny jest domyślnie analityczny. Można przekazać `mode_profiles`
i `branch_ids` z własnej kalibracji.

Dla `W4/W2` i `W5/W2` można dodać w `parameters` dwa źródła
kontrolne. Serwer rozwiązuje je tak samo jak źródło główne.

```json
{
  "incident_sources": {
    "W1": {"kind": "artifact_path", "path": "/results/W1.zarr", "stage_id": "propagate"},
    "W0": {"kind": "artifact_path", "path": "/results/W0.zarr", "stage_id": "propagate"}
  },
  "protocol": {"source_case": "W4", "reference_case": "W2", "incident_drive_direction": 1},
  "waveguide_probes": {
    "equilibrium_frame_index": 0,
    "reference_equilibrium_frame_index": 0,
    "incident_equilibrium_frame_index": 0,
    "incident_baseline_equilibrium_frame_index": 0
  }
}
```

To fragment żądania. Uzupełnij go o geometrię i położenia sond z
poprzedniego przykładu. Dla `W5` wybierz osobny `W1` z pobudzeniem
od prawej i ustaw `incident_drive_direction: -1`. Zmierzona
`group_velocity_m_s` musi mieć znak zgodny z kierunkiem od sondy do
rdzenia. Bez pomiaru prędkości grupowej czas dotarcia pozostaje
nieokreślony. Sygnał w porcie może zawierać odbicia, więc sam pomiar
nie rozdziela składowych padającej i odbitej.

Dla rozpraszania wybierz `W3` jako źródło i `W1` jako referencję, a następnie
dodaj `reference_has_matching_pinning_trap: true` w `protocol` tylko wtedy,
gdy oba biegi rzeczywiście mają takie samo pułapkowanie. Siatki i czasy
muszą się zgadzać. `scattering_from_probes` zawiera `branches` z
identyfikatorami i skalibrowanymi `k_plus_flux_rad_m` oraz
`k_minus_flux_rad_m`, a także `target_frequencies_hz`. Podaj
`flux_normalized`, `is_steady_state` i `all_propagating_channels_collected`
wyłącznie po sprawdzeniu odpowiednich warunków. Bez kalibracji strumienia
bilans absorpcji pozostaje nieokreślony.

Dla zakrzywionego toru można wskazać `kind: "polyline"`, `width_m` i
`centerline_points_m`, na przykład `[[0,4e-8],[1.2e-7,4e-8],[2.4e-7,4.2e-8]]`.
Położenia sond mierzy się wzdłuż polilinii od pierwszego punktu. Sonda
w wierzchołku nie ma jednoznacznej normalnej. Rozpraszanie wymaga dyspersji
dla tej geometrii oraz jawnego `dispersion_geometry: "this_waveguide"`
w `scattering_from_probes`. Nie używaj kalibracji prostej dla toru
zakrzywionego. Różnica ruchu `W4/W2` sama nie wyznacza siły magnonowej.

## Mapa czasowo-przestrzenna i lokalne widma

W Analyze Studio wybierz zapis magnetyzacji, obiekt, etap oraz przekrój.
W domenie falowodu podaj geometrię osi i uruchom analizę ruchu. Jeśli
istnieje kilka torów, wybierz interesujący Cię odcinek. W sekcji
**Space–time map and local spectra** podaj zakres odległości od początku
osi w nm, liczbę próbek podłużnych i poprzecznych, składową magnetyzacji
oraz zakres klatek. Po obliczeniu użyj **Load measured map and spectra**.
Kursor czasu łączy mapę z trajektorią. Przy włączonym **Follow core position**
lokalne widmo czasowe pochodzi z próby najbliższej położeniu rdzenia.

Dla eksperymentu W4 przy 62,5 GHz można przekazać następujące
`parameters` operacji `waveguide`. Odległości w API są w metrach.
Jeśli wybór jest niejednoznaczny, dodaj `track_id` oraz `segment_id` z
wyniku śledzenia tego samego pola.

```json
{
  "waveguide": {
    "kind": "straight",
    "origin_m": [-4e-7, 0],
    "direction": [1, 0],
    "length_m": 8e-7,
    "width_m": 1.6e-7
  },
  "waveguide_map": {
    "s_range_m": [1.5e-7, 6.5e-7],
    "s_samples": 64,
    "transverse_samples": 8,
    "component": "x",
    "equilibrium_frame_index": 0,
    "start_index": 0,
    "sample_count": 801,
    "window_samples": 128,
    "hop_samples": 64
  }
}
```

Wynik zawiera siedem bloków FMTB. Trzy osie opisują czas w sekundach,
odległość w metrach i częstotliwość w Hz. Mapa i jej maska mają wymiary
`[czas, pozycja]`. Widma i maska widm używają kolejności
`[okno, pozycja, częstotliwość]`. Próbka poza materiałem albo nieuwzględnione
okno nie mogą zastępować sygnału zerem. Odczyt wymaga zgodności rozmiaru,
kształtu i SHA-256. Limit wynosi 8 MiB na blok i 16 MiB łącznie. Przy
przekroczeniu limitu zmniejsz zakres czasu, liczbę przekrojów lub liczbę okien.
Mapa opisuje zmiany wybranej składowej względem próbki odniesienia.
Do rozdzielenia fal padających i odbitych potrzebne są odrębne pomiary sond.

### Profil zespolony z zapisanego pola

W operacji `classify_modes` pole `parameters.recorded_modes` może wskazywać
`{"frequencies_hz":[7.5e9],"equilibrium_frame_index":0}`. W tym samym
`parameters` przekaż identyfikatory toru, segmentu i klatki
(`track_id`, `segment_id`, `frame_id`) odpowiadające wybranemu środkowi.
Wybór częstości musi odpowiadać próbkowaniu i długości pomiaru.
Ta ścieżka dopasowuje od jednej do ośmiu częstości na płaszczyźnie FDM
`xy` z rzeczywistą maską. Odczytaj udział wyjaśnionej zmienności oraz
jakość klasyfikacji. Wybór klatki zerowej nie dowodzi równowagi.
Profil dopasowany do wymuszenia może zawierać kilka modów własnych.

Skrypt `scripts/analysis/verify_magnetic_waveguide_modes.py` sprawdza
dla tego przykładu tor, bloki mapy, maski i widma. Osobno dopasowuje
fazory metodą QR do oryginalnego zapisu dla obu konwencji znaku i porównuje
je z wynikiem zadań API. Wymaga pełnego katalogu W4 wraz z modelem i
potwierdzeniem zakończenia symulacji w sąsiednim katalogu `activations`.
W [pomiarze W4](../validation/magnetic-textures/real-mode-inputs.md) z całego
pola składowa 7,5 GHz wyjaśniała 72,23% zmienności. Dla 62,5 GHz udział
wyniósł tylko 0,286%. Ta częstość opisuje wymuszenie i pozostaje użyteczna
w analizie fal w sondach. Nie wystarczyła do klasyfikacji całego pola.

## Krótki eksperyment FDM

Generator przygotowuje siedem niezależnych skryptów i żądania porównania. Korzysta
z modelu `examples/magnetic_textures/waveguide_controls.py`. Skraca długość
falowodu do 800 nm, ogranicza relaksację do 2000 kroków i zapisuje próbki co
2 ps przez 0,4 ns. Porównaj W1 z W0 dla pustego toru, a W3 z W1_trap dla tej samej pułapki.
Dla W4 i W5 odejmij ruch bez fali z W2. W5 pobudza falę od prawej strony.
Oś położenia zachowuje kierunek, zmienia się sonda wejściowa.

```bash
python3 -B scripts/analysis/prepare_magnetic_waveguide_smoke.py \
  --output-dir <zapisywalny-katalog-skryptów> \
  --results-dir <absolutny-katalog-wyników-widoczny-dla-API>
```

Wskaż katalogi dostępne w wybranej grupie. Katalog wyników musi być dostępny
dla zapisu solvera i odczytu API. Generator nie uruchamia symulacji i nie
nadpisuje istniejących plików. W Control Room uruchom kolejno siedem skryptów,
obserwując ślady w viewporcie. Po zakończeniu rozwiąż rzeczywiste ścieżki
wyników i przygotuj żądania.

```bash
python3 -B scripts/analysis/prepare_magnetic_waveguide_smoke.py \
  --output-dir <zapisywalny-katalog-skryptów> \
  --results-dir <absolutny-katalog-wyników-widoczny-dla-API> \
  --local-results-dir <ten-sam-katalog-widoczny-z-WSL> \
  --resolve-results
```

Dodaj `--with-incident-controls` do `--resolve-results`, aby uwzględnić
pomiary W1/W0 dla W4/W5. Wymaga to również wariantu `w1_reverse`, który
można wygenerować osobno przez `--only w1_reverse`.

Plik `analysis-requests.resolved.json` zawiera cztery osobne żądania do
`POST /v2/analysis/textures/jobs`. Sprawdź kompletność śladów i wybór klatki
równowagi. Krótki eksperyment sprawdza przepływ danych. Nie potwierdza
zbieżności relaksacji, stanu ustalonego ani wartości siły. Rozpraszanie wymaga
osobnej kalibracji dyspersji i strumienia. Żądania nie zawierają wymyślonych
wartości tych parametrów.

## Interpretacja wyniku

Brakujące pomiary pozostają nieokreślone. Rekordy bez czasu lub położenia
trafiają do wykazu luk. Wyniki niepełne zawierają stan kompletności i znane
liczby klatek. Macierze widmowe są dostępne w blokach danych wraz z kształtem
i jednostkami. Wysoka bikoherencja bez sprawdzonej reguły momentu pędu lub
przy bezpośrednim wzbudzeniu modów potomnych nie potwierdza rozpadu 3MS.

## Ograniczenia analizy sieci

Analiza obejmuje jedną klatkę i maksymalnie 2000 rdzeni. Odpowiedź zachowuje
metadane śladów źródła, do 10 000 śladów, i pomija próbki trajektorii oraz
zdarzenia. Do analizy ruchu należy uruchomić operację `track`. Obecne wyznaczanie
korelacji radialnej używa tablic par punktów, których rozmiar rośnie jak
`N²`. Żądanie większej liczby rdzeni jest odrzucane przed obliczeniami.
Siatka `k_vectors_rad_m` może zawierać od 1 do 1024 wektorów, a iloczyn
liczby rdzeni i wektorów nie może przekraczać 2 000 000. Wartość `S_R(k)`
dotyczy wyłącznie podanych wektorów. Bez siatki k wynik nie zawiera widma
ani wykrytych pików Bragga.

Tablice lokalnego uporządkowania, krawędzi, poligonów, korelacji i
struktury są przekazywane w blokach FMTB. Położenia i liczby sąsiadów
pozostają w ograniczonym podsumowaniu używanym również przez eksport PPTX.
Na brzegu próbki część komórek Voronoia nie ma skończonego poligonu.
Krawędzie do okresowych obrazów pozostają w wyniku z przesunięciem obrazu,
lecz widok nie rysuje ich pomiędzy położeniami w komórce podstawowej.
Brakujące pomiary pozostają lukami.

Dla układu współliniowego analiza nie podaje dwuwymiarowego uporządkowania
wiązaniowego ani radialnej korelacji obszarowej. Dla sieci kwadratowej
odniesieniem liczby koordynacyjnej jest 4, a dla heksagonalnej 6.

Model normalizacji `g(r)` jest zapisany w `lattice_pair_normalization`.
Dla pełnej okresowości jest to komórka okresowa. Dla otwartego obszaru
używany jest jawny prostokąt ROI lub prostokąt siatki FDM. Gdy geometria
obszaru jest nieznana, prostokąt jest szacowany z położeń rdzeni i wynik
pozostaje przybliżony. Maski aktywnych komórek nie są uwzględniane w polu
powierzchni prostokąta ani komórki okresowej. Widok pokazuje to ograniczenie.

Dla ukośnego paska z okresowością w jednej osi widok nie pokazuje `g(r)`,
ponieważ obecna korekta brzegowa zakłada pasek równoległy do osi. Przycięte
ROI z okresowością oraz brak wymaganych wektorów komórki powodują jawny
błąd analizy sieci. Koszyki bez dostępnej powierzchni pozostają lukami.

## Ruch populacji i fazy rdzeni

Operacja `collective` przyjmuje opcjonalne `msd_analysis` oraz
`orbit_phases`. Oba wymagają rzeczywistej osi czasu i jednoznacznych,
ciągłych odcinków śladów. Dla MSD odstępy czasu muszą być równomierne.
Brakujące ślady nie są uzupełniane interpolacją.

```json
{
  "msd_analysis": {
    "dimension": 2,
    "removal_method": "drift",
    "max_lag_fraction": 0.25,
    "gate": {
      "min_independent_samples": 10,
      "min_exponent": 0.8,
      "max_exponent": 1.2,
      "min_r_squared": 0.94,
      "max_relative_uncertainty": 0.5,
      "min_displacement_floor_m2": 1e-26
    }
  },
  "orbit_phases": {
    "disk_centers_m": {"track-a": [1e-8, 2e-8], "track-b": [3e-8, 2e-8]},
    "polarities": {"track-a": 1, "track-b": -1}
  }
}
```

Wymiary 1 i 2 oznaczają odpowiednio składową u albo obie składowe
płaszczyzny. Metoda usuwania ruchu przyjmuje `none`, `drift`,
`rigid` lub `affine`. Dwie ostatnie wymagają pełnych śladów i
odpowiednio rozróżnialnej lub niekollinearnej geometrii. Współczynnik
dyfuzji jest podawany tylko po przejściu bramki nachylenia, dopasowania,
niepewności i liczby okien. Liczba niezależnych próbek jest szacunkiem
z niepokrywających się okien i wspólnych śladów. Korelacje między rdzeniami
mogą zmniejszać rzeczywistą liczbę niezależnych obserwacji.

Środki dysków są współrzędnymi `unwrapped_uv` w metrach. Fazy wymagają
wirów lub antywirów oraz zsynchronizowanych śladów. Polaryzacja może pochodzić
ze źródła albo z jawnej mapy operatora. Mapa musi zgadzać się z dostępnymi
pomiarami. Wynik rozróżnia `measured` i `operator_declared`. Faza w samym
środku jest nieokreślona i powoduje odmowę obliczenia.

`summary.msd_analysis` zawiera wyniki kwalifikacji, współczynniki w m²/s
lub `null`, przyczyny odmowy i identyfikatory bloków `msd_lag_times`,
`msd_lab`, `msd_comoving`. `summary.orbit_phases` wskazuje bloki czasu,
faz laboratoryjnych i wyrównanych, koherencji oraz opcjonalnych różnic faz
par rdzeni. Macierze faz mają kształt [czas, ślad] w kolejności `track_ids`.
Blok różnic zawiera indeksy dwóch śladów i różnicę w radianach. Liczby
w blokach są przesyłane przez płaszczyznę danych FMTB.

## Gałęzie modów

Operacja `classify_modes` przyjmuje `branch_tracking`. Wystarczy ona do
śledzenia gałęzi bez klasyfikacji cylindrycznej.

```json
{"branch_tracking": {"group": "mode_sweep", "use_reference": true, "min_subspace_exchange": 0.45}}
```

`use_reference` wybiera autoryzowane `reference_source` zamiast źródła
głównego. Nie wolno podawać ścieżek w parametrach. Źródło musi być archiwum
Zarr lub HDF5 zawierającym grupę o pojedynczej nazwie. Każdy krok ma
niezależny identyfikator źródła i hash fizyki. Grupa `fullmag.mode_sweep.v1`
wymaga atrybutów `schema`, `source_kind=modal_eigen`, `mesh_id`,
`parameter_name`, `parameter_units`, `phasor_convention`, `source_ids`
i `physics_sha256`. Konwencja fazy musi odpowiadać żądaniu. Identyczność
siatki, kolejności węzłów i wag musi być potwierdzona przez producenta
archiwum. Nie można łączyć modów różnych siatek na podstawie samej liczby
węzłów.

Wymagane tablice to `parameter_values` [S], `frequencies_hz` [S,M],
`raw_indices` [S,M], `weights` [N] oraz `mode_vectors_ri`
[S,M,N,3,2], gdzie ostatnia oś zawiera część rzeczywistą i urojoną.
Parametr musi zmieniać się ściśle monotonicznie. Obsługiwane są 3–64 kroki,
2–16 modów i do 2 000 000 wartości składowych wektorów. Wagi są
nieujemne i nie wszystkie zerowe. Próg wymiany podprzestrzeni należy do
(0,1]. Wynik `summary.branch_tracking` zawiera zdarzenia antyprzecięć,
identyfikatory i pochodzenie. Bloki `branch_parameters`,
`branch_frequencies`, `branch_overlaps`, `branch_raw_indices`
mają odpowiednio kształty [S], [B,S], [B,S], [B,S].

## Energia rdzenia i polaryzacja

Operacja `bicoherence_3ms` może obliczyć korelację niezależnie od widma.
Wybierz `track_id` oraz w razie potrzeby `segment_id`.

```json
{
  "track_id": "track-a",
  "compute_bicoherence": false,
  "core_energy_polarity": {"group": "core_energy", "use_reference": true}
}
```

Źródło główne lub autoryzowane źródło odniesienia musi zawierać grupę
`fullmag.core_energy.v1`. Atrybuty obejmują `schema`, `energy_scope=core_aperture`,
`coordinate_frame=unwrapped_uv`, `track_id`, `object_id`,
`source_id`, `physics_sha256`, `aperture_radius_m`, `energy_components`
oraz `nonlocal_energy_partition` o wartości `excluded`, `half_pair` lub
`field_energy_density`. Wymagany jest zgodny `trajectory_source_id` lub
`trajectory_physics_sha256`. Tablice `times_s` [T] i `centers_m` [T,2]
muszą odpowiadać wybranemu śladowi. Polaryzacja pochodzi ze śladu. Energia
całej próbki oraz norma modu własnego nie są energią rdzenia.

Domyślna reprezentacja `integrated` wymaga `core_local_energy_j` [T].
Reprezentacja `energy_representation=density` integruje
`energy_density_j_per_m3` [T,Ny,Nx] lub [T,Nz,Ny,Nx] publiczną funkcją
`compute_core_local_energy`. Wymaga zgodnego hasha fizyki materiału,
`density_units=J/m^3`, `x_coords_m` i `y_coords_m` [Ny,Nx],
`active_mask` [Ny,Nx] lub [Nz,Ny,Nx] oraz `cell_volume_m3`.
Dla danych 3D wymagane jest również `cell_size_w_m`. Obsługiwana jest
pełna, nieokresowa siatka XY FDM z jawną maską. Siatka, maska wybranego
obiektu, objętość komórki i granice apertury są sprawdzane. Wariant ten
odrzuca przycięte ROI, okresowość i FEM. Dane gęstości muszą pochodzić
z obliczenia energii przy zgodnych parametrach materiałowych. Samo pole
magnetyzacji nie wystarcza do wyznaczenia wszystkich składników energii.

Opcjonalne `has_core_counts=true` wymaga tablicy `core_counts` [T].
Trzy rdzenie w oknie są jedynie kandydatem na układ wir–antywir–wir.
Odstęp czasu większy niż 5 ps ogranicza rozdzielczość takiej obserwacji.
Wynik `summary.core_energy_polarity` wskazuje zdarzenia, promień, składniki
i konwencję składników nielokalnych. Bloki czasu, energii, polaryzacji
oraz opcjonalnego ładunku i liczby rdzeni mają jednostki s, J, 1, 1 i 1.
