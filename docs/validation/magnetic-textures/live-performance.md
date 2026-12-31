# Pomiar kosztu ścieżki live

Skrypt porównuje trzy warianty wybranego modelu. Pierwszy przykład korzysta z FDM CPU
na podstawie `examples/magnetic_textures/two_cores_cpu_live.py`. Drugi wykorzystuje
FDM GPU z siecią 100 skyrmionów. W obrębie serii warianty mają identyczną
siatkę, pole, krok czasu, czas symulacji i zapis pól. Różnią się deklaracją
monitora i jego polityką przechowywania. Wariant `off` nie tworzy monitora ani
subskrypcji. `preview` i `tracks` tworzą subskrypcję przed Solve. Każdy pomiar
wykonuje jeden Solve na dokładnie sprawdzonym, wstrzymanym modelu.

## Przygotowanie

Wybierz działającą grupę DEV i nowy katalog źródeł w jej checkoutcie. Wartość
`--server-output-dir` musi wskazywać nowy katalog wyników pod zamontowanym
`/opt/fullmag/script-output`. Utwórz go w hostowym katalogu wskazanym przez
`FULLMAG_SCRIPT_OUTPUT_DIRECTORY` i użyj odpowiadającej mu ścieżki w kontenerze.
Nie używaj katalogu istniejącego biegu. Skrypt nie nadpisuje przygotowanych
źródeł ani raportów, a model odmawia nadpisania istniejącego Zarr.

```bash
RUN=live-perf-20261229
OUT="$PWD/examples/magnetic_textures/qualification/$RUN"
python3 -B scripts/analysis/benchmark_magnetic_live_performance.py prepare \
  --source examples/magnetic_textures/two_cores_cpu_live.py \
  --output-dir "$OUT" --server-output-dir "/opt/fullmag/script-output/magnetic_textures/qualification/$RUN" \
  --steps 600 --sample-steps 100
```

Przykład zakłada, że grupa montuje `examples` pod `/opt/fullmag/script-output`.
Powstaną trzy samodzielne skrypty i manifest z ich SHA-256. Liczba kroków musi
być podzielna przez odstęp próbkowania. Domyślne wartości dają 600 kroków i
siedem oczekiwanych próbek, od stanu początkowego do końca. Przygotowanie nie
uruchamia solvera.

## Pomiar

Użyj dwóch terminali w katalogu wybranego worktree. W obu ustaw `RUN`, `OUT`
i `PORT`. W pierwszym uruchom `just docker-dev-script` dla jednego wariantu.
To polecenie pozostaje aktywne do zakończenia obliczeń. Po załadowaniu modelu
wykonaj w drugim terminalu odpowiednie polecenie `python3`.
Użyj jej rzeczywistego portu. Poniższe polecenia pokazują kolejność dla
`off`. Przed kolejnym pomiarem załaduj odpowiednio `magnetic_live_preview.py`
lub `magnetic_live_tracks.py` i zmień `--variant` oraz nazwę raportu. Uruchom
polecenie dopiero po gotowości API i modelu. Nie naciskaj Solve w GUI.

```bash
PORT=3497
just docker-dev-script "$OUT/magnetic_live_off.py" "$PWD" "$PORT"
python3 -B scripts/analysis/benchmark_magnetic_live_performance.py run \
  --manifest "$OUT/magnetic_live_benchmark.json" --variant off --port "$PORT" \
  --report "$OUT/off.json" --telemetry \
  --result-dir "$OUT/magnetic_live_off.zarr"
```

Analogicznie dla pozostałych wariantów po załadowaniu odpowiedniego modelu

