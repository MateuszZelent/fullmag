# Kwalifikacja numeryczna i wydajność analizy tekstur

Pomiary z 29 grudnia 2026 obejmują postprocesor Pythona i analizę pojedynczej klatki live. Porównanie W1/W0 korzysta z rzeczywistych pól FDM GPU. Dalsze testy na siatkach i test podglądu wykorzystują deterministyczne pola syntetyczne. Czasy te nie obejmują drogi do znacznika w przeglądarce.

## Ponowne użycie siatki w analizie falowodu

Dla zapisanych przebiegów W1 i W0 FDM GPU przy 62,5 GHz zmierzyłem
czas funkcji `execute_texture_analysis_job` na CPU. Każdy przebieg miał
801 klatek w odstępie 1 ps. Odczyt i analiza używały jednego wątku BLAS
i jednego wątku OpenMP. W tym samym procesie wykonałem tę samą operację
z zachowaniem ostatniej triangulacji, a następnie z jej budową w każdej
klatce. Porównanie całego wyniku używało
`sha256(json.dumps(result, sort_keys=True, allow_nan=False).encode())`.

| Wariant | Czas [s] | Zgodność całego wyniku |
|---|---:|---|
| Triangulacja zachowana w bieżącym trackerze | 27,27 | identyczny SHA-256 |
| Nowa triangulacja dla każdej klatki | 146,37 | identyczny SHA-256 |

Oba wyniki miały skrót
`833893f72c95205cbe5f1756db9bfc774f2a26c798752d7c687d39c0f82c0163`.
Skrót obejmuje również identyfikatory źródeł. Przy innym położeniu
archiwum należy porównywać obie metody między sobą w tym samym środowisku.
Pojedyncza para pomiarów obejmuje odczyt plików i obliczenia bez HTTP.
Na jej podstawie nie można przewidzieć opóźnienia znacznika na ekranie.

Tracker zachowuje jedną triangulację FDM. Dla każdej klatki sprawdza
bieżącą maskę i metadane przekroju, w tym kierunki osi, początek siatki
i warunki periodyczne. Test `test_tracker_reuses_only_equivalent_fdm_geometry`
porównuje podsumowania i detekcje z niezależnym wywołaniem detektora
i sprawdza zmianę maski w miejscu przy niezmienionym identyfikatorze klatki.

## Odtworzenie testów syntetycznych

Z katalogu głównego repozytorium należy uruchomić

```bash
env OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 PYTHONDONTWRITEBYTECODE=1 \
  python3 -B scripts/analysis/qualify_magnetic_textures.py \
  --grid-repeats 3 --preview-repeats 30 > /tmp/magnetic-textures-qualification.json
```

Skrypt uruchamia każdy przypadek w osobnym procesie. Pełny pomiar 1000 rdzeni trwa kilkadziesiąt sekund i wymaga znacznej pamięci. Wynik JSON zawiera czasy prób, p95 oraz szczytowe RSS procesu. Pomiar ograniczony do 2 GiB ustawia linuksowy limit przestrzeni adresowej `RLIMIT_AS`. Czas pełnej detekcji obejmuje wywołanie `detect_textures` na przygotowanej klatce. Pomiar podglądu obejmuje detekcję i połączenie z poprzednim stanem. Pomiar live obejmuje `process_live_frame` z gotowego słownika snapshotu i checkpointu, wraz z budową wyniku. Nie obejmuje dekodowania JSON, IPC, solvera ani renderowania.

Środowisko pomiaru to Linux WSL2 x86_64, Python 3.10.12 i NumPy 2.2.6. Jednostką RSS jest KiB według `getrusage` na Linuksie. Wyniki czasowe zależą od obciążenia hosta. P95 dla trzech pełnych prób ma wyłącznie charakter orientacyjny.

## Zbieżność i znaki

Profil syntetyczny ma promień konturu `m_n = 0` równy 15 nm. Środek leży poza węzłami siatki. Błąd środka jest odległością od zadanego środka.

