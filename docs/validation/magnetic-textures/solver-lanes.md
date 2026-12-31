# Rzeczywiste obliczenia solvera i ponowny odczyt

## Warunek zgodności

Przed Compute weryfikator porównuje skrypt załadowany przez API z plikiem
modelu, sprawdza właściciela sesji, obiekt i płaszczyznę oraz podłącza
subskrypcję. Wynik musi zawierać wszystkie klatki w kolejności bez utraty
ani przerwy. W przypadku przebiegu wstrzymanego do czasu wydania Compute
co najmniej jedną klatkę trzeba odebrać, kiedy solver nadal pracuje.
Osobne zadanie czyta magnetyzację z właściwego etapu zapisanego w Zarr.

Identyfikatory torów w dwóch analizach są lokalne. Porównanie sprawdza jeden
spójny przydział w całym przedziale czasu, pozycje i lokalny ładunek.
Dla pojedynczego rdzenia przyjęto tolerancję położenia 3 × 10⁻¹⁵ m oraz
ładunku 10⁻¹⁰. Zerowa różnica oznacza zgodność dwóch odczytów tych samych pól,
a nie dokładność rozwiązania równania LLG.

## Próby z 29 grudnia 2026

Wszystkie udane porównania poniżej wykorzystują tryb `strict` i precyzję
podwójną. Analiza klatek działa na CPU. Dla każdej klatki weryfikujemy
osobno urządzenie solvera i brak przejścia na wykonanie zastępcze.

| Solver | Geometria | Próbki | Największa różnica pozycji i Q |
|---|---|---|---|
| FDM CPU | Dwa rdzenie, 80 × 40 × 1 | 17 klatek w trakcie pracy, 34 pomiary, 0–320 ps | 0 m, 0 |
| FDM GPU | Jeden rdzeń, 30 × 30 × 2 | 5 klatek w trakcie pracy, 0–8 ps | 0 m, 0 |
| FEM CPU | Jeden rdzeń, Tet4 P1, `fem_cpu_native` | 5 klatek w trakcie pracy, 0–160 fs | 0 m, 0 |
| FEM GPU | Jeden rdzeń, Tet4 P1, `fem_native_gpu` | 5 klatek w trakcie pracy, 0–3,2 ps | 0 m, 0 |

[Dwa rdzenie](two-cores.md) opisują próbę z niezależnym projektem. Wszystkie
cztery wiersze mają oddzielne zapisy stanu solvera podczas pobierania próbek.
Dwie ścieżki FEM wykorzystują pakiet DEV `594cb02b1f8b42d68ac5294002907153`,
źródła na bazie `6443287da50fb923be1ef5f5baf439b8d4e7dd74` oraz skrót
wykonanego snapshotu `e2ba76e5b8e8115581a8f82f593aa460231459b6fb31a4a2fbbb3f2f80ddc2b2`.
Karta NVIDIA GeForce RTX 4080 SUPER wykonywała obliczenia CUDA z celem
`89-real`. W obu testach FEM analizowano płaszczyznę xy na wysokości
−1,5 nm w warstwie 90 × 90 × 6 nm. Siatka miała dwie warstwy czworościanów P1.
Dokładne czasy odczytu pól odpowiadają czasom monitora.
Dodatkowo przebieg `run-live-4af956ed07392e829401a146942dc6b71cda8753442f63f47e05c71213efb0e8`
został uruchomiony po założeniu subskrypcji z przeglądarki. Oddzielny klient
odczytał klatki od kroku 0 do 3200 co 200. Każdy odczyt przypadł na aktywny
stan solvera. Porównanie z zapisem i poprzednim niezależnym przebiegiem
zwróciło 0 m, 0 s i zerową różnicę Q.

Przebieg FDM GPU `run-live-11ba5a1182bdc5484c8fa884867c43bc3ef01763892187b30600168ba8e1bd52`
wykonał 40 000 kroków RK4 po 0,2 fs. Na wysokości −1,5 nm lokalny ładunek
zmienił się z −0,99995917 do −0,96346490. Krótsza próba 400 kroków
dostarczyła wszystkie pięć klatek dopiero po zakończeniu obliczeń.
Nie wliczamy jej do potwierdzeń obserwacji w czasie pracy.

## FEM w trakcie pracy i po zakończeniu