```bash
just docker-dev-script "$OUT/magnetic_live_preview.py" "$PWD" "$PORT"
python3 -B scripts/analysis/benchmark_magnetic_live_performance.py run \
  --manifest "$OUT/magnetic_live_benchmark.json" --variant preview --port "$PORT" \
  --report "$OUT/preview.json" --telemetry \
  --result-dir "$OUT/magnetic_live_preview.zarr"

just docker-dev-script "$OUT/magnetic_live_tracks.py" "$PWD" "$PORT"
python3 -B scripts/analysis/benchmark_magnetic_live_performance.py run \
  --manifest "$OUT/magnetic_live_benchmark.json" --variant tracks --port "$PORT" \
  --report "$OUT/tracks.json" --telemetry \
  --result-dir "$OUT/magnetic_live_tracks.zarr"
```

Polecenie `just docker-dev-script` wymaga działającej grupy. Korzystaj z
portu i katalogu przypisanych do własnej grupy. Jeśli model nie jest gotowy,
skrypt kończy pracę przed Solve. Po przekroczeniu czasu pomiaru solver może
nadal działać. Sprawdź jego stan przed kolejną próbą. Skrypt usuwa wyłącznie
własną subskrypcję w tej samej sesji.

## Interpretacja raportu

- `elapsed_wall_s` obejmuje czas od wysłania Solve do zaobserwowania końca.
  Zawiera kolejkę i opóźnienie odpytywania. `end_to_end_steps_per_s` dzieli
  największy zaobserwowany krok przez ten czas. Nie jest to pomiar czasu samego
  integratora. `drain_wall_s` obejmuje oczekiwanie na końcowe wyniki analizy.
- `worker_observed_steps_per_s` korzysta z publicznej diagnostyki próby
  workera. Dzieli różnicę pierwszego i ostatniego zaobserwowanego kroku przez
  czas monotoniczny rejestratora. Ten czas może obejmować przygotowanie i
  finalizację. Brak zgodnej tożsamości biegu lub danych daje wartość pustą.
  `run_performance` zachowuje dostępne punkty CPU, RSS i GPU oraz powody braku
  danych. Zakres GPU jest opisany w `gpu_scope`.
- `frame_request_latency` podaje p50 i p95 czasu żądania HTTP klatki wraz z
  odczytem JSON. `discovery_to_response_latency` mierzy czas od zauważenia
  numeru klatki w odpowiedzi statusowej do odebrania i sprawdzenia klatki oraz
  tożsamości sesji. Obejmuje kolejkę pobierania. Nie mierzy czasu od powstania
  pola na urządzeniu do publikacji.
- `missing_sequences`, `reported_gaps`, `reported_dropped_frames` i
  `monitor_warnings` wskazują utratę lub problemy obserwacji. Brak danych nie
  jest zerową latencją. Raport `partial` oznacza niepełne pokrycie. Skrypt
  sprawdza sesję, obiekt, kolejność i rozstrzygniętą realizację każdej klatki.
- `frame_json_bytes` obejmuje rozmiar treści odpowiedzi JSON bez nagłówków.
  Opcjonalne `--result-dir` z istniejącą, dostępną lokalnie ścieżką Zarr podaje
  rozmiar plików wyniku. Nie obejmuje to niedostępnego spool backendu.
- `--telemetry` pobiera dostępne odpowiedzi diagnostyczne CPU i GPU. Dane
  dotyczą zakresu raportowanego przez API, w tym procesu API, i nie muszą
  obejmować osobnego workera solvera. Stan `unavailable` lub błąd pozostaje w
  raporcie. Odpytywanie i telemetria również kosztują czas.

Porównuj warianty z tym samym odstępem odpytywania i ustawieniami telemetrii.
Dla oceny rozrzutu powtórz pomiar na nowych katalogach wyników. Krótki bieg
służy pomiarowi kosztu infrastruktury. Nie kwalifikuje wydajności GPU ani
fizyki ruchu skyrmionów.

## Pomiar na rzeczywistym solverze 29 grudnia 2026

W grupie DEV z wersją `dd4ec59fbb7a701ebd13d0918df55efae4503b34`
włączono telemetrię i odpytywanie co 0,1 s. W każdej serii były trzy oddzielne
uruchomienia. Solver zapisał też pole początkowe. Podgląd używa uproszczonego
detektora płaskiego FDM i oznacza ten tryb w wyniku. Pełne śledzenie wyznacza
obszary poszczególnych rdzeni oraz ich kształt. Oba warianty zachowały po
siedem klatek. W żadnym z nich klient nie zgłosił luki.

