# Dwa rdzenie w przeglądarce

## Przebieg i odtworzenie

Próba `9aca58ac5d464f44859bdbc76e0555da` w grupie DEV zakończyła się
stanem `succeeded`. Uruchomiono przykład
[`two_cores_cpu_live.py`](../../../examples/magnetic_textures/two_cores_cpu_live.py)
z nowym, osobnym katalogiem wyników. Skrót tej kopii wynosi
`d5d194a06bf2f1c0d99ccde21241eefe39c4ba21b6ead48dcf4d0b111c254aec`.
Przeglądarka założyła subskrypcję monitora `two-cores-cpu-live-textures`.
Po sprawdzeniu identyfikatora, sesji oraz treści modelu osobny klient zlecił
Compute. Identyfikator biegu to
`run-live-bc667ea63957f801d017993425c944c32cc9ae0fb239782a264a7ace64591e94`.

Przy pierwszej obserwacji solver był na kroku 155, a po narysowaniu wykresu
na kroku 546. Widoczne były trzy próbki z przedziału 0–40 ps. Podczas
pracy solvera widok przestrzenny zarejestrował dwa znaczniki. W oddzielnym
dzienniku tej samej subskrypcji zachowano wszystkie 17 klatek w stanie
`is_busy=true`. Dla 34 pozycji największe różnice czasu, środka i lokalnego
ładunku względem ponownej analizy zapisanego pola z tego biegu wynoszą
odpowiednio 0 s, 0 m i 0. Porównanie sprawdza każdą parę na całej długości
toru. Sam zrzut wykresu pokazuje tylko wybraną chwilę.

## Widoki i interakcja

- Sprawdzono obydwa motywy w oknach 1440 × 900, 1280 × 800 i 900 × 800.
  Panel wykresu miał szerokości 790, 694 i 410 px.
- Klawiaturą i myszą wskazano różne tory. Po przestawieniu kursora z klatki 0
  na 1 odczyt czasu 0,020 ns zgadzał się z suwakiem.
- W końcowej klatce współrzędne na płaszczyźnie i współrzędne świata obu
  znaczników były zgodne. W sześciu obserwacjach widoku dzielonego
  bufor WebGL2 miał rozmiar 332 × 621. Kontekst nie został utracony,
  a canvas po powrocie był tym samym obiektem.
- Próba używała SwiftShader. Sprawdza działanie WebGL2, ale nie wydajność
  renderowania na karcie użytkownika. Logowanie urządzenia nie było częścią
  próby. Przechwycono automatyczne żądanie logowania i nie wysłano poświadczeń.
- Zrzut z aktywnego widoku 3D wskazuje oczekiwanie na aktualizację warstwy
  pola. Jest dowodem obecności nakładki. Nie potwierdza równoczesnego
  zakończenia aktualizacji wszystkich wektorów magnetyzacji.

## Przełączanie

Podczas 30 zmian dziedziny liczba węzłów DOM po 6 i 30 zmianach była
taka sama i wynosiła 11 883. Liczba nasłuchów wynosiła 2685. Zajętość
sterty JS wzrosła o 714 140 bajtów. Przy 30 przejściach między sceną
i studiem liczba węzłów wzrosła z 13 834 do 15 502, a liczba nasłuchów
z 3012 do 3220. Sterta JS wzrosła o 9 376 128 bajtów. W obu przypadkach
pozostał jeden canvas, a interfejs nie wysłał dodatkowego zadania analizy.
Pomiar dotyczy wersji deweloperskiej. Wymaga dalszego sprawdzenia retencji
po przejściach między sceną i studiem.

Zrzuty i instrukcja są w [samouczku](../../../public_docs/site/tutorials/track-magnetic-textures.md).
