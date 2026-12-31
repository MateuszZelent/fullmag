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

## Ponowne otwarcie i pomiary z 31 grudnia 2026

W wersji `39752d1d609ed5ca1490484c938d6bfff08b326f` próba
`9a9467053b00425092c32ae1b96710cd` przeszła w Chromium ze SwiftShader.
Przeglądarka włączyła monitor przed Compute. Pierwszy odczyt stanu
przypadł na krok 187, a po narysowaniu wykresu solver był na kroku 739.
W dzienniku jest 17 z 17 chwil z czasu pracy solvera. Odczyt Zarr potwierdził
34 położenia i lokalne ładunki Q bez różnic i zamian torów. Na ostatniej
klatce pole `m` było gotowe, bez komunikatu o oczekiwaniu. Widok zawierał
3200 komórek i dwa znaczniki. Próba nie sprawdzała osobnych strzałek pola.

Sprawdzono trzy rozmiary okna w dwóch motywach. Osobno sprawdzono zmianę
toru klawiaturą i myszą oraz odczyt czasu 0,020 ns po przesunięciu kursora. Wymiana paneli
w widoku dzielonym zachowała ten sam canvas i kontekst. Po 30 zmianach
dziedziny i 30 przejściach między sceną a analizą bufor WebGL2 miał
673 × 649 px. Studio wróciło do podglądu obu rdzeni. Zmiany widoków nie
zleciły nowego zadania analizy.

### Opóźnienie i pamięć

Sześć zaobserwowanych prezentacji odpowiadało krokom 800, 1000, 1400, 1600,
2600 i 3200. Dla tej podpróby mediana i p95 od przekazania próbki do publikacji
w API wynosiły 108 i 127 ms. Do drugiego wywołania `requestAnimationFrame`
z tym samym identyfikatorem nakładki było to 26,643 i 49,111 s. Pomiar
obejmował przechodzenie między kartami, oczekiwanie na rysowanie i zrzuty
ekranu w programowym rendererze. Obejmuje tylko widoczne nakładki, które
przetrwały do drugiego wywołania. Nie rozdziela kosztu komunikacji, kolejki
przeglądarki i aktualizacji sceny. Nie dowodzi osiągnięcia celu 250 ms.

Po 6 i 30 zmianach dziedziny liczba węzłów DOM wynosiła 12 074.
Przy przejściach między studiem a sceną wzrosła z 14 235 do 15 903,
a zajętość sterty JS z 107 851 928 do 115 480 244 bajtów. Wśród odłączonych
elementów liczba kontenerów `fm-viewport-tabs__portal-inner` wzrosła z 6 do
18, a elementów canvas z 5 do 17.

Dwie osobne próby w świeżych profilach Chromium 151 wskazały ścieżkę od
`helpersByRoot` mechanizmu React Refresh przez stan renderera React Three
Fiber i `WebGLRenderer.domElement` do poprzednich elementów canvas. Po
bezczynności i odśmiecaniu w drugiej próbie pozostały cztery stare elementy.
Po wyłączeniu z przeszukiwania grafu referencji obiektu `__REACT_DEVTOOLS_GLOBAL_HOOK__`
i `helpersByRoot` żadna z czterech referencji nie była osiągalna w tym
przeszukaniu. Nie zmieniano kodu Reacta ani działania aplikacji. To ustalenie
dotyczy trybu deweloperskiego. Stabilność pamięci w wydaniu wymaga osobnego
pomiaru.

### Dwa rdzenie przy otwartej scenie 3D

W dodatkowych próbach na Windows użyto Chrome 151 w osobnym profilu
oraz tej samej grupy Docker DEV w WSL. W każdej próbie solver FDM CPU
wykonał 3200 kroków. Zmieniano katalog wynikowy. Po włączeniu nakładki
nie zmieniano sceny ani nie robiono zrzutów. Zapisano czasy publikacji
w API, żądań danych znacznika i dwóch kolejnych `requestAnimationFrame`
z tym samym identyfikatorem i dwoma widocznymi znacznikami. Zegary hostów
porównane przed Compute różniły się o najwyżej 3 ms.

| Rysowanie i wersja | Do API p50 / p95 [ms] | Żądanie klatki p50 / p95 [ms] | Do drugiego wywołania p50 / p95 [s] |
|---|---:|---:|---:|
| SwiftShader, przed zmianą | 123 / 696 | 13,77 / 15,88 | 10,465 / 13,398 |
| RTX 4080 SUPER, przed zmianą | 116 / 584 | 12,31 / 14,83 | 7,721 / 10,377 |
| RTX 4080 SUPER, po zmianie | 104 / 750 | 12,73 / 16,42 | 6,280 / 9,180 |

Pierwsza i ostatnia kolumna czasu liczą od przekazania próbki przez solver.
Środkowa obejmuje samo żądanie HTTP klatki. Każdy pomiar obejmował 17 chwil.
W każdej próbie osobny klient odebrał 17 klatek w trakcie Solve, a przeglądarka
wyświetliła wszystkie 17 do końca obserwacji. Kontekst WebGL2 pozostał aktywny.
Powtórne obliczenie z Zarr potwierdziło 34 położenia i lokalne ładunki Q
w każdej próbie bez różnic i zamian torów.

Porównanie sprzętowe dotyczy wersji
`1694d27935bb8923b26e4bfec55d8c6b67b93a5a` oraz
`78b53f5b8cf7caaafd125a0eaf23a4b217fb6706`. W obu próbach włączono
profilowanie JS z okresem 5 ms na tym samym urządzeniu przez ANGLE i D3D11.
Czas własny `canonicalizeSessionResourcePath` w próbkach profilu spadł
z 16,802 s w 220,549 s do 3,547 s w 216,669 s. Odbiorcy tej samej wersji
zasobu korzystają ze wspólnego odczytu do chwili zmiany rewizji lub
odłączenia ostatniego odbiorcy.

Po zmianie mediana od publikacji do rozpoczęcia żądania wynosiła 3,945 s,
a od odpowiedzi do aktualizacji znacznika w DOM 1,777 s. Opóźnienie obejmuje
kolejkę zdarzeń i renderowanie deweloperskiej wersji aplikacji. Dwa wywołania
przeglądarki wyznaczają okazję do prezentacji. Fizycznego odświeżenia
monitora nie mierzono. Pojedyncze przebiegi nie wystarczają do oceny
powtarzalności wyniku ani do kwalifikacji podglądu przy 5 klatkach na sekundę.

### Projekt i ustawienia

Próba `31332a29f35c405d9fa8dc748eba3972` dotyczyła osobnej sesji z projektu
`two_cores_live.fms`. Wcześniej porównano w niej 17 klatek w trakcie Solve
z ponowną analizą przez API. Oba tory były zgodne w każdej wspólnej chwili.
W przeglądarce zapisano przepis analizy, wybór toru i ustawienia widoku.
Weryfikator skopiował scenę z trzema definicjami do pustej sesji, wygenerował
skrypt dla tej rewizji, potwierdził tożsamość jego bajtów w archiwum i ponownie
otworzył plik kompaktowy. Zachowały się wszystkie trzy definicje. Kontrola
z podmienionym skrótem źródła została odrzucona. Import kompaktowy nie
odtwarza pól solvera i nie potwierdza automatycznego powiązania widoku
ze źródłem. Pola i skrypt zachowano oddzielnie.