Dla CPU zastosowano skrypt z początku strony. Na GPU NVIDIA RTX 4080 SUPER
użyto `examples/magnetic_textures/magnetic_live_512_gpu.py` z parametrami
`--steps 300 --sample-steps 50`, czyli 300 kroków po 2 fs. W każdym skrypcie
GPU wybrano FDM, FP64 i ścisły wybór urządzenia. Przy generowaniu skryptów
należy użyć nowego katalogu dla każdej serii. Do każdego wywołania `run`
na tej siatce dodaj `--result-dir "$OUT/magnetic_live_$VARIANT.zarr"`
i `--telemetry`. Gdy pole ma zapisane odniesienie do projektu, a w etapie
brakuje SHA skryptu, podaj także
`--accepted-runs-dir "$STATE_ROOT/runs/docker-all/session-store/runs"`.
`STATE_ROOT` to `state_root` z bieżącego potwierdzenia uruchomienia grupy DEV.
Skrypt sprawdza wtedy tożsamość biegu, sesję i jej epokę, SHA skryptu,
definicji projektu i zapis próby. Niezgodnego SHA etapu nie wolno zastąpić
danymi z innego źródła.

| Źródło i wariant | Czas do końca Solve [s] | Zmiana czasu względem off | Kroki/s w rejestratorze | Źródło [kl./s] | Pierwsza [ms] | p50 / p95 wszystkich [ms] | p50 / p95 po pierwszej [ms] |
|---|---:|---:|---:|---:|---:|---:|---:|
| CPU, 2 rdzenie, off | 29,425 | — | 25,08 | — | — | — | — |
| CPU, preview | 37,270 | +26,7% | 18,35 | 0,188 | 3653 | 59 / 2577 | 54,5 / 63,8 |
| CPU, tracks | 34,656 | +17,8% | 19,89 | 0,204 | 3948 | 208 / 2836 | 201,5 / 239,5 |
| GPU, 512 × 512, off | 19,820 | — | 74,15 | — | — | — | — |
| GPU, 100 rdzeni, preview | 28,029 | +41,4% | 40,67 | 3,527 | 6932 | 9254 / 11700 | 9677 / 11748 |
| GPU, 100 rdzeni, tracks | 25,773 | +30,0% | 39,76 | 3,382 | 37820 | 88022 / 130642 | 95402 / 131508 |

Czasy klatek dotyczą drogi od przekazania pola do publikacji w API.
Pełna analiza GPU przetwarzała kolejkę jeszcze przez 123,03 s po Solve.
Wszystkie siedem klatek w obu aktywnych wariantach zawierało po 100 rdzeni.
Nie jest to pomiar czasu wyświetlenia znacznika w przeglądarce.

| Źródło i wariant | Mediana CPU procesu [%] | Maks. RSS [MiB] | Mediana obciążenia całego GPU [%] | JSON klatek [B] | Wynik [B] | Początek ID po `run-live-` |
|---|---:|---:|---:|---:|---:|---|
| CPU, off | 417,4 | 307,2 | 6 | 0 | 941434 | `fa019b9c17` |
| CPU, preview | 450,7 | 307,3 | 5 | 25959 | 17146244 | `cbe2ae470a` |
| CPU, tracks | 448,7 | 305,8 | 5 | 26793 | 941440 | `1c55501558` |
| GPU, off | 102,4 | 831,0 | 5 | 0 | 78453195 | `1aa4a231e1` |
| GPU, preview | 103,5 | 837,5 | 6 | 712321 | 78453221 | `9d43482b6f` |
| GPU, tracks | 103,0 | 845,0 | 5 | 784902 | 78453225 | `581c887c5e` |

