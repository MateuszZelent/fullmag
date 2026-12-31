# Porównanie serii falowodu W0–W5

Porównywacz działa offline na ukończonych raportach `verify_magnetic_waveguide_series.py`. Wymaga rozstrzygniętych żądań, modeli, końcowych potwierdzeń uruchomienia i lokalnych archiwów Zarr. Ponownie odczytuje pola, odtwarza pomiary i sprawdza ich zgodność z raportami. Sprawdza też SHA modeli, żądań, archiwów i obu raportów dyspersji, tożsamość biegu, osobną kontrolę W1 z pułapką oraz ścisły tryb GPU FP64. Odczyt i hashowanie mogą objąć wiele GB danych.

Wskaż trzy katalogi z modelami i wynikami. Ścieżki raportów i rozstrzygniętych żądań mogą znajdować się poza tymi katalogami. Katalog widoczny dla solvera jest rodzicem trzech nazw serii. Przykład w powłoce WSL po ustawieniu `W` na checkout i `Q` na katalog kwalifikacji `qualification/stable`

Jeżeli archiwum zmieniło lokalizację po pomiarze dyspersji, dodaj do
poniższego polecenia `--recorded-calibration-root "$OLD_Q"`. Wartość
`OLD_Q` jest bezwzględną ścieżką hosta do pierwotnego wspólnego katalogu
`dispersion` i `dispersion_reverse`. Nie zmieniaj `--server-results-root`.
Skrypt czyta wyłącznie przeniesione pola. Odtwarza identyfikatory źródeł
z pierwotnej ścieżki, zachowując nazwy przebiegu, próby i zbioru danych.
Sprawdza też skrót zawartości uwzględniający pola, nośnik i czasy.
Inna ścieżka pierwotna lub zmieniona zawartość powoduje błąd.

Sprawdzono cztery źródła kalibracyjne i 24 archiwa właściwych przebiegów
po przeniesieniu. Próba bez wskazania pierwotnego katalogu została odrzucona.
Przy jego jawnym wskazaniu ponownie wyliczony raport trzech serii miał ten
sam SHA-256 co kontrola wykonana przed przeniesieniem
(`96cde9a2bbaa8c1a724d5359506cc066383a63595d394ab8f5a98639c5ba7d28`).
Ten skrót dotyczy powtórnego sprawdzenia na raportach z uzupełnionym
pochodzeniem każdej serii.

