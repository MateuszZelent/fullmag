# Analiza tekstur magnetycznych po PR #970

Punktem odniesienia jest wersja `2b833fbe960431b266c999a7c2458287df30b684`.
Tabela łączy każdy problem z warunkiem, który może wykryć jego powrót.
Zaliczenie testu źródłowego nie dowodzi wykonania na określonym urządzeniu.
Dowód wykonania wymaga próbek z solvera, a dowód zgodności pomiarów wymaga
niezależnego odczytu zapisanych pól magnetyzacji.

## Poprawki i przypadki kontrolne

| Pozycja | Co sprawdzić | Gdzie szukać regresji |
|---|---|---|
| B01 | Przerwać publikację nowego wyniku i ponownie odczytać poprzednie dane oraz sumę kontrolną. | `test_texture_integrity.py`, `test_texture_result_io.py` |
| B02 | Dwa różne sygnały mają dać różne pomiary. Brak danych nie może wygenerować toru, widma ani pola. | `test_texture_api_job_driver.py`, `test_texture_science_guards.py` |
| B03 | Po przełączeniu źródła znikają stare tory. Brak wyniku i błąd zadania muszą być widoczne. | `MagneticTexturesPlugin.dom.test.tsx` |
| B04 | Subskrypcja otrzymuje kolejne zaakceptowane próbki, odróżnia próbę zadania, zgłasza utratę i kończy pracę po odłączeniu. | `accepted_texture_spool.rs`, `test_texture_live.py`, `verify_magnetic_texture_session.py` |
| B05 | Płaszczyzna i obiekt wynikają z geometrii solvera. Porównać pole jednorodne, jeden rdzeń i parę. | `test_texture_integrity.py`, `live_texture_input.rs` |
| B06 | Po zmianie dowolnej wcześniejszej próbki, maski lub konfiguracji odrzucić wznowienie niezgodnego przebiegu. | `test_texture_integrity.py`, `test_texture_source_selection.py` |
| B07 | Zmienić wybrany mod, przebieg i rodzaj pomiaru. Sprawdzić zawartość wykresów, podpisy i skróty obrazów w OOXML. | `test_texture_report_job.py`, `test_texture_report_pptx.py` |
| B08 | Import podstawowego pakietu działa bez modułów wykresów. To zachowanie było już poprawione w bazie. | `fullmag.analysis`, importy wykonywane dopiero przy eksporcie |
| B09 | Dla W3 porównać sondy z W1 z taką samą pułapką. Dla W4 porównać ruch z W2. Każde porównanie wymaga zgodnych osi i kontroli. | `test_texture_waveguide_sources.py`, `test_texture_backaction.py` |
| R01 | Po anulowaniu lub przerwaniu zachować informację o niepełnym pokryciu. Odrzucić taki wynik w raporcie końcowym. | `test_texture_result_io.py`, `test_texture_report_job.py` |
| R02 | Sprawdzić etap, obiekt, warstwę, orientację i wybrany tor. Niejednoznaczny wybór wymaga jawnego rozstrzygnięcia. | `test_texture_source_selection.py`, `test_texture_monitor_roundtrip.py` |
| R03 | Odrzucone okna mają zerowy udział w estymatorze. Przy braku dobrych okien wynik pozostaje niedostępny. | `test_texture_science_guards.py` |
| R04 | Sprawdzić zmierzone pole, kształty modów, kontrolę wymuszenia, surogaty i zgodność indeksów kątowych lub wektorów falowych w sieci. Sama bikoherencja pozostawia kandydata. | `test_texture_3ms_spatial_evidence.py`, `test_texture_science_guards.py` |
| R05 | Sprawdzić domknięcie łańcucha, ukośne okresy, przekroczenie narożnika i zmianę koordynacji na szwie. | `test_texture_integrity.py`, `test_texture_pbc_events.py` |
| R06 | Wczytać oryginalny raport FeGe z czasem i warstwą. Błąd odczytu pozostaje błędem źródła. | `test_skyrmion_tracking.py`, testy w Control Room |
| R07 | Wybrać drugi tor zaczynający się później. Indeks, czas i położenie kursora muszą wskazywać tę samą próbkę. | `MagneticTexturesPlugin.dom.test.tsx`, scenariusz `magnetic-textures` |
| R08 | Porównać pobrany raport z potwierdzeniem, sprawdzić SHA-256 zrzutu i odtworzyć monitor ze skryptu w projekcie. | [PowerPoint](reports.md), `magneticTexturesReportDownload.test.ts`, `test_texture_report_job.py`, `test_export_magnetic_texture_project.py` |
| R09 | Sprawdzić różne okresy fizyczne, skok czasu, niepoprawne odstępy, liczniki i przepełnienie bufora. | `texture_monitor_stream.rs`, `live_field_cadence.rs`, `accepted_texture_spool.rs` |

