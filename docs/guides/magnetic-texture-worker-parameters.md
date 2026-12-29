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
| `lattice` | Opcjonalny `frame_id`. Wynik zawiera położenia, sąsiedztwo, lokalne parametry wiązań, oznaczenie brzegu i krawędzie. |
| `collective` | `removal_method` przyjmuje `none`, `drift`, `rigid` lub `affine`. `k_vectors_rad_m` włącza widmo, a `peak` wskazuje `channel`, `k_index` i `frequency_index`. Opcjonalne `delta_m` zawiera dane wektorowe w kolejności śladów i klatek. |
| `waveguide` | `track_id`, `waveguide` i opcjonalne `controls`, `scattering`, `moving_scattering`. Geometria `straight` wymaga `origin_m`, `direction`, `length_m`, `width_m`. `polyline` wymaga `centerline_points_m`, `width_m`. |
| `classify_modes` | `equilibrium`, `x_coords_m`, `y_coords_m`, `modes` z `mode_id`, `frequency_hz`, `real`, `imag`. Opcjonalnie `driven_response` i `rf_diagnostics`. |
| `thiele_fit` | `track_id`, opcjonalne `fit_config` i `allow_resample`. Współczynniki bez niezależnej kalibracji siły mogą pozostać nieidentyfikowalne. |
| `bicoherence_3ms` | `signal` lub `coordinate` równe `x` albo `y`, opcjonalne `drive_signal`, `drive_frequencies_hz`, `mode_m_by_frequency_hz`, `segment_samples`, `overlap_fraction`, `surrogate_trials`. `hilbert` włącza analizę obwiedni. `driven_frc` analizuje krzywą odpowiedzi. `compute_bicoherence: false` pozwala uruchomić te analizy osobno. |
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
magnetyzacją. `rf_diagnostics` mapuje identyfikatory modów na ustawienia
takie jak `alpha`, `q_top`, `antenna_profile` i `weights`.

`driven_frc` wymaga `frequencies_hz`, `power_p` i jawnego
`power_definition`. Bez danych Floqueta stabilność pozostaje niezweryfikowana.
Opcjonalny `floquet_overlay` zawiera `source_orbit_stage_id`,
`source_physics_sha256` i `points` z indeksem, częstotliwością,
maksymalnym tempem wzrostu oraz rozdzielczością jego znaku. Identyfikator
etapu, hash i częstotliwości muszą odpowiadać źródłu. Dane przekazane w
żądaniu zachowują oznaczenie pochodzenia i nie stanowią samodzielnego
certyfikatu wykonania obliczeń Floqueta.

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