```bash
PYTHONPATH="$W/packages/fullmag-py/src" python3 -B \
  "$W/scripts/analysis/compare_magnetic_waveguide_series.py" \
  --repo-root "$W" \
  --server-results-root /opt/fullmag/script-output/magnetic_textures/qualification/stable \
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

## Co pokazały rzeczywiste próby FDM GPU z 29 grudnia 2026

Wymiary falowodu wynosiły 800 × 160 × 2 nm, a komórki 4 × 4 × 2 nm.
Użyłem materiału o magnetyzacji nasycenia 580 kA/m, stałej wymiany
15 pJ/m, anizotropii prostopadłej 0,78 MJ/m³ i tłumieniu 0,01.
Przebiegi W0–W5 trwały 800 ps. Solver wykonał 8000 kroków po 0,1 ps.
Zapisał stan początkowy i kolejne próbki co 1 ps. W1 z pułapką oraz
W1 z anteną po przeciwnej stronie mają osobne przebiegi. W porównaniu
W3 z tłem używam W1 z tą samą pułapką.

### Dwa przypadki, w których nie można wyciągnąć wniosku o ruchu

- Przy 18 GHz składowa wymuszenia wyjaśniała co najwyżej 0,21% wariancji
  w sześciu sondach pustego falowodu. To za mało, żeby na tej podstawie
  wyznaczać prędkość propagacji.
- Przy 62,5 GHz, 1,5 mT i międzyfazowym DMI 2,8 mJ/m² kontrola kierunku
  wypadła poprawnie. W2, W4 i W5 mają jednak po 19 próbek rdzenia na 801
  pól. Tylko W3 z pułapką daje 801 próbek. Niezależny odczyt pola potwierdził
  zanik odwróconej magnetyzacji w środku próbki w pierwszych 25 ps.
  Powtórzenie analizy na pełnych archiwach daje `measured_unqualified`.
  Nie należy raportować z tego przypadku przemieszczenia skyrmionu ani
  rozpraszania przez trwałą teksturę.

### Ponowna kalibracja obu kierunków

Do kolejnych prób wybrałem DMI 3,65 mJ/m² po osobnym sprawdzeniu przeżycia
rdzenia bez fali i pułapki. Dla tej zmiany powtórzyłem oba pomiary impulsowe
i przebiegi odniesienia pustego falowodu. W każdym pomiarze uzyskałem 401
klatek co 1 ps. W pierwszej kolumnie podaję planowaną częstotliwość napędu,
w drugiej częstotliwość analizowanego koszyka widma impulsu.

| Napęd [GHz] | Koszyk [GHz] | k w stronę +x [rad/nm] | k w stronę −x [rad/nm] |
|---:|---:|---:|---:|
| 60 | 59,8504 | 0,047753 | −0,047753 |
| 62,5 | 62,3441 | 0,057179 | −0,057179 |

Dla rozstawu sond 8 nm oba kierunki spełniają granicę 0,08 rad/nm
w badanym paśmie. Wynik dotyczy tej projekcji poprzecznej i tego materiału.
Znak nachylenia fazy nie określa kierunku przepływu energii.

| Pomiar impulsowy | SHA-256 raportu |
|---|---|
| +x | `7a4297d9727799c25824866ac1f41fef79871811c9dd16de051693f6543b3611` |
| −x | `63bed3690754f186b47c9ef36be61593083709bb986fb2cb4c214b224ab4e354` |

### Ruch względem kontroli W2

Porównanie obejmuje 24 niezależnie uruchomione zadania. W każdym zestawie
są W0, W1, W1 z pułapką, W1 z odwróconą anteną, W2, W3, W4 i W5.
Wszystkie trzy raporty przeszły dziewięć sprawdzeń pomiaru. W każdym z W2,
W3, W4 i W5 ciągły tor obejmował 801 próbek, od 0 do 800 ps. Wykonanie
solverów to FDM GPU FP64 w trybie strict. Analiza pól korzysta z CPU.

Przyjąłem oś s w kierunku +x również po odwróceniu anteny. Kolejne kolumny
podają składowe różnicy przemieszczeń przy 800 ps po odjęciu ruchu W2.
Jednostką wyniku jest pikometr.

| Częstotliwość [GHz] | Pole [mT] | Δs W4 [pm] | Δu W4 [pm] | Δs W5 [pm] | Δu W5 [pm] |
|---:|---:|---:|---:|---:|---:|
| 62,5 | 1,50 | −0,20005 | +0,66084 | −0,38426 | −0,43086 |
| 62,5 | 0,75 | −0,09570 | +0,23751 | −0,18061 | −0,06869 |
| 60,0 | 1,50 | +0,01671 | +0,25429 | −0,15934 | −0,08686 |

Zmiana znaku Δu po odwróceniu anteny wystąpiła w każdej parze. Różnice
są znacznie mniejsze od boku komórki 4000 pm. Nawet przy powtarzalnym
śledzeniu podkomórkowym porównanie wymaga dalszego zagęszczania siatki
przed interpretacją ilościową. Odróżniam reakcję względem W2 od przypisania
siły magnonowej. Brakuje niezależnego pomiaru strumienia pędu. Badanie
zależności od parametrów daje dwie sieczne, bez przedziału ufności.

### Rozpraszanie przy ruchomym i ograniczonym rdzeniu

Skrypt `scripts/analysis/measure_magnetic_waveguide_ports.py` odtwarza
kierunkowe składowe pola z sygnałów w wielu przekrojach. Dzieli amplitudę
składowej wychodzącej przez amplitudę w tym samym przekroju odpowiedniej
pustej kontroli. Każdy pomiar wymaga rozdzielenia obu kierunków, kontroli fazy,
jakości dopasowania w oknie i jawnej granicy |k| w paśmie z impulsu. Wymaga
również właściwego portu odniesienia i odpowiedniej serii tła. Wartości
bezwymiarowe w tabeli dotyczą amplitud pola. Do obliczenia współczynnika
transmisji mocy potrzebna byłaby normalizacja do strumienia energii.

| GHz | mT | Okno [ps] | W4 / W1 | W5 / W1 odwr. | W3 / W1 z pułapką |
|---:|---:|---:|---:|---:|---:|
| 62,5 | 1,50 | 401–600 | 0,50912 | 0,50913 | 0,97659 |
| 62,5 | 1,50 | 601–800 | 0,47543 | 0,47545 | odrzucono |
| 62,5 | 0,75 | 401–600 | 0,50918 | 0,50919 | 0,97436 |
| 62,5 | 0,75 | 601–800 | 0,47550 | 0,47550 | odrzucono |
| 60,0 | 1,50 | 401–600 | 0,70615 | 0,70614 | odrzucono |
| 60,0 | 1,50 | 601–800 | 0,76903 | 0,76901 | 1,15096 |

Dla częstotliwości 62,5 GHz wspólne okno wszystkich trzech porównań
to 401–600 ps, a dla 60 GHz jest nim 601–800 ps. W drugim oknie 62,5 GHz
odniesienie dla W3 przekracza dozwoloną resztę. Porównanie W4 i W5 pozostaje
dostępne. Zmiana wyników między oknami jest większa niż różnica amplitud
po zmianie kierunku. Nie ma podstaw do wnioskowania o różnej transmisji
w obu kierunkach na podstawie tej różnicy. Wartość większa od 1 przy 60 GHz dotyczy lokalnej
amplitudy względem pustej kontroli z pułapką. Dodatkowe pasmo 57,36 GHz
przy napędzie 62,5 GHz odrzucono z powodu przesłuchu i reszty dopasowania.
Sygnały nie potwierdzają w tym przypadku konwersji do pasma bocznego.

### Ponowny odczyt i tożsamość zbioru danych

Porównywacz sprawdza osobno skrót katalogu z API, identyfikator artefaktu
i identyfikator odczytanego pola w konkretnym etapie. Ten ostatni zależy
od ścieżki widzianej przez proces analizy. Po odczycie danych w WSL skrypt
odtwarza go dla przypiętej ścieżki kontenera, z tych samych zdekodowanych
klatek, czasów, geometrii i metadanych wykonania. Ścieżkę porównuje wcześniej
z deklaracją modelu i powiązaniem uruchomienia. Zastąpienie identyfikatora
pola identyfikatorem archiwum, zmiana etapu lub zbioru danych przerywa kontrolę.

| Raport | SHA-256 |
|---|---|
| 62,5 GHz, 1,50 mT | `ba3e9a082a25c538416cb441ff13d2d191645c7c1020144255bbb81c97148ab4` |
| 62,5 GHz, 0,75 mT | `068b42d625c83bae1ca39140132812c0b83b9ae87f0d22452a7252a88b9deb98` |
| 60 GHz, 1,50 mT | `3fd2dd4cb6d5fc5cc4d9460db14bbcb46f45f7617df60f41d1d1ccd3af727a4c` |
| Porównanie po ponownym odczycie | `cc29637b832354dd0af9719449a35137dd1ab54f29d02bdaa53e25dcd1150fec` |

W biegu W4 przy 62,5 GHz i 1,50 mT licznik transferów pełnego wektora
na potrzeby wszystkich obserwacji wskazał 3333 odczyty i 326 848 000 bajtów.
Licznik pełnego wektora w pętli obliczeniowej wskazał zero bajtów.
Pomiar obejmuje również inne obserwacje i nie izoluje kosztu monitora tekstur.

### Kontrola odległości sondy od rdzenia

Ponowny pomiar zespolonego ilorazu wymaga pełnego toru i promienia rdzenia.
W każdym oknie odległość środka od sondy pomniejszona o promień musi być
dodatnia i wynosić co najmniej 10 nm. Brak toru, niejednoznaczny rzut lub
niezgodny zegar uniemożliwia podanie ilorazu. Wynik zawiera minimalny
prześwit i powód odrzucenia dla każdej sondy. Próg jest warunkiem analizy,
nie oszacowaniem niepewności położenia. Starszy raport bez tych pól wymaga
ponownej analizy przed kwalifikacją okien.

W powtórzonym odczycie trzech serii po dwa kierunki, dwa okna i trzy sondy
dają 36 porównań. Wszystkie przeszły kontrolę prześwitu. Najmniejsza
odległość pomniejszona o promień wynosiła 116,71 nm. Ponowny odczyt
korzystał z oryginalnych identyfikatorów źródeł i już zmierzonych torów.
Pełna kontrola skryptów, archiwów, dyspersji, czasów i przekrojów dała
raport porównawczy SHA-256
`96cde9a2bbaa8c1a724d5359506cc066383a63595d394ab8f5a98639c5ba7d28`.

To kryterium sprawdza położenie względem sond. Wartości w tabeli dotyczą
osobnego dopasowania fal biegnących na wielu przekrojach. Lokalny iloraz
amplitud pojedynczej sondy może obejmować falę odbitą. Do interpretacji
nieliniowej służy [porównanie bikoherencji z kontrolą bez napędu](waves62-local-3ms.md).