Przy obliczeniach na CPU obciążenie sumuje się po wątkach.
Wskazania GPU obejmują całe urządzenie, także inne procesy.
W przebiegach GPU licznik pełnych odczytów wektora podczas obserwacji
wynosił 56 (159383552 B) bez monitora i 57 (178257920 B) z monitorem.
W wewnętrznej pętli integratora każdy wariant raportował zero takich odczytów.

W każdej trójce wszystkie wartości pola były identyczne bitowo.
SHA-256 rozkodowanego pola FP64 w kolejności C wynosił
`5725ed497550584553f67fa9075f31a257b7c8a53e799d39a2e0ba02d5c2317c`
na CPU (7 × 9600) i
`44f3cf3654dd68609ad7078441b7d4eca3bb10424771624f8d3565169b11c09e`
na GPU (7 × 786432). Większy zapis CPU preview powstał po publikacji
niepełnego bloku w trakcie biegu. Blok zachował 218 miejsc na próbki,
z których 211 to dopełnienie o rozmiarze 16204800 B. Kształt tablicy
i odczytane czasy obejmują tylko siedem pomiarów.

Każdy wiersz to jeden krótki przebieg. Mała liczba próbek i różna szybkość
źródła ograniczają porównanie. Ta seria nie osiągnęła planowanego narzutu
podglądu do 5% ani opóźnienia p95 do 250 ms dla 100 rdzeni przy 5 kl./s.

## Powtórzenie na GPU 30 grudnia 2026

Próba pośrednia obejmowała szybszy podgląd i buforowany zapis do procesu
analizy. W grupie DEV uruchomiono pakiet z lokalnymi zmianami względem
`8dee2d3725da36d0a5f75555ab9e2b4d3464c5ab`. Identyfikator zestawu źródeł
wynosił `47ba7494162397b63849d6f7d5a8e1223e3e5b7e0cdef77fcf0160189cffdc5c`,
a identyfikator uruchomienia DEV `c00214b5d820463aaf385b6ca4188e10`.
Późniejsze zmiany segmentacji, pakowania masek i odczytu odpowiedzi
wymagają osobnego pomiaru.

Na tym samym modelu 512 × 512 i RTX 4080 SUPER ze sterownikiem 617.42
powtórzono trzy przebiegi FDM GPU w trybie ścisłym i podwójnej precyzji.
Jeden przebieg miał 300 kroków po 2 fs. Próbki co 50 kroków wraz z polem
początkowym dały siedem zapisanych chwil. Detektor pracował na CPU.

| Tryb | Do końca Solve [s] | Zmiana czasu Solve | Po Solve [s] | Próbki/s u źródła | Do publikacji p50 / p95 [ms] |
|---|---:|---:|---:|---:|---:|
| Wyłączony | 18,176 | — | 0,011 | — | — |
| Podgląd | 20,092 | +10,5% | 0,016 | 8,08 | 4853 / 5534 |
| Pełne śledzenie | 21,661 | +19,2% | 69,598 | 7,91 | 50737 / 76714 |

Czas Solve mierzy klient. Osobna wartość `time_overhead_percent_at_equal_steps`
w raporcie porównuje przedziały z rejestratora procesu obliczeniowego.
Dla podglądu wyniosła 7,07%, a dla pełnego śledzenia 31,22%.
W żadnym trybie nie pominięto zapisanej próbki. Skrót rozkodowanego pola
dla wszystkich trzech przebiegów był taki sam jak w poprzedniej serii GPU.

Porównanie po 100 rdzeni w siedmiu chwilach wykazało 700 przypisań bez zamiany
torów w każdym z dwóch trybów. Pełne śledzenie dało zerową różnicę położenia
i lokalnego ładunku względem niezależnego odczytu Zarr. Dla podglądu największe
różnice wyniosły 4,68 pm i 0,0000495. Do pomiaru ilościowego należy użyć
pełnego śledzenia. Uproszczony detektor służy do obserwacji ruchu.

