# Rzeczywiste wejścia do analizy modów tekstur

## Zakres pomiaru

Skrypt [verify_magnetic_texture_modes.py](../../../scripts/analysis/verify_magnetic_texture_modes.py)
czyta wyłącznie zapisane pola dwóch przebiegów kwalifikacyjnych oraz raport trajektorii
FeGe. Nie uruchamia solvera. Liczy ślady, widma diagnostyczne i projekcje kątowe
w stałym oknie wokół początkowej pozycji rdzenia. Pierwsza klatka jest stanem
odniesienia, którego równowagi nie potwierdzono. Ruch rdzenia i relaksacja mogą
wnosić składowe do projekcji. Interpretację wielkości opisuje
[nota 1080](../../physics/1080-topological-spin-texture-excitation-spectroscopy.md).

## Wyniki z 29 grudnia 2026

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
około $1,20\cdot10^{-6}$. Brakuje pary niezależnych odpowiedzi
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

## Brakująca kwalifikacja

Potrzebny jest izolowany skyrmion po potwierdzonej relaksacji, kontrola bez
wymuszenia oraz dwa przebiegi z niezależnym wymuszeniem w płaszczyźnie
o wspólnym stanie początkowym i odniesieniu fazy. Należy zapisać rzeczywiste
przebiegi pola i magnetyzacji, sprawdzić liniowość na co najmniej dwóch
amplitudach i zachować informację o geometrii oraz kroku czasu.

Przykładowy cel dla pasma od 1 GHz obejmuje 10 ns obserwacji, co daje
odstęp koszyków około 0,1 GHz. Zapis co 5 ps daje częstotliwość Nyquista
100 GHz. Wymuszenie musi mieć mierzalną moc w badanym paśmie, a częstotliwości
o małym sygnale wejściowym należy odrzucić. Taki przebieg nadal wymaga
sprawdzenia zależności od siatki, czasu i amplitudy. Dane z tej sekcji są
projektem pomiaru, a nie wynikiem wykonanej symulacji.
