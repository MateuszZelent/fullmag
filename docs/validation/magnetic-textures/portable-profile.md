# Kwalifikacja przenośnego profilu analizy

Skrypt sprawdza przeniesienie archiwum FDM Zarr ZIP i wznowienie analizy dwóch
rdzeni. Wymaga pakietu Python Fullmag z zależnościami analizy tekstur oraz
obsługi `portable_identity` w czytniku Zarr. Obiekt i etap muszą mieć jawne
potwierdzenie w źródle. Próba wymaga dwóch ciągłych śladów bez luk.

## Uruchomienie

W środowisku Python z zależnościami Fullmag ustaw ścieżkę archiwum, identyfikatory
etapu i obiektu oraz nowy katalog wynikowy. Katalog wynikowy nie może istnieć.

~~~bash
python3 -B scripts/analysis/qualify_magnetic_portable_profile.py "$ARCHIVE" \
  --stage "$STAGE" --object "$OBJECT" --plane xy \
  --checkpoint-frames 5 --output-dir "$NEW_OUTPUT"
~~~

Wynikiem są `analysis.textures.zip` i `measurements.json`. Opcjonalne
`--package-root` wskazuje katalog źródeł pakietu Python, a powtarzalne
`--dependency-root` pozwala wskazać katalogi z już zainstalowanymi
zależnościami. Skrypt nie instaluje pakietów. Potrzebuje dodatkowego miejsca na
kopię archiwum i wyniki pośrednie w katalogu tymczasowym.

Skrypt otwiera źródło z jawną tożsamością przenośną, wykonuje pełną analizę,
zapisuje przerwany prefiks i wznawia go z kopii źródła pod inną nazwą.
Sprawdza odrzucenie brakującego obiektu, zmienionej recepty, tożsamości i
pierwszej klatki. Porównuje rekordy pełnego wyniku, wznowienia i odczytanego
ZIP oraz wybrane okno sekwencji. Sprawdza też sumę SHA-256 źródła przed i po
próbie. Czasy są w sekundach, pozycje w metrach, prędkości w m/s, a lokalny
ładunek Q jest bezwymiarowy.

Tożsamość Zarr wiąże wszystkie zdekodowane klatki, czas, wybór danych,
geometrię, maskę i metadane pochodzenia. Pełny odczyt ponownie sprawdza
zawartość. Wznowienie porównuje również konfigurację i zapisane pola
tożsamości. Pierwotna lokalizacja pozostaje w metadanych wyniku, a kolejne
zweryfikowane lokalizacje są zapisywane w historii. Archiwum analizy może
zawierać lokalne ścieżki i metadane źródła. Przed udostępnieniem sprawdź jego
zawartość. Zapisane sesje i wyniki Study zachowują własne zasady tożsamości.
Opcja przenośna dotyczy obecnie pól FDM w Zarr.

## Co chroni wznowienie

Każdy ukończony fragment zapisuje odcisk próbek wejściowych. Sprawdzane są
również jakość i powody odrzucenia, energia, jednostki, geometria i rzeczywista
magnetyzacja. Sama zgodność numerów klatek i czasu nie wystarcza do wznowienia.
Starszy nieukończony checkpoint bez tych informacji wymaga nowej analizy
w osobnym katalogu. Zapisany pełny wynik nadal można otworzyć.

Nowe archiwa wiążą kompletność i zakres wyniku z manifestem. Dodatkowe sumy
obejmują topologię, kontury, luki i pochodzenie. Starsze archiwa v1 nie mają
dowodu integralności geometrii. Sumy wykrywają niezgodność danych z zapisanym
manifestem. Nie potwierdzają autorstwa pliku.

Ponowny pomiar na przeniesionej kopii źródła pary po zmianie formatu
checkpointu odtworzył pełny wynik po przerwaniu na pięciu klatkach.
Zmiana identyfikatora, recepty, pierwszej próbki lub usunięcie obiektu
zablokowały odczyt bądź wznowienie.

## Zakres izolacji

Proces analizy działa z nowym `HOME` i katalogiem roboczym utworzonymi przez
`tempfile`. Uruchomienie z `-I -S -B` pomija ustawienia użytkownika i
inicjalizację modułu `site`. Skrypt przekazuje jawne katalogi pakietów.
Hak audytu Pythona ogranicza otwieranie plików do źródła, profilu oraz
katalogów bibliotek. Blokuje też operacje sieciowe, uruchamianie procesów i
modyfikacje plików poza profilem na poziomie zdarzeń audytu Pythona.

Hak nie jest izolacją systemową. Nie ogranicza kodu natywnego, wywołań
systemowych poza zdarzeniami audytu ani zużycia zasobów. Dla niezaufanych
danych potrzebna jest osobna izolacja systemowa. Po zwykłym zakończeniu
`tempfile` usuwa profil wraz z kopią źródła i wynikami pośrednimi.

## Wynik sprawdzenia

Na zapisanym biegu FDM CPU sprawdzono 17 klatek od 0 do 320 ps. Dwa ślady
miały po 17 próbek. Q obu rdzeni zmieniło się z −1 do około −0,977822.
Przesunięcia w osi x wyniosły około ±0,879378 nm, a średnie prędkości
±2,74805 m/s. Prefiks obejmował pięć klatek, a okno sekwencji 2–4 sześć
próbek. Wznowienie z przeniesionej kopii oraz odczyt ZIP dały zgodne rekordy.
Próby zmiany wejścia i recepty zostały odrzucone. Źródło zachowało swoją
sumę SHA-256.

To sprawdzenie odczytu i przenośności analizy. Nie kwalifikuje zbieżności
solverów ani modelu oddziaływania rdzeni.
