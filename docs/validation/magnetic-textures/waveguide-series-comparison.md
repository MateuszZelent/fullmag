# Porównanie serii falowodu W0–W5

Porównywacz działa offline na ukończonych raportach `verify_magnetic_waveguide_series.py`. Wymaga rozstrzygniętych żądań, modeli, końcowych potwierdzeń uruchomienia i lokalnych archiwów Zarr. Ponownie odczytuje pola, odtwarza pomiary i sprawdza ich zgodność z raportami. Sprawdza też SHA modeli, żądań, archiwów i obu raportów dyspersji, tożsamość biegu, osobną kontrolę W1 z pułapką oraz ścisły tryb GPU FP64. Odczyt i hashowanie mogą objąć wiele GB danych.

Wskaż trzy katalogi z modelami i wynikami. Ścieżki raportów i rozstrzygniętych żądań mogą znajdować się poza tymi katalogami. Katalog widoczny dla solvera jest rodzicem trzech nazw serii. Przykład w powłoce WSL po ustawieniu `W` na checkout i `Q` na katalog kwalifikacji

```bash
PYTHONPATH="$W/packages/fullmag-py/src" python3 -B \
  "$W/scripts/analysis/compare_magnetic_waveguide_series.py" \
  --repo-root "$W" \
  --server-results-root /opt/fullmag/script-output/magnetic_textures/qualification \
  --series "$Q/waves62" "$Q/waves62/waveguide-series.json" "$Q/waves62/analysis-requests.resolved.json" \
  --series "$Q/waveslow" "$Q/waveslow/waveguide-series.json" "$Q/waveslow/analysis-requests.resolved.json" \
  --series "$Q/waves60" "$Q/waves60/waveguide-series.json" "$Q/waves60/analysis-requests.resolved.json" \
  --forward-dispersion "$Q/dispersion/dispersion-report.json" \
  --reverse-dispersion "$Q/dispersion_reverse/dispersion-reverse-report.json" \
  --reverse-dispersion-sha256 "$REVERSE_SHA256" \
  --output "$Q/waveguide-comparison.json"
```

Ustaw `REVERSE_SHA256` na wcześniej sprawdzony i zapisany SHA-256 raportu odwrotnego. SHA raportu dodatniego jest zapisany w receptach. Plik wynikowy musi być nowy. Do testów bez danych solvera służy `python3 -B scripts/test_compare_magnetic_waveguide_series.py`.

Trzy serie muszą mieć identyczny model, ustawienia stałe, wersję źródeł i ustawienia wykonania GPU. Częstotliwość i amplituda napędu mogą się różnić. Każdy przypadek wymaga osobnego biegu. Raport osobno pokazuje wersje obu kalibracji dyspersji. Zgodność kalibracji z wersją serii pozostaje niepotwierdzona, jeśli ich tożsamości się różnią.

Wynik zawiera różnice ruchu W4–W2 i W5–W2 w osi laboratoryjnej, porównanie odpowiedzi w lustrzanych punktach oraz różnice nachyleń i reszt dopasowania w dwóch oknach. Odpowiedź jest porównywana po przejściu kontroli kierunku, pasma, rozdzielczości i dyspersji. Słaby sygnał pozostaje niedostępny. Przy odrzuconym kierunku ruch opisowy jest dostępny wyłącznie dla pełnych, zgodnych torów. Różnice parametrów są siecznymi dla par zmieniających tylko jedną wielkość. Różnice fazy są zawijane do najkrótszego kąta.

Różnice między oknami i reszty dopasowania opisują wrażliwość pomiaru. Bez niezależnych powtórzeń nie wyznaczają przedziałów ufności. Kierunek wyjścia W4 nie jest niezależnie wyznaczany przez raport serii. Wynik nie potwierdza stanu ustalonego, zbieżności siatki, siły, strumienia energii ani bilansu energii.

## Pokrycie rdzenia i kompletność pól

Pełny zapis pól nie oznacza pełnej trajektorii. Weryfikator wykonuje osobne śledzenie W2 i sprawdza jego tożsamość z archiwum kontrolnym. Dla W2, W3, W4 i W5 wymaga wybranego toru z próbką na każdym czasie pola, stałego znaku ładunku skyrmionu, modułu ładunku w zakresie 0,5–1,5, dodatniego promienia i odstępów od brzegu oraz jednoznacznego rzutu na oś. Sprawdza też, czy różnice W4–W2 i W5–W2 odpowiadają niezależnie odczytanemu torowi W2. Przerwa, zanik rdzenia lub brak zgodności wykluczają interpretację całej serii. Diagnostyka różnic samych pól pozostaje dostępna jako `field_diagnostics`. Nie jest to pomiar odpowiedzi skyrmionu.

Próg odniesienia ruchu wynosi `10⁻⁶ min(hx, hy)` i jest liczony z odstępów siatki. Dla komórki 4 nm daje 4 × 10⁻¹⁵ m. To jawny próg porównania numerycznego, bez interpretacji jako niepewność fizyczna. Arytmetycznie niezerowa różnica może leżeć poniżej progu. Sieczne ruchu między seriami powstają tylko przy przekroczeniu progu w obu kierunkach każdej serii. Pełne pokrycie jest wymagane również przy porównaniu odpowiedzi falowej.

Starsze raporty bez niezależnego toru W2 i wersjonowanej kontroli pokrycia są odrzucane. Należy ponownie wykonać weryfikację na tych samych archiwach. Nie wymaga to ponownego uruchomienia solvera. Porównywacz sprawdza również zgodność interfejsowego DMI recepty, obu raportów dyspersji i szablonów `waves/w0.py` oraz `waves/w1.py` obok katalogów kalibracji.
