# Odczyt natywnego Zarr FEM

Odczyt postprocessingu korzysta z pola `fields/m` i pliku `fem_mesh.json` w tym samym katalogu etapu. Obsługuje katalog Zarr oraz archiwum ZIP z tym samym układem. Plik siatki pochodzi z zapisu `autosave_zarr` w solverze. Czytnik wymaga współrzędnych w metrach, liniowych elementów Tet4 i pełnego pola węzłowego o kolejności składowych xyz. Obsługuje zapis składowych blokami i przeplatany.

Wybór etapu i obiektu można wykonać przez `open_texture_source(path, stage_id="drive", object_id="film", plane="xy", slice_coordinate_m=...)`. Gdy siatka zawiera jeden obiekt magnetyczny, jego identyfikator można pominąć. Przy wielu obiektach wymagany jest wybór. Własność elementów pochodzi z zakresów `object_segments` lub z jawnej binarnej maski elementów, gdy istnieje tylko jeden obiekt magnetyczny. Zapis części siatki nie zachowuje pełnego selektora zbioru znaczników. Czytnik odrzuca wieloznaczną własność zamiast odtwarzać ją z położenia węzłów.

Przekrój jest wyznaczany bez przekształcenia do siatki kartezjańskiej. Dla siatki periodycznej trzeba przekazać osie i fizyczne wektory okresu. Brak pliku siatki, niezgodna liczba węzłów, geometria kwadratowa i elementy inne niż Tet4 powodują jawny błąd. Pole o niepełnym zakresie wymaga osobnego mapowania węzłów i nie jest obsługiwane przez ten czytnik.

Test `test_texture_native_fem_source.py` sprawdza katalog i ZIP na siatce z dwoma obiektami, znaki Q, maskę pojedynczego obiektu oraz odmowę przy brakującej geometrii i nieokreślonej periodyczności. Są to dane testowe w formacie solvera. Uruchomienie solvera FEM pozostaje osobną bramką runtime.