## Dodatkowe przypadki

- Zmiana przypisania toru wymaga uzasadnienia i ponownego wyznaczenia prędkości.
  Sprawdzenie odwracalności obejmuje historię korekty i cofnięcie decyzji.
- Rekonstrukcja modu kolektywnego musi zachować czysty sygnał poprzeczny.
  Test obejmuje również składową prostopadłą do płaszczyzny.
- Samo oznaczenie bilansu strumienia jako sprawdzonego nie wystarcza do
  przypisania siły falom. Wymagane są niezależne pomiary tła i ruchu.
- Środek analizy modalnej pochodzi ze wskazanego toru albo z jawnej współrzędnej.
  Dychroizm wymaga zgodnych zespolonych danych odpowiedzi.
- Parametr serii, wartość i jednostka pochodzą z metadanych. Nieudana symulacja
  pozostaje widoczna w tabeli i nie uczestniczy w porównaniu. Sama nazwa pliku
  nie kwalifikuje osi. Dublet bez klasyfikacji nie wyznacza częstości żyrotropowej.
- Dwa niezależne konteksty mogą analizować ten sam plik. Identyczny klucz
  zawartości nie może powodować powtórzenia adresu zadania, wyniku ani raportu.
  Po zmianie sesji sprawdzamy też odczyt bloków, anulowanie i eksport.
  Test obejmuje ponowny import w aktywnej sesji i powrót do pustego obszaru
  roboczego po zamknięciu sesji.
- Zmiana maski, warstwy lub obiektu unieważnia zapamiętany opis przekroju.
  Czas i rewizja pola pochodzą z bieżącej zaakceptowanej próbki.
- Porównanie pomiarów po przeniesieniu archiwum wymaga identyfikacji
  [obu kierunków kalibracji falowodu](waveguide-series-comparison.md).
  Zmiana samego katalogu nadrzędnego nie pozwala zastąpić danych innego biegu.

## Jak odtworzyć porównanie

W grupie DEV wybranego checkoutu użyj `just docker-dev-control-checks "$PWD" magnetic-textures-contracts`
oraz `just docker-dev-control-checks "$PWD" frontend-magnetic-textures`.
Pierwsza bramka wykonuje testy API i obserwatora, druga sprawdza typy,
reguły interfejsu i zachowanie komponentów. Uruchomienie skryptu wymaga
zdrowej grupy, wolnej sesji i przyznanego zapisu podkatalogu `examples`.

Ścieżka `--source` ma wskazywać widoczny dla API magazyn z zapisanym polem
`m`. Zestawienie wymaga tych samych czasów, rosnących numerów kroków,
ciągłych identyfikatorów i braku utraconych klatek. Po dopasowaniu rdzeni
w pierwszym pomiarze test zachowuje to samo przypisanie do końca.
Każdy wynik zawiera obie współrzędne położenia przed i po rozwinięciu
okresowości oraz lokalny ładunek. Flaga `--start-held-run` wymaga skryptu
oczekującego na Compute. Test porównuje jego treść z aktywnym skryptem
i subskrybuje monitor przed Solve. Osobno sprawdza, czy odebrano dane w
czasie pracy solvera. Wcześniej zakończony bieg służy wyłącznie do porównania
zapisanych pomiarów.

Dalsze szczegóły opisują [parametry zadań](../../guides/magnetic-texture-worker-parameters.md),
[przekroje FEM](native-fem-source.md) oraz [pomiar zbieżności i kosztu](numerics.md).
