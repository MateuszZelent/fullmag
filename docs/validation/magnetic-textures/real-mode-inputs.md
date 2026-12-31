# Rzeczywiste wejścia do analizy modów tekstur

## Zakres pomiaru

Skrypt [verify_magnetic_texture_modes.py](../../../scripts/analysis/verify_magnetic_texture_modes.py)
czyta wyłącznie zapisane pola dwóch przebiegów kwalifikacyjnych oraz raport trajektorii
FeGe. Nie uruchamia solvera. Liczy ślady, widma diagnostyczne i projekcje kątowe
w stałym oknie wokół początkowej pozycji rdzenia. Pierwsza klatka jest stanem
odniesienia, którego równowagi nie potwierdzono. Ruch rdzenia i relaksacja mogą
wnosić składowe do projekcji. Interpretację wielkości opisuje
[nota 1080](../../physics/1080-topological-spin-texture-excitation-spectroscopy.md).

## Wcześniejsze zapisy diagnostyczne z 29 grudnia 2026

Pierwsza próba pary rdzeni pochodzi sprzed naprawy duplikatu końcowego.
[Powtórzenie po poprawce](two-cores.md) zawiera 17 klatek w obu trybach.

| Wejście | Pomiar | Granica interpretacji |
| --- | --- | --- |
| `two_cores_cpu_live.zarr`, etap `drive_opposing` | 18 zapisów przez 320 ps, dwa ślady po 18 próbek, $Q$ od −1 do −0,97782 | Końcowy zapis powtarza pole z 320 ps. Po usunięciu identycznego duplikatu pozostaje 17 próbek co 20 ps. |
| Ten sam przebieg, oba rdzenie | Maksimum lokalnego DFT przy 11,765 GHz, $m=0$, czystość 0,99919, pokrycie pierścieni 0,99662 | Projekcja pojedynczego koszyka DFT ma charakter diagnostyczny. Brakuje niezależnej kontroli równowagi, zbieżności i izolacji modu. |
| `fdm_gpu.zarr`, etap `dynamics` | 5 klatek przez 16 fs, jeden ślad, $Q$ około −0,999959 | Za mało próbek do klasyfikacji widmowej. Częstotliwość Nyquista 125 THz nie oznacza rozdzielczości w zakresie GHz. |
| `fig3_5.skyrmion.json` | 151 pozycji przez 15 ns, odstęp około 100 ps | Brak pól przestrzennych. Po interpolacji niewielkich odchyleń czasu maksimum widma trajektorii wypada w pierwszym koszyku 66,2 MHz, obejmującym mniej niż jeden okres w oknie. |

Dla CPU rozdzielczość koszyków DFT wynosi około 2,94 GHz, a odwrotność
czasu obserwacji 3,125 GHz. Maksimum widma trajektorii po usunięciu trendu
leży w pierwszym koszyku i nie rozstrzyga o częstości oscylacji. Wagi
nakładania z jednorodnym polem RF opisują geometrię projekcji, bez pomiaru
pochłaniania. Dla CPU waga $x$ wynosi około $2,46\cdot10^{-5}$, a $y$
około $1,20\cdot10^{-6}$. W tych starszych zapisach brakuje pary niezależnych odpowiedzi
zespolonych $x/y$ lub pełnego tensora podatności. Dychroizm pozostaje
niedostępny. Nie wyznaczono tłumienia ani czasu życia modu.

## Odtworzenie

Z katalogu głównego repozytorium wybierz nową ścieżkę wyniku.

~~~sh
PYTHONPATH=packages/fullmag-py/src OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 \
  /usr/bin/python3 -B scripts/analysis/verify_magnetic_texture_modes.py \
  --output /tmp/real-mode-inputs-new.json
~~~

JSON zawiera czasy, rozmiary próbkowania, identyfikatory źródeł, sumy SHA-256
zawartości Zarr i raportu FeGe, pozycje szczytów oraz jawne ograniczenia.
Sumę Zarr oblicza się z posortowanych nazw względnych, długości i bajtów plików.
Względne odchylenia odstępu czasu do 1% są jawnie interpolowane liniowo.
Sprzeczne duplikaty i większe przerwy blokują widmo. W analizie lokalnej
wyklucza się składową stałą i koszyk Nyquista.

