# Sieć skyrmionów, wakans i macierz wirów

## Co zmierzono

Porównaliśmy środki i lokalne ładunki z monitora podczas Solve oraz z pól
magnetyzacji w Zarr. Każdy z trzech biegów FDM CPU w podwójnej precyzji
przekazał 17 próbek co 0,4 ps. Na dysku było 9 pól co 0,8 ps. Porównanie
obejmuje wszystkie wspólne czasy. Dodatkowych ośmiu próbek na bieg nie
interpolowaliśmy.

| Układ | Etap | Odebrano podczas Solve | Porównano rdzeni | Maks. różnica położenia [m] | Maks. różnica lokalnego Q | Zmiany przypisania |
|---|---|---:|---:|---:|---:|---:|
| Sieć 12 skyrmionów | `drift_and_phonons` | 17/17 | 108 | 0 | 0 | 0 |
| Sieć z jednym wakansem | `drift_and_phonons` | 17/17 | 99 | 0 | 0 | 0 |
| Cztery wiry | `ringdown` | 14/17 | 36 | 0 | 0 | 0 |

W ostatniej klatce pełnej sieci wszystkie 12 węzłów miało sześciu sąsiadów.
Mediana odległości wyniosła 48,0013 nm. Po wyłączeniu jednego miejsca
algorytm przypisał 11 rdzeni i zlokalizował pusty węzeł w punkcie (0, 0) nm.
W macierzy czterech dysków o rozstawie 96 nm sąsiednie wiry miały przeciwne
polaryzacje. Okna 6,4 ps pozwalają sprawdzić geometrię i śledzenie.
Nie wystarczają do potwierdzenia równowagi ani częstości modów kolektywnych.

W pierwszym odczycie czterech wirów monitor używał warstwy o środku
na wysokości −2 nm. Odtworzenie tej samej warstwy dało pełną zgodność 36 porównań.
Domyślny wybór po obu stronach ujednolicono do indeksu `N/2` z dzieleniem
całkowitym, czyli +2 nm dla tego układu. Tabela pokazuje oddzielny bieg po tej zmianie. Jawny wybór −2 nm pozostaje możliwy.

W sieci ważny okazał się okres wyliczony z liczby i wymiaru komórek.
Wcześniejszy skrypt porównawczy używał długości z modelu. Różnica
2,65 × 10⁻²³ m w kierunku y zmieniała rozstrzygnięcie remisów przy podziale
basenów między symetrycznymi rdzeniami. Maksymalna różnica środków dochodziła
do 14,22 pm. Po odczycie okresu z tej samej siatki co w monitorze wszystkie
207 par środków i ładunków jest zgodnych. Dokładna powtarzalność przy
identycznych danych nie oznacza odporności segmentacji na dowolną perturbację
pola.

## Przejście przez granicę okresową

Na płytce 64 × 64 nm z PBC w obu kierunkach włączyliśmy moment
spinowy Zhang–Li z prądem −8 × 10¹⁰ A/m² wzdłuż x. Po wstępnym
etapie 6,4 ps badany odcinek trwał 512 ps i obejmował 5120 kroków RK4.
Monitor zarejestrował 1281 chwil od 6,4 do 518,4 ps. Między 127,2
a 127,6 ps współrzędna w komórce zmieniła się z 31,998803 na −31,997928 nm.
Po rozwinięciu toru druga pozycja miała x = 32,002072 nm. Numer obrazu
wzrósł o jeden. Zachowano ten sam tor i segment bez przerw.

W zapisie pola było 130 chwil. Obejmowały oba końce etapu i 128
wielokrotności 4 ps globalnego zegara. Pierwszy odstęp wyniósł 1,6 ps,
ostatni 2,4 ps. Wykryte środki i lokalne Q w 130 wspólnych chwilach
miały maksymalne różnice 0 m i 0. Po ponownym zawinięciu współrzędnych
z toru pojawia się zaokrąglenie poniżej 7 × 10⁻²⁴ m. Każda analiza ma
własne identyfikatory. Ciągłość sprawdzano wewnątrz analizy, a zgodność
między analizami na podstawie czasu, położenia i lokalnego ładunku.

Podczas pracy solvera klient odebrał 247 próbek. Przy 51,66 klatki/s
z solvera i średnio 10,11 klatki/s publikowanych w API opóźnienie od
przekazania pola do publikacji w API narastało do 104,67 s. Percentyl
95 wyniósł 99,625 s. Klient ostatecznie odebrał wszystkie 1281 próbek.
Ten pomiar dotyczy zapisu torów pod obciążeniem. Nie obejmuje czasu
rysowania ani próby dla źródła dostarczającego 5 klatek/s.

