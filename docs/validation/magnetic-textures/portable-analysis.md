# Przenośna analiza dwóch rdzeni

Przykład `examples/magnetic_textures/analyze_two_cores_portable.py` odczytuje
zapisany etap `drive_opposing` obiektu `nanotrack`. Tworzy pełny wynik,
zapisuje przerwany prefiks, sprawdza odrzucenie zmienionej tożsamości i klatki,
wznawia analizę z pełnego źródła i porównuje rekordy. Następnie eksportuje
samą analizę do ZIP, otwiera ją ponownie i sprawdza odczyt wybranego okna.
Źródło magnetyzacji nie jest częścią eksportu. Archiwum zawiera wyniki,
metadane i geometrię potrzebną do ich interpretacji.

## Uruchomienie

Z katalogu repozytorium, w środowisku z zainstalowanym pakietem Fullmag
i jego zależnościami Python. Wskaż istniejący wynik i nowy katalog wyjściowy.
Nie umieszczaj wyników analizy wewnątrz źródła.

~~~bash
python3 -B examples/magnetic_textures/analyze_two_cores_portable.py \
  /path/to/two_cores_cpu_live.zarr \
  --output-dir /path/to/new-two-core-analysis --checkpoint-frames 5
~~~

Katalog wyjściowy zawiera `full.textures.zarr`,
`resumed.textures.zarr`, `analysis.textures.zip` i `measurements.json`.
Istniejący katalog wyjściowy powoduje błąd. Wznowienie wymaga tych samych
danych, konfiguracji i geometrii. Zmiana klatki już zapisanej w prefiksie
przerywa wznowienie. Test zmiany wykonuje się w pamięci, bez zapisu do źródła.

`TextureResultV1.iter_tracks(seq_min=..., seq_max=...)` zwraca próbki
z domkniętego przedziału numerów sekwencji. Numer sekwencji nie zastępuje
czasu fizycznego. Przykład odtwarza przesunięcie z pozycji rozwiniętej
`unwrapped_m`, a średnią prędkość z różnicy położeń i czasu między końcami
śladu. Pozycja ma jednostkę m, czas s, prędkość m/s, a lokalny ładunek
`q_local` jest bezwymiarowy. Średnia prędkość nie opisuje chwilowej dynamiki.

## Sprawdzenie na zapisanym biegu CPU

Sprawdzono na kopii wyniku
`storage/results/magnetic-textures-completion-20261229/spool/two_cores_cpu_live.zarr`.
Porównanie SHA-256 wszystkich 27 plików potwierdziło zgodność kopii ze
źródłem. Analiza użyła 17 klatek od 0 do 320 ps. Prefiks miał 5 klatek,
a odczyt sekwencji 2–4 obejmował 6 próbek dwóch rdzeni. Obie próby zmiany
źródła zostały odrzucone. Pełny wynik, wznowienie i odczyt ZIP miały zgodne
hashy rekordów i identyczne rekordy trajektorii.

| Rdzeń | Przesunięcie x [nm] | Przesunięcie y [nm] | Średnia prędkość x [m/s] | Q początkowe | Q końcowe |
|---|---:|---:|---:|---:|---:|
| Lewy | 0,879378 | 0,056816 | 2,74805 | −1 | −0,977822 |
| Prawy | −0,879378 | −0,056816 | −2,74805 | −1 | −0,977822 |

Identyfikator treści źródła zwrócony przez czytnik
`7f82a54823582d765a41757e73566da056d088ee92730d6818e660dea2a30dab`.
Zaokrąglenia w tabeli pochodzą z `measurements.json`. To sprawdzenie
odczytu, wznowienia i przenośności, nie kwalifikacja zbieżności solvera
ani potwierdzenie modelu sił.

## Powiązania z implementacją

- `packages/fullmag-py/src/fullmag/analysis/textures/sources.py` –
  `open_texture_source` i `TextureFrameStream` odczytują klatki źródła.
- `packages/fullmag-py/src/fullmag/analysis/textures/pipeline.py` –
  `track_textures` prowadzi analizę i sprawdza klatki przy wznowieniu.
- `packages/fullmag-py/src/fullmag/analysis/textures/storage.py` –
  `load_texture_result` i `export_texture_result_zip` odczytują i eksportują wynik.
- `packages/fullmag-py/src/fullmag/analysis/textures/models.py` –
  `TextureResultV1` udostępnia okna, a `TextureTrackSampleV1` przechowuje próbki.