Eksport projektu z pełnym śledzeniem utworzył archiwum FMS o rozmiarze
75 086 427 B. Sprawdzono CRC plików, rozmiary, liczby wierszy i SHA-256
czterech unikatowych bloków gęstych tablic. Czternaście odwołań korzystało
z tych bloków. Tożsamość uruchomionego skryptu potwierdził zapis intencji
biegu. Wygenerowany przez edytor `project/main.py` ma inną treść.

Siedem próbek nie wystarcza do wyznaczenia stabilnego p95 dla długiego biegu.
W obu powtórzeniach mierzono publikację w API. Czas rysowania wymaga
[osobnego pomiaru w przeglądarce](browser.md).

## Powtórzenie po zmianie przesyłania pól i wyników

W wersji `6e0726ca6ab0bdabb868755fe73069b4f5e6e31e` porównano dwie serie
na siatce FDM 512 × 512 ze 100 rdzeniami. Solver korzystał z RTX 4080 SUPER
w trybie GPU `strict` z precyzją FP64. Detekcja działała na CPU.
Krok wynosił 2 fs. W pierwszej serii zapisywano co 50 kroków, w drugiej
co 100. W każdej serii były trzy oddzielne obliczenia tej samej konfiguracji
fizycznej. Czas po Solve obejmuje oczekiwanie na pozostałe wyniki analizy.

| Kroki i tryb | Czas Solve [s] | Zmiana | Źródło [kl./s] | Opóźnienie do API p50 / p95 [s] | Czas po Solve [s] |
|---|---:|---:|---:|---:|---:|
| 300, wyłączony | 18,255 | — | — | — | 0,009 |
| 300, podgląd | 17,582 | −3,68% | 9,68 | 1,652 / 1,863 | 0,008 |
| 300, pełne śledzenie | 17,302 | −5,22% | 10,03 | 26,717 / 39,583 | 33,102 |
| 600, wyłączony | 19,688 | — | — | — | 0,013 |
| 600, podgląd | 20,844 | +5,87% | 5,96 | 3,023 / 3,141 | 0,010 |
| 600, pełne śledzenie | 21,943 | +11,46% | 3,83 | 31,992 / 45,242 | 36,330 |

W pierwszej serii p95 publikacji podglądu spadło z pierwotnych 11,700 s do
1,863 s. Dla pełnego śledzenia skróciło się ze 130,642 s do 39,583 s, a czas
opróżnienia kolejki ze 123,03 s do 33,10 s. Każdy wariant obejmował siedem
chwil pomiarowych z polem początkowym włącznie. Z takiej próby nie można
wnioskować o stabilnym p95 ani o przyspieszeniu solvera przez monitor.

W drugiej serii źródło dostarczało podglądowi około sześciu próbek na sekundę.
Przyrost czasu Solve z perspektywy klienta wyniósł 5,87%. W krótszym oknie
rejestratora procesu obliczeniowego koszt tej samej liczby kroków wzrósł
o 45,35%. Nie osiągnięto celów 5% narzutu i 250 ms do znacznika. Sama
publikacja w API trwała dłużej, a tabela nie uwzględnia rysowania w przeglądarce.

Dla każdego z dwóch przebiegów z pełnym śledzeniem porównano 700 położeń
i ładunków z niezależnym odczytem Zarr. Wszystkie wartości były identyczne,
bez braków i zamiany torów. Maksymalne różnice dla podglądu wyniosły 4,68 pm
i 0,0000495 w Q. Skrót SHA-256 rozkodowanego pola był wspólny dla trzech
wariantów w każdej serii.

| Kroki | SHA-256 rozkodowanego pola |
|---|---|
| 300 | `44f3cf3654dd68609ad7078441b7d4eca3bb10424771624f8d3565169b11c09e` |
| 600 | `454a7003fa34c4f85530b6e34813770f0555fa7bb1b8532840f29948fd783806` |

## Kontrola bez API

```bash
python3 -B scripts/test_benchmark_magnetic_live_performance.py -v
```

Testy używają klienta symulowanego. Pomiary w tabelach uzyskano osobno
na solverze w grupie DEV.
