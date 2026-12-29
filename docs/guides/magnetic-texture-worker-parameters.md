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

## Interpretacja wyniku

Brakujące pomiary pozostają nieokreślone. Rekordy bez czasu lub położenia
trafiają do wykazu luk. Wyniki niepełne zawierają stan kompletności i znane
liczby klatek. Macierze widmowe są dostępne w blokach danych wraz z kształtem
i jednostkami. Wysoka bikoherencja bez sprawdzonej reguły momentu pędu lub
przy bezpośrednim wzbudzeniu modów potomnych nie potwierdza rozpadu 3MS.
