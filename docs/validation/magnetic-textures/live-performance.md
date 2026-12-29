# Pomiar kosztu ścieżki live

Skrypt porównuje trzy warianty tego samego krótkiego modelu FDM CPU, opartego na
`examples/magnetic_textures/two_cores_cpu_live.py`. Warianty mają identyczną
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

## Kontrola bez API

```bash
python3 -B scripts/test_benchmark_magnetic_live_performance.py -v
```

Testy używają klienta symulowanego. Nie uruchamiają solvera ani API. Wyniki
rzeczywistych pomiarów wymagają wykonania powyższej procedury na wybranym DEV.
