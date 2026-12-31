# Kontrola raportu z pomiaru tekstur

## Co odrzucał PowerPoint

29 grudnia 2026 sprawdziliśmy plik pobrany przez API po pomiarze pojedynczego
skyrmionu w FDM GPU. Zgadzają się rozmiar, suma kontrolna i powiązania
czterech slajdów z notatkami. PowerPoint 16.0 odrzucił plik z błędem
`0x80070570`. Prezentacja kontrolna w tym samym katalogu otworzyła się.

Zmieniając osobno części OOXML tego samego pomiaru, uzyskaliśmy następujące
wyniki. Liczba stylów odnosi się do każdej z czterech list w `a:fmtScheme`.

| Style | Motyw wzorca notatek | Odczyt w PowerPoint 16.0 |
|---|---|---|
| Jeden wpis na listę | Wspólny z wzorcem slajdów | Błąd |
| Trzy wpisy na listę | Wspólny z wzorcem slajdów | Błąd |
| Jeden wpis na listę | Oddzielna część pakietu | Błąd |
| Trzy wpisy na listę | Oddzielna część pakietu | Otwarto 4 slajdy |

Kontrola wyeksportowała cztery obrazy 1440 × 810. Plik pozostał otwarty
tylko do odczytu. SHA-256 przed otwarciem i po zamknięciu był ten sam.

## Powtórzenie z innym pomiarem

Po zmianie generatora utworzyliśmy raport z 34 rekordów dwóch rdzeni
w FDM CPU. PowerPoint wyświetlił wszystkie cztery slajdy. Rozdzielenie
paneli dla współrzędnych u oraz v pozwala odczytać ruch poprzeczny rzędu
0,06 nm mimo rozstawu rdzeni około 70 nm. Numery torów na wykresie odpowiadają
kolejności w tabeli. Notatki przechowują identyfikatory źródłowe.

| Element | Identyfikator |
|---|---|
| Commit generatora | `7c83313505c8c4966f8e3b6c497ca2944efb602c` |
| Bieg z dwoma rdzeniami | `run-live-1652a999ec27d82c99f06edebb2c833e56e62298fd692e174a3f410212a1b576` |
| SHA-256 raportu diagnostycznego | `2c633c451255eac299a3194628affd53f5bd7b5ccd30811f67f280ed940fb3aa` |

W tym wcześniejszym manifeście pomiaru pole urządzenia miało wartość
`unknown`. Kolejna kontrola odczytuje `execution_resolution` z atrybutów
pola magnetyzacji. Dla tej samej pary w katalogu i w ZIP potwierdza FDM CPU,
a dla pojedynczego rdzenia FDM GPU. Oba wykonania miały ustawienia
`double` i `strict`. Skrypt odtwarzający pomiar zachował czasy, współrzędne
i ładunki wszystkich próbek.

## Eksport sprawdzonego pomiaru przez API

[Raport dwóch rdzeni](../../../public_docs/site/_static/tutorials/magnetic-textures/two-cores.pptx)
pochodzi z pełnego [pomiaru 17 klatek](two-cores.md). Wykresy osi u i v mają
oddzielne skale. Weryfikacja obejmowała tabelę początkowych położeń, opis
FDM CPU w trybie `strict`, ponowny odczyt przez `report_id` oraz porównanie
plików z API i z katalogu wyników. Każdy z czterech slajdów ma własne
notatki z identyfikatorem wyniku. Wykres pochodzi z danych pomiarowych,
bez dołączania zrzutów UI. Sprawdzono składnię XML, odwołania, zgodność
skrótu z potwierdzeniem API i renderowanie czterech stron w PowerPoint 16.0.
SHA-256 pliku o rozmiarze 99 518 bajtów wynosi
`8544deee596eb46da028a5d683d4b97f874a038e03c71e3434923c6a5f078887`.

## Raport ze zrzutami na żywo i po odtworzeniu

Po [próbie w przeglądarce](browser.md) wywołano eksport z dwiema
oryginalnymi ilustracjami. Raport ma sześć slajdów, sześć notatek i trzy
obrazy. Ostatnie dwa slajdy przedstawiają wykres w czasie pracy solvera
i wykres po odczycie Zarr. Grafika położenia w dwóch kierunkach pochodzi
z pomiarów. Bajty ilustracji w `ppt/media` są zgodne z przekazanymi PNG.
Rozmiar pobranego raportu wyniósł 140 449 bajtów, a jego SHA-256 wynosi
`c7eb7bef7c76d18c3861986a59e42a89676c3967381a66ef26ed426edf2916a0`.
PowerPoint 16.0 odczytał wszystkie slajdy i zapisał ich obrazy.
Po zamknięciu plik źródłowy zachował ten sam skrót.

## Jak odtworzyć kontrolę

Uruchom `test_texture_report_job.py` i `test_texture_report_pptx.py` w pakiecie
Pythona. Dwa testy modyfikują wyłącznie XML poprawnego raportu i oczekują
odrzucenia przed publikacją. Pozostałe sprawdzają między innymi zależność
rysunku od wybranego modu, zgodność ustawień porównywanej serii, całe
notatki i sumy kontrolne obrazów.

Następnie otwórz plik pobrany z API w programie do prezentacji. Sprawdź każdy
slajd w widoku pokazu i widoku notatek. W przypadku dwóch rdzeni porównaj
pierwszą tabelę, oba wykresy i ostatnią próbkę z plikiem CSV. Zmiana
położenia próbki powinna zmienić wykres oraz jego sumę kontrolną. Dla
zrzutów Control Room porównaj zawartość `ppt/media` z obrazem wskazanym
w potwierdzeniu eksportu.