### Powtórzenie z poprawioną obsługą kolejki

Dla wersji `dd4ec59fbb7a701ebd13d0918df55efae4503b34` powtórzono pełny
przebieg okresowy. W skrypcie zmieniła się wyłącznie ścieżka zapisu.
Po potwierdzeniu próbki proces od razu sprawdza następny zapis.
Proces Pythona ponownie wykorzystuje geometrię po sprawdzeniu jej zgodności.
Każdy krok nadal dostaje jawny stan śledzenia.

| Przebieg | Źródło [kl./s] | Publikacja API [kl./s] | Odebrane podczas Solve | p50 [s] | p95 [s] | Maks. [s] |
|---|---:|---:|---:|---:|---:|---:|
| Pierwszy | 51,66 | 10,11 | 247 | 53,488 | 99,625 | 104,671 |
| Powtórzenie | 53,58 | 10,62 | 274 | 49,804 | 95,026 | 99,700 |

Czas liczono od przekazania próbki do publikacji w API. W obu próbach
klient odebrał 1281 klatek bez luk. Położenia w komórce i po rozwinięciu,
numery obrazu, czasy, promienie, prędkości, lokalne Q i kody jakości
były identyczne we wszystkich 1281 chwilach. Ponownie 130 zapisanych pól
dało zgodne położenia i Q bez utraty tożsamości. W obu próbach powstał
jeden tor i jeden segment. Nie doliczamy drugiego pomiaru tego samego
przypadku do 373 porównań z tabeli.

Przepustowość publikacji wzrosła w tej parze pomiarów o około 5%.
Przy dopływie ponad 50 klatek/s kolejka nadal narasta. Do bieżącej obserwacji
na tym stanowisku trzeba dobrać rzadsze próbkowanie. Do pełnej analizy
służą zachowane próbki, także te odebrane po zakończeniu symulacji.
Pojedyncze powtórzenie przy innej prędkości źródła nie rozstrzyga
o powtarzalnej poprawie wydajności.

## Ponowna analiza po zmianie detektora

Po zmianie `48a340dd73c10f78097519f3639a2ddfb60ddbda` otwarto archiwa
z innego katalogu niż miejsce ich utworzenia. Dla każdej próby użyto
pierwotnej geometrii, rzeczywistych czasów i konfiguracji monitora.
Przy wyznaczaniu kształtu można pominąć trójkąty z trzema ujemnymi
wartościami funkcji poziomicowej. Na obszarze bez periodyczności można
też zebrać powtarzające się wierzchołki według pierwszego wystąpienia,
jeżeli ich pozycje są dokładnie zgodne z geometrią źródłową. Obie zmiany
zachowują kolejność sumowania. Przy rozbieżnych współrzędnych lub
periodyczności pozostaje rozróżnienie obrazów tego samego wierzchołka.

Ponowny postprocessing dał takie same położenia i lokalny ładunek jak
zachowane wcześniej klatki API. W sieciach było 108 i 99 porównań,
w macierzy wirów 36, a dla przejścia przez okres 130. Dodatkowe 49
porównań pochodziło z czterech [prób wykonania](solver-lanes.md).
Były to 34 pozycje pary rdzeni FDM CPU i po pięć pozycji pojedynczej
tekstury dla FDM GPU, FEM CPU oraz FEM GPU. We wszystkich 422 przypadkach
maksymalne różnice współrzędnych i Q wynosiły zero i nie było zamiany torów.
Porównanie objęło 189 par klatek. Wszystkie zapisane chwile miały
odpowiednik w danych monitora. Dla 1175 dodatkowych obserwacji monitora
nie zapisano pola w tej samej chwili, dlatego pominięto je bez interpolacji.
Te liczby opisują powtórną analizę tych samych pól. Zbieżność solvera
wymaga odrębnych [porównań przy zmianie siatki i kroku](convergence.md).

## Identyfikatory prób z 29 grudnia 2026

Dla sieci użyto solvera `6443287da50fb923be1ef5f5baf439b8d4e7dd74`.
Dla wirów i przejścia PBC w tabeli i opisie użyto solvera
`975537ff0edd1f45d6be9a9b52b6afaf4b83c47a`.
Weryfikator porównał SHA-256 źródła z potwierdzeniem uruchomienia
i identyfikator biegu z obserwacjami.

