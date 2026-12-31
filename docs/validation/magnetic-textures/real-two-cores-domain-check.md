# Dwie tekstury z zapisanego przebiegu CPU

Analiza korzysta z kopii `two_cores_cpu_live.zarr`. Skrypt otwiera archiwum tylko do odczytu. Nie uruchamia solvera. Wymaga aktywnej implementacji diagnostyk populacji, 3MS i energii rdzenia.

```sh
PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=packages/fullmag-py/src \
  python3 -B scripts/analysis/analyze_real_two_cores.py /ścieżka/do/two_cores_cpu_live.zarr

FULLMAG_TWO_CORES_ZARR=/ścieżka/do/two_cores_cpu_live.zarr \
  PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=packages/fullmag-py/src \
  python3 -B -m pytest -q -p no:cacheprovider scripts/test_analyze_real_two_cores.py
```

Poniższe wartości pochodzą z archiwum CPU z etapem `drive_opposing`. Dwa rdzenie przesunęły się
o około 0,881211 nm w przeciwnych kierunkach. Ładunek lokalny wynosi od -1
do -0,97335. Przy 17 próbkach co 20 ps pomiar MSD jest możliwy, lecz
bramka liczby niezależnych próbek odmawia podania współczynnika dyfuzji.
Symetria ruchu sprawia, że odjęcie dryfu praktycznie nie zmienia MSD.

Dane nie kwalifikują procesu 3MS. Worker wymaga co najmniej 80 próbek dla
segmentu 32 i 50% nakładania. Zapisany jest tylko wektor magnetyzacji oraz
średnie magnetyzacje i energia całej próbki. Brak niezależnych modów,
zweryfikowanej symetrii i zapisanego sygnału wymuszenia. Test przestrzenny
sprawdza zgodność odczytu średniego mz z rzeczywistym polem i odrzucenie
niepełnych danych modów. Nie stanowi potwierdzenia 3MS.

Energia całej próbki nie określa energii w ruchomej aperturze. Archiwum
nie zawiera lokalnej gęstości energii ani gotowego przebiegu energii rdzenia.
Do obliczenia tej korelacji potrzebne są dodatkowe dane z udokumentowanym
zakresem energii, zgodnością materiału, geometrii i zegara.

Archiwum zawiera `m` o wymiarach [17, 3200, 3] i tabelę
`t, mx, my, mz, e_total`. MSD dla opóźnień 20, 40, 60 i 80 ps
wynosi odpowiednio 0,07656, 0,06482, 0,05765 i 0,06169 nm².
Szacowana liczba niezależnych próbek wynosi 4 przy progu 10.