W przebiegu procesorowym
`run-live-12a02e41ece56e98975ba91eca432828c4608e7365ec1d31cfba32bd62288562`
zastosowano 1600 kroków po 0,1 fs. Odczytano kroki 0, 400, 800, 1200
i 1600, gdy solver zgłaszał odpowiednio krok 270, 440, 879, 1240 i 1600.
Na GPU w próbie tej samej długości
`run-live-a927fcc40ba71e0d4ad425602ccabd7422ee6982a4dd648c6fae75d3f25c5cfb`
pierwsza odpowiedź przyszła dopiero przy ostatnim kroku. Pozostałe cztery
przyszły po zakończeniu. Wydłużenie próby do 32 000 kroków przy tym samym
kroku czasu w przebiegu
`run-live-8c081cbb895c5d375505413c61a8087a46176c31c344521b0f366bf63d1c7428`
pozwoliło odebrać próbki 0, 8000, 16 000, 24 000 i 32 000 przy aktywnych
krokach 3053, 8420, 16 407, 24 822 i 32 000. Dla tej dłuższej próby
ustaw w osobnej kopii wygenerowanego `fem_gpu.py` wartości `STEPS = 32000`
i `SAMPLE_STEPS = 8000`, nadając wynikowi odrębny katalog.

W dwóch obliczeniach po 1600 kroków otwarto zapisane pola w płaszczyznach
z = −2, 0 i +2 nm. Funkcja `link_depth_tubes` połączyła każdorazowo trzy
detekcje jednego rdzenia bez luki. Zastosowano jawne wagi 2 nm i wyłączono
uzupełnianie pojedynczej luki. Maksymalna różnica położeń między CPU i GPU
wyniosła 5,61 × 10⁻²⁵ m w 15 porównaniach. Różnica całki Q w każdym
przekroju wyniosła zero. Końcowe Q wynoszą −0,996786, −0,996141 i −0,994898.
Całka po przekroju i lokalny ładunek przypisany detekcji to różne wielkości.
Porównanie dotyczy jednej geometrii i jednego krótkiego przedziału czasu.

## Jak odtworzyć pomiar

Wybierz zarejestrowaną grupę DEV, dla której `examples` jest katalogiem
zapisu skryptów. Ustaw `PORT` na port tej grupy i `LANE` na `fdm_gpu`,
`fem_cpu` lub `fem_gpu`. Każdej próbie nadaj nowy katalog. Przechowywanie dużych pól wcześniejszego
biegu tuż obok nowego skryptu może przekroczyć limit przechwytywania źródeł.

```bash
NAME="lane-${LANE}"
HOST="examples/magnetic_textures/$NAME"
SERVER="/opt/fullmag/script-output/magnetic_textures/$NAME"
python3 -B scripts/analysis/prepare_magnetic_lane_smoke.py \
    --held --output-dir "$HOST" --results-dir "$SERVER"
just docker-dev-script "$HOST/$LANE.py" "$PWD" "$PORT"
```

Po załadowaniu skryptu uruchom w drugim terminalu poniższe polecenie
z tymi samymi zmiennymi i ścieżką do nowego pliku `EVIDENCE`.

```bash
python3 -B scripts/analysis/verify_magnetic_texture_session.py \
    --port "$PORT" --source "$SERVER/$LANE.zarr" \
    --start-held-run "$HOST/$LANE.py" --timeout 430 --evidence "$EVIDENCE" \
    --backend "${LANE%_*}" --device "${LANE#*_}" --object-id film \
    --monitor "magnetic-lane-${LANE/_/-}" --cores 1 --frames 5 \
    --position-atol-m 3e-15 --charge-atol 1e-10
```

## Wykryty przypadek brzegowy FEM

W pierwszej próbie FEM CPU pole magnetyzacji miało sześć czasów zamiast pięciu.
Dwa ostatnie czasy wynosiły 1,5999999999999985 × 10⁻¹³ s i 1,6 × 10⁻¹³ s.
Wektor zmienił się w 2687 z 15 723 składowych, a największa różnica wyniosła
1,39 × 10⁻¹⁶. Solver wykonał dodatkowy krok długości 1,51 × 10⁻²⁸ s po
80 krokach po 2 fs. Weryfikator odrzucił nierówną liczbę próbek. Naprawa
dotyczy doboru kroku przy zdarzeniu fizycznym i końcu przedziału w
[schedulerze FEM](../../physics/0960-canonical-llg-time-domain-solver-and-qualification-contract.md).
W odczycie archiwum pozostawiamy oryginalną oś i wszystkie pola.

Po zmianie zegara przebieg
`run-live-7fe898c1bf13822aca44a95657d114c654174117b0be8f7dd1b61b75525bccaa`
zakończył się na kroku 80. W Zarr zostało pięć zapisów od 0 do 160 fs,
a ostatni stan przypada dokładnie na 160 fs. Obserwator dostarczył próbki
dopiero po zakończeniu. W porównaniu z próbą CPU o kroku 0,1 fs, w tych
samych trzech przekrojach, największa odległość środków wyniosła
1,11 × 10⁻²² m, a największa różnica całki Q wyniosła 1,88 × 10⁻¹².
Dwa kroki czasu nie wystarczą do oszacowania rzędu zbieżności.