## Pomiar odpowiedzi na dwie amplitudy

W sześciu przebiegach FDM GPU FP64 w grupie testowej z 29 grudnia 2026
(bramka DEV `4d9d5fb3b31544a1bd3cae808ec8bd0a`) zmierzono odpowiedź
próbki 96 × 96 × 3 nm z pojedynczym skyrmionem. Dla każdej amplitudy
użyto niezależnej kontroli i dwóch jednorodnych impulsów trójkątnych,
wzdłuż X i Y. Impuls trwał 40 ps i osiągał maksimum w 20 ps. Pole stałe
wynosiło 50 mT, a DMI 3,65 mJ/m². Po etapie relaksacji każda symulacja
wykonała 20 000 kroków RK4 po 100 fs. Zapis obejmuje 1001 próbek
od 0 do 2 ns co 2 ps. Ostatnia próbka występuje jeden raz.

| Amplituda [mT] | Próba | Identyfikator wykonania |
|---|---|---|
| 1 | `control` | `run-live-aaf59de9609ea7092956be7755f18282ece6f71090f9ce689b3ba0feb8d3c354` |
| 1 | `drive_x` | `run-live-78e7015e3670408e6e6d49be923c8d392ac0b1bce1438a14b8add7119c5fa759` |
| 1 | `drive_y` | `run-live-eb77f6773167f60635305f2eb516b8fd4d0c1f5c0fd7643dc78a6f55ded03738` |
| 0,5 | `control` | `run-live-a857409cb055d1c5dd04807705df2e5d1b37b4eee9c4d912089d591bca3632af` |
| 0,5 | `drive_x` | `run-live-29f0ef992c0e5306da82b0df462e7e2024ea8c9cab7c6936ccc4c6722ab3554b` |
| 0,5 | `drive_y` | `run-live-b92940762bb3dad6a514ebeebe990e08258a47385d252e906b8fb6f3c1ab1ef5` |

Do analizy użyto zmierzonych `m` i `H_drive`. Pola mają różny układ
składowych w plikach. Program odczytuje każde na podstawie jego metadanych.
Po odjęciu kontroli program oblicza średnią odpowiedź próbki i rozwiązuje
układ dwóch wymuszeń zespolonych przy konwencji `exp(+iωt)`.
W obu kontrolach wszystkie próbki magnetyzacji są identyczne. Maksymalny
dryf RMS względem pierwszej klatki wyniósł 0,01879 przy limicie 0,02.
W 0, 1 i 2 ns dla wszystkich sześciu przebiegów potwierdzono pojedynczy
rdzeń z Q między −0,950045 a −0,950036. To kontrola w trzech chwilach.
Wcześniejszą próbę z DMI 3,0 mJ/m² wykluczono po utracie rdzenia.

W paśmie od 3 do 20 GHz obie serie mają 34 wspólne punkty DFT
od 3,4965 do 19,9800 GHz. Odstęp wynosi 0,4995 GHz. W żadnym z nich
nie trzeba było odrzucać wyniku z powodu słabego wymuszenia lub ujemnych
strat. Największa różnica tensorów, liczona jako norma Frobeniusa różnicy
podzielona przez większą z obu norm, wynosi 2,72 × 10⁻⁸ przy progu 0,1.
Dla 1 mT dychroizm rośnie z 0,12846 do 0,73194 między skrajnymi punktami.
Są to wyniki dla całej próbki w oknie 2 ns. Obie amplitudy dają zgodną
odpowiedź w tym zakresie. Nie ustalono zbieżności względem czasu obserwacji
i siatki, równowagi po relaksacji ani lokalnego charakteru modów.

### Powtórzenie pomiaru

Ustaw `HOST` na nowy katalog roboczy hosta, a `SERVER` na odpowiadający mu
bezwzględny katalog widoczny dla solvera. Użyj osobnych podkatalogów
`probe_full` i `probe_half`. Uruchom
`scripts/analysis/prepare_magnetic_driven_smoke.py` z argumentami
`--output-dir "$HOST/$case_name" --results-dir "$SERVER/$case_name"`
i `--amplitude-b-mt 1` albo `--amplitude-b-mt 0.5`.
Uruchom każdą trójkę skryptów w grupie odpowiedniego checkoutu.
Zachowaj końcowe potwierdzenia wykonania jako `activations/<nazwa>.json`
obok skryptów. Przerwane zadanie, różne siatki lub powtórzone identyfikatory
nie przejdą kontroli. Poniższe polecenie porównuje gotowe zapisy.

