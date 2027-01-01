# Weryfikacja lokalnych reguł FEM i geometrii woodpile

Próby wykonano w grupie Compose `fullmag-worktree-fullmag-4121bd06141fec66`.
[Rejestr zmian](../superpowers/plans/2026-12-18-mesh-ui-woodpile.md) zawiera
identyfikatory źródeł. [Procedura](../../tests/fem_woodpile_validation/README.md)
podaje recepty, a [nota naukowa](../physics/woodpile-geometry.md) równania,
tolerancje i ograniczenia. Instrukcje użytkownika obejmują
[Control Room](../../public_docs/site/frontend/meshing/woodpile.md)
i [Python](../../public_docs/site/python-api/meshing/fem/local-rules.md).

## Czy maleją elementy w wybranym węźle?

W Gmsh 4.15.2 dołożenie sfery o promieniu 20 nm z celem 2 nm i przejściem
10 nm zmniejszyło medianę w środku o 60,3%. Na ośmiu pozostałych
skrzyżowaniach zmiana mieściła się w przedziale od −2,8% do +5,1%.
Obie wartości spełniają progi 20% i 15%. Tło w magnesie wynosiło 5 nm,
w powietrzu 30 nm. Wciśnięcie wynosiło 2 nm przy wysokości 20 nm.

Każda liczba w poniższej tabeli jest medianą najdłuższej krawędzi Tet4
w nm wśród elementów magnetycznych ze środkiem ciężkości w promieniu
12 nm od skrzyżowania. Kolejność to numery prętów w warstwach 0 i 1.

| Wybór | 0/0 | 0/1 | 0/2 | 1/0 | 1/1 | 1/2 | 2/0 | 2/1 | 2/2 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| A, tło | 8,792 | 8,570 | 8,521 | 8,196 | 8,351 | 8,284 | 8,276 | 8,296 | 8,315 |
| B, środek | 8,787 | 8,357 | 8,436 | 8,617 | **3,316** | 8,474 | 8,277 | 8,345 | 8,085 |
| D9, wszystkie | 3,314 | 3,289 | 3,294 | 3,305 | 3,299 | 3,325 | 3,316 | 3,320 | 3,284 |
| D8, wyjątek 0/0 | **8,454** | 3,289 | 3,297 | 3,296 | 3,310 | 3,309 | 3,321 | 3,290 | 3,322 |

W D8 i D9 raport wykazał odpowiednio osiem zastosowań i jedno wykluczenie
oraz dziewięć zastosowań. Każdy punkt aktywny miał pomiar. W D8 najsłabszy
element magnesu miał znacznie niższy wskaźnik jakości niż w D9. Trafność
wyboru i jakość elementów trzeba oceniać osobno.

## Jak działa Edge na dwóch bryłach i na krzywej po Union?

Kontrola Gmsh `8f65532e1476419a97f8f674d84418d0` objęła 240 testów.
Poniższe dwa pomiary wykonał [test CAD](../../packages/fullmag-py/tests/test_cad_measurements.py).
Dla dwóch sześcianów o boku 60 nm, oddzielonych o 15 nm, mierzono
odstępy między kolejnymi węzłami Tet4 na środkowej połowie krawędzi.
W kolumnach podano mediany w nm i liczby odcinków w nawiasach.
Kolumna „Cel” śledzi tę samą krawędź pierwszej bryły, również przy wykluczeniu.

| Wybór | Trafienia | Cel | Pierwsza bryła | Druga bryła | Węzły / Tet4 | Budowa [s] |
|---|---:|---:|---:|---:|---:|---:|
| Tło | 0 | 12,00 (3) | 12,00 (36) | 12,00 (36) | 1 608 / 7 647 | 4,86 |
| Jedna | 1 | 1,50 (20) | 10,49 (57) | 12,00 (36) | 3 451 / 19 087 | 11,46 |
| Wszystkie | 24 | 1,50 (20) | 1,50 (240) | 1,50 (240) | 35 262 / 217 332 | 125,63 |
| Bez celu | 23 | 7,31 (5) | 1,50 (225) | 1,50 (240) | 34 005 / 209 407 | 125,88 |

Spadek na celu wyniósł 87,5%. Druga bryła zachowała tło przy wyborze
pojedynczym. Wykluczenie dało odcinki 4,87 razy dłuższe niż przy
zaznaczeniu wszystkich. Sąsiednie krawędzie nadal wpływają na rozmiar.
Seria trwała 279,62 s przy szczycie RSS 410,17 MiB.

Na dwóch prostopadłych prętach mierzono najdłuższe krawędzie różnych
magnetycznych Tet4 o centroidach najbliższych próbkom krzywej. Na końcach
pierwszego pręta użyto sześciu oddalonych sond. Obie pary kolumn zawierają
mediany przed i po zastosowaniu reguły. Rozpiętość pionowa łuków jest
równa wciśnięciu. Maksymalna bezwymiarowa reszta kwadratowych równań obu
elips nie przekroczyła 2,47 × 10⁻⁷. Po zmianie rozstawu zachowano ręczne
powiązanie łuku i cztery trafienia filtra przecięć.

| Wciśnięcie [nm] | Blisko [nm] | Liczba Tet4 w sondzie | Daleko [nm] | Węzły | Wszystkie Tet4 | Budowa [s] |
|---|---:|---:|---:|---:|---:|---:|
| 5 | 18,39 → 2,30 | 31 → 122 | 22,01 → 21,52 | 1 503 → 5 181 | 7 149 → 29 994 | 7,93 → 18,19 |
| 3 | 17,04 → 2,29 | 23 → 113 | 21,89 → 19,05 | 1 525 → 4 535 | 7 248 → 26 022 | 5,28 → 16,57 |

Seria trwała 49,23 s. Wspólny proces zgłosił ten sam szczyt RSS
410,17 MiB. Obie serie zmieściły się w limitach 600 s i 4096 MiB.
Weryfikacja przebiegała bez zastępczego generatora.

## Rozdzielczość i koszt

Wiersze obejmują wyłącznie zakończone pomiary siatki. N oznacza wszystkie
węzły, czyli skalarne stopnie swobody P1 przed ograniczeniami. Kolejne dwie
kolumny podają liczby Tet4 w magnesie i powietrzu oraz węzły należące do
magnesu. Statystyki krawędzi dotyczą środkowego skrzyżowania, w R1 w oknie
200 nm. Jakość to minimum miary mean ratio, osobno w obu domenach.
Czas obejmuje najpierw samą budowę, następnie pełny proces z analizą.
RSS to szczyt pamięci procesu, bez pamięci GPU. Wartości w tabeli zachowują
kropkę dziesiętną z raportów JSON.

| Próba | N | Tet4 M / pow. | N w M | Mediana / p95 [nm] | Jakość M / pow. | Czas [s] | RSS [MiB] | Objętość M [nm³] |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| A | 20478 | 64731 / 55907 | 15876 | 8.351 / 9.199 | 0.02224 / 0.02780 | 11.07 / 15.09 | 241.1 | 1554598 |
| B | 24991 | 89634 / 59716 | 20113 | 3.316 / 3.719 | 0.01728 / 0.01469 | 13.32 / 17.49 | 292.6 | 1554691 |
| C1 | 50200 | 243367 / 66243 | 44963 | 1.655 / 1.875 | 0.01116 / 0.02228 | 24.23 / 31.35 | 436.0 | 1554813 |
| D9 | 59994 | 289550 / 81171 | 54126 | 3.299 / 3.733 | 0.01975 / 0.02100 | 29.13 / 36.70 | 497.2 | 1555534 |
| D8 | 55567 | 263117 / 79399 | 49723 | 3.310 / 3.745 | 0.00231 / 0.02556 | 27.06 / 34.49 | 462.0 | 1555558 |
| E | 185339 | 926577 / 209749 | 177984 | 3.273 / 3.733 | 0.01422 / 0.00720 | 113.10 / 139.89 | 1193.6 | 1570599 |
| F-gap-mesh | 21351 | 66046 / 59512 | 16633 | 8.084 / 9.373 | 0.03257 / 0.03903 | 10.16 / 14.17 | 245.0 | 1564341 |
| R1 | 85495 | 153280 / 359704 | 45103 | 16.032 / 18.804 | 0.03009 / 0.01258 | 42.43 / 48.46 | 658.9 | 376256470 |

W B liczba węzłów wyniosła 13,5% liczby w E. Obie mediany w środku
różniły się o około 1,3%, lecz objętości magnetyczne różniły się o 1,0%.
Próby mierzą różne dyskretyzacje tej samej geometrii. Z porównania
samych median nie wynika równoważność fizyczna. W tych siatkach nie
stwierdzono żadnego odwróconego ani zdegenerowanego Tet4.

W kolejnych seriach tylko proces nadzorujący może stwierdzić
`budget_exceeded`. Dołącza limity oraz `limits_exceeded` wskazujące
czas (`elapsed_s`), szczyt pamięci procesu (`peak_rss_bytes`) lub oba
pomiary. Niepotwierdzona deklaracja procesu pomiarowego ma status błędu
i nie może zwolnić z porównania globalnego. Dla prób samej siatki log
stderr rejestruje również początek każdej próby OCC. Algorytm żądany
w konfiguracji nie dowodzi, który algorytm pracował w chwili przerwania.
Budżet podstawowy pozostaje równy 600 s i 4096 MiB na przypadek.

W pierwszej serii C przy 0,5 nm proces przekroczył 4096 MiB po 226 s.
To pomiar przerwanego procesu, bez wyniku dla siatki. W F przy przejściu
do szczeliny lub styczności próba ponownego użycia poprzedniej reguły
zakończyła się oczekiwanym błędem przypisania. W nowej siatce szczeliny
2 nm sześć prętów tworzyło sześć składowych, żadna z czterech przekątnych
w każdym z dziewięciu węzłów nie przecinała materiału w płaszczyźnie środkowej.

## Mniejsza strefa i duże macierze

Po zgrupowaniu pól ponowienie C0.5 przy promieniu 20 nm zatrzymało się na
limicie pamięci po 228,81 s. W osobnej serii Compact zmniejszono promień
do 10 nm na wszystkich trzech poziomach. Pozostały te same parametry
geometrii, przejście 10 nm oraz okno pomiaru rdzenia 12 nm. Nie należy
łączyć jej z pierwotnym B w jednym porównaniu zbieżności. W D256 i D289
tło wynosiło 8 nm, cel 3 nm, promień 12 nm. Dane poniżej obejmują
skrzyżowanie najbliższe początkowi układu, w D256 o współrzędnych
(−45, −45, 0) nm. Pełne pokrycie oceniono oddzielnie.

| Próba | N | Tet4 M / pow. | N w M | Mediana / p95 [nm] | Jakość M / pow. | Czas [s] | RSS [MiB] | Objętość M [nm³] |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Compact-B | 21297 | 69886 / 55770 | 16703 | 3.417 / 4.211 | 0.02224 / 0.02375 | 26.56 / 33.69 | 264.7 | 1554521 |
| Compact-C1 | 25140 | 94271 / 55907 | 20550 | 1.708 / 2.430 | 0.02224 / 0.05235 | 12.88 / 17.01 | 284.3 | 1554639 |
| Compact-C0.5 | 41463 | 212134 / 42396 | 38818 | 0.900 / 1.481 | 0.01094 / 0.00530 | 28.48 / 34.64 | 396.4 | 1554660 |
| D256 | 305985 | 1108428 / 740782 | 243737 | 5.045 / 5.844 | 0.01555 / 0.00655 | 318.72 / 349.49 | 2177.3 | 46069786 |
| D289 | 344896 | 1249171 / 835518 | 274814 | 4.978 / 5.758 | 0.00983 / 0.00602 | 368.88 / 403.03 | 2479.1 | 52017328 |

W D256 i D289 generator odrzucił wynik HXT z powodu degeneracji.
W obu raportach zapisano `conformal_occ_hxt_degenerate_retry_delaunay`.
Ostateczne siatki powstały algorytmem 1 przy żądanym 10. Miały po jednej
spójnej składowej każdego materiału i nie zawierały niewłaściwie
zorientowanych ani zdegenerowanych Tet4. Zmierzono odpowiednio 256/256
i 289/289 węzłów. Zakresy median to 4,898–5,136 nm i 4,919–5,138 nm.
Maksymalny błąd obrysu wyniósł 0,198 nm w obu próbach. Cel pola rozmiaru
nie ustanawia ścisłego ograniczenia najdłuższej krawędzi.

W oddzielnym teście Airbox 32 rozłączne sfery i zewnętrzna ściana
dały 33 grupy. Gmsh zbudował wspólną siatkę OCC, z 32 markerami brył
i markerem 0 dla powietrza. Zarejestrowano 12 zapytań odległości
obejmujących 528 par grup. Test podziału grup weryfikuje każdą parę
kombinatorycznie. Nie mierzono szerokości 528 szczelin.

## Czy solver otrzymał te same elementy?

Próba `d6764c23050c49d4bcaa4b45c77c4605` na CPU obejmowała trzy poziomy
serii Compact oraz osobną kontrolę globalną E. W trzech próbach lokalnych
potwierdzono `fem_cpu_native`, podwójną precyzję i brak zmiany urządzenia.
Porównano współrzędne, kolejność lokalną w Tet4 i na ścianach, role ścian
oraz markery materiałów. Plan grupował elementy według regionów, więc
sprawdzano odwzorowanie numeracji. Energia wymiany z solvera zgadzała się
z niezależną całką z gradientu P1 na siatce planu.

Sonda dotyczy chwili początkowej spirali o długości fali 300 nm, przy
włączonej wyłącznie wymianie. Okno obserwacji ma promień **20 nm**, a strefa
zagęszczenia 10 nm. W tabeli powyżej do oceny samej siatki użyto okna
12 nm, stąd inne mediany najdłuższej krawędzi magnetycznych Tet4.

| Poziom | Węzły | Mediana [nm] | Energia wymiany [J] | Czas [s] | Szczyt RSS [MiB] |
|---|---:|---:|---:|---:|---:|
| B | 21 297 | 3,9018 | 8,861165 × 10⁻¹⁸ | 18,54 | 746 |
| C1 | 25 140 | 1,7661 | 8,861882 × 10⁻¹⁸ | 19,32 | 810 |
| C0.5 | 41 463 | 0,9041 | 8,862230 × 10⁻¹⁸ | 27,72 | 1066 |