- Pełna sieć ma identyfikator `run-live-8f32af150957e34d71af2eb3d06b1616f870532cb9970d643a2b08851ec93bb7`.
- Sieć z wakansem ma identyfikator `run-live-9343042cf003863dc6b7478095580ebc0fbbcf61cb0cc880b47803e8e481d887`.
- Macierz wirów ma identyfikator `run-live-a9cc191e3d3427dc7589da21e6c15b4ac90d319ded5fe0d559b9cb68aa98dfe8`.
- Powtórzenie po zmianie obsługi kolejki ma identyfikator `run-live-55d593046c1f73ccea4b0d41d48c7f3f28a4665e85931640f5c54ca578c78ec3`.
- Ruch okresowy ma identyfikator `run-live-a07b25db28697655692be6b1c45565f8373daa2caf30f7735f1319dfcd24f439`.

## Odtworzenie

W zarejestrowanym środowisku z zapisem do `examples` ustaw `PORT` zgodnie
z wybraną grupą DEV. Wskaż nowy, pusty katalog na wyniki. Poniższe polecenie
generuje modele. Każdy skrypt zatrzyma się przed Solve.

```bash
Q=examples/magnetic_textures/qualification/stage_monitor
python3 -B scripts/analysis/prepare_magnetic_array_smoke.py \
  --output-dir "$Q" \
  --results-dir /opt/fullmag/script-output/magnetic_textures/qualification/stage_monitor \
  --lattice-step-fs 2 --only skyrmion_lattice_smoke \
  --only skyrmion_lattice_defect_smoke --only vortex_array_smoke \
  --only pbc_crossing_long
```

Dla każdego przypadku osobno ustaw `CASE` na nazwę modelu bez rozszerzenia
oraz `OBJ` na `b20_plate` dla sieci lub `vortex_array` dla wirów. Ustaw
`E` na oddzielny nowy katalog dowodów. W pierwszym terminalu uruchom
`just docker-dev-script "$Q/$CASE.py" "$PWD" "$PORT"`. Po załadowaniu
modelu w drugim terminalu z tymi samymi zmiennymi uruchom obserwatora.
Skrypt sprawdza właściciela, subskrybuje monitor i zwalnia oczekujący bieg.

```bash
python3 -B scripts/analysis/verify_magnetic_array_session.py \
  --port "$PORT" --start-held-run "$Q/$CASE.py" --evidence-dir "$E" --min-frames 17
PYTHONPATH=packages/fullmag-py/src python3 -B scripts/analysis/measure_magnetic_array_smoke.py \
  --case "$CASE" --store "$Q/$CASE.zarr" --monitor-source "$Q/$CASE.py" \
  --live-evidence "$OBJ=$E/$OBJ.live.json" --output "$E/comparison.json"
```

Dla `pbc_crossing_long` ustaw `OBJ=periodic_track`, użyj
`--min-frames 1281 --timeout 1000` i zaczekaj na opróżnienie kolejki.

Określenie „podczas Solve” wymaga aktywnego solvera w chwili obserwacji.
Zakończony bieg może nadal dostarczyć dane do odtworzenia. Ich późniejszy
odczyt nie stanowi dowodu, że były widoczne na żywo.

## Ponowne porównanie czterech wirów z 31 grudnia 2026

W biegu `run-live-1fd5e5e71542affad24a661f873bb93259188c80857146d28f07ba0329284861`
solver FDM CPU zapisał dwa etapy z polami, każdy w oddzielnym zbiorze.
Do odczytu przekazano katalog całego biegu. Sprawdzono, że manifesty
`settle_probe` oraz `ringdown` dotyczą tej samej próby i są kompletne.
Każdy z nich zawierał dziewięć chwil pomiarowych.

Monitor etapu `ringdown` przekazał 17 próbek. Przy 16 odczytach solver
zgłaszał trwające obliczenia. W dziewięciu wspólnych chwilach zgadzało
się 36 z 36 położeń i lokalnych wartości Q. Nie wystąpiły zamiany torów.
Osiem dodatkowych chwil monitora nie miało odpowiadającego pola na dysku.
W etapie `settle_probe` maksymalna zmiana kąta wyniosła 2,82 × 10⁻⁵ rad.
Próg 10⁻³ rad dotyczy tylko tego krótkiego okna i nie rozstrzyga równowagi.