~~~sh
PYTHONPATH=packages/fullmag-py/src OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 \
  /usr/bin/python3 -B scripts/analysis/compare_magnetic_driven_smoke.py \
  --high-models-dir "$HOST/probe_full" --high-activation-dir "$HOST/probe_full/activations" \
  --high-local-results-dir "$HOST/probe_full" --high-server-results-dir "$SERVER/probe_full" \
  --low-models-dir "$HOST/probe_half" --low-activation-dir "$HOST/probe_half/activations" \
  --low-local-results-dir "$HOST/probe_half" --low-server-results-dir "$SERVER/probe_half" \
  --output "$HOST/drive-linearity.json"
~~~

SHA-256 raportu z tego pomiaru wynosi
`d15049fc25c0b837b53d1f24d3b0fa15dd1a29caef7f0a3cdb94600091dffff3`.
Panel **Driven response, RF and Floquet evidence** sprawdza sumę pliku.
Raport z niezależnych symulacji pozostaje oddzielony od otwartej sceny.

## Profil na podstawie 801 klatek falowodu W4

Dla przebiegu `run-live-de36bd63d8940b6f3255344d5cecb05b5705681daee59558abf084f62c02aaa9`
z serii 62,5 GHz zweryfikowano tor, 51 264 ważne wartości mapy (801 × 64),
maski i widma (11 × 64 × 65) z binarnych bloków API. Niezależne dopasowanie
QR do pól z Zarr potwierdziło profil zespolony dla obu konwencji fazy.
Częstotliwość wymuszenia wyjaśnia tylko 0,286% zmienności całego pola,
więc dla tej częstości nie przyjęto klasyfikacji. Dla 7,5 GHz dopasowanie
wyjaśnia 72,23%, w porównaniu z 72,41% dla szóstego prążka DFT
z pierwszych 800 próbek. W obu konwencjach dominująca składowa ma
`m = 0`, `n_r = 0` i czystość 0,99959. Pojedyncza płaszczyzna nie określa
`n_z`. Klatka odniesienia pochodzi z początku zapisu. Profil może
obejmować relaksację i ruch rdzenia, więc nie dowodzi istnienia modu własnego.

Druga kontrola porównała macierz bikoherencji z API z obliczeniem z archiwum
dla składowej X w stałej komórce `[y,x] = [20,99]` i zapisanego pola
wymuszającego. W 11 oknach maksymalna różnica dla macierzy 65 × 65
wyniosła zero. Spośród jednego kandydata nie potwierdzono żadnego rozpadu.
[Porównanie z kontrolą W2](waves62-local-3ms.md) wyjaśnia ograniczenie.
Do odtworzenia służą kolejno
[verify_magnetic_waveguide_modes.py](../../../scripts/analysis/verify_magnetic_waveguide_modes.py)
i [verify_magnetic_waveguide_readout.py](../../../scripts/analysis/verify_magnetic_waveguide_readout.py).
Wynik pierwszego programu przekaż jako `--mode-evidence` do drugiego.
Oba wymagają tego samego źródła i tej samej sesji API.

## Dalsza kwalifikacja widm niskoczęstotliwościowych

Dłuższe pomiary powinny zachować obie kontrole, próbkowanie zapisanego pola
i ocenę dryfu. Zbieżność należy sprawdzić także dla zmienionej siatki.

Przykładowy cel dla pasma od 1 GHz obejmuje 10 ns obserwacji, co daje
odstęp koszyków około 0,1 GHz. Zapis co 5 ps daje częstotliwość Nyquista
100 GHz. Wymuszenie musi mieć mierzalną moc w badanym paśmie, a częstotliwości
o małym sygnale wejściowym należy odrzucić. Taki przebieg nadal wymaga
sprawdzenia zależności od siatki, czasu i amplitudy. Dane z tej sekcji są
projektem pomiaru, a nie wynikiem wykonanej symulacji.