Od C1 do C0.5 zmiana energii wyniosła 0,00392%, momentu 0,00304%,
momentu zredukowanego 0,00377%, a lokalnej średniej magnetyzacji
zredukowanej 0,0937%. Wszystkie cztery wartości spełniły kryteria
dla tej sondy. Osobna kontrola E zakończyła się błędem sprawdzenia
nazw pól raportu. Dlatego kod wyjścia całej pierwszej próby wyniósł 1.
Zbieżność sondy nie potwierdza zbieżności relaksacji ani widma Ni.

Próba GPU `2a2f4c6c06764390af45c79b23c02a80` miała ten sam wynik
kwalifikacji lokalnej i ten sam błąd E. Na wszystkich trzech poziomach
raport potwierdził `cuda_fem_static_probe` na RTX 3080 (8.6), klasę
`device_resident` dla sondy i brak zmiany urządzenia. Komunikat
o przydziale buforów podczas inicjalizacji nie był podstawą tego wniosku.
Czasy wyniosły 19,42 / 20,18 / 27,43 s, a szczyty RSS procesu
767 / 830 / 1075 MiB. RSS nie uwzględnia VRAM.

W dodatkowym porównaniu CPU i GPU skróty topologii były identyczne
na każdym poziomie, osobno przed planowaniem i po nim. Największa
względna różnica energii wyniosła 2,61 × 10⁻¹⁵. Dla średniego pola
wymiany bliskiego zeru największa norma różnicy wyniosła
1,21 × 10⁻¹¹ A/m. W takiej sytuacji względna różnica może przekroczyć
100%. Są to obserwacje statyczne, bez kwalifikacji przebiegu czasowego.

### Powtórzenie z poprawioną kontrolą globalną E

Pełne serie Compact `635a1907d4104fd2be677b8f02763075` (CPU)
i `62b5f3cb02a7439783c526b8684c7851` (GPU) zakończyły się kodem 0.
Każdy z czterech poziomów przeszedł kontrolę topologii i energii P1 na
obu urządzeniach. Zachowano tę samą numerację siatki solvera na CPU i GPU
dla danego poziomu. Wariant B miał cel lokalny 2 nm, a E ustawiał 2 nm
w całym materiale magnetycznym. Powietrze w E miało osobny cel 30 nm.

| Wariant | Węzły | Energia wymiany [aJ] | Czas CPU / GPU [s] | Szczyt RSS CPU / GPU [MiB] |
|---|---:|---:|---:|---:|
| B | 21 297 | 8,861165 | 18,89 / 33,06 | 748 / 771 |
| C1 | 25 140 | 8,861882 | 20,72 / 25,22 | 813 / 834 |
| C0.5 | 41 463 | 8,862230 | 28,34 / 32,54 | 1057 / 1065 |
| E | 185 339 | 8,955636 | 165,06 / 194,12 | 3267 / 3197 |

Przy 88,51% mniej węzłów B względem E zmiana energii wyniosła 1,055%,
momentu 0,369%, momentu zredukowanego 0,662% i średniej lokalnej 0,152%.
Każda obserwabla spełniła ustalone kryterium. Mała zmiana C1 → C0.5
opisuje dalsze zagęszczanie tylko w wybranych miejscach. Obserwacje
z E pokazują, że dyskretyzacja poza nimi nadal wpływa na energię.

Pomiar `bounded_trial` obejmował start i zakończenie osobnego procesu.
Dla B przygotowanie modelu z siatką zajęło 4,89 / 7,10 s (CPU / GPU),
wywołanie natywne z zapisem i odczytem metadanych 9,18 / 19,95 s,
a reszta, w tym weryfikacja, 4,82 / 6,02 s. Łączna różnica wyniosła
14,17 s, choć w pierwszej serii na tej samej siatce wynosiła 0,88 s.
Zapis wykonania CUDA potwierdza operatory urządzenia bez przejścia na
CPU i zero kroków czasowych. Sonda statyczna nie mierzy oddzielnie
czasu obliczeń na karcie ani wydajności wielu kroków relaksacji.

Niezależna kontrola `static-field-probes` z pakietu
`b64b01a714bcba42892237c0c2c12d8811763255` przeszła w próbie
`d2dd2ee8ab1546bfa1d7a0a1d817d6ef`. Uruchomiono dwa zadania FDM
dla sześcianu, osobno CPU oraz GPU, i 16 testów Rust. Obejmowały
one pole demagnetyzacji FDM, wykonanie FEM na dwóch czworościanach
na obu urządzeniach oraz zapis próbki w chwili zerowej.

## Zmiana wciśnięcia

W pierwszej serii F okno o promieniu 20 nm dla strefy lokalnej nie sięgało
do narożników na przekątnych przy wciśnięciu 4 nm. W dziewięciu oknach
zabrakło próbek powietrza. Powtórzenie przy stałym promieniu przeglądu
30 nm dla wszystkich F zachowało okno rdzenia 12 nm i mierzyło przejście
wyłącznie między promieniami 10 a 20 nm dla strefy lokalnej. Otrzymano
poniższe pełne pomiary, za każdym razem dla dziewięciu skrzyżowań.

| Próba | N | Tet4 M / pow. | N w M | Mediana / p95 [nm] | Jakość M / pow. | Czas [s] | RSS [MiB] | Objętość M [nm³] |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| F0.5-A | 21225 | 66255 / 58816 | 16570 | 8.002 / 9.035 | 0.02349 / 0.01815 | 11.13 / 15.30 | 242.9 | 1563542 |
| F0.5-B | 22076 | 71277 / 59161 | 17427 | 3.427 / 4.204 | 0.04149 / 0.02407 | 12.13 / 16.19 | 278.0 | 1563488 |
| F0.5-C1 | 26037 | 95379 / 60155 | 21367 | 1.712 / 2.415 | 0.01566 / 0.02702 | 13.45 / 17.58 | 293.9 | 1563484 |
| F1-A | 20969 | 65883 / 57701 | 16356 | 8.181 / 9.206 | 0.01219 / 0.02226 | 11.01 / 15.11 | 237.6 | 1561744 |
| F1-B | 21817 | 71057 / 57863 | 17198 | 3.438 / 4.241 | 0.02957 / 0.02687 | 11.74 / 15.66 | 269.9 | 1561708 |
| F1-C1 | 25677 | 95242 / 58279 | 21029 | 1.709 / 2.438 | 0.02429 / 0.01676 | 13.10 / 17.17 | 293.1 | 1561644 |
| F4-A | 19737 | 63044 / 52769 | 15174 | 8.409 / 9.288 | 0.00874 / 0.04649 | 10.39 / 14.38 | 237.9 | 1528174 |
| F4-B | 20507 | 68057 / 52535 | 15996 | 3.449 / 4.158 | 0.04394 / 0.01157 | 11.11 / 15.04 | 262.7 | 1528045 |
| F4-C1 | 24386 | 92478 / 52678 | 19855 | 1.709 / 2.415 | 0.01183 / 0.04094 | 12.28 / 16.43 | 282.2 | 1528141 |
| F4-C0.5 | 40778 | 210835 / 39633 | 38130 | 0.900 / 1.474 | 0.01217 / 0.00632 | 27.79 / 33.92 | 379.9 | 1528080 |

| Wciśnięcie [nm] | Pole analityczne w połowie odległości osi [nm²] | Mediana B/A w środku | Zakres B/A w 8 oknach kontrolnych |
|---:|---:|---:|---:|
| 0,5 | 177,75 | 0,428 | 0,991–1,046 |
| 1 | 351 | 0,420 | 0,965–1,038 |
| 4 | 1296 | 0,410 | 0,988–1,030 |

Lokalność B względem A przeszła przy każdej głębokości. Pole w tabeli
to wartość nominalna. Z siatki zmierzono położenie przecięć czterech
półprostych z obrysem. W środkowym węźle przy 0,5 nm błąd spadł
z 0,236 nm do poniżej 0,001 nm dla B, a dla C1 wyniósł 0,0095 nm.
Samo zagęszczanie nie gwarantuje monotonicznego spadku błędu obrysu.

Przy wciśnięciach 0,5 i 1 nm dwukrotnie przerwano poziom C0.5 na limicie
pamięci podczas generowania w Gmsh. W powtórzeniu z żądaniem HXT zanotowano
odpowiednio 147,72 s i 4149 MiB oraz 145,97 s i 4097 MiB. Nie potwierdzono
końcowego algorytmu ani siatki. Przy 4 nm najdrobniejszy poziom powstał
po przejściu z Delaunaya na HXT. Pozostałe zakończone F wykonano
Delaunayem. Te próby dotyczą geometrii i lokalności. Nie wyznaczono
z nich zbieżności rozwiązania fizycznego.

## Ponowienie trzech gęstych siatek po naprawie optymalizacji OCC

Pomiar z 2 stycznia 2027, Gmsh 4.15.2, liniowe Tet4, bez Solve.
Przed poprawką kontrola `woodpile-qualify-C0.5` w próbie
`5e197dfb04ed412988fc71c84fe338cb` odrzuciła najpierw element Delaunaya
o wyznaczniku 9,556 × 10⁻³¹ m³, potem element HXT o wyznaczniku
1,062 × 10⁻³¹ m³. Automatyczna trzecia próba Frontal przekroczyła
4096 MiB po 235,56 s od startu procesu. W osobnej sesji UI bez
automatycznego limitu proces osiągnął 32,6 GiB i wymagał anulowania.
Z logu sesji UI nie da się samodzielnie ustalić końcowego algorytmu.

Po poprawce kontrola C0.5 `8fdc2ea7d57c49928cb3ff2cb4777788` zmieściła
się w 4096 MiB. Pierwszy raport błędnie oznaczył optymalizację jako
degradację. Po korekcie raportu `woodpile-qualify-dense` w próbie
`78ac7920bcab4ff8908a8b6aabf3e6fa` wymaga również braku degradacji.
Budżet tej grupy wynosił 8192 MiB i 600 s na przypadek.
W obu pomiarach C0.5 skrót topologii wyniósł
`7d1d277d0e018d34439c6515db675885d4444a7edf42b327fc5b683229950c36`.

| Próba | Promień reguły [nm] | Algorytm | Tet4 materiał / powietrze | Budowa / test [s] | Szczyt [GiB] | Mediana w środku [nm] |
|---|---:|---|---:|---:|---:|---:|
| C0.5 | 20 | Delaunay | 1 350 393 / 305 445 | 175,24 / 206,96 | 1,635 | 0,825 |
| F0.5-C0.5 | 10 | HXT | 210 712 / 233 603 | 21,11 / 28,94 | 0,479 | 0,883 |
| F1-C0.5 | 10 | HXT | 209 668 / 229 328 | 20,44 / 27,95 | 0,473 | 0,883 |

Wszystkie trzy próby ukończył pierwszy algorytm po optymalizacji
(wykryto odpowiednio 22, 36 i 1 cienki element). Zachowano próg
wyznacznika i docelowy rozmiar 0,5 nm. Każda siatka ma jeden spójny
materiał, jedno spójne powietrze i zero odwróconych lub zdegenerowanych
komórek. Zmierzono dziewięć skrzyżowań. W kolumnie mediany mierzymy
najdłuższą krawędź elementu w oknie rdzenia, które dla C0.5 ma promień
12 nm, a dla F ma 10 nm. W ośmiu pozostałych oknach stosunek median do
odpowiedniego archiwalnego tła A wyniósł 0,985–1,022 dla C0.5,
1,016–1,155 dla F0.5 i 1,025–1,087 dla F1. To porównanie opisowe
z wcześniejszą serią, bez wnioskowania o lokalności B/A lub zbieżności RF.

## Powłoka Ni