| Krok siatki [nm] | Q | Błąd środka [nm] | Promień [nm] |
|---:|---:|---:|---:|
| 4 | −1 | 2,419e−4 | 14,91428 |
| 2 | −1 | 1,732e−5 | 14,97817 |
| 1 | −1 | 5,770e−6 | 14,99450 |
| 0,5 | −1 | 7,227e−7 | 14,99861 |

Odwrócenie magnetyzacji zmieniło znak ładunku skyrmionu z −1 na +1. Dla czterech kombinacji zwinięcia `w = ±1` i polaryzacji `p = ±1` wykryto właściwe znaki obu wielkości. Wartość bezwzględna całkowitego Q wynosiła około 0,5, a lokalnego Q około 0,49949. Dwa przesuwające się rdzenie zachowały osobne ślady. Oczekiwane prędkości wynosiły (20, 10) i (−20, −10) m/s. Największy błąd składowej wyniósł 0,001654 m/s.

## Skalowanie

Każdy wiersz obejmuje jedną próbę pełnej detekcji na polu o podobnej gęstości. Liczba komórek rośnie wraz z liczbą rdzeni.

| Rdzenie | Siatka | Wykryte | Q | Czas [ms] | Szczyt RSS [KiB] |
|---:|---:|---:|---:|---:|---:|
| 1 | 24 × 24 | 1 | −1 | 25,1 | 129716 |
| 2 | 24 × 48 | 2 | −2 | 51,9 | 130060 |
| 100 | 240 × 240 | 100 | −100 | 2995,3 | 268968 |
| 1000 | 768 × 768 | 1000 | −1000 | 40162,5 | 1776528 |

Dodatkowa próba 1000 rdzeni z limitem przestrzeni adresowej 2 GiB zakończyła się poprawnie. Czas wyniósł 44,1 s, a szczyt RSS 1774220 KiB. Wynik dotyczy tego pola i nie gwarantuje zmieszczenia dowolnego zbioru w limicie API.

## Siatka 512 × 512 i 100 rdzeni

Pełny detektor osiągnął p95 12139,5 ms w trzech próbach i szczyt RSS 922316 KiB. Pełna analiza przekracza cel 250 ms.

Podgląd FDM wykrył 100 rdzeni i połączył 100 śladów. Całkowity Q wyniósł −100,00000000000001 przy −100 dla pełnego detektora. Największa różnica położenia wyniosła 2,01e−12 nm, a lokalnego Q 1,89e−15. Detekcja z połączeniem osiągnęła p95 208,9 ms w 30 próbach. Cała ścieżka Python live z gotowego snapshotu osiągnęła p95 237,5 ms, zakres 197,8–255,1 ms i szczyt RSS 201260 KiB. Szczyt RSS samego podglądu z połączeniem wyniósł 172824 KiB.

Po podziale obliczeń na bloki po 32 wiersze powtórzyłem oba pomiary po
30 razy na wersji `240cce48860665b8161d257b8070003f2760fd72`. Dla
`--worker preview512` p95 wyniosło 120,48 ms, a dla
`--worker live_preview512` 164,36 ms przy zakresie 147,59–215,81 ms.
Szczyt RSS wyniósł odpowiednio 161988 i 191204 KiB. Każdy wariant wykrył
100 rdzeni i zwrócił 100 powiązanych próbek. Maksymalna różnica położenia
względem pełnego detektora wyniosła 1,97 × 10⁻¹² nm, a lokalnego Q
1,89 × 10⁻¹⁵. Te pomiary nadal zaczynają się od danych w pamięci Pythona.

Podgląd obsługuje izolowane skyrmiony na nieperiodycznej płaszczyźnie FDM z jednorodnym tłem. Promień, zwinięcie i heliczność pozostają nieokreślone. Wynik ma oznaczenie `insufficient_reference`. Przypadki nieobsługiwane przechodzą do pełnego detektora. Brak dowodu osiągnięcia 250 ms dla tych przypadków.

Cel p95 od przekazania próbki do widocznego znacznika, koszt monitora do 5% czasu symulacji, transfer D2H, przełączanie sceny i analizy oraz stabilność pamięci długiego przebiegu pozostają `NOT VERIFIED`. Wymagają pomiaru w działającym solverze i Control Room.
