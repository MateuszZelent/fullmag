# Pomiar dyspersji pustego falowodu

Pomiar pomocniczy porównuje osobny przebieg z lokalnym impulsem sinc z przebiegiem bez wymuszenia. Nie zastępuje testów W0–W5. Model wykorzystuje tę samą geometrię i materiał co wygenerowane modele kwalifikacyjne. Fizyka i ograniczenia transportu są opisane w [nocie 1083](../physics/1083-waveguide-texture-transport-and-scattering.md).

## Przygotowanie

Wybierz aktywny checkout `R`, widoczny dla solvera katalog `SERVER` pod `/opt/fullmag/script-output` i jego odpowiednik WSL `HOST`. `ACT` oznacza nowy katalog na terminalne receipty, a `PORT` port działającej grupy DEV. Modele `w0.py` i `w1.py` muszą pochodzić z tego samego generatora co analizowana seria.

```bash
python3 -B scripts/analysis/prepare_magnetic_waveguide_dispersion.py \
  --repo-root "$R" --output-dir "$R/examples/magnetic_textures/qualification/dispersion" \
  --results-dir "$SERVER" --device gpu
mkdir -p "$ACT"
python3 -B scripts/analysis/stage_magnetic_texture_models.py \
  --repo-root "$R" --models-dir "$R/examples/magnetic_textures/qualification/dispersion" \
  --launch-dir "$R/examples/magnetic_textures/qualification/launch/dispersion" \
  --results-dir "$SERVER" --device gpu --kind dispersion \
  --labels dispersion_pulse dispersion_baseline
```

Dla gotowych modeli W0–W5 użyj `--kind waves`, katalogu z ich skryptami i jawnej listy etykiet. Narzędzie porównuje treść z generatorem, sprawdza deklarację wyjścia i kopiuje wyłącznie wskazane pliki. Każdy katalog uruchomieniowy zawiera jeden skrypt. Ścieżka `study.storage` pozostaje bez zmian. Narzędzie odmawia nadpisania istniejących katalogów. Opcja `--dry-run` sprawdza wejścia bez zapisu.

## Uruchomienie i odczyt

W działającej, zgodnej grupie DEV uruchamiaj skrypty kolejno. Zachowaj terminalny JSON każdej aktywacji i sprawdź kod zakończenia. Gdy stan aktywacji jest nieznany, najpierw uzgodnij jej wynik istniejącą procedurą DEV.

```bash
for label in dispersion_pulse dispersion_baseline; do
  just docker-dev-script "examples/magnetic_textures/qualification/launch/dispersion/$label/$label.py" \
    "$R" "$PORT" "probe-$label" > "$ACT/$label.json" || break
done
```

Po potwierdzeniu obu zakończeń odczytaj wyniki.

```bash
PYTHONPATH="$R/packages/fullmag-py/src" python3 -B scripts/analysis/measure_magnetic_waveguide_dispersion.py \
  --repo-root "$R" --models-dir "$R/examples/magnetic_textures/qualification/dispersion" \
  --activation-dir "$ACT" --local-results-dir "$HOST" --server-results-dir "$SERVER" \
  --device gpu --output "$HOST/dispersion-report.json"
```

Pomiar wykorzystuje 1 ps i dziewięć przekrojów co 8 nm w oknie 0,4 ns. Dopasowanie zespolone obejmuje fale w obu kierunkach i dyskretną siatkę tłumienia. Odrzuca prążki o słabym sygnale, dużej reszcie lub znaczącej fali przeciwnej. Prędkość grupowa jest szacunkiem z trzech kolejnych zaakceptowanych prążków o rosnącym `k`. Odbicia, kilka modów poprzecznych, przejściowa odpowiedź i skończone okno mogą zniekształcić wynik. Brak kandydatów oznacza potrzebę dalszego pomiaru. Raport nie potwierdza normalizacji strumienia ani stanu ustalonego.

## Niezależny pomiar od prawej strony

Dla zestawu parametrów 62,5 GHz pomiar od strony lewej nie potwierdza automatycznie limitu liczby falowej dla ruchu w kierunku $-x$. Przygotuj osobny impuls i tło. Nie zmieniaj zestawu parametrów ani raportu użytego przez istniejącą serię.

`Q` to ścieżka do katalogu z modelami w wybranym checkoutcie. W przykładzie
`examples` jest katalogiem zapisu skryptów. Ustaw `RECIPE` na plik parametrów
serii powiązany z raportem dyspersji dla dodatniego kierunku.

```bash
Q="$R/examples/magnetic_textures/qualification"
SERVER_FORWARD=/opt/fullmag/script-output/magnetic_textures/qualification/dispersion
SERVER_REVERSE=/opt/fullmag/script-output/magnetic_textures/qualification/dispersion_reverse
RECIPE="$Q/waves62/recipe.json"
python3 -B scripts/analysis/prepare_magnetic_waveguide_reverse_dispersion.py \
  --repo-root "$R" --output-dir "$Q/dispersion_reverse" \
  --launch-dir "$R/examples/magnetic_textures/qualification/launch/dispersion_reverse" \
  --results-dir "$SERVER_REVERSE" --device gpu
mkdir -p "$Q/dispersion_reverse/activations"
for label in dispersion_reverse_pulse dispersion_reverse_baseline; do
  just docker-dev-script "examples/magnetic_textures/qualification/launch/dispersion_reverse/$label/$label.py" \
    "$R" "$PORT" "probe-$label" > "$Q/dispersion_reverse/activations/$label.json" || break
done
```

Sprawdź kod zakończenia i końcowe potwierdzenia obu aktywacji. Odczyt wymaga tego samego urządzenia oraz oryginalnego raportu i zestawu parametrów.

```bash
PYTHONPATH="$R/packages/fullmag-py/src" python3 -B scripts/analysis/measure_magnetic_waveguide_reverse_dispersion.py \
  --repo-root "$R" --models-dir "$Q/dispersion_reverse" \
  --activation-dir "$Q/dispersion_reverse/activations" \
  --local-results-dir "$Q/dispersion_reverse" --server-results-dir "$SERVER_REVERSE" \
  --forward-results-dir "$SERVER_FORWARD" --forward-report "$Q/dispersion/dispersion-report.json" \
  --recipe "$RECIPE" --device gpu --output "$Q/dispersion_reverse/dispersion-reverse-report.json" \
  --comparison-output "$Q/dispersion_reverse/directional-bound.json"
```

`SERVER_FORWARD` i `SERVER_REVERSE` oznaczają oryginalne katalogi wyników widoczne w kontenerze. Raport porównania wiąże skróty raportów z receptą. Kod zakończenia 3 oznacza brak potwierdzenia limitu w obu kierunkach. Raport pozostaje zapisany do diagnostyki. Oceniany jest wyłącznie mierzony rzut poprzeczny w pobliżu wybranej częstotliwości. Kwalifikacja innych modów i strumienia energii wymaga osobnego pomiaru.