Źródłem wymiarów jest [praca Guo, Lenz, Gołębiewskiego i współautorów](https://pmc.ncbi.nlm.nih.gov/articles/PMC12862454/).
19 grudnia pobrano z [Zenodo, wersja 1](https://zenodo.org/records/18552513)
STL, MPH i oba pliki FMR dla 14 GHz. Cztery sumy MD5 są zgodne z rekordem.
[Skrypt kontroli źródeł](../../tests/fem_woodpile_validation/source_sections.py)
przypina też SHA-256. Wyniki dotyczą konkretnych plików. Siatkę trójkątów
i czworościanów odczytano z zapisu COMSOL 6.1.0.357 w archiwum MPH bez
uruchamiania programu. Skrypt nie interpretuje dowolnego modelu COMSOL.

**R0 wykrył rozbieżność geometrii.** Jednostką `geom1` w MPH jest nm.
Przyjmując nm również dla bezjednostkowego STL, otrzymano zgodny rozstaw
poprzeczny, wysokość i średnice w prostym odcinku. Zachowano oryginalną
skalę. Rozpiętość w płaszczyźnie jest o 4,64% mniejsza niż w MPH i R2,
czyli poza ustaloną tolerancją 2%. Automatyczne skalowanie wszystkich osi
pogorszyłoby zgodność grubości i wysokości.

| Wielkość | STL | Siatka archiwalna MPH | R2 w Fullmagu |
|---|---:|---:|---:|
| Rozpiętość X i Y [nm] | 4110 | 4310 | 4310 |
| Wysokość [nm] | 3231,32 | 3231,32 | 3174,87 |
| Pręty od dołu | 4, 4, 3, 3, 4, 4, 3, 3 | 4, 4, 3, 3, 4, 4, 3, 3 | 8 × 3 |
| Kierunek najniższej podwarstwy | Y | Y | X |
| Odstępy osi w pionie [nm] | 350 i 357,11 | 350 i 357,11 | 353,55 |
| Pełny przekrój zewnętrzny [nm] | ok. 310 × 760 | 310 × 760 | 250 × 700 |
| Pełny przekrój wnęki [nm] | ok. 250 × 700 | 250 × 700 | 190 × 640 |

W STL sprawdzono 447 012 trójkątów bez sklejania wierzchołków tolerancją.
Dwie spójne powierzchnie o głębokościach 0 i 1 ograniczają jedną powłokę
o objętości 4,537 µm³. W MPH odczytano 62 002 węzły i 361 713 Tet4.
Domena 2 ma 149 077 Tet4 o objętości 4,780 µm³. Jej 98 498 ścian granicznych
porównano ze ścianami pozostałych domen i z listą trójkątów archiwum.
Domena 1 sięga do brzegu powietrza, domena 3 wypełnia wnękę. Wartości
odnoszą się do płaskich ścian elementów. Jedna warstwa Ni tworzy zewnętrzną
i wewnętrzną granicę, bez dodatkowego materiału w środku prętów.

Poniższe sondy przecinają powierzchnie pod tymi samymi współrzędnymi
względem dolnego pręta równoległego do Y. Przyjęto X osi równe −1500 nm,
a Z osi ustalono oddzielnie z końcówek każdej siatki. Odsunięcia od osi
omijają wierzchołki. Liczby oznaczają współrzędne przecięć w nm.
Nie są to wszędzie pomiary po normalnej.

| Sonda | STL | MPH |
|---|---|---|
| Prosty odcinek, względne X przy Y = 1751,73 oraz ΔZ = 2,37 | −154,98 / −124,99 / 124,99 / 154,98 | −154,89 / −124,91 / 124,88 / 154,89 |
| Pierwsze skrzyżowanie, względne Z przy ΔX = 2,37 oraz Y = −1496,83 | −379,82 / −349,83 / 699,77 / 729,86 | −378,68 / −348,41 / 697,90 / 728,37 |
| Dodatni koniec, Y przy ΔX = 2,37 oraz ΔZ = 3,17 | 2024,83 / 2054,89 | 2123,89 / 2154,32 |

W węźle obie sondy wykazują wspólną wnękę między drugą i trzecią
współrzędną. Na końcu zewnętrzny kontur jest przesunięty o 99,43 nm.
Wynik wyjaśnia różnicę długości, bez przypisywania STL historii operacji CAD.

Dla kątów 0° i 45° wskazano największą z 50 próbek kwadratu modułu
zespolonego sygnału w każdej serii. Po przeliczeniu drugiej kolumny
z A/m na µ₀H maksima próbek danych autorów wynoszą odpowiednio
0,284 i 0,365 T dla FINAL oraz 0,284 i 0,324 T dla CAPS. Są to maksima
próbek całego zakresu, bez interpolacji i bez identyfikacji konkretnego
modu. Pomiary rekonstrukcji parametrycznej przy 14,26 GHz i 0,794 T
opisują osobny punkt. Dla GIF-a `14GHz_45deg_077T.gif` ścieżka w MPH
prowadzi od wykresu `pg26` przez zbiór `dset9` i rozwiązanie `sol8` do
studium `std5`. Indeks pola 34 odpowiada 615 507,3818650905 A/m,
czyli 0,7734693876390623 T po przeliczeniu stałą Fullmaga. Indeks
kąta 10 odpowiada 45°. Studium ustawia 14,263 GHz, a podpis GIF-a
podaje 14,26 GHz. [Model MPH, tabele i GIF](https://zenodo.org/records/18552513)

Dla tego punktu sprawdzono ProblemIR prób P1 i P2 na zaimportowanej
siatce MPH. Wejścia zawierają pełną wartość pola i obie częstotliwości.
Model autora stosuje warunek Magnetic Insulation dla potencjału
dynamicznego. Próby Fullmaga są skonfigurowane z Poissonem–Dirichletem.
Odtworzenia fazy i zgodności widm z pracą jeszcze nie potwierdzono.

### Model parametryczny o 28 prętach

[Przykład Fullmaga](../../examples/fem_woodpile_ni_28.py) odtwarza układ
z pliku `woodpile_14GHz_FULL_ROT.mph`. W sekwencji `geom1` półosie
`elp4` są o `d_sh` większe od półosi `elp5`. Odcinek prosty ma
`a_xy · (s − 1/2) + q = 4000 nm`. Do jego końców dochodzą dwie
połówki elipsoidy. Powłoka Ni jest różnicą brył zadaną przez
`Difference(Union(...), Union(...))`. Najpierw łączymy wszystkie
zewnętrzne bryły prętów, a potem odejmujemy sumę ich wnętrz.
Przesunięcie półosi o 30 nm nie daje w każdym punkcie grubości
30 nm wzdłuż normalnej. Zwykła opcja `Woodpile.shell_thickness`
stosuje odsunięcie po normalnej i pozostaje osobnym wariantem modelu.

Cztery pary zaczynają się podwarstwą Y. Odstęp środków par wynosi
`1000/√2 nm`. Zmienna `penetration` określa przenikanie zewnętrznych
obrysów w parze, w nm. Dla 410 nm odstęp osi w parze wynosi 350 nm,
a do następnej pary około 357,107 nm. Przy zmianie tego parametru
stałe pozostają środki par. Daje to 86 skrzyżowań sąsiednich warstw
(16 + 12 + 9 + 12 + 16 + 12 + 9). Jedno skrzyżowanie może zawierać wiele
krawędzi CAD, w tym osobne krzywe wewnętrzne i zewnętrzne.

[Kontrola powierzchni](../../tests/fem_woodpile_validation/compare_ni_28.py)
czyta geometrię za pośrednictwem publicznego skryptu Fullmaga. Dla każdego
wierzchołka obu powierzchni MPH oblicza najmniejszą spośród 28 wartości
`hypot(ρ/r, Δz/h) − 1`, gdzie ρ uwzględnia odległość poza końcem prostego
odcinka. Maksymalne wartości bezwzględne wyniosły 3,816 × 10⁻⁶
na zewnątrz (26 005 punktów) oraz 1,234 × 10⁻⁶ wewnątrz (23 012 punktów),
po zaokrągleniu w górę. To bezwymiarowa reszta równania powierzchni.
Regresja stosuje próg 10⁻⁵ ustalony po pomiarze. Nie jest to dowód
zgodności wnętrz trójkątów, siatki objętościowej ani rozwiązania FMR.

W katalogu danych Zenodo uruchom skrypt z `packages/fullmag-py/src` na
`PYTHONPATH`. Nie wymaga licencji COMSOL. Weryfikacja obejmuje SHA-256
pliku MPH i odczyt obu granic domeny 2. Scenariusz jednego kroku relaksacji
przy 0,2 T, z prostopadłościennym obszarem powietrza, służy wyłącznie
do kontroli przepływu danych. W działającym API na rewizji sceny 2 katalog FMCE zawierał 1 domenę,
224 powierzchnie, 1368 krzywych i 912 wierzchołków. Z 1368 krzywych
680 było szwami lub gładkimi połączeniami. Dla każdej z 688 pozostałych
sprawdzono 33 próbki względem równań obu prętów (reszta poniżej 0,003).
Każde z 86 skrzyżowań miało po 4 odcinki zewnętrzne i 4 wewnętrzne.
W teście przed poprawką walidatora trzeba było przenieść `name` z parametrów
każdej podwarstwy do pola `geometry_name`. Wymiary pozostały bez zmian.

### Pomiar przy rzeczywistym skrzyżowaniu modelu o 28 prętach

Przed odczytaniem pomiarów A i B wybieramy zewnętrzne skrzyżowanie
środkowych prętów podwarstw 2 i 3, z numeracją od zera. Środek
to (0, 0, −353,553) nm. Reguła dotyczy czterech fragmentów jednej
krzywej. Tło 80 nm w materiale i 300 nm w powietrzu pozostaje stałe.
Przyjmujemy cel 12 nm, minimum 4 nm, grubość 20 nm, przejście 120 nm
i wzrost 1,5 w obu ośrodkach. Generator może wydłużyć przejście ze
względu na ograniczenie wzrostu. Budżet to 600 s na generator i 4 GiB
RSS procesu, jak w pozostałych pomiarach. Raportujemy osobno czas API.

Na krawędzi Tet4 oba końce muszą leżeć na obu zewnętrznych elipsach
z resztą równania poniżej 0,003, tak jak w kontroli CAD. To wyklucza
wnękę i krawędzie po jednej stronie złącza. Sprawdzamy, czy długość
łamanej odtwarza obwód CAD z błędem do 5%. Wymagamy zmniejszenia mediany
długości odcinków o co najmniej 20% względem A. Spośród ośmiu pozostałych
skrzyżowań tej pary najbliższe leży 1000 nm od wybranego. Na każdym z nich
dopuszczamy zmianę mediany do 15%, aby uwzględnić różny podział łuków
w niestrukturalnej triangulacji. Brak danych nie spełnia kryterium.

| Wariant | Węzły | Tet4 | Czas polecenia Build | Odcinki pętli | Mediana | Długość / obwód CAD |
|---|---:|---:|---:|---:|---:|---:|
| A, tło | 83 818 | 500 172 | 437,781 s | 28 | 75,1142 nm | 0,99021 |
| B, cztery łuki | 87 978 | 524 889 | 515,859 s | 176 | 11,9963 nm | 1,00009 |

Na wybranej pętli mediana spadła o 84,0%. Na każdym z ośmiu pozostałych
skrzyżowań pozostało 28 odcinków o medianie 75,1142 nm. Wszystkie pętle
były zamknięte. Kryteria geometrii obwodu i lokalności zostały spełnione.
Wzrost 1,5 wydłużył przejście ze 120 do 136 nm w niklu i 576 nm w powietrzu.
Generacje A i B to odpowiednio `8208731424423996906` oraz
`10629602356987563260`. [Skrypt pomiarowy](../../tests/fem_woodpile_validation/verify_ni_edges.py)
sprawdza krawędzie wspólnej siatki
FMMT, po usunięciu powtórzeń par indeksów. Czas od przyjęcia przez API
do zakończenia obejmuje również publikację wyniku. Nie zmierzono
szczytowego RSS procesu, więc budżet pamięci pozostaje niezweryfikowany.

Raport Build dla każdego z czterech łuków potwierdził zastosowanie pola.
W strefach było od 1809 do 1857 czworościanów, w tym 544–562 w powietrzu.
Strefy mogą się nakładać. Mediany **najdłuższej krawędzi czworościanu**
wyniosły 19,37–19,76 nm. Jest to inna miara niż długość odcinka leżącego
na przecięciu. Dwie strefy zawierały po jednym słabym elemencie, żadna
nie zawierała elementu niepoprawnego według raportu. Wynik nie dowodzi
rozdzielczości przez całą grubość powłoki ani zbieżności rozwiązania.

### Sprawdzenie wszystkich końców i jakości Tet4

Punkty kontrolne leżą na osiach prętów przy współrzędnej ±2155 nm.
Dla każdej podwarstwy od dołu użyto kierunków Y, X na przemian, a dla
położeń poprzecznych wartości −1500, −500, 500 i 1500 nm albo −1000,
0 i 1000 nm. Osiem wysokości wynika ze skoku par 500√2 nm oraz odstępu
350 nm w parze. Każdy z 56 punktów ma inny najbliższy węzeł powierzchni
i inny najbliższy środek Tet4 niklu. W A i B maksymalne odległości
wyniosły odpowiednio 37,91 nm i 20,06 nm, w MPH poniżej 0,001 nm i 39,36 nm.
Kontrola wykrywa utratę końca, lecz nie gwarantuje prawidłowej topologii
wewnątrz pręta. Widok edycyjny pokazuje zewnętrzną obwiednię. Poprawiono
odczyt przesunięcia `Translate.by`, którego pominięcie nakładało na siebie
cztery poziomy X w podglądzie przed zbudowaniem domeny.

Do porównania odczytano wszystkie Tet4 magnetyczne domeny 2 z MPH oraz
odpowiadającą im część magnetyczną z FMMT w A i B. Dla każdego Tet4
przyjęto najdłuższą krawędź h, objętość zorientowaną V oraz miarę
q = 12(3|V|)^(2/3) / Σℓ² z sumą po sześciu krawędziach. Wszystkie
objętości zorientowane w obu ośrodkach były dodatnie. Próg q < 0,1
to pomoc w wyszukiwaniu elementów wymagających obejrzenia.

| Siatka Ni | Tet4 | Mediana h [nm] | q min. | q p5 | q mediana | q < 0,1 | V [µm³] |
|---|---:|---:|---:|---:|---:|---:|---:|
| MPH | 149077 | 99,53 | 0,0977 | 0,5413 | 0,6671 | 2 | 4,77972 |
| A | 207893 | 82,65 | 0,0361 | 0,5653 | 0,7358 | 73 | 4,80733 |
| B | 220916 | 82,20 | 0,0361 | 0,5657 | 0,7390 | 78 | 4,80765 |

W odległości do 20 nm od połączonych czterech łuków zmierzono odpowiednio
42, 56 oraz 4818 środków Tet4. Odległość przybliżono przez najbliższą
próbkę po podziale każdego odcinka polilinii CAD na 32 części. Daje to
inne okno niż pomiar przy pojedynczym trafieniu. Mediany h w tym oknie
wynoszą 99,78, 84,42 oraz 19,83 nm. W B jeden element o q = 0,0871 leży
przy (126, 142, −281) nm. Minimum całego niklu w A i B leży przy
(1364, 862, 1178) nm. Co najmniej 900 nm od środka styku mediana h
zmieniła się z 82,64 do 82,65 nm. Objętość otoczenia powietrznego
w MPH wynosi około 90505 µm³, a w A i B około 204 µm³. Porównanie
rozwiązań wymaga zbadania wpływu warunku na zewnętrznej granicy.

### Rozdzielczość na końcach prętów

Dla punktów leżących do 255 nm od skrajnej płaszczyzny przyjęto
max(|x|, |y|) ≥ 1900 nm w środku Tet4 niklu. To jawne przybliżenie
geometryczne, którego nie utożsamiamy z numerami domen CAPS w COMSOL.

| Siatka | Tet4 na końcach | h p5 [nm] | h mediana [nm] | h p95 [nm] |
|---|---:|---:|---:|---:|
| MPH | 23981 | 79,33 | 94,48 | 111,69 |
| A | 28755 | 72,19 | 81,46 | 97,07 |
| B | 28740 | 72,10 | 81,49 | 96,67 |

Dla Aₑₓ = 8 pJ/m i Mₛ = 400 kA/m długość wymiany
√(2Aₑₓ / (μ₀ Mₛ²)) wynosi 8,92 nm. W B mediana h w strefie styku wynosi
2,22 długości wymiany, na końcach 9,13. Ten stosunek opisuje rozdzielczość.
O zbieżności odpowiedzi z końców mogą rozstrzygnąć dopiero niezależne
zagęszczenia w tym obszarze i porównanie pól oraz sygnałów.

### Lokalna zmiana siatki na wszystkich 56 końcach

[Pomiar topologii](../../tests/fem_woodpile_validation/verify_ni_caps.py)
porównuje zapis B z generacją `16695582946129694991`. Odczyt próbek CAD
rozróżnia 56 zewnętrznych i 56 wewnętrznych powierzchni. Obie generacje
zachowują te same cztery łuki skrzyżowania i tło Ni 80 nm. W h30 dodano
regułę powierzchniową dla Ni i powietrza na 112 powierzchniach. Minimum
wynosi 4 nm, maksimum 30 nm, grubość 20 nm, odległość przejścia 100 nm
i współczynnik wzrostu 1,6. Dla każdej końcówki mierzymy
najdłuższą krawędź każdego Tet4 Ni od 2000 nm wzdłuż osi pręta,
a na powierzchni każdą unikatową krawędź tylko raz. Przedziały w tabeli
to najmniejszy i największy iloraz median h30/h80 spośród 56 końcówek.

| Miejsce | Iloraz median długości |
|---|---:|
| Ni na końcu pręta | 0,482–0,489 |
| Ni w środkowej części grubości powłoki | 0,496–0,507 |
| Powierzchnia wewnętrzna | 0,377–0,381 |
| Powierzchnia zewnętrzna | 0,373–0,378 |
| Tło na tym samym pręcie od 1700 do 1800 nm | 0,977–1,050 |

Mediany daleko od celu zmieniły się o +0,89% w niklu i +0,72% w powietrzu.
Sprawdzono zgodność trójkątów na granicach Ni z powietrzem.
W obu generacjach **żaden z 56 końców nie ma wewnętrznego wierzchołka Ni**
w strefie pomiarowej. W h30 aż 126 704 ze 126 706 elementów rdzenia
końców łączą obie powierzchnie powłoki. Zwiększenie liczby stopni
swobody P2 na krawędziach nie zapewnia drugiej warstwy Tet4.
Próba spełnia robocze kryteria rozmiaru i zasięgu. Ocenę zbieżności
przez grubość 30 nm i zgodności FMR należy przeprowadzić osobno.

### Próba Compute na modelu 28 prętów

Dla generacji B przyjęto polecenie `fm-1548b5c6-91ff-4fd9-8d24-55b2a4881834`
z żądaniem i rozstrzygnięciem FEM CPU double. Definicję uruchomienia
przygotowano. Proces przygotowania domeny nie otrzymał zgody na start.
Po zapisie zamiaru i zajętym zapisie magazynu odczyt stanu węzła obliczeniowego
miał 33,909 s przy granicy 30 s. W dzienniku grupy pozostało jedno pozwolenie
`pending`, bez właściciela uruchomionego procesu, bez wyniku i bez kroku
solverowego. Ten przypadek wymaga weryfikacji ponowienia na tej samej
dzierżawie po odświeżeniu pomiaru. Obecność generacji w statusie API
nie dowodzi użycia tej siatki w obliczeniu.

### Fullmag FEM CPU na pełnej powłoce przy 0,794 T i 45°

Pole w płaszczyźnie xy ustawiono równolegle do początkowej magnetyzacji.
Uruchomiono wymianę, pole Zeemana i rozmagnesowanie Poisson–Robin
w trybie double, strict, P1. Budowa `fm-c0850247-f435-4bee-bb69-57324b6ec533`
trwała 475,393 s. Plik FMMT jest identyczny z B, SHA-256
`b3a91aa22c777c6041738d33de1869336e7b60355adc8092721aa12bef56a560`.
Po przeniesieniu węzłów magnetycznych przed powietrze potwierdzono
zgodność współrzędnych 87 978 węzłów i łączności wszystkich 524 889 Tet4
ze sceną przyjętą do obliczeń. Maska pola wskazała 70 633 węzły Ni.

Dla zadania `run-live-6f325b0d0cb1891d484a0670d5a75e50844359ee968951aa7e227cd5899c4097`
zapisano obserwację przygotowanego stanu z 19.12.2026 o 23:03:07 UTC.
SHA-256 pakietu pól to `84998ef36228f5a6c7553a759cd14c0ea41fc55b2f06a6ddc579ac97ac6883ce`.
Sprawdzono skróty części i połączonych wektorów, identyfikatory planu,
maskę i zgodność odcisku topologii z certyfikatem. Zlecona i wykonana ścieżka
obserwacji to `fem_cpu`. Wszystkie wartości dotyczą **kroku 0, czasu 0 s**.

| Energia | Fullmag [J] | Kontrola |
|---|---:|---|
| Zeemana | −1,52691008 × 10⁻¹² | −Mₛ (m · B) V z sumy objętości Tet4 niklu |
| Rozmagnesowania | 1,89204830 × 10⁻¹³ | Całka P1 po Ni z −μ₀ Mₛ m · (H_eff − H_ext − H_ex) / 2 |
| Wymiany | −3,67 × 10⁻³² | Jednorodne m, oczekiwane zero z dokładnością zaokrąglenia |
| Razem | −1,33770525 × 10⁻¹² | Suma trzech składników |

Obie niezerowe energie odtworzono z błędem względnym poniżej 10⁻¹².
To kontrola bilansu dla tego samego pola. Mediana i maksimum μ₀|m × H_eff|
w węzłach Ni wyniosły 215,88 oraz 244,60 mT. Stan wymaga relaksacji.

**Dwa sposoby odtworzenia pola na granicy.** Całkowanie wyeksportowanej
gęstości węzłowej `eden_demag` po Ni zwróciło 0,04089904 pJ. Zweryfikowano
ją punktowo ze wzoru −μ₀ Mₛ m · H_demag / 2. Pole `H_demag` do wizualizacji
korzysta z obu stron granicy. W polu efektywnym na węzłach Ni pozostaje
wkład odzyskany od strony magnetycznej. Przy progu różnicy 10⁻⁶ A/m
rozbieżność wystąpiła na wszystkich 69 898 węzłach powierzchni i żadnym
z 735 wewnętrznych. To istotne w tak cienkiej powłoce. Do bilansu przyjęto
globalną energię solvera. Porównaj
[odzyskiwanie gradientu](../../backends/fem/cpu/mfem/interactions/demag_poisson_recovery.cpp)
oraz [składanie pola efektywnego](../../backends/fem/cpu/mfem/interactions/demag_poisson_field.cpp).

Wspólne polecenie Solve odrzucono przed wykonaniem RF. Obsługiwana
ścieżka odpowiedzi wymaga dostarczonego stanu równowagi.
Osobna relaksacja `fm-1ab52f10-efa0-4561-9317-8ca39d1bbee9` przeszła
ponowienie na jednej dzierżawie przygotowania, po czym zapisała obserwację.
Dalszą pracę zatrzymała kontrola w procesie obliczeniowym. Pomiar stanu hosta
miał 36,60 s przy limicie 30 s. Potwierdzono wyjście procesu i zwolnienie
obu dzierżaw bez zaakceptowanego kroku. Pomiar początkowy nie daje mapy
równowagi ani niezależnego punktu widma.

Kolejna próba `fm-1b3f200f-1f81-47d7-a4ef-4861e6d31b0b` zapisała obserwację
w zadaniu `run-live-52fb9fcd354f713ed28cef41a610d49b9d739f86e7bc38114d4ad981970603a2`.
SHA-256 drugiego pakietu to
`d21d779019ce98c1ffe46add6e78503169d792b4ec6f3b39cc173e16c3632f82`.
Pakiety mają różne identyfikatory. Składniki energii i skróty tablic
wszystkich dziewięciu pól zgadzają się dokładnie. Proces zakończył się
przed pierwszym krokiem przy wieku próbki 57,45 s. Obie dzierżawy zwolniono.

### Relaksacja pełnej powłoki po aktualizacji obsługi zadania

Próba DEV `3822a277c8804c00b537cf08771dff33` używała źródeł
`29d7a4988f6dcbe99d96bc8fdec740e1f700a8ef`. Budowa
`fm-64b1cca8-b47b-4698-84dc-975c38941162` trwała 515,330 s.
Powtórzyła całą zawartość FMMT wariantu B, w tym 87 978 węzłów i 524 889
czworościanów. Cztery wskazane krzywe otrzymały statusy `applied` i
`measured`. Polecenie `fm-5f0ca71f-1a7f-4949-8d2f-bd4e6885a107` uruchomiło
osobny etap relaksacji
`run-live-6b3b49a1f87a2114ef14db6a959228dd3e162f297323ade8079384fc786da6cd`.

**Warunki próby.** Parametry geometrii i lokalnej reguły jak w B.
Początkowe m = (1, 1, 0) / √2, pole 0,794 T pod kątem 45°,
FEM CPU double strict, wymiana, Zeeman i rozmagnesowanie Poisson–Robin.
Metoda `projected_gradient_bb`, limit 500 kroków, próg
max ‖m × H_eff‖ = 0,003 A/m. Zapisano 23 wiersze z czasem 0 s.
Numer iteracji minimalizacji nie jest czasem fizycznym.

| Krok | Energia całkowita [pJ] | Maksymalny moment [A/m] |
|---:|---:|---:|
| 0 | −1,337705246389 | 194 646,464 |
| 1 | −1,375837643287 | 74 947,441 |
| 5 | −1,379503067314 | 1 498,813 |
| 10 | −1,379503101456 | 28,4223 |
| 15 | −1,379503101459 | 1,10085 |
| 20 | −1,379503101459 | 0,050970 |
| 22 | −1,379503101459 | 0,027710 |

**Próba nie osiągnęła zbieżności.** Po 22 zaakceptowanych iteracjach
solver nie znalazł następnego kroku spełniającego warunek Armijo.
Po 20 redukcjach przywrócił ostatni zaakceptowany stan i zgłosił błąd.
Górna granica przyrostu energii ostatniej próby wyniosła +5,5150 × 10⁻³¹ J.
Zwolnienie obu dzierżaw potwierdzono. Spadek o 41,798 fJ oraz pozornie
stała energia pod koniec nie są dowodem spełnienia kryterium momentu.
Brak certyfikatu równowagi dla tego przebiegu.

Zachowano ostatni zaakceptowany wektor m w kolejności węzłów solvera.
SHA-256 składowych xyz w układzie węzłowym, float64 little-endian, to
`ffc8ffe688b73c9481c7ee831c5097c5eac69e0a0532b11ded674d875fd9c771`.
Weryfikacja obejmowała odcisk topologii, maskę, skróty danych, normy
w węzłach Ni, zgodność średniej objętościowej z zapisem skalarnym,
energię Zeemana i maksimum z iloczynu wektorowego. Dla kroków 10 i 20
sprawdzono też identyczność wszystkich 87 978 wektorów między obserwacją
bieżącą a zapisem Zarr po zmianie kolejności osi. Krok 22 pochodzi
z obserwacji bieżącej, ostatnia klatka okresowa ma numer kroku 20.

W kroku 22 zakres m_z w Ni to od −0,22016 do +0,22770, a średnia
objętościowa wynosi −0,00008163. Aby uniknąć znoszenia znaków,
obliczono wartość skuteczną po objętości. Na liniowym Tet4 całka
z kwadratu m_z wynosi V[(Σ zᵢ)² + Σ zᵢ²]/20, gdzie zᵢ to wartości
m_z w czterech wierzchołkach. Okna określa położenie środka elementu.

| Okno w Ni | Tet4 | Objętość [µm³] | RMS m_z | Średnia m wzdłuż pola |
|---|---:|---:|---:|---:|
| Całość | 220 916 | 4,807651 | 0,08012 | 0,97679 |
| Do 20 nm od czterech łuków | 4 818 | 0,001894 | 0,08681 | 0,98762 |
| Końce do 255 nm | 28 740 | 0,682429 | 0,08003 | 0,98241 |
| Pozostała część | 187 358 | 4,123328 | 0,08014 | 0,97586 |

Okno styku obejmuje 0,039% objętości Ni. Tabela porównuje obszary
jednej siatki. Nie wyznacza wpływu zagęszczenia na zbieżność magnetyzacji
ani lokalizacji modów odpowiedzi przy 14,26 GHz.

### Ponowna próba relaksacji na tej samej siatce Ni

W osobnej sesji Build `fm-60a7577b-72e0-4215-be3a-754717da9011`
trwał 445,176 s i powtórzył FMMT wariantu B. Pierwsze polecenie odrzucono
przed uruchomieniem, ponieważ ścieżka w `study.initial_state` odnosiła
się do hosta. Po wskazaniu tego samego pliku w obu polach sceny
(`study.initial_state` i `magnetization_assets`) polecenie
`fm-2157bce7-83b6-45e3-a0cd-fb09c85f641f` uruchomiło próbę
`run-live-9274b4df4b113dd083ca9745ddbc395238bdfe0863cf171f97053d4685532f3b`.
Zachowano pole, geometrię, składniki energii, materiały i próg 0,003 A/m.
Zmieniono algorytm na `nonlinear_cg`, a limit na 48 zaakceptowanych kroków.

Porównano współrzędne, komórki, ściany i markery obu wejść ProblemIR.
Wszystkie 87 978 wektorów z kroku 22 pierwszej próby były identyczne
z wejściem drugiej próby i klatką 0 odczytaną z Zarr. SHA-256 po ułożeniu
składowych xyz w kolejności węzłów jako little-endian float64 wynosi
`ffc8ffe688b73c9481c7ee831c5097c5eac69e0a0532b11ded674d875fd9c771`.
Energia wyniosła −1,379503101459068 pJ, a maksymalny moment z tabeli
0,0277102646 A/m. Po 90 redukcjach kroku warunek Armijo pozostał
niespełniony. Solver przywrócił pierwotny stan i zakończył próbę błędem.
Nie zaakceptował dalszych kroków. Nie uzyskano potwierdzenia równowagi.

**Czułość na zakres całkowania.** Wyrażenie `int2` w źródłowym MPH
ogranicza całki części rzeczywistej i urojonej dmZ do obszaru
max(|x|, |y|) > 1,9 µm. Nagłówki tabel podają m³. Na siatce B płaszczyzny
zakresu przecinają 7 820 Tet4. Dla kontroli użyto pola statycznego z kroku 22.
Wybór środkiem elementu dał 0,6824293 µm³ oraz średnie m_z = −0,00051178.
Całka P1 po części czworościanu po stronie końcówki dała 0,6870708 µm³
i −0,00049015. Zmiana modułu tej średniej o −4,23% dotyczy wyłącznie
tego pola. Nie wyznacza błędu amplitudy RF ani sposobu kwadratury COMSOL.
Sprawdzono sumę wag po obu stronach płaszczyzny dla 324 testów, a dla
przeciętych komórek również objętości i pierwsze momenty niezależną
triangulacją otoczki wypukłej.

### Co wyjaśniają ostatnie próby Armijo

W obu przebiegach ostatnia próba dawała dodatni przyrost energii oraz
dodatni człon liniowy wzdłuż znormalizowanej zmiany m. Ten drugi wynik
wystarcza, aby odrzucić próbę. Sama równość zaokrąglonych energii
całkowitych nie opisuje przyczyny. Nie zmieniono progu ani wymogu spadku.

- Dla stanu po kroku 22 ponowna operacja normalizacji bez przesunięcia
  zmieniła bity 13 454 z 70 633 aktywnych wektorów. Każdy po drugiej
  normalizacji powrócił do poprzedniego wzorca. Przy zapisanym polu
  krok zerowy daje człon liniowy +5,48387926 × 10⁻³¹ J. To wskazuje na
  wrażliwość na zaokrąglenia w końcowych próbach.
- Maksimum momentu leży w węźle 52740, około 10,41 nm od wybranych łuków.
  W odległości do 20 nm próg przekracza 301 węzłów, poza tym obszarem
  420. Maksimum poza obszarem to 0,02231 A/m. RMS z wagami równymi
  sumie ćwiartek objętości sąsiednich Tet4 Ni wynosi 0,00031103 A/m.
  Kryterium dotyczy maksimum, więc mały RMS nie potwierdza równowagi.
- Przy stałym polu i kierunku ujemnego gradientu wśród 391 dodatkowych
  próbek od 0,1 do 4,0 × 10⁻⁶ m/A co 10⁻⁸ m/A w 31 przypadkach człon
  liniowy był ujemny. Sama wartość tego składnika nie rozstrzyga
  o akceptacji prób. Poniżej podano wynik późniejszej kontroli pola.

Zarejestrowano szczyty RSS procesu 1,995 GiB dla PG-BB i 2,037 GiB
dla NCG. Odczyty dotyczą obliczeń CPU. Pamięć GPU oraz cała grupa
Docker Compose mają osobne budżety.

### Wpływ błędu normy na próbę kroku 23

Dla tego samego pola i siatki B odtworzono kierunek PG-BB w SciPy.
Wykorzystano spójną macierz masy P1 w operatorze wstępnego uwarunkowania,
skalowanie diagonalne oraz tolerancje PCG 10⁻¹¹ i 10⁻¹³. W obu wariantach
pochodna kierunkowa zgadza się z logiem z błędem względnym poniżej
2 × 10⁻¹³. Log natywny zawiera wynik ostatniej próby. Kierunek i wcześniejsze
próby są rekonstrukcją. Zgodność skalarów nie potwierdza identyczności
wektorów w kolejnych iteracjach MFEM.

Porównano przemieszczenie zapisane w podwójnej precyzji `d = u − m`
i zmianę kierunku `d̂ = u/|u| − m/|m|` odtworzoną w rozszerzonej precyzji.
Dla drugiej pary skorygowano też pole początkowe o wkład wymiany
i rozmagnesowania od `m/|m| − m`. Przyrost energii jest sumą składnika
liniowego `L = −μ₀ Mₛ Σᵢ Vᵢ dᵢ·H_eff,ᵢ` i dwóch form kwadratowych
dla wymiany i rozmagnesowania. Składowa liniowa była dodatnia dla
zapisu i ujemna dla kierunków jednostkowych przy każdej z 21 długości
kroku, od 1,55281842 × 10⁻⁶ m/A do 1,48088305 × 10⁻¹² m/A.
Kontrola w arytmetyce dziesiętnej o 60 cyfrach dla obu skrajnych
długości i ustalonego pola potwierdziła znaki L.

Dla obu skrajnych prób ponownie rozwiązano równanie Poissona z warunkiem
Robina na 703 661 stopniach swobody P2. Błąd względny odtworzenia
statycznego pola efektywnego względem zapisu wyniósł 4,40 × 10⁻¹⁴.
Poniższe wartości dotyczą tolerancji 10⁻¹³.

| Liczba podziałów kroku przez dwa | ΔE dla zapisu [J] | ΔE dla kierunków jednostkowych [J] |
|---:|---:|---:|
| 0 | +6,297229 × 10⁻³¹ | −1,497249 × 10⁻³¹ |
| 20 | +5,515009 × 10⁻³¹ | −2,005398 × 10⁻³⁷ |

W ostatniej próbie przed normalizacją zmieniło się 37 150 wektorów,
po niej 43 935. Przyrost dla zapisu zgadza się z natywnym
`direct_delta_j` z błędem względnym poniżej 3 × 10⁻¹³. W oddzielnej
kontroli dla gradientu bez wstępnego uwarunkowania zbadano dwie
spośród 391 dodatkowych długości. Dla 0,36 i 1,35 µm/A pełna
zmiana energii dla zapisu wyniosła odpowiednio −2,08611 × 10⁻³¹
i −4,09377 × 10⁻³¹ J. Nie były to próby z natywnej sekwencji PG-BB.

Wyniki wskazują, że błąd długości wektora może przesłonić spadek
energii związany ze zmianą kierunku. Nie stanowią certyfikatu błędu
obliczeń ani podstawy do przyjęcia kroku 23. Obowiązuje dotychczasowe
kryterium dla zapisywanego stanu. Maksimum 0,027710 A/m pozostaje
powyżej progu 0,003 A/m.

Archiwum pomiarowe `Fullmag-Armijo-22.zip` ma SHA-256
`fb8c895c1cc1a5e13119a33cd13905cfb659a2d3611356bd72f007a5262540be`.
Zawiera FMMT, pole i metadane kroku 22, tabelę 391 prób, wyniki oraz
skrypty odtwarzające. Kontrola `python3 -B sprawdz_armijo_22.py`
sprawdza obie tolerancje PG-BB, 18 rozwiązań Poissona i obliczenia
dziesiętne. Wykonano ją po rozpakowaniu w osobnym katalogu.

### Potwierdzenie stanu statycznego po korekcie wektorów

Na rewizji `6353198bc603c2895f8bfaf8b87b42f7a6925842` powtórzono
Build (`fm-f99c97d3-6bac-4808-8edf-c6b776f6c048`, 548,18 s).
Siatka B była identyczna bajt w bajt. Pierwsze uruchomienie zatrzymała
blokada zapisu magazynu sesji przed startem procesu solvera. Po zwolnieniu
zasobów nowe polecenie trafiło do próby
`run-live-95a60866a5c5a373c16ff20660a2562efa75eb4bb574ad2f80b6e0b3623028bb`.
Użyto tego samego pola 0,794 T pod kątem 45°, tego samego progu 0,003 A/m,
PG-BB, FEM CPU, double i strict. Zmieniono tylko stan początkowy względem
wcześniejszej próby PG-BB oraz ustawienia zapisu i nazwę wyjścia.

Przed startem obliczono poza solverem jedną poprawkę w lokalnych
płaszczyznach stycznych do wektorów z kroku 22. W liniowej pochodnej
uwzględniono wymianę i zmianę rzutnika przy ustalonym polu odmagnesowania.
Dla bazy stycznej T rozwiązano
`Tᵀ[2K_A/(μ₀Mₛ) + diag(Vᵢ mᵢ·Hᵢ)]Tu = Tᵀ diag(Vᵢ)H`,
gdzie K_A jest macierzą sztywności P1 ze stałą wymiany, Vᵢ to skupione
objętości węzłowe w Ni, a H to efektywne pole w A/m. Znormalizowano
`m + Tu` w Ni. Maksymalna zmiana wektora wyniosła 2,0563 × 10⁻⁸.
Poprawka jest eksperymentem dla tego modelu. Nie zmieniono reguły Armijo.

Natywny solver ponownie obliczył pełne pole z domknięciem Robina.
Zachował bez zmiany wszystkie 87 978 wektorów i zgłosił
`converged=true`, `reason=torque`, zero nowych iteracji. Maksimum
‖m × H_eff‖ wynosiło 0,00051096735 A/m przy zakończeniu i 0,00051097342 A/m
po ponownym obliczeniu. Obie liczby sprawdzono niezależnie z wektorów
na 70 633 aktywnych węzłach. Certyfikat pól ma status `matched`, a jego
identyfikator to
`sha256:9c27262086e07b00c7ff405b3434bae66fb027617bc5c3cde2c457612d2a3d6c`.
Stosunek do wartości z kroku 22 to około 1/54,2. Spełnienie kryterium
stacjonarności nie dowodzi osiągnięcia minimum globalnego.
API w badanej rewizji odrzuciło zwykły wynik bez wyjścia modalnego
z powodu `invalid native clock`. Sesja ma status niepowodzenia.

Do porównania z [rys. 2d](https://pmc.ncbi.nlm.nih.gov/articles/PMC12862454/#smll71873-fig-0002)
użyto kierunku i pionu kamery ortograficznej `view37` z archiwum MPH.
Dopasowano przesunięcie i powiększenie do pięciu końcówek. Odchylenie RMS
ich położeń wyniosło 1,77 piksela na kadrze o szerokości 128 pikseli.
Odwzorowano m_z w zakresie od −0,7 do +0,7. Rzut magnetyzacji na kierunek
pola ma średnią objętościową 0,97679. W węzłach m_z jest pomiędzy −0,2202
a +0,2277. Podobieństwo ułożenia przy końcach pozostaje jakościowe.
Rysunek dotyczy 0,8 T. Bez zapisanych wektorów autorów i przy różnym polu
nie da się wyznaczyć bezpośredniego błędu rozwiązania.

Osobno przecięto każdy z 56 końców płaszczyzną poziomą przechodzącą
przez oś danego pręta. Dla każdej połówki obliczono średnią objętościową
m_z z liniowego pola w czworościanach Ni. Najpierw przycięto elementy
do obszaru końców, a następnie do jednej strony osi. Odwrócenie
kolejności obu cięć zmieniło znormalizowane wagi funkcji kształtu
o mniej niż 2 × 10⁻¹². Suma objętości wyniosła 0,687071 µm³.

Na każdym końcu skierowanym w stronę +x lub +y średnia górnej połowy
była ujemna, a dolnej dodatnia. Na przeciwległych końcach znaki się
odwracały. Dla najwyższego końca +x w porównywanym narożniku średnie
wyniosły −0,02064 i +0,04687. To wartości Fullmaga po korekcie.
Z kolorów na rysunku autorów nie wyznaczano średnich objętościowych.

### Przerwanie odpowiedzi przy 14,26 GHz

Dla pola 0,794 T pod kątem 45° użyto skorygowanego stanu z potwierdzeniem
natywnym. Do niezależnej sesji wprowadzono magnetyzację wprost. Nie użyto
nieudanej publikacji kroku 0 jako automatycznego wejścia modalnego.
Budowa `fm-0ce3e1f8-06a4-40df-8d3f-c946984e20de` powtórzyła całą
siatkę B w 467,021 s. Włączono wymianę, odmagnesowanie i tłumienie
α = 0,008. Zadano jednorodne pole RF 1 mT wzdłuż z.

Próba FEM CPU
`run-live-51fa27aa437b066c294535b97024ff49c66b381cd8598572af3797021123a15c`
rozpoczęła pierwszy punkt. Rejestr postępu potwierdza częstotliwość
14,26 GHz, pole odmagnesowania, początkowe względne residuum 1 i zero
ukończonych częstotliwości. System zatrzymał proces sygnałem SIGKILL.
Dziennik jądra WSL potwierdził wyczerpanie limitu pamięci grupy procesów
20 grudnia 2026 o 18.36.55 CET. Anonimowy RSS zabitego procesu wynosił
9 845 460 KiB (9,39 GiB). Limit całego kontenera backendu wynosił 11 GiB.
Nie zapisano wektora odpowiedzi. Brak wyniku nie jest zerową amplitudą.

Przyczynę zapotrzebowania na pamięć można oszacować z rozmiaru bazy
GMRES. W [solverze wymuszonym](../../backends/fem/src/frequency_domain/driven_response_solver.cpp)
bez jawnego restartu domyślna długość cyklu jest równa limitowi iteracji,
tutaj 8192. [Implementacja CPU](../../backends/fem/cpu/frequency_domain/production_cpu_driven_response.cpp)
po publikacji pierwszego residuum przydziela bazę o `(r + 1) × 4N` liczbach
double dla N węzłów magnetycznych i długości restartu r. Przy N = 70 633
sama ta tablica wymagałaby 17,25 GiB dla r = 8192 i 0,272 GiB dla r = 128.
Druga baza przy prawym prekondycjonowaniu, macierz Hessenberga i pola FEM
zużywają pamięć osobno. Są to obliczenia rozmiaru, a nie odczyt zużycia
procesu ani dowód miejsca konkretnej nieudanej alokacji.

### Powtórzenie z krótszym cyklem GMRES

W odrębnej sesji powtórzono punkt przy 14,26 GHz z ustawieniami
`solver_restart_iterations=128` oraz `solver_max_iterations=512`.
Pozostawiono to samo pole, tłumienie, wzbudzenie i wejściowy stan
statyczny. Budowa `fm-477f8be2-db15-4316-b920-43ee4accb7bc`
trwała 470,972 s. Skrót SHA-256 siatki B pozostał zgodny, a raport
potwierdził cztery wybrane łuki. W przebiegu
`run-live-eb86a2a6c6e5cc51414b4ab5a5fcda6680b9fc651daabd1d3339fd149c95f392`
potwierdzono to samo początkowe residuum bezwzględne co poprzednio
(5,1265627033 × 10¹⁰ w normie układu liniowego) i względne 1.

GMRES zakończył 20 iteracji z residuum względnym 0,000473313749.
Żądany próg wynosił 0,001. Wynik przekracza próg porównania R3 równy
0,0001 oraz tolerancję 0,00001 wymaganą w bieżącej próbie R3.
Szczyt RSS procesu wyniósł 2,023 GiB w 1599 próbkach. Zachowany
manifest obejmuje jeden ukończony punkt w trybie `production_cpu`,
bez przejścia na inny solver. Sesja ma status niepowodzenia.
Podczas publikacji API odrzuciło metadane jednego punktu o rozmiarze
17 339 828 B. Granica wynosiła 204 × 70 633 + 16 384 = 14 425 516 B.
Usunięcie tylko białych znaków poza literałami tekstowymi sprowadziło
plik do 12 536 231 B bez zmiany zapisu żadnej liczby. Żaden wynik
odzyskany z katalogu roboczego nie jest zatwierdzonym wynikiem sesji.

Wartości w zachowanych danych XYZ i w Zarr były identyczne bajtowo.
Odtworzenie pola z obu składowych stycznych dało maksymalną różnicę
poniżej 10⁻¹⁸. Sprawdzono zgodność 87 978 współrzędnych, wszystkich
220 916 Tet4 w Ni i początkowej magnetyzacji z osobnym wynikiem relaksacji.
Skrót SHA-256 pola zespolonego w kolejności XYZ (część rzeczywista,
urojona, double little endian) wyniósł
`90d93232894f72b096fd72d3bedf637e02cd4ce8d0f0538a44261b5bd4c6e9b6`.

### Niezależna kontrola dynamiki na siatce B

Dla zależności czasowej exp(+iωt) przyjmijmy Jv = m₀ × v, u = δm,
b = −γ₀ J h_RF. Podstawiono zapisane u do
[równania Gilberta](../physics/0700-frequency-domain-linearized-llg.md).
Wyznaczono normę euklidesową różnicy względem b podzieloną przez normę b,
bez ważenia węzłów objętością. Lewa strona jest równa
`iω(u − αJu) + γ₀J[δH_d(u) + δH_ex(u) − u(m₀·H_eff)]`.
Wszystkie pola H wyrażone są w A/m.

Niezależnie złożono wymianę P1 z objętościami węzłowymi Ni oraz problem
potencjału P2 na całym obszarze z warunkiem Robina β = 4/L_max.
Układ ma 703 661 stopni swobody. Użyto skalowania diagonalnego i CG
z tolerancją względną 10⁻⁸. Wektor statyczny i obie części odpowiedzi
wymagały odpowiednio 451, 432 i 447 iteracji. Sprawdzono bilans energii
problemu Poissona. Dla statyki względne różnice względem certyfikatu
wyniosły 1,29 × 10⁻⁸ dla odmagnesowania i 1,64 × 10⁻¹⁴ dla wymiany.

| Zastosowane równanie dla tego samego pola u | Residuum względne |
| --- | ---: |
| Pełne LLG, dodatnie wymuszenie wzdłuż z | 1,823090070 |
| Po odwróceniu znaku wymuszenia | 0,221536018 |
| Dodatkowo bez statycznej części odmagnesowania | 0,010997936 |
| Dodatkowo bez obu członów wymiany | 0,000473313683 |
| Wartość raportowana przez GMRES | 0,000473313749 |

Przegląd kodu odtworzył trzy przyczyny w badanej ścieżce FEM CPU.

1. [Runner](../../crates/fullmag-runner/src/frequency_response.rs)
   buduje b ze znakiem minus.
   [Adapter operatora](../../backends/fem/src/frequency_domain/driven_response_solver.cpp)
   neguje obie części operatora przy tej samej prawej stronie.
   Samo odwrócenie znaku zmienia fazę o π, zachowując kwadrat modułu.
2. [Część statyczna](../../backends/fem/src/frequency_domain/zeeman_operator.cpp)
   uwzględnia tylko pole zewnętrzne. Projekcja dynamicznego pola
   odmagnesowania nie zastępuje części −u(m₀·H_d[m₀]).
3. [Wymiana](../../backends/fem/src/frequency_domain/operator_terms.cpp)
   otrzymuje stałą A w J/m jako wagę na krawędź. Nie odtwarza projekcji
   −2(K_A u)ᵢ/(μ₀ Mₛ Vᵢ) w A/m ani odpowiedniego członu statycznego.
   Porównano z [realizacją statyczną](../../backends/fem/cpu/mfem/interactions/exchange_mass_projection.cpp).

**Kontrola pełnego równania nie przeszła.** Do ponownej kwalifikacji
potrzeba analitycznego testu makrospinu przez produkcyjny GMRES i eksport
XYZ, testu pochodnej pełnego pola na niejednorodnej siatce oraz kontroli
residuum na Ni. Zmiana formatu metadanych nie naprawia dynamiki.

### Porównanie diagnostyczne z rysunkiem 4e

Do renderowania użyto kamery ortograficznej z `view36`, korygując
kierunek o 2,05°. Błąd RMS dopasowania 23 końców wyniósł 2,58 piksela.
Porównano Re(δm_z) przy fazie 0° w zakresie ±0,05 z
[rysunkiem 4e](https://pmc.ncbi.nlm.nih.gov/articles/PMC12862454/#smll71873-fig-0004).
Fazy wyświetlenia autorów nie ustalono. Największy moduł δm_z
w pierwszym odzyskanym polu wyniósł 0,001786.

Poniższe wartości oznaczają kwadrat modułu całki z zespolonego δm_z,
w jednostkach 10⁻⁴² m⁶, przed normalizacją widma. Użyto dokładnych
wag P1 w elementach przeciętych płaszczyznami x lub y = ±1,9 µm.

| Obszar | Fullmag, 0,794 T | [Zenodo](https://zenodo.org/records/18552513), 0,79388046 T | Iloraz |
| --- | ---: | ---: | ---: |
| Cała powłoka | 52,630 | 136,683 | 38,50% |
| Końce prętów | 1,121 | 14,334 | 7,82% |

Wartości dokumentują rozbieżność. Nie można jej przypisać samej siatce.
Nie wykazano odtworzenia modów, położeń szczytów ani amplitud z publikacji.

### Czy dokładniejsze rozwiązanie usuwa rozbieżność?

Powtórzenie przy 14,26 GHz, 0,794 T i 45° zmieniło tolerancję względną
GMRES z 10⁻³ na 10⁻⁵. Użyto tej samej siatki B, magnetyzacji, wymuszenia,
restartu 128 i limitu 512. Budowa `fm-6a9e6b73-4d40-4089-88b4-6c33f988222f`
trwała 455,543 s. Próba
`run-live-82b9895c8153d29e3d1ee58fc4d96d4459ce869080e6f730738fd9b3f01519ac`
zakończyła się po 34 iteracjach przy szczycie 2,015 GiB RSS procesu
w 2389 próbkach. API odrzuciło plik metadanych 17 340 259 B przy
niezmienionym limicie 14 425 516 B. Bez odstępów zajmuje 12 536 662 B.
Zachowane pole ma SHA-256
`11977ae3558945137742448d18cbc8b06d7374f4483b479583ae9c828e4d8904`.

Residuum GMRES spadło do 0,00000629410521, poniżej progu technicznego
R3. Po odwróceniu znaku i pominięciu tych samych pól niezależny rachunek
dał 0,00000629417393. Pełne LLG nadal daje 1,82308310. Względem próby
dokładniejszej norma różnicy wektorów wyniosła 0,0639%. Różnica sygnału
całej powłoki wyniosła 0,00184%, na końcach 0,0293%. Iloraz sygnału
końców do najbliższego punktu Zenodo wyniósł 7,817%. Zbyt luźna
tolerancja GMRES nie wyjaśnia obserwowanej rozbieżności.

W [zapisie wyników](../../crates/fullmag-runner/src/frequency_response.rs)
ograniczono formatowanie gęstych tablic i usunięto powtórny zapis
niezmienionego punktu przy uzupełnianiu zestawień. Rozmiary dopuszczalne
pozostały bez zmian. Obie próby poprzedzały tę zmianę. W późniejszej
[kontroli odpowiedzi Ni-28](#odpowiedź-skorygowanego-operatora-na-pełnej-powłoce-ni)
odczytaliśmy pola zespolone przy obu tolerancjach.

### Korekta operatora wymuszonego FEM CPU

W obydwu opisanych przebiegach działał pakiet
`6353198bc603c2895f8bfaf8b87b42f7a6925842`. W jego adapterze CPU
negacja obu macierzy przy zachowanym prawym członie odwracała zespoloną
odpowiedź. Sama zmiana fazy o π zachowuje intensywność. Współczynnik
wymiany w J/m trafiał do operatora bez całkowania po elementach i podziału
przez masę magnetyczną węzła. Człon przywracający uwzględniał pole zewnętrzne
bez rzutu statycznego pola wymiany i odmagnesowania.

Poprawka dla swobodnych, nieperiodycznych Tet4 P1 bez DMI zachowuje znaki
macierzy, integruje wymianę i odejmuje raz podłużną część pola wewnętrznego.
Szczegóły zawiera [nota o linearyzacji](../physics/0700-frequency-domain-linearized-llg.md).
Błąd montażu zatrzymuje żądany przebieg produkcyjny. Test pojedynczego momentu
porównuje zespolone XYZ poniżej rezonansu i w rezonansie, dla obu konwencji
czasu, także z podłużnym polem wewnętrznym. Test dwóch różnych orientacji
porównuje pochodną momentu z różnicą centralną.

Sprawdzono niezależnie sam wzór na siatce B. Spośród 361 795 par węzłów
118 554 współczynniki pozadiagonalne były dodatnie, a 243 241 ujemne.
Zachowanie znaku jest istotne. Względna różnica rzutu statycznego pola
wymiany względem zapisanego pola wyniosła 7,11 × 10⁻¹⁴. Dla zespolonych
zaburzeń z poprzednich prób porównanie wymiany w lokalnych bazach
z pełną macierzą kartezjańską dało 1,32 × 10⁻¹⁴ i 1,28 × 10⁻¹⁴.
Ten rachunek odtwarza działanie operatora na zapisanych wektorach.

Poniżej zestawiamy kontrolę obu wcześniejszych wektorów z nowym pomiarem
na poprawionym operatorze. Zmiana nie kwalifikuje solvera modalnego, GPU
ani warunków okresowych.

### Sprawdzenie objętości i bilansu mocy

Powtórzono niezależną rekonstrukcję na obu **wcześniejszych** wektorach
z pakietu `6353198bc603c2895f8bfaf8b87b42f7a6925842`. Przyjęto
γ₀ = μ₀ × (193,6 × 10⁹ rad/(T·s)) z μ₀ = 4π × 10⁻⁷ H/m,
a dla pomocniczych rozwiązań Poissona P2 tolerancję względną 10⁻¹¹.
Względna różnica statycznego pola odmagnesowania względem zapisu
backendu spadła do 1,17 × 10⁻¹¹. Największa objętość węzłowa była
650,72 razy większa od najmniejszej.

| Tolerancja GMRES | Norma węzłowa | Norma z masą skupioną | Całka P1 | Maksimum | Moc RF [nW] | Straty Gilberta [nW] |
|---|---:|---:|---:|---:|---:|---:|
| 10⁻³ | 1,823090 | 1,822094 | 1,821910 | 2,030381 | −0,892287 | +0,892315 |
| 10⁻⁵ | 1,823083 | 1,822087 | 1,821904 | 2,033640 | −0,892344 | +0,892344 |

Każdy błąd to norma residuum podzielona przez tę samą normę wymuszenia.
Całka P1 używa na każdym tetraedrze macierzy masy z wyrazami
Vₜ(1 + δᵢⱼ)/20. Maksimum jest ilorazem maksimów długości wektorów.
Dla konwencji exp(+iωt) moc RF wynosi
−ωμ₀Mₛ Im Σᵢ Vᵢ hᵢ*·uᵢ / 2, a moc tłumienia
αω²μ₀Mₛ Σᵢ Vᵢ |uᵢ|² / (2γ₀). Ujemna moc RF przy dodatnim
tłumieniu i pasywnym stanie równowagi jest sprzeczna z bilansem.
Ważenie objętością nie usuwa błędu równania.
Zmiana znaku całego pola pozostawia błąd objętościowy około 0,22.

[W CI](https://github.com/MateuszZelent/fullmag/actions/runs/50684216714/job/156396982509)
przeszły testy ABI, fazy makrospinu, pochodnej momentu i składania wierszy
P1 z wyłączeniem powietrza. Dotyczą konkretnych części operatora.
Wariant z Ku1 wymaga dodatkowo wspólnego Mₛ węzłów magnetycznych.
Przy Ku1 = 25 kJ/m³ podwojenie Mₛ z 400 do 800 kA/m zmniejsza Hk
z 99,47 do 49,74 kA/m. W pomiarach Ni nie było tego członu.

### Odpowiedź skorygowanego operatora na pełnej powłoce Ni

Na rewizji `e88717cda8b4c9ef7a0e99678aada070ef4c0f66` powtórzono **wymuszoną
odpowiedź w dziedzinie częstotliwości** przy 14,26 GHz, polu 0,794 T pod kątem
45° i jednorodnym pobudzeniu 1 mT wzdłuż z. Użyto FEM CPU double, magnetyzacji
P1, wymiany z warunkiem Neumanna i potencjału z warunkiem Robina. W obu
próbach sprawdzono identyczność opcji fizyki, siatki B i początkowego
wektora równowagi. Po zewnętrznej korekcie kroku 22 Fullmag potwierdził
maksymalny moment 0,0005109734 A/m w kroku 0. Ten pomiar nie dowodzi
samodzielnego dojścia PG-BB do progu 0,003 A/m.

| Względna tolerancja GMRES | Iteracje | Residuum solvera | Niezależne residuum węzłowe LLG | Niezależne residuum objętościowe P1 |
|---|---:|---:|---:|---:|
| 10⁻⁵ | 39 | 8,7151224 × 10⁻⁶ | 8,7151222 × 10⁻⁶ | 6,6166278 × 10⁻⁶ |
| 10⁻⁷ | 57 | 9,0535074 × 10⁻⁸ | brak pomiaru | brak pomiaru |

Dla pierwszego rozwiązania podstawienie przeciwnego znaku pobudzenia
zwiększyło residuum węzłowe do 2,0000. Moc pochłonięta wyniosła
4,470401 nW, a straty Gilberta 4,470826 nW. Iloraz wyniósł 0,999905.
Porównanie zespolonych pól obu prób w 70 633 węzłach Ni daje względną
różnicę normy wektora XYZ równą 1,27945 × 10⁻⁴. Największa zmiana fazy
δm_z w węźle to 0,02130°. Zmiana tolerancji nie tłumaczy różnicy faz
obserwowanej na filmach.

W tabeli całkujemy zespolone δm_z w podanej objętości, potem liczymy
kwadrat modułu całki. Porównanie dotyczy pierwszego rozwiązania
i najbliższego punktu [danych autorów](https://zenodo.org/records/18552513).
Różnica pól wynosi 0,11954 mT. Udziały w ostatniej kolumnie dotyczą
kwadratów modułów. Nie są stosunkiem amplitud.

| Objętość | Fullmag 0,794 T [10⁻⁴² m⁶] | Dane autorów 0,79388046 T [10⁻⁴² m⁶] | Iloraz |
|---|---:|---:|---:|
| Cała powłoka | 110,4361 | 136,6828 | 80,80% |
| Zakończenia | 6,2535 | 14,3339 | 43,63% |

Dla konwencji exp(+iωt) faza całki po końcach względem całej próbki
wynosi −2,67° w Fullmagu. W plikach `fmr_rot_re_im_8subs_14GHz_CAPS.txt`
i `fmr_rot_re_im_8subs_14GHz_FINAL.txt` wynosi −7,87° przy 0,793880 T
oraz −72,79° przy 0,773473 T. Ta miara różni się od fazy czterech lokalnych
sygnałów względem pierwszego końca. Na widocznej powierzchni szóstego
rzędu od dołu otrzymano 0°, −0,08°, 0,90° i 3,18°. Dopasowanie po 126
próbek z każdego pliku `floating_45deg_1.txt` do `floating_45deg_4.txt`
daje 0°, 8,57°, 33,40° i 130,20°. Względną fazę liczymy jako arg(zⱼ·z₁*).
Same pliki przebiegów nie określają współrzędnych sond ani pola. Wartość
0,77347 T pochodzi z klatki filmu autorów.

W historii modelu MPH widok powierzchniowy `pg26` dla eksportu
`14GHz_45deg_077T.gif` ma `ppr(dmZ)`, przedział od −0,1 do 0,1
i [pełny cykl harmoniczny](https://doc.comsol.com/6.4/doc/com.comsol.help.comsol/comsol_ref_results.37.223.html).
Węzły całek objętościowych zawierają bezpośrednio część rzeczywistą
i urojoną dmZ. Kolor na ekranie, wielomian FEM oraz całka obszarowa
opisują różne odczyty. Nie zweryfikowano działania
[operatora ppr](https://doc.comsol.com/6.4/doc/com.comsol.help.comsol/comsol_ref_definitions.21.039.html)
dla konkretnego wektora zapisanego w COMSOL.

W dodatkowej kontroli dopasowano kamerę ortograficzną do obrysu 30 klatek
i siatki MPH. Na rastrze co 5 pikseli stosunek pola przecięcia masek do
pola ich sumy wyniósł 0,970. Dla 360 kierunków mediana błędu obrysu
wyniosła 0,33 px, a 95. percentyl 13,99 px. W szóstej warstwie środki
czterech barwnych obszarów leżą w rzucie na powierzchni 105–110 nm od osi
prętów. Dla tego samego pola Fullmaga z przebiegu `81a2f789` bezpośrednia
interpolacja P1 na pierwszym widocznym trójkącie i średnia zespolona w
promieniu 5 pikseli dały 0°, 0,16°, 1,99° i 3,32°. Na osi 15 nm pod
końcem pręta otrzymano 0°, −0,60°, 1,00° i 0,75°. Uzgodnienie kamery
nie odtwarza przesunięcia z filmu przy innym polu.

[Suplement, S4 i S6](https://pmc-oa-opendata.s3.amazonaws.com/PMC12862454.1/SMLL-22-e08983-s002.pdf)
wiąże przesunięcie fazy ze sprzężeniem dipolowym między zakończeniami.
W szeregu rur efekt maleje po zwiększeniu rozstawu. Porównanie z
[rysunkiem 5](https://pmc.ncbi.nlm.nih.gov/articles/PMC12862454/#smll71873-fig-0005)
wymaga relaksacji przy polu filmu, zgodnych sond i kontroli wpływu granicy
powietrza. W S4 potencjał na odległej granicy wynosi zero. Tu użyto warunku
Robina na obszarze 6,465 × 6,465 × 5 µm. **NOT VERIFIED** pozostają
odtworzenie przesunięć faz w warunkach filmu, zbieżność względem siatki
i całe widmo. Pomiar dotyczy tej wersji solvera wymuszonego FEM CPU.

| Dane potwierdzone w Zarr | Identyfikator lub SHA-256 |
|---|---|
| Równowaga po korekcie | `run-live-0aaf124138d3371f28883bbd23e2c47554c381705a34b02e6c4e3e9e49454dd6` |
| Odpowiedź 10⁻⁵ | `run-live-81a2f789d5ac65108edc5a790b1b1416a7320d2e9ea3bcd6fc3b53a77da0be3d` |
| Odpowiedź 10⁻⁷ | `run-live-9076484c04eec24fe6516a9aa8e6c02db81dc6c310596360e9c7e524ea0d0ddb` |
| Siatka FMMT | `b3a91aa22c777c6041738d33de1869336e7b60355adc8092721aa12bef56a560` |
| Równowaga przekazana do obu obliczeń | `cb7a66ded3cbc91668a5dbe1d2675daf8324b0cb02d91573a87318328672d64c` |
| Pole XYZ 10⁻⁵ | `1f6eaa1c4b93d0b1f683bc7b6a63dafdca5ad13c95303bcdf66661ace24f3f02` |
| Pole XYZ 10⁻⁷ | `18bbf7ed23caf611f9bf2522563d07dc391d1f7d34cbd41a843a57b0e1c50b14` |

### Znak pochodnej momentu na całej siatce Ni

Na siatce B wybrano jeden kierunek q. Jest to część rzeczywista pola
z 34 iteracji starego solvera, rzutowana na płaszczyzny styczne i dzielona
przez największą długość wektora węzłowego. Dla każdej pary
m± = normalize(m₀ ± εq) ponownie złożono pole i moment
τ = −γ₀ m × H_eff. W stałych płaszczyznach stycznych przy m₀ porównano
P₀[τ(m+) − τ(m−)]/(2ε) z Lq = −γ₀ m₀ × [δH − q(m₀·H_eff,0)].
Błąd oznacza normę różnicy ważoną objętościami węzłowymi podzieloną
przez tę samą normę Lq. Różnice skończone korzystają z pełnej macierzy
sztywności, a Lq z sumy po parach z zachowaniem znaku każdej wagi.
Obie realizacje dynamicznej wymiany różnią się względnie o 5,95 × 10⁻¹⁵.

| ε | Błąd przy tolerancji Poissona 10⁻¹¹ | Błąd przy 10⁻¹³ | Błąd po zastąpieniu L przez −L przy 10⁻¹¹ |
|---|---:|---:|---:|
| 0,01 | 3,38833 × 10⁻⁵ | nie badano | 1,999967 |
| 0,005 | 8,47116 × 10⁻⁶ | nie badano | 1,999992 |
| 0,0025 | 2,11783 × 10⁻⁶ | nie badano | 1,999998 |
| 0,0001 | 3,53337 × 10⁻⁹ | 3,38852 × 10⁻⁹ | ≈ 2 |
| 0,00001 | 2,56955 × 10⁻⁸ | 2,59523 × 10⁻¹⁰ | ≈ 2 |

Przy ε od 0,04 do 0,0025 każde zmniejszenie kroku o połowę obniża błąd
od 3,997 do 4,000 razy. Przy najmniejszym ε wynik silnie zależy od
tolerancji Poissona. Przy ε = 10⁻⁵ i tolerancji 10⁻¹³ pominięcie
statycznego przesunięcia od pola odmagnesowania daje błąd 0,179194,
a pominięcie obu wkładów wymiany daje 0,004845. Niezależny rachunek
NumPy i SciPy sprawdza jeden kierunek dla 70 633 węzłów magnetycznych
i 703 661 stopni swobody P2. Na poprawionym operatorze
sprawdziliśmy [jeden punkt dla Ni-28](#odpowiedź-skorygowanego-operatora-na-pełnej-powłoce-ni).
Porównanie pełnego widma z publikacją pozostaje otwarte.

### Oddzielny błąd przed uruchomieniem obliczeń

Przy próbie GPU polecenie Build `fm-a224790e-418a-472f-90d9-06710967c6c7`
odtworzyło siatkę B bajt w bajt. W przebiegu
`run-live-237b37f097834102ec3a33a669851cf0f645e63652ce417185c08601413fcb04`
potwierdzono rezerwację RTX 3080 i późniejsze zwolnienie zasobów. Przy
sprawdzaniu zgody na start zarejestrowano 843 konflikty blokady, zero
odmów z powodu wieku próbki i zero tymczasowych odmów inwentaryzacji GPU.
Ostatnia odmowa dotyczyła magazynu sesji. Zabrakło katalogu próby solvera.
Maksimum 920 MiB z 475 odczytów całej karty nie mierzy zapotrzebowania
solvera. Osobna próba po wyborze krawędzi w UI na CPU zgłosiła 3579
konfliktów i również nie zaczęła obliczeń.

W teście z dwoma uchwytami do jednego magazynu sam współbieżny odczyt
wystarczył do odtworzenia odmowy. Nie ustalono tożsamości każdego
posiadacza blokady w sesji. Pierwsze wydanie zgody nadal wymaga wyłączności.
Powtórne sprawdzenie wykorzystanego uprawnienia współdzieli blokadę
z odczytami sesji i rejestru hosta, zawsze w kolejności host → sesja.
Błędny token, zmiana epoki i równoczesny zapis muszą zatrzymać start.

W kolejnej próbie na tej samej karcie i siatce
(`fm-73b0da0f-cd4b-48de-8632-dcb9d601353c`, 502,646 s)
polecenie `fm-3b10ad42-b1e2-4251-adee-528cfce77f3f` utworzyło przebieg
`run-live-9b571014afe90801aba91dbfcebb0cd2fbc63999aa4cdadbf5105089d88f9a43`.
Wykonano 865 obserwacji konfliktu, tym razem ostatnia dotyczyła deskryptora
rejestru zasobów hosta. Wpis poprzedniego właściciela wskazywał zwolnienie.
Nie jest to identyfikacja procesu, który w tej chwili zajmował deskryptor.
Licznik przestarzałych próbek i licznik tymczasowych odmów inwentaryzacji
GPU pozostały zerowe. Obie rezerwacje zwolniono. Nie powstał katalog
obliczeń ani wynik Zarr. Z 412 pomiarów całej karty uzyskano 1348 MiB
na początku i maksymalnie 1563 MiB. Żadna z dwóch prób nie rozstrzyga
o czasie, zbieżności ani zużyciu VRAM przez relaksację 28 prętów na GPU.

### Chwilowa pochodna z pola początkowego

Dla pola efektywnego z pierwszej próby obliczono prawą stronę
[równania LLG](../physics/llg_conventions.md) w węzłach Ni. Użyto pełnej
precesji, α = 0,008 oraz γμ₀ = 243 284,935 m/(A·s), bez pola RF.
Sprawdzono postać uwikłaną Gilberta i prostopadłość pochodnej do m.
To analiza zapisanego pola w chwili zerowej. Nie wykonuje iteracji
minimalizatora ani całkowania w czasie.

Dla wartości węzłowych dᵢ = ∂m_z/∂t na czworościanie o objętości V
całka kwadratu interpolacji P1 wynosi V ((Σdᵢ)² + Σdᵢ²) / 20.
Wartość skuteczna to pierwiastek z sumy całek podzielonej przez objętość
danego obszaru. Do końców przypisano elementy o środku z max(|x|, |y|)
co najmniej 1900 nm.

| Część Ni | Tet4 | Objętość [µm³] | Średnia ∂m_z/∂t [1/ns] | Wartość skuteczna [1/ns] |
|---|---:|---:|---:|---:|
| Całość | 220 916 | 4,807651 | 0,00342 | 34,34 |
| Końce | 28 740 | 0,682429 | 0,03341 | 27,19 |
| Pozostała część | 192 176 | 4,125222 | −0,00154 | 35,38 |

Pochodne przeciwnego znaku na kolejnych warstwach w dużej mierze znoszą
się w średniej. Z samej początkowej pochodnej nie można wyznaczyć
częstotliwości rezonansu ani amplitudy modu na końcach.

### Wcześniejsza rekonstrukcja regularna

W tabelach poniżej R1–R3 nadal oznaczają
wcześniejszą, regularną rekonstrukcję.

W R1 pierwotna interpolacja przyniosła nakładające się trójkąty. Próba
przejścia przez STL przekroczyła 600 s. Kontrola OCC wykazała zawracanie
promienia południka przy biegunie. Po poprawce interpolacji i wyłączeniu
takiego przejścia dla parametrycznego woodpile geometryczne R1 przeszło
z tymi samymi rozmiarami i progami. Zmierzono jedną składową Ni i dwie
niemagnetyczne, w tym wspólną wnękę. Cztery przekątne nie wykazały przegrody.
Maksymalny błąd współrzędnej naroża na konturze wewnętrznym wyniósł
0,019 nm, na zewnętrznym poniżej 0,001 nm. Grubości w 18 przekrojach
normalnych wyniosły 29,56–30,40 nm przy dopuszczalnych 27–33 nm.

### Kontrola relaksacji na próbce R1

Próbę statyczną dla 0,8 T i 45° oraz próbę z żądaniem odpowiedzi dla
0,79 T i 45° zatrzymał limit 600 s obejmujący przygotowanie i solver.
Zapisano odpowiednio 600,74 s i 600,86 s, około 2152 i 2154 MiB RSS.
Druga próba dodatkowo nie przeszła końcowego sprawdzenia zgodności
pakietu z checkoutem po zmianie źródeł. Raporty diagnostyczne
`141062190e7d4ea4adc412de4e656d46` i `9aa450af7972455e8c35543de5f3dcf1`
nie dostarczają certyfikatu równowagi ani mapy FMR. Składowych z eksportu
autorów nie traktujemy jako niezależnego wyniku Fullmaga.

### Osiem podwarstw

Każdy z pięciu wariantów miał tę samą geometrię. Zmierzono 63 skrzyżowania,
48 zakończeń i 216 odcinków normalnych. Gmsh odrzucił zdegenerowaną próbę HXT
i zastosował Delaunaya w każdym wariancie. Czas obejmuje ponowienie.
Statystyki krawędzi podano dla skrzyżowania najbliższego początkowi układu.
Dwa pierwsze wiersze mają komplet pomiarów oraz **niezaliczoną geometrię**.

| Próba | N | Tet4 Ni / pow. | N w Ni | Mediana / p95 [nm] | Jakość Ni / pow. | Czas [s] | RSS [MiB] | Objętość Ni [nm³] |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| R2-base | 116627 | 295606 / 400246 | 95553 | 63.118 / 73.839 | 0.04920 / 0.00302 | 241.39 / 250.73 | 1163.0 | 4135312065 |
| R2-joints | 238954 | 465730 / 1006617 | 149354 | 40.936 / 44.407 | 0.05038 / 0.00709 | 320.02 / 336.86 | 1899.3 | 4131537757 |
| R2-caps | 451681 | 491776 / 2332566 | 158145 | 63.122 / 72.528 | 0.04358 / 0.00490 | 440.42 / 466.82 | 3169.9 | 4138471323 |
| R2-both | 571030 | 657533 / 2919953 | 211675 | 40.867 / 44.926 | 0.04539 / 0.00851 | 539.52 / 570.77 | 3963.3 | 4133396540 |
| R2-global | 404033 | 1142661 / 1193132 | 367308 | 41.154 / 44.643 | 0.04880 / 0.00152 | 535.26 / 567.06 | 3342.8 | 4143440770 |

| Wariant | Trafienia aktywnych reguł | Grubość min–max [nm] | Maks. błąd wewn. / zewn. [nm] | Wynik |
|---|---|---|---|---|
| Tło 60 nm | brak reguł | 28,662–30,571 | 3,019 / 2,929 | 30 przekroczeń przy łukach końców |
| Skrzyżowania 30 nm | 63/63 | 28,969–30,571 | 3,019 / 2,929 | 30 przekroczeń przy łukach końców |
| Zakończenia 30 nm | 48/48 | 29,597–30,401 | 1,070 / 0,932 | zaliczono |
| Obie strefy 30 nm | 111/111 | 29,192–30,401 | 1,070 / 1,296 | zaliczono |
| Globalnie 30 nm | brak reguł | 29,192–30,452 | 1,070 / 1,296 | zaliczono |

W każdym przypadku wystąpiła jedna spójna powłoka i dwie niemagnetyczne
składowe, wnęka i otoczenie. Nie wykryto przegrody ani niewłaściwego Tet4.
Przy tle i samych skrzyżowaniach wszystkie grubości były w granicach
27–33 nm, ale wewnętrzna powierzchnia przekroczyła tolerancję położenia 3 nm.
Dlatego potrzebne są osobne pomiary obu powierzchni.

Wariant z obiema regułami zmniejszył liczbę Tet4 w Ni o około 42% względem
globalnego. W otoczeniu miał około 2,45 razy więcej Tet4. Łącznie wymagał
o około 41% więcej węzłów i 19% więcej pamięci. Dla tej geometrii samo
zawężenie reguły do kontaktów i zakończeń nie dało oszczędności całości.
Warto porównywać osobno obie domeny i obejrzeć strefę przejścia w powietrzu.

## Wybór w widoku 3D i rzeczywista przebudowa

Próba Chromium `51f1a17c17094c2e91808cd52332cb0a` dotyczyła
[próbki 3 × 3](../../examples/fem_woodpile_mesh_qa.py) z sześciu pełnych
prętów. Do pomiaru siatki modelu z 28 prętów powyżej użyto API.
W próbce wskaźnik wybrał środkowe skrzyżowanie, a potem dwie krawędzie
CAD, z których jedną wykluczono. Katalog zawierał 90 krawędzi, w tym
36 łuków przecięć. Tryb automatyczny pomijał szwy. Podgląd obejmował
strefę 4 nm. W pięciu ujęciach zapisano stan początkowy, edycję, porównanie,
ponowne otwarcie i wybór krawędzi. Sprawdzono oba motywy, widoczny canvas
1009 × 594 i aktywny WebGL. Kontrole obejmowały anulowanie przed wysłaniem,
odmowę nieaktualnej rewizji, utratę odpowiedzi z identycznym ponowieniem
oraz odczyt reguł z archiwum przez API i odświeżenie działającej sesji.

| Polityka | Tet4 | Mediana w promieniu 20 nm | Wybrany łuk | Wykluczony łuk | Daleko od skrzyżowań |
|---|---:|---:|---:|---:|---:|
| Tło | 120 028 | 6,7899 | 4,7799 | 4,7799 | 7,4834 |
| + środkowe skrzyżowanie | 148 956 | 2,7199 | 1,9166 | 4,7799 | 7,3958 |
| + reguła Edge | 152 517 | 2,6185 | 1,4377 | 4,7799 | 7,4231 |

Podano mediany długości unikalnych krawędzi Tet4 w nm. Do łuku zaliczamy
odcinki, których oba końce leżą do 0,05 nm od łamanej CAD. Na łuku w środku
było kolejno 6, 15 i 20 odcinków, na wykluczonym po 6. Do pomiaru daleko
od złączy wybieramy środki odcinków ponad 50 nm od najbliższego skrzyżowania
w obszarze |x|, |y| < 150 nm i |z| < 19 nm. Zmiana w otoczeniu może
obejmować również wykluczoną krzywą, jeśli leży wewnątrz innej strefy.

### Kontrola w ośmiu warstwach oraz regresja czasu pobierania

Chromium w próbie `94f49270cf004e3cbc258ea5f7aacfcf` potwierdził 56
końców. Warstwa zasobów przerywała budowę katalogu CAD po 30, 60 i 90 s.
Każde ponowienie zaczynało obliczenia od początku. Po zmianie pobranie
ma jeden limit klienta 375 s przy limicie serwera 360 s. Anulowanie
po zmianie rewizji nadal obowiązuje. Pierwsze pełne pobranie po zmianie
trwało 111,413 s. W dwóch kolejnych próbach `eebd9dd218474e9fa75883f639b0bb50`
i `1cb7b23724eb44afa102cfb0cb254e32` test zakończył się przed potwierdzeniem
całego scenariusza, odpowiednio podczas odzyskiwania odpowiedzi i odczytu
po przeładowaniu. Stany poleceń oraz reguły sprawdzono w API.
Archiwa osobnych sesji testowych zachowano przed ponowieniem.

**Pełna próba Chromium** `7017e483dbcf4126be00a55121e6edc8` przeszła
bez błędów. W modelu 28 prętów potwierdzono położenie wszystkich
56 końców w danych wierzchołków przesłanych do WebGL. Na 1368 krzywych
katalogu sprawdzono dokładne cztery identyfikatory reguły. Obserwacja
strefy w widoku potwierdziła 20 nm, zmianę na 25 nm oraz przywrócenie
20 nm przed zatwierdzeniem. Porównanie całej sceny potwierdziło brak zmian.
Canvas był widoczny, kontekst aktywny, bufor 1009 × 594.

W tej samej próbie na osobnym modelu sześciu prętów wykonano trzy budowy,
porównanie, wybór wskaźnikiem, wykluczenie i ponowne otwarcie projektu.
Po celowym zgubieniu obu odpowiedzi wysłano dwa identyczne żądania
i potwierdzono jedno polecenie `fm-ba054265-105a-4eb2-9e38-03e4d8963607`.
Ostatnia generacja `15264416089384891332` zachowała regułę skrzyżowania
i wybór jednego łuku z jednym wykluczeniem. Mediana raportowana w strefie
Edge to 2,4514 nm z 2644 próbek. Ta miara obejmuje otoczenie. Pomiar
odcinków na samej krzywej podano w tabeli powyżej.

### Pojedynczy krok na sześciu pełnych prętach

Próba `run-live-2a786a9d76f10d2c2373252a257763ec53fc0f092d1d09b546b0fa2555720123`
z polecenia `fm-0e92c866-5810-4e6a-843c-beb836fdbf7c` sprawdzała
przekazanie do solvera siatki początkowej próbki 3 × 3. Plan zawierał
20 401 węzłów i 120 028 Tet4, w tym 15 844 węzły aktywne i 64 431
elementów magnetycznych. Użyto FEM CPU double strict, wymiany
i rozmagnesowania, Mₛ = 800 kA/m i A = 13 pJ/m, bez pola zewnętrznego.
Początkowe m wskazywało oś x. Po jednym kroku energia zmalała z 91,9041
do 88,7489 aJ, a μ₀ max ‖m × H_eff‖ z 259,499 do 118,777 mT.
Zakres m_z wyniósł od −0,12329 do +0,12277. Celowo zadano
`max_steps=1`. Zakończenie `max_steps` i `converged=false` nie oznacza
równowagi. To inny materiał i pełne pręty, bez powłoki z modelu Ni.

### Czy Compute zachował skrzyżowanie i wybraną krawędź?

W próbie Chromium `7017e483dbcf4126be00a55121e6edc8` zapisano środkowe
skrzyżowanie `L0:R1/L1:R1`, ręcznie wybrany łuk i jeden wykluczony łuk.
Porównano projekt `.fms`, zapisany w nim edytowalny Python, jego ponowny
import przez API i scenę nowej sesji. Obie reguły i ich parametry SI
były identyczne. W tej sesji powtórzono Build i wykonano jeden krok
relaksacji. Zestawienie dotyczy pakietu FEM CPU
`6353198bc603c2895f8bfaf8b87b42f7a6925842`.

| Okno pomiarowe | Tet4 w materiale | Tet4 w powietrzu | Mediana [nm] | P95 [nm] | Słabe | Nieprawidłowe |
|---|---:|---:|---:|---:|---:|---:|
| Rdzeń o promieniu 20 nm | 19 766 | 371 | 3,2585 | 3,7408 | 18 | 0 |
| Strefa Edge o grubości 4 nm | 2 203 | 441 | 2,4514 | 2,8910 | 3 | 0 |

Miarą jest najdłuższa krawędź każdego Tet4 w strefie. Okna nakładają się.
Mediana 1,4377 nm w tabeli wyboru 3D dotyczy wyłącznie odcinków na łuku.
W obu strefach minimalny mean ratio wyniósł 0,02027. Zagęszczenie nie
usunęło wszystkich słabych elementów. Lista grup w rdzeniu jest skrócona.

Przed Compute domena miała generację `15264416089384891332`. Po publikacji
wyniku miała generację `6047676344591086814`. Każdy raport wskazywał swoją
aktualną generację. Trzy bufory FMMT v2 z przeglądarki, powtórzonego
Build i ponownego odczytu po Compute zawierały te same 7 051 296 bajtów.
Ich SHA-256 wynosi `67eb59f97cbbd5c978d980d0aacde4a9646774080d10184c786bed57f0488bc3`.
Porównano z planem wszystkie współrzędne, typy, indeksy, offsety, numery
globalne, role ścian i markery materiału oraz pełne rekordy pomiarowe obu
reguł. Zgodne były 25 524 węzły, 152 517 Tet4 i 26 334 trójkąty granic.
W materiale było 20 632 aktywnych węzłów i 92 140 Tet4.

Z planu niezależnie odtworzono [binarny skrót v3 oraz skrót v2 z JSON](../../crates/fullmag-ir/src/mesh_hints.rs).
Pierwszy identyfikuje topologię w widoku, drugi trafia do metadanych
przez `topology_fingerprint_v6`. Odtworzono też [podpis solvera](../../crates/fullmag-runner/src/artifacts.rs)
`solver_mesh_signature`. Porównanie różnych formatów skrótu wprost
prowadziłoby tu do fałszywego alarmu.

Polecenie `fm-b8d821bd-f6bc-4399-bbf2-43dae0d26502` i próba
`run-live-5a8c705659f256d5643293c0b772cb28b1e50c6e190bbfee7f57d862e4e34338`
zakończyły się poprawnie, kod procesu 0. Użyto tego samego materiału
i wymuszonego FEM CPU double strict co w kontroli powyżej. Po jednym
zaakceptowanym kroku PG-BB energia zmalała z 91,9369 do 88,7754 aJ,
a μ₀ max ‖m × H_eff‖ z 280,462 do 115,796 mT. Zakres m_z wyniósł
od −0,12479 do +0,12259. Początkowe i końcowe m są zgodne bajtowo z Zarr
po uwzględnieniu porządku składowych. Sprawdzono normy, średnie ważone
objętością i bilans energii. Zakończenie `max_steps` z `converged=false`
potwierdza wyłącznie przepływ danych i jeden krok. Próba nie kwalifikuje
równowagi ani widma powłoki Ni.

Porównanie pokazało też, że źródło limitu objętościowego 5 nm zmieniło się
z domyślnego na jawne po uzupełnieniu przez importer pustego aliasu
`hmax`. Przy jednym obiekcie limit odziedziczony miał tę samą wartość.
Na dwóch właścicielach z różnymi limitami odtworzono utratę pól 2 i 8 nm
oraz stref przejścia. [Test regresji](../../packages/fullmag-py/tests/test_mesh_bulk_fields.py)
sprawdza uzgodnienie planu z raportem po poprawce. [Test z dwiema kulami](../../packages/fullmag-py/tests/test_shared_domain_body_hmax.py)
mierzy oddzielnie efekt zamiany limitów 6 i 18 nm. Powyższy przebieg
Compute pochodzi sprzed tej poprawki.

## Identyfikatory prób

| Kontrola | Identyfikator operacji |
|---|---|
| A, B | `7739f5a175f04b61944d00daba883dbf` |
| D9, D8, przed grupowaniem | `a380dd997c834198abf0844d6d22de30` |
| D9, D8, wspólne pole odległości, dane w tabelach | `1b8d5caacd184ff3995061aa90606411` |
| F, pierwsza seria dodatniego wciśnięcia | `a54b12fc05cc4d3ba651a5f299a39ff2` |
| F, ze stałym oknem przeglądu | `f2adfe49ec5c4de2b5995842a96a2d1c` |
| F, szczelina i styczność | `11fd5fb3925648e88ed88cfecbc93758` |
| C1, C0.5 i E, pierwsza seria | `af4c2e3d218147d69b0f695c18fee8c3` |
| R1, przekroczenie czasu | `64f5cd8209b6446cbde95940503edab3` |
| R1, identyfikacja nakładających się ścian | `fc757f1b4adc4a65babc38a5f752fbae` |
| R2, obie reguły przed grupowaniem, przekroczenie czasu | `d8234cc7525e47d4be7b4fa9417e71a6` |
| R2, komplet pięciu wariantów po grupowaniu | `def732c423dc4265ac2dfae66d0f1fdd` |
| R1, po korekcie | `5fc8db4f448740d68365fed67b51db55` |
| C0.5, ponowienie pierwotnej próby | `246e90d175f24e37a5abd489507550ae` |
| Compact, trzy poziomy rozdzielczości | `578ab5877f134d8c9b859a80c7a2d33a` |
| Macierze 16 × 16 oraz 17 × 17 | `52ad2bbb6530437ba9e88b5c19d8e300` |
| 214 testów po poprawieniu okna F i renderowania projektu | `51518adfb5204bb290d66a6a912152fd` |
| 33 grupy ścian i 212 testów siatki łącznie | `8bb2c10d52e54f208f7cd907ec97b953` |
| 47 testów Rust z zapisem i otwarciem projektu | `8fcfdd1b85c94d9f9eda89017a8a12f7` |
| 668 testów Control Room, typy, ESLint i React Doctor | `85165ab9fe584450b526ca3b9c855eb9` |
